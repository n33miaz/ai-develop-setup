use super::*;

fn artifact(
    id: &str,
    user: &str,
    kind: crate::HandoffArtifactKind,
    body: &str,
) -> crate::HandoffArtifact {
    crate::HandoffArtifact {
        artifact_id: CommonIdV1::new(id.to_owned()).unwrap(),
        user_id: CommonIdV1::new(user.to_owned()).unwrap(),
        kind,
        created_at: CommonTimestampV1::new("2030-01-02T03:04:05Z".to_owned()).unwrap(),
        body: body.to_owned(),
    }
}

#[test]
fn artifact_pair_is_encrypted_atomic_and_isolated_by_user() {
    let path = fixture();
    let mut log = open(&path);
    let state = artifact(
        "state-a",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# state",
    );
    let prompt = artifact(
        "prompt-a",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "read state-a",
    );
    log.store_handoff_artifacts(&state, &prompt).unwrap();
    let user_a = CommonIdV1::new("user-a".to_owned()).unwrap();
    let user_b = CommonIdV1::new("user-b".to_owned()).unwrap();
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &user_a)
            .unwrap(),
        Some(state)
    );
    assert_eq!(
        log.read_handoff_artifact(&prompt.artifact_id, &user_a)
            .unwrap(),
        Some(prompt)
    );
    assert_eq!(
        log.read_handoff_artifact(&CommonIdV1::new("state-a".to_owned()).unwrap(), &user_b)
            .unwrap(),
        None
    );

    let first = artifact(
        "state-b",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# second",
    );
    let duplicate = artifact(
        "prompt-a",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "different",
    );
    assert_eq!(
        log.store_handoff_artifacts(&first, &duplicate),
        Err(StorageError::Constraint)
    );
    assert_eq!(
        log.read_handoff_artifact(&first.artifact_id, &user_a)
            .unwrap(),
        None
    );
}

#[test]
fn empty_artifact_is_rejected_without_writing_the_pair() {
    let path = fixture();
    let mut log = open(&path);
    let state = artifact(
        "state-empty",
        "user-a",
        crate::HandoffArtifactKind::StateDocument,
        "# valid",
    );
    let prompt = artifact(
        "prompt-empty",
        "user-a",
        crate::HandoffArtifactKind::OpeningPrompt,
        "",
    );
    assert_eq!(
        log.store_handoff_artifacts(&state, &prompt),
        Err(StorageError::InvalidEvent)
    );
    let user = CommonIdV1::new("user-a".to_owned()).unwrap();
    assert_eq!(
        log.read_handoff_artifact(&state.artifact_id, &user)
            .unwrap(),
        None
    );
}
