use super::*;

#[test]
fn product_uses_only_the_canonical_database_path() {
    let root = fixture();
    let canonical = root.join("ads").join("audit.db");
    let other = root.join("audit.db");
    let config = configured_for(&canonical);
    let vault = MemoryVault::default();
    assert_eq!(canonical_path(&config), Ok(canonical.clone()));
    drop(open_configured(&canonical, &config, &vault).unwrap());
    assert_eq!(
        open_configured(&other, &config, &vault).unwrap_err(),
        StorageError::NonCanonicalDatabase
    );
    assert!(!other.exists());
}

#[test]
fn independent_databases_keep_separate_anchors() {
    let root = fixture();
    let first = root.join("first.db");
    let second = root.join("second.db");
    let vault = MemoryVault::default();
    std::thread::scope(|scope| {
        let one = scope.spawn(|| {
            open_with(&first, &vault, false)
                .unwrap()
                .append(&event(1))
                .unwrap()
        });
        open_with(&second, &vault, false)
            .unwrap()
            .append(&event(1))
            .unwrap();
        one.join().unwrap();
    });
    assert_eq!(vault.0.lock().unwrap().len(), 2);
    open_with(&first, &vault, false)
        .unwrap()
        .append(&event(2))
        .unwrap();
    assert_eq!(
        open_with(&second, &vault, false)
            .unwrap()
            .head(&event(1).stream)
            .unwrap(),
        1
    );
}

#[test]
fn copied_database_identity_is_rejected_at_a_different_location() {
    let root = fixture();
    let original = root.join("original.db");
    let copy = root.join("copy.db");
    let vault = MemoryVault::default();
    drop(open_with(&original, &vault, false).unwrap());
    fs::copy(&original, &copy).unwrap();
    assert_eq!(
        open_with(&copy, &vault, false).unwrap_err(),
        StorageError::DuplicateDatabaseIdentity
    );
    open_with(&original, &vault, false).unwrap();
}

#[test]
fn canonical_database_adopts_only_its_matching_legacy_anchor_once() {
    let root = fixture();
    let original = root.join("original.db");
    let unrelated = root.join("unrelated.db");
    let source = MemoryVault::default();
    open_with(&original, &source, false)
        .unwrap()
        .append(&event(1))
        .unwrap();
    drop(open_with(&unrelated, &source, false).unwrap());
    let anchor = VaultAnchor::new(source, &original, false).unwrap();
    let slots = anchor.vault.0.lock().unwrap();
    let commitment = slots
        .values()
        .find_map(|secret| {
            let (location, bytes) = secret.expose().split_at(32);
            (location == anchor.location).then_some(bytes)
        })
        .unwrap();
    let migrated = MemoryVault::default();
    migrated
        .store(
            SecretName::AuditAnchor,
            &Secret::new(commitment.to_vec()).unwrap(),
        )
        .unwrap();
    assert_eq!(
        open_with(&unrelated, &migrated, true).unwrap_err(),
        StorageError::AnchorMismatch
    );
    assert_eq!(migrated.0.lock().unwrap().len(), 1);
    open_with(&original, &migrated, true)
        .unwrap()
        .append(&event(2))
        .unwrap();
    assert_eq!(migrated.0.lock().unwrap().len(), 3);
    migrated
        .store(SecretName::AuditAnchor, &Secret::new(vec![0]).unwrap())
        .unwrap();
    drop(open_with(&original, &migrated, true).unwrap());
    let pinned = VaultAnchor::new(migrated.clone(), &original, true).unwrap();
    assert_eq!(pinned.legacy(), Ok(None));
    assert_eq!(pinned.can_create(), Ok(false));
    fs::copy(&unrelated, &original).unwrap();
    assert_eq!(
        open_with(&original, &migrated, true).unwrap_err(),
        StorageError::AnchorMismatch
    );
}

#[test]
fn confirmed_move_recognizes_only_the_current_database() {
    let root = fixture();
    let old = root.join("old.db");
    let moved = root.join("moved.db");
    let old_config = configured_for(&old);
    let config = configured_for(&moved);
    let vault = MemoryVault::default();
    drop(open_configured(&old, &old_config, &vault).unwrap());
    fs::copy(&old, &moved).unwrap();
    open_configured(&old, &old_config, &vault)
        .unwrap()
        .append(&event(1))
        .unwrap();
    let (path, anchor) = canonical_anchor(&moved, &config, false, vault.clone(), &[]).unwrap();
    let plan = || EventLog::plan_reanchor(&path, &config, Box::new(Keys), &anchor);
    assert_eq!(plan(), Err(StorageError::AnchorMismatch));
    fs::copy(&old, &moved).unwrap();
    let proposed = plan().unwrap();
    let summary = proposed.summary();
    assert_eq!(summary.previous_id, Some(summary.proposed_id));
    assert_eq!(summary.location_changed, Some(true));
    assert_eq!(
        open_configured(&moved, &config, &vault).unwrap_err(),
        StorageError::DuplicateDatabaseIdentity
    );
    EventLog::reanchor(&path, &config, Box::new(Keys), &anchor, proposed).unwrap();
    assert_eq!(
        open_configured(&moved, &config, &vault)
            .unwrap()
            .head(&event(1).stream),
        Ok(1)
    );
    assert_eq!(
        open_configured(&old, &old_config, &vault).unwrap_err(),
        StorageError::DuplicateDatabaseIdentity
    );
}

#[test]
fn confirmed_empty_replacement_keeps_the_old_database_in_quarantine() {
    let root = fixture();
    let path = root.join("audit.db");
    let quarantine = root.join("quarantined.db");
    let config = configured_for(&path);
    let vault = MemoryVault::default();
    open_configured(&path, &config, &vault)
        .unwrap()
        .append(&event(1))
        .unwrap();
    fs::rename(&path, &quarantine).unwrap();
    assert!(open_configured(&path, &config, &vault).is_err());
    assert!(!path.exists());
    drop(ads_storage::AuditStore::open(&path, &config).unwrap());
    let (canonical, anchor) = canonical_anchor(&path, &config, false, vault.clone(), &[]).unwrap();
    let plan = EventLog::plan_reanchor(&canonical, &config, Box::new(Keys), &anchor).unwrap();
    let summary = plan.summary();
    assert_ne!(summary.previous_id, Some(summary.proposed_id));
    assert_eq!(summary.previous_position, Some(1));
    assert_eq!(summary.proposed_position, 0);
    assert_eq!(
        open_configured(&path, &config, &vault).unwrap_err(),
        StorageError::AnchorMismatch
    );
    EventLog::reanchor(&canonical, &config, Box::new(Keys), &anchor, plan).unwrap();
    let log = open_configured(&path, &config, &vault).unwrap();
    assert_eq!(log.head(&event(1).stream), Ok(0));
    drop(log);
    assert!(quarantine.exists());
    fs::copy(&quarantine, &path).unwrap();
    assert_eq!(
        open_configured(&path, &config, &vault).unwrap_err(),
        StorageError::AnchorMismatch
    );
}

#[test]
fn interrupted_legacy_adoption_finishes_binding_on_reopen() {
    let root = fixture();
    let path = root.join("audit.db");
    let config = configured_for(&path);
    let vault = MemoryVault::default();
    let log = open_with(&path, &vault, false).unwrap();
    drop(log);
    let (_, anchor) = canonical_anchor(&path, &config, false, vault.clone(), &[]).unwrap();
    let plan = EventLog::plan_reanchor(&path, &config, Box::new(Keys), &anchor).unwrap();
    let id = plan.summary().proposed_id;
    anchor
        .store_secret(SecretName::AuditAnchor, plan.proposed_commitment().to_vec())
        .unwrap();
    assert_eq!(anchor.pinned_id(), Ok(None));
    drop(open_configured(&path, &config, &vault).unwrap());
    assert_eq!(anchor.pinned_id(), Ok(Some(id)));
    assert_eq!(anchor.legacy(), Ok(None));
}

#[test]
fn scoped_record_validates_commitment_encoding() {
    let root = fixture();
    let store = VaultAnchor::new(MemoryVault::default(), &root.join("audit.db"), false).unwrap();
    let id = [17; 32];
    assert_eq!(store.read(id), Ok(None));
    let mut commitment = [17; size_of::<Commitment>()];
    commitment[0] = COMMITMENT_VERSION;
    store.store(id, &commitment).unwrap();
    assert_eq!(store.read(id), Ok(Some(commitment)));
    store
        .store_secret(SecretName::AuditAnchorFor(id), vec![1])
        .unwrap();
    assert_eq!(store.read(id), Err(StorageError::AnchorMismatch));
    commitment[0] += 1;
    store.store(id, &commitment).unwrap();
    assert_eq!(store.read(id), Err(StorageError::UnsupportedSchema));
}
