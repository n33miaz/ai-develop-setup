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

fn generated(id: &str) -> (HandoffDocument, OpeningPrompt) {
    let text = || "text".to_owned();
    generate(&HandoffInput {
        lineage: CommonIdV1::new("lineage-1").unwrap(),
        current_number: 1,
        previous_document_id: None,
        document_id: CommonIdV1::new(id).unwrap(),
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
    .unwrap()
}

fn prompt(id: &str) -> OpeningPrompt {
    generated(id).1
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
    let (document, prompt) = generated("state-1");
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

fn second_record() -> RecordSessionHandoffV2 {
    let mut value = serde_json::to_value(record()).unwrap();
    for (field, text) in [
        ("id", "handoff-2"),
        ("source_session_id", "target-1"),
        ("target_session_id", "target-2"),
        ("previous_handoff_id", "handoff-1"),
        ("created_at", "2030-01-03T03:04:05Z"),
        ("state_document_id", "state-2"),
        ("opening_prompt_id", "prompt-2"),
    ] {
        value[field] = text.into();
    }
    value["number"] = 3.into();
    serde_json::from_value(value).unwrap()
}

/// Stores texts for `record` without the checks of `persist_handoff`.
fn store(storage: &mut EventLog, record: &RecordSessionHandoffV2, prompt: &str, at: &str) {
    let artifact = |id: &CommonIdV1, kind, body: &str| HandoffArtifact {
        artifact_id: id.clone(),
        user_id: user(),
        kind,
        created_at: CommonTimestampV1::new(at).unwrap(),
        body: body.into(),
    };
    storage
        .store_handoff_artifacts(
            &artifact(
                &record.state_document_id,
                HandoffArtifactKind::StateDocument,
                "# State",
            ),
            &artifact(
                &record.opening_prompt_id,
                HandoffArtifactKind::OpeningPrompt,
                prompt,
            ),
        )
        .unwrap();
}

#[test]
fn each_session_opens_with_the_texts_of_the_handoff_that_created_it() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let mut chain = Vec::new();
    for (record, state) in [(record(), "state-1"), (second_record(), "state-2")] {
        let mut document = document(state);
        document.markdown = format!("# Handoff {state}");
        persist_handoff(
            &mut chain,
            record,
            &document,
            &prompt(state),
            &mut storage,
            |chain, record| {
                chain.push(record);
                Ok::<_, ()>(())
            },
        )
        .unwrap();
    }

    for (session, state) in [("target-1", "state-1"), ("target-2", "state-2")] {
        let session = CommonIdV1::new(session).unwrap();
        let opening = read_opening(&chain, &session, &user(), &storage)
            .unwrap()
            .unwrap();
        assert_eq!(opening.prompt, prompt(state));
        assert_eq!(opening.state_document_id.as_str(), state);
        assert_eq!(opening.state_document, format!("# Handoff {state}"));
    }
}

#[test]
fn the_first_session_has_no_opening() {
    let fixture = Fixture::new();
    let storage = fixture.open();
    let first = CommonIdV1::new("source-1").unwrap();
    for chain in [vec![], vec![record()]] {
        let opening = read_opening(&chain, &first, &user(), &storage).unwrap();
        assert!(opening.is_none());
    }
}

#[test]
fn an_opening_is_refused_to_other_users_and_unknown_sessions() {
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    let record = record();
    store(
        &mut storage,
        &record,
        &prompt("state-1").0,
        record.created_at.as_str(),
    );
    let chain = [record];
    let other = CommonIdV1::new("user-2").unwrap();
    for (session, user) in [
        ("target-1", &other),
        ("source-1", &other),
        ("elsewhere", &user()),
    ] {
        let session = CommonIdV1::new(session).unwrap();
        assert!(matches!(
            read_opening(&chain, &session, user, &storage),
            Err(OpeningError::UnknownSession)
        ));
    }
}

#[test]
fn an_opening_needs_the_exact_stored_pair_and_a_valid_chain() {
    let record = record();
    let session = record.target_session_id.clone();
    let created_at = record.created_at.as_str();
    let good = prompt("state-1").0;

    let fixture = Fixture::new();
    let storage = fixture.open();
    assert!(matches!(
        read_opening(std::slice::from_ref(&record), &session, &user(), &storage),
        Err(OpeningError::MissingArtifact)
    ));
    assert!(matches!(
        read_opening(&[second_record()], &session, &user(), &storage),
        Err(OpeningError::Chain(ChainError::PreviousHandoff))
    ));

    let mut swapped = record.clone();
    std::mem::swap(
        &mut swapped.state_document_id,
        &mut swapped.opening_prompt_id,
    );
    for (listed, text, at) in [
        (&record, prompt("state-10").0, created_at),
        (&record, good.clone(), "2030-01-01T00:00:00Z"),
        (&swapped, good, created_at),
    ] {
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        store(&mut storage, &record, &text, at);
        assert!(matches!(
            read_opening(std::slice::from_ref(listed), &session, &user(), &storage),
            Err(OpeningError::InvalidArtifacts)
        ));
    }
}

#[test]
fn the_opening_instruction_must_name_the_recorded_document() {
    let record = record();
    // The session name cites the recorded document, the instruction tells to read another one.
    let decoys = ["`state-1`".to_owned(), prompt("state-1").0];
    for decoy in decoys {
        let text = prompt("state-2")
            .0
            .replacen("session \"", &format!("session \"{decoy} "), 1);
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        let result = persist_handoff(
            &mut Vec::new(),
            record.clone(),
            &document("state-1"),
            &OpeningPrompt(text.clone()),
            &mut storage,
            |chain, record| {
                chain.push(record);
                Ok::<_, ()>(())
            },
        );
        assert!(
            matches!(result, Err(PersistHandoffError::InvalidArtifacts)),
            "{decoy}"
        );

        store(&mut storage, &record, &text, record.created_at.as_str());
        let session = &record.target_session_id;
        assert!(
            matches!(
                read_opening(std::slice::from_ref(&record), session, &user(), &storage),
                Err(OpeningError::InvalidArtifacts)
            ),
            "{decoy}"
        );
    }
}

#[test]
fn an_opening_compares_creation_instants_not_their_spelling() {
    let record = record();
    for (at, same) in [
        ("2030-01-02T03:04:05.000000Z", true),
        ("2030-01-02T03:04:05.000001Z", false),
    ] {
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        store(&mut storage, &record, &prompt("state-1").0, at);
        let result = read_opening(
            std::slice::from_ref(&record),
            &record.target_session_id,
            &user(),
            &storage,
        );
        match result {
            Ok(opening) => assert!(same && opening.is_some(), "{at}"),
            Err(error) => assert!(
                !same && matches!(error, OpeningError::InvalidArtifacts),
                "{at}: {error}"
            ),
        }
    }
}

#[test]
fn a_prompt_with_an_earlier_wording_still_opens_the_session() {
    let record = record();
    for text in [
        "Read the product handoff document `state-1` first.",
        "You are continuing work as session \"lineage-1 n2\". Before anything else, read the \
         handoff document `state-1` kept by the product, then confirm the open work.",
    ] {
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        let mut chain = Vec::new();
        persist_handoff(
            &mut chain,
            record.clone(),
            &document("state-1"),
            &OpeningPrompt(text.into()),
            &mut storage,
            |chain, record| {
                chain.push(record);
                Ok::<_, ()>(())
            },
        )
        .unwrap();

        let opening = read_opening(&chain, &record.target_session_id, &user(), &storage)
            .unwrap()
            .unwrap();
        assert_eq!(opening.prompt.0, text);
    }
}

#[test]
fn an_earlier_wording_must_quote_only_the_recorded_document() {
    let record = record();
    for text in [
        "Read the product handoff document `state-10` first.",
        "Read the product handoff document state-1 first.",
        "Read the product handoff document `state-1 first.",
        "Session \"`state-1`\". Read the product handoff document `state-2` first.",
        "Session \"`state-1\". Read the product handoff document `state-2` first.",
        "Read the product handoff document `state-1` first, then `state-2`.",
    ] {
        let fixture = Fixture::new();
        let mut storage = fixture.open();
        store(&mut storage, &record, text, record.created_at.as_str());
        let session = &record.target_session_id;
        assert!(
            matches!(
                read_opening(std::slice::from_ref(&record), session, &user(), &storage),
                Err(OpeningError::InvalidArtifacts)
            ),
            "{text}"
        );
    }
}

#[test]
fn a_session_name_with_backticks_does_not_hide_the_instruction() {
    let record = record();
    let text = prompt("state-1")
        .0
        .replacen("session \"", "session \"`draft` ", 1);
    let fixture = Fixture::new();
    let mut storage = fixture.open();
    store(&mut storage, &record, &text, record.created_at.as_str());
    let opening = read_opening(
        std::slice::from_ref(&record),
        &record.target_session_id,
        &user(),
        &storage,
    )
    .unwrap()
    .unwrap();
    assert_eq!(opening.prompt.0, text);
}

#[test]
fn an_invalid_chain_of_another_user_is_an_unknown_session() {
    let fixture = Fixture::new();
    let storage = fixture.open();
    let other = CommonIdV1::new("user-2").unwrap();
    let mut repeated = second_record();
    repeated.id = record().id;
    for chain in [vec![second_record()], vec![record(), repeated]] {
        for session in ["source-1", "target-1", "target-2", "elsewhere"] {
            let session = CommonIdV1::new(session).unwrap();
            assert!(matches!(
                read_opening(&chain, &session, &other, &storage),
                Err(OpeningError::UnknownSession)
            ));
            assert!(matches!(
                read_opening(&chain, &session, &user(), &storage),
                Err(OpeningError::Chain(_))
            ));
        }
    }
}
