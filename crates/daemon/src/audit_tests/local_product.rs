use super::*;

#[test]
fn open_product_keeps_its_validated_column_key() {
    let fixture = LocalFixture::new();
    let (log, _) = fixture.open().unwrap();
    log.log().unwrap().append(&event(1)).unwrap();
    fixture.vault.remove(SecretName::StorageKey).unwrap();
    assert_eq!(log.log().unwrap().verify_chain(), Ok(1));
}

#[cfg(windows)]
#[test]
fn local_product_restarts_with_the_windows_vault() {
    let fixture = LocalFixture::new();
    let mut run = [0; 16];
    getrandom::fill(&mut run).unwrap();
    let vault = Arc::new(ads_adapter_vault::TestVault::new(u128::from_be_bytes(run)));
    let open = || {
        open_local_product_in(
            &fixture.root.path.join("vault"),
            &fixture.storage,
            vault.clone(),
            None,
            &[],
        )
    };
    let (log, ids) = open().unwrap();
    log.log().unwrap().append(&event(1)).unwrap();
    drop(log);
    let (log, reopened_ids) = open().unwrap();
    assert_eq!(ids, reopened_ids);
    assert_eq!(log.log().unwrap().verify_chain(), Ok(1));
    drop(log);
    vault.remove(SecretName::StorageKey).unwrap();
    assert!(matches!(
        open(),
        Err(crate::product::StartupError::Audit(
            ProductLogError::Storage(StorageError::KeyUnavailable)
        ))
    ));
}

#[test]
fn local_product_provisions_on_first_start() {
    let fixture = LocalFixture::new();
    assert!(!fixture.identities().exists());
    assert!(
        fixture
            .vault
            .read(SecretName::StorageKey)
            .unwrap()
            .is_none()
    );
    let (log, ids) = fixture.open().unwrap();
    let key = fixture.vault.read(SecretName::StorageKey).unwrap().unwrap();
    assert_eq!(key.expose().len(), 32);
    let text = fs::read_to_string(fixture.identities()).unwrap();
    assert_eq!(
        toml::from_str::<crate::product::LocalIdentities>(&text).unwrap(),
        ids
    );
    assert_eq!(log.log().unwrap().verify_chain(), Ok(0));
    let (queue, approvals) = crate::product::controls(log, ids, &[], 1024 * 1024).unwrap();
    assert!(matches!(
        fixture.open(),
        Err(crate::product::StartupError::Audit(
            ProductLogError::Storage(StorageError::Busy)
        ))
    ));
    drop((queue, approvals));
    assert!(fixture.open().is_ok());
}

#[test]
fn local_product_restart_reuses_ids_and_decrypts_history() {
    use ads_contracts::RecordTaskQueueV1State::{Enabled, Stopped};

    use crate::{approvals::ApprovalControl, auth::Token, queue::QueueControl};

    let fixture = LocalFixture::new();
    let (log, ids) = fixture.open().unwrap();
    let queue_id = ids.queue_id.clone();
    let token = Token::generate().unwrap();
    let bootstrap = zeroize::Zeroizing::new(token.desktop_bootstrap(1));
    let local = token
        .open_session(bootstrap.split_once(' ').unwrap().1)
        .unwrap();
    let (queue, approvals) = crate::product::controls(log, ids, &[], 1024 * 1024).unwrap();
    assert!(approvals.pending(&local).unwrap().approvals.is_empty());
    queue
        .create(&local, &queue_id, &crate::events::new_id().unwrap())
        .unwrap();
    queue
        .start(&local, &queue_id, &crate::events::new_id().unwrap())
        .unwrap();
    assert_eq!(queue.state(&local, &queue_id).unwrap(), Enabled);
    drop((queue, approvals));

    let (log, reopened_ids) = fixture.open().unwrap();
    assert_eq!(queue_id, reopened_ids.queue_id);
    assert_eq!(log.log().unwrap().verify_chain(), Ok(2));
    let (queue, approvals) = crate::product::controls(log, reopened_ids, &[], 1024 * 1024).unwrap();
    assert_eq!(queue.state(&local, &queue_id).unwrap(), Stopped);
    assert!(approvals.pending(&local).unwrap().approvals.is_empty());
}

#[test]
fn local_product_refuses_to_replace_a_missing_key() {
    let fixture = LocalFixture::new();
    let (log, _) = fixture.open().unwrap();
    log.log().unwrap().append(&event(1)).unwrap();
    drop(log);
    fixture.vault.remove(SecretName::StorageKey).unwrap();
    assert!(matches!(
        fixture.open(),
        Err(crate::product::StartupError::Audit(
            ProductLogError::Storage(StorageError::KeyUnavailable)
        ))
    ));
    assert!(
        fixture
            .vault
            .read(SecretName::StorageKey)
            .unwrap()
            .is_none()
    );
}

#[test]
fn local_product_preserves_corrupt_identities_and_refuses_missing_ones() {
    use crate::product::{IdentityError, StartupError};
    let fixture = LocalFixture::new();
    drop(fixture.open().unwrap());
    let path = fixture.identities();
    let saved = path.with_extension("backup");
    fs::rename(&path, &saved).unwrap();
    assert!(matches!(
        fixture.open(),
        Err(StartupError::Identity(IdentityError::Missing))
    ));
    fs::rename(&saved, &path).unwrap();
    let damaged = "queue_id = 7";
    fs::write(&path, damaged).unwrap();
    assert!(matches!(
        fixture.open(),
        Err(StartupError::Identity(IdentityError::Invalid))
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), damaged);
}
