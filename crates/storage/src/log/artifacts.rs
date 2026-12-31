//! Handoff artifact rows: encrypted body, authenticated clear columns and a keyed chain of their
//! own that starts at the log genesis. The commitment covers its head.
use super::*;

const ARTIFACT_COLUMNS: &str = "sequence, event_position, artifact_id, user_id, kind, created_at, \
     key_id, nonce, encrypted_body, prev_chain, chain";

/// One `handoff_artifact` row as stored.
pub(super) struct ArtifactRow {
    sequence: i64,
    event_position: i64,
    artifact_id: String,
    user_id: String,
    kind: String,
    created_at: String,
    key_id: String,
    nonce: Vec<u8>,
    encrypted_body: Vec<u8>,
    prev_chain: Vec<u8>,
    chain: Vec<u8>,
}

impl ArtifactRow {
    fn from_sql(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            sequence: r.get(0)?,
            event_position: r.get(1)?,
            artifact_id: r.get(2)?,
            user_id: r.get(3)?,
            kind: r.get(4)?,
            created_at: r.get(5)?,
            key_id: r.get(6)?,
            nonce: r.get(7)?,
            encrypted_body: r.get(8)?,
            prev_chain: r.get(9)?,
            chain: r.get(10)?,
        })
    }

    /// Every clear column except the key id, which the cipher binds itself.
    fn associated<R>(&self, use_fields: impl FnOnce(&[Option<&[u8]>]) -> R) -> R {
        use_fields(&[
            Some(HANDOFF_ARTIFACT_LABEL),
            Some(&self.sequence.to_be_bytes()),
            Some(&self.event_position.to_be_bytes()),
            Some(self.artifact_id.as_bytes()),
            Some(self.user_id.as_bytes()),
            Some(self.kind.as_bytes()),
            Some(self.created_at.as_bytes()),
            Some(&self.prev_chain),
        ])
    }

    /// Every column, ciphertext included, for the chain MAC.
    fn chained<R>(&self, use_fields: impl FnOnce(&[Option<&[u8]>]) -> R) -> R {
        use_fields(&[
            Some(HANDOFF_CHAIN_LABEL),
            Some(&self.prev_chain),
            Some(&self.sequence.to_be_bytes()),
            Some(&self.event_position.to_be_bytes()),
            Some(self.artifact_id.as_bytes()),
            Some(self.user_id.as_bytes()),
            Some(self.kind.as_bytes()),
            Some(self.created_at.as_bytes()),
            Some(self.key_id.as_bytes()),
            Some(&self.nonce),
            Some(&self.encrypted_body),
        ])
    }

    /// The row that follows the last one, sealed and linked to it.
    pub(super) fn seal(
        tx: &Transaction<'_>,
        artifact: &HandoffArtifact,
        key_id: &KeyId,
        key: &SecretKey,
    ) -> Result<Self, StorageError> {
        let (last, prev_chain) = match artifact_head(tx)? {
            Some(head) => head,
            None => (0, genesis(tx)?),
        };
        let event_position =
            tx.query_row("SELECT coalesce(max(position), 0) FROM event", [], |row| {
                row.get(0)
            })?;
        let mut row = Self {
            sequence: last + 1,
            event_position,
            artifact_id: artifact.artifact_id.as_str().to_owned(),
            user_id: artifact.user_id.as_str().to_owned(),
            kind: artifact.kind.as_str().to_owned(),
            created_at: artifact.created_at.as_str().to_owned(),
            key_id: key_id.as_str().to_owned(),
            nonce: Vec::new(),
            encrypted_body: Vec::new(),
            prev_chain,
            chain: Vec::new(),
        };
        let sealed = row.associated(|fields| {
            cipher::encrypt_with(
                key_id,
                key,
                &AssociatedData(fields),
                artifact.body.as_bytes(),
            )
        })?;
        row.nonce = sealed.nonce.to_vec();
        row.encrypted_body = sealed.bytes;
        row.chain = row
            .chained(|fields| ChainKey::derive(key).mac(fields))
            .to_vec();
        Ok(row)
    }

    pub(super) fn insert(&self, tx: &Transaction<'_>) -> Result<(), StorageError> {
        tx.execute(
            &format!(
                "INSERT INTO handoff_artifact ({ARTIFACT_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            params![
                self.sequence,
                self.event_position,
                self.artifact_id,
                self.user_id,
                self.kind,
                self.created_at,
                self.key_id,
                self.nonce,
                self.encrypted_body,
                self.prev_chain,
                self.chain,
            ],
        )?;
        Ok(())
    }

    fn open(self, keys: &dyn KeyProvider) -> Result<HandoffArtifact, StorageError> {
        let ciphertext = Ciphertext {
            key_id: KeyId::new(&self.key_id)?,
            nonce: self
                .nonce
                .as_slice()
                .try_into()
                .map_err(|_| StorageError::Corrupt)?,
            bytes: self.encrypted_body.clone(),
        };
        let plaintext =
            self.associated(|fields| cipher::decrypt(keys, &AssociatedData(fields), &ciphertext))?;
        Ok(HandoffArtifact {
            artifact_id: CommonIdV1::new(self.artifact_id).map_err(|_| StorageError::Corrupt)?,
            user_id: CommonIdV1::new(self.user_id).map_err(|_| StorageError::Corrupt)?,
            kind: match self.kind.as_str() {
                "state_document" => HandoffArtifactKind::StateDocument,
                "opening_prompt" => HandoffArtifactKind::OpeningPrompt,
                _ => return Err(StorageError::Corrupt),
            },
            created_at: CommonTimestampV1::new(self.created_at)
                .map_err(|_| StorageError::Corrupt)?,
            body: String::from_utf8(plaintext.to_vec()).map_err(|_| StorageError::Tampered)?,
        })
    }
}

/// Sequence and link of the last artifact row.
pub(super) fn artifact_head(
    tx: &rusqlite::Connection,
) -> Result<Option<(i64, Vec<u8>)>, StorageError> {
    Ok(tx
        .query_row(
            "SELECT sequence, chain FROM handoff_artifact ORDER BY sequence DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// The provider's key for a stored id. An id that no registration backs is `Tampered`.
fn registered_key(
    tx: &rusqlite::Connection,
    keys: &dyn KeyProvider,
    id: &str,
) -> Result<SecretKey, StorageError> {
    let id = KeyId::new(id).map_err(|_| StorageError::Tampered)?;
    if !check_registered(tx, keys, &id)? {
        return Err(StorageError::Tampered);
    }
    Ok(keys.by_id(&id)?)
}

/// Authenticates every artifact row against a log of `events` events. `Tampered` for a changed,
/// missing or foreign row or half a pair; `WrongKey` and `KeyUnavailable` when the provider's key is at fault.
pub(super) fn verify_artifacts_in(
    tx: &rusqlite::Connection,
    keys: &dyn KeyProvider,
    events: i64,
) -> Result<(), StorageError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {ARTIFACT_COLUMNS} FROM handoff_artifact ORDER BY sequence"
    ))?;
    let mut rows = statement.query([])?;
    let mut active: Option<(String, ChainKey)> = None;
    let mut previous = genesis(tx)?;
    let mut count: i64 = 0;
    while let Some(row) = rows.next()? {
        let row = ArtifactRow::from_sql(row)?;
        count += 1;
        // Rows are stored in pairs: the state document on the odd sequence, then its prompt.
        let kind = if count % 2 == 1 {
            "state_document"
        } else {
            "opening_prompt"
        };
        if row.sequence != count
            || row.kind != kind
            || row.prev_chain != previous
            || row.event_position > events
        {
            return Err(StorageError::Tampered);
        }
        if active.as_ref().is_none_or(|(id, _)| id != &row.key_id) {
            let key = registered_key(tx, keys, &row.key_id)?;
            active = Some((row.key_id.clone(), ChainKey::derive(&key)));
        }
        let (_, key) = active.as_ref().expect("active key for this row");
        if !row.chained(|fields| key.verify(fields, &row.chain)) {
            return Err(StorageError::Tampered);
        }
        previous = row.chain;
    }
    if count % 2 != 0 {
        return Err(StorageError::Tampered);
    }
    Ok(())
}

/// The artifact, found on the table and never through its index: the chain covers the table alone.
pub(super) fn read_artifact_in(
    tx: &rusqlite::Connection,
    keys: &dyn KeyProvider,
    artifact_id: &CommonIdV1,
    user_id: &CommonIdV1,
) -> Result<Option<HandoffArtifact>, StorageError> {
    let row = tx
        .query_row(
            &format!(
                "SELECT {ARTIFACT_COLUMNS} FROM handoff_artifact NOT INDEXED
                 WHERE artifact_id = ?1 AND user_id = ?2"
            ),
            params![artifact_id.as_str(), user_id.as_str()],
            ArtifactRow::from_sql,
        )
        .optional()?;
    let Some(row) = row else {
        return Ok(None);
    };
    registered_key(tx, keys, &row.key_id)?;
    row.open(keys).map(Some)
}
