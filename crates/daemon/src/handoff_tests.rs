use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use ads_contracts::RecordSessionHandoffV2;
use ads_core::handoff_document::{
    HandoffDocument, HandoffInput, NextStep, OpeningPrompt, generate,
};
use ads_storage::{
    EventLog, HandoffArtifact, HandoffArtifactKind, StorageConfig, StorageError,
    anchor::AnchorStore,
    cipher::{CipherError, KeyId, KeyProvider, SecretKey},
};

use super::*;

struct Keys;

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let id = KeyId::new("handoff-test-key")?;
        Ok((id, self.by_id(&KeyId::new("handoff-test-key")?)?))
    }

    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        if id.as_str() != "handoff-test-key" {
            return Err(CipherError::KeyUnavailable);
        }
        Ok(SecretKey::new(&[29; 32]))
    }
}

#[derive(Default)]
struct Anchor(Mutex<Option<[u8; 105]>>);

impl AnchorStore for Anchor {
    fn can_create(&self) -> Result<bool, StorageError> {
        Ok(self.0.lock().unwrap().is_none())
    }

    fn read(&self, _: [u8; 32]) -> Result<Option<[u8; 105]>, StorageError> {
        Ok(*self.0.lock().unwrap())
    }

    fn store(&self, _: [u8; 32], commitment: &[u8; 105]) -> Result<(), StorageError> {
        *self.0.lock().unwrap() = Some(*commitment);
        Ok(())
    }
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.test-tmp");
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join(format!(
            "handoff-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> EventLog {
        EventLog::open(
            &self.0.join("audit.db"),
            &StorageConfig::defaults(),
            Box::new(Keys),
            Box::new(Anchor::default()),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn record() -> RecordSessionHandoffV2 {
    serde_json::from_value(serde_json::json!({
        "id": "handoff-1",
        "source_session_id": "source-1",
        "target_session_id": "target-1",
        "previous_handoff_id": null,
        "trigger": "context_limit",
        "lineage": "lineage-1",
        "number": 2,
        "created_at": "2030-01-02T03:04:05Z",
        "state_document_id": "state-1",
        "opening_prompt_id": "prompt-1",
        "consent": {
            "user_id": "user-1",
            "channel": "local",
            "event_id": "01J00000000000000000000000"
        }
    }))
    .unwrap()
}

fn document(id: &str) -> HandoffDocument {
    HandoffDocument {
        session_name: "lineage n2".into(),
        number: 2,
        document_id: CommonIdV1::new(id).unwrap(),
        previous_document_id: None,
        markdown: "# Handoff state".into(),
    }
}

fn prompt(id: &str) -> OpeningPrompt {
    OpeningPrompt(format!("Read the product handoff document `{id}` first."))
}

fn user() -> CommonIdV1 {
    CommonIdV1::new("user-1").unwrap()
}

#[test]
fn validation_failure_leaves_chain_and_artifact_store_unchanged() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let mut chain = Vec::new();
    let record = record();
    let id = record.state_document_id.clone();

    let result = persist_handoff(
        &mut chain,
        record,
        &document("state-1"),
        &prompt("state-1"),
        &mut storage,
        |_, _| Err("consent rejected"),
    );

    assert!(matches!(
        result,
        Err(PersistHandoffError::Validation("consent rejected"))
    ));
    assert!(chain.is_empty());
    assert_eq!(storage.read_handoff_artifact(&id, &user()).unwrap(), None);
}

#[test]
fn storage_failure_does_not_complete_the_handoff_chain() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let existing = HandoffArtifact {
        artifact_id: CommonIdV1::new("prompt-1").unwrap(),
        user_id: user(),
        kind: HandoffArtifactKind::OpeningPrompt,
        created_at: CommonTimestampV1::new("2030-01-01T00:00:00Z").unwrap(),
        body: "already stored".into(),
    };
    let other = HandoffArtifact {
        artifact_id: CommonIdV1::new("other-state").unwrap(),
        user_id: user(),
        kind: HandoffArtifactKind::StateDocument,
        created_at: existing.created_at.clone(),
        body: "existing".into(),
    };
    storage.store_handoff_artifacts(&other, &existing).unwrap();

    let mut chain = Vec::new();
    let state_id = CommonIdV1::new("state-1").unwrap();
    let result = persist_handoff(
        &mut chain,
        record(),
        &document("state-1"),
        &prompt("state-1"),
        &mut storage,
        |chain, record| {
            chain.push(record);
            Ok::<_, ()>(())
        },
    );

    assert!(matches!(
        result,
        Err(PersistHandoffError::Storage(StorageError::Constraint))
    ));
    assert!(chain.is_empty());
    assert_eq!(
        storage.read_handoff_artifact(&state_id, &user()).unwrap(),
        None
    );
}

#[test]
fn successful_handoff_persists_the_prompt_and_completes_the_chain() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let mut chain = Vec::new();
    let record = record();
    let state_id = record.state_document_id.clone();
    let prompt_id = record.opening_prompt_id.clone();
    let expected_prompt = prompt("state-1");

    persist_handoff(
        &mut chain,
        record.clone(),
        &document("state-1"),
        &expected_prompt,
        &mut storage,
        |chain, record| {
            chain.push(record);
            Ok::<_, ()>(())
        },
    )
    .unwrap();

    assert_eq!(chain, vec![record]);
    assert_eq!(
        storage
            .read_handoff_artifact(&state_id, &user())
            .unwrap()
            .unwrap()
            .body,
        "# Handoff state"
    );
    assert_eq!(
        storage
            .read_handoff_artifact(&prompt_id, &user())
            .unwrap()
            .unwrap()
            .body,
        expected_prompt.0
    );
}

#[test]
fn invalid_artifact_pair_never_reaches_storage() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let mut chain = Vec::new();
    let state_id = CommonIdV1::new("state-1").unwrap();

    let result = persist_handoff(
        &mut chain,
        record(),
        &document("different-state"),
        &prompt("state-1"),
        &mut storage,
        |chain, record| {
            chain.push(record);
            Ok::<_, ()>(())
        },
    );

    assert!(matches!(result, Err(PersistHandoffError::InvalidArtifacts)));
    assert!(chain.is_empty());
    assert_eq!(
        storage.read_handoff_artifact(&state_id, &user()).unwrap(),
        None
    );
}

#[test]
fn prompt_must_reference_the_exact_document() {
    for wrong in ["state-10", "my-state-1", "state-1.old"] {
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        let mut chain = Vec::new();

        let result = persist_handoff(
            &mut chain,
            record(),
            &document("state-1"),
            &prompt(wrong),
            &mut storage,
            |chain, record| {
                chain.push(record);
                Ok::<_, ()>(())
            },
        );

        assert!(
            matches!(result, Err(PersistHandoffError::InvalidArtifacts)),
            "{wrong}"
        );
        assert!(chain.is_empty());
        let state_id = CommonIdV1::new("state-1").unwrap();
        assert_eq!(
            storage.read_handoff_artifact(&state_id, &user()).unwrap(),
            None
        );
    }
}

#[test]
fn generated_prompt_is_accepted() {
    let text = || "text".to_owned();
    let (document, prompt) = generate(&HandoffInput {
        lineage: CommonIdV1::new("lineage-1").unwrap(),
        current_number: 1,
        previous_document_id: None,
        document_id: CommonIdV1::new("state-1").unwrap(),
        created_at: CommonTimestampV1::new("2030-01-02T03:04:05Z").unwrap(),
        goal: text(),
        open_work: vec![],
        next_step: NextStep {
            action: text(),
            place: text(),
            check: text(),
        },
        decisions: vec![],
        rules_in_force: vec![],
        locations: vec![],
        recovery: text(),
    })
    .unwrap();
    let fixture = Fixture::new();
    let mut chain = Vec::new();

    persist_handoff(
        &mut chain,
        record(),
        &document,
        &prompt,
        &mut fixture.open(),
        |chain, record| {
            chain.push(record);
            Ok::<_, ()>(())
        },
    )
    .unwrap();

    assert_eq!(chain, vec![record()]);
}
