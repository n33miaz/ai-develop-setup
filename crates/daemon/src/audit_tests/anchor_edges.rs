use super::*;

const ID: DatabaseId = [7; 32];
const OTHER_ID: DatabaseId = [9; 32];

/// A real recovery plan for a database in `root`.
fn plan_in(root: &Path) -> ReanchorPlan {
    let path = root.join("plan.db");
    let vault = MemoryVault::default();
    drop(open_with(&path, &vault, false).unwrap());
    let anchor = VaultAnchor::new(vault, &normalized_path(&path).unwrap(), false).unwrap();
    EventLog::plan_reanchor(&path, &StorageConfig::defaults(), Box::new(Keys), &anchor).unwrap()
}

fn anchor_at(root: &Path, canonical: bool) -> VaultAnchor<TestVault> {
    VaultAnchor::new(TestVault::default(), &root.join("audit.db"), canonical).unwrap()
}

fn stored<V: Vault>(anchor: &VaultAnchor<V>, name: SecretName) -> Option<Vec<u8>> {
    anchor
        .read_secret(name)
        .unwrap()
        .map(|secret| secret.expose().to_vec())
}

#[test]
fn normalized_path_resolves_the_folder_and_keeps_the_file_name() {
    let root = Fixture::new("normalized-folder", &["target"]);
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    let link = root.join("link");
    link_folder(&link, &target);
    let missing = normalized_path(&link.join("audit.db"));
    fs::write(target.join("audit.db"), []).unwrap();
    let existing = normalized_path(&link.join("audit.db"));
    unlink_folder(&link);
    assert_eq!(missing, Ok(target.join("audit.db")));
    assert_eq!(existing, Ok(target.join("audit.db")));
    assert_eq!(
        normalized_path(Path::new("..")),
        Err(StorageError::CantOpen)
    );
}

#[test]
fn normalized_path_refuses_a_final_component_that_is_a_link() {
    let root = Fixture::new("normalized-link", &["target"]);
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    let link = root.join("audit.db");
    link_folder(&link, &target);
    let result = normalized_path(&link);
    unlink_folder(&link);
    assert_eq!(result, Err(StorageError::NonCanonicalDatabase));
}

#[cfg(windows)]
#[test]
fn normalized_path_reports_a_file_it_cannot_resolve() {
    let root = fixture();
    assert!(normalized_path(&root.join("audit<.db")).is_err());
}

#[test]
fn bind_pins_only_a_canonical_database_and_never_replaces_the_pin() {
    let root = fixture();
    let loose = anchor_at(&root, false);
    assert_eq!(loose.bind(ID), Ok(()));
    assert_eq!(stored(&loose, SecretName::AuditDatabase), None);

    let anchor = anchor_at(&root, true);
    assert_eq!(anchor.bind(ID), Ok(()));
    assert_eq!(
        stored(&anchor, SecretName::AuditDatabase),
        Some(ID.to_vec())
    );

    anchor.vault.refuse_next(1);
    assert_eq!(anchor.bind(ID), Ok(()), "a matching pin is not rewritten");
    anchor.vault.refuse_next(0);
    assert_eq!(anchor.bind(OTHER_ID), Err(StorageError::AnchorMismatch));
    assert_eq!(
        stored(&anchor, SecretName::AuditDatabase),
        Some(ID.to_vec())
    );
}

#[test]
fn recover_stores_the_commitment_and_moves_only_a_canonical_pin() {
    let root = fixture();
    let plan = plan_in(&root);
    let id = plan.summary().proposed_id;
    assert_ne!(id, OTHER_ID);
    let scoped = |anchor: &VaultAnchor<TestVault>| {
        [anchor.location.as_slice(), plan.proposed_commitment()].concat()
    };

    let loose = anchor_at(&root, false);
    loose.recover(&plan).unwrap();
    assert_eq!(
        stored(&loose, SecretName::AuditAnchorFor(id)),
        Some(scoped(&loose))
    );
    assert_eq!(stored(&loose, SecretName::AuditDatabase), None);

    let anchor = anchor_at(&root, true);
    anchor
        .store_secret(SecretName::AuditDatabase, OTHER_ID.to_vec())
        .unwrap();
    anchor.recover(&plan).unwrap();
    assert_eq!(
        stored(&anchor, SecretName::AuditAnchorFor(id)),
        Some(scoped(&anchor))
    );
    assert_eq!(
        stored(&anchor, SecretName::AuditDatabase),
        Some(id.to_vec())
    );

    anchor.vault.fail_after(1);
    assert_eq!(anchor.recover(&plan), Ok(()), "a matching pin is kept");
}

#[test]
fn audit_location_on_a_share_is_refused_by_name() {
    assert_eq!(
        check_audit_location(
            Path::new(r"\\localhost\ads-audit-edge-missing\audit.db"),
            &[]
        ),
        if cfg!(windows) {
            Err(StorageError::AuditDatabaseOnNetwork)
        } else {
            Ok(())
        }
    );
}

#[cfg(windows)]
#[test]
fn audit_location_that_cannot_be_resolved_is_refused() {
    let root = fixture();
    assert!(check_audit_location(&root.join("a<b").join("audit.db"), &[]).is_err());
}

#[test]
fn canonical_anchor_returns_the_resolved_path_and_holds_its_folder() {
    let root = Fixture::new("anchor-created", &["first/second", "first"]);
    let path = root.join("first").join("second").join("audit.db");
    let (canonical, anchor) = canonical_anchor(
        &path,
        &configured_for(&path),
        true,
        MemoryVault::default(),
        &[],
    )
    .unwrap();
    assert_eq!(canonical, path);
    let location: [u8; 32] = Sha256::digest(path.to_str().unwrap().as_bytes()).into();
    assert_eq!(anchor.location, location);
    assert!(anchor.canonical);
    assert!(anchor._directory.is_some());
}

#[test]
fn canonical_anchor_creates_nothing_unless_asked_for_the_configured_path() {
    let root = Fixture::new("anchor-absent", &["first/second", "first", "ads"]);
    let nested = root.join("first").join("second").join("audit.db");
    let anchored = |path: &Path, configured: &Path, create| {
        canonical_anchor(
            path,
            &configured_for(configured),
            create,
            MemoryVault::default(),
            &[],
        )
        .map(|_| ())
    };
    assert!(anchored(&nested, &nested, false).is_err());
    assert!(!root.join("first").exists());

    let flat = root.join("ads").join("audit.db");
    assert!(anchored(&flat, &flat, false).is_err());
    assert!(!root.join("ads").exists());

    let elsewhere = root.join("audit.db");
    assert!(anchored(&elsewhere, &flat, true).is_err());
    assert!(!root.join("ads").exists());
}

#[test]
fn canonical_anchor_refuses_another_file_name_before_inspecting_it() {
    let root = Fixture::new("anchor-name", &["work"]);
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    let result = canonical_anchor(
        &work.join("other.db"),
        &configured_for(&root.join("audit.db")),
        false,
        MemoryVault::default(),
        &[work],
    );
    assert_eq!(result.err(), Some(StorageError::NonCanonicalDatabase));
}

#[test]
fn canonical_anchor_checks_the_requested_spelling_against_work_folders() {
    let root = Fixture::new("anchor-alias", &["work", "private"]);
    let work = root.join("work");
    let private = root.join("private");
    fs::create_dir(&work).unwrap();
    ads_private_dir::create_dir(&private, &Identity::current().unwrap()).unwrap();
    let link = work.join("alias");
    link_folder(&link, &private);
    let result = canonical_anchor(
        &link.join("audit.db"),
        &configured_for(&private.join("audit.db")),
        false,
        MemoryVault::default(),
        &[work],
    )
    .map(|_| ());
    unlink_folder(&link);
    assert_eq!(result, Err(StorageError::AuditDatabaseInWorkdir));
}

#[test]
fn lock_with_timeout_gives_up_only_after_the_timeout() {
    let mutex = Mutex::new(());
    assert!(lock_with_timeout(&mutex, Duration::ZERO).is_ok());
    let held = mutex.lock().unwrap();
    let timeout = Duration::from_millis(50);
    let started = Instant::now();
    assert_eq!(
        lock_with_timeout(&mutex, timeout).err(),
        Some(StorageError::Busy)
    );
    assert!(started.elapsed() >= timeout);
    drop(held);
}

#[test]
fn lock_with_timeout_waits_for_the_holder_to_release() {
    let mutex = Mutex::new(());
    let (locked, ready) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _held = mutex.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        });
        ready.recv().unwrap();
        assert!(lock_with_timeout(&mutex, Duration::from_secs(30)).is_ok());
    });
}

#[test]
fn product_log_keeps_the_configured_busy_timeout() {
    let root = Fixture::new("busy-timeout", &["audit", "vault"]);
    let log = test_product_log(&root, "busy_timeout_ms = 1234", &TestVault::default());
    assert_eq!(log.busy_timeout(), Duration::from_millis(1234));
}

/// The public entry point uses the system vault, so only a refusal that happens before the
/// vault is reached can be exercised here.
#[test]
fn reanchor_refuses_a_database_that_is_not_the_configured_one() {
    let root = fixture();
    let plan = plan_in(&root);
    let configured = root.join("audit.db");
    assert_eq!(
        reanchor(
            &root.join("other.db"),
            &configured_for(&configured),
            Box::new(Keys),
            plan,
            &[]
        ),
        Err(StorageError::NonCanonicalDatabase)
    );
}
