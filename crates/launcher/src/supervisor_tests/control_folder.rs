use super::*;

#[test]
fn a_session_that_creates_as_administrators_starts_nothing() {
    let dir = TestDir::new();
    let control = dir.0.join("control");
    let refused = as_administrator(|| {
        run_with_interrupt(
            &config(),
            &control,
            fixture(None),
            fixture(None),
            None,
            SystemTime::now(),
            || panic!("nothing may run in this session"),
        )
    });
    let error = refused.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(error.to_string(), ads_private_dir::ELEVATED_SESSION);
    assert!(!control.exists());
}

#[test]
fn separate_installations_never_share_the_lock() {
    let settings = config();
    let local = Identity::current().unwrap();
    let [first, second] = [TestDir::new(), TestDir::new()].map(|dir| {
        let (control, _, _) = crate::installation_commands(&settings, &dir.0, &dir.0);
        ControlDir::open(&control, &local).unwrap()
    });
    assert_ne!(first.path(), second.path());
    let _held = open_lock(&first, &settings.lock_file).unwrap();
    let again = open_lock(&first, &settings.lock_file).unwrap_err();
    assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    assert!(open_lock(&second, &settings.lock_file).is_ok());
}

/// Asserts the exact access list of the folder and of the lock and state files: protected,
/// with the user's entry alone, inherited by new files only from the folder.
fn assert_private(control: &Path, settings: &Config, local: &Identity) {
    let files = [
        settings.lock_file.as_str(),
        settings.state_file.as_str(),
        crate::DAEMON_LOCK_FILE,
    ]
    .map(|name| control.join(name));
    #[cfg(windows)]
    {
        let folder =
            private::canonical_access_list(&format!("D:P(A;OICI;FA;;;{})", local.user)).unwrap();
        assert_eq!(private::access_list_text(control).unwrap(), folder);
        let file = private::canonical_access_list(&format!("D:P(A;;FA;;;{})", local.user)).unwrap();
        for path in files {
            assert_eq!(private::access_list_text(&path).unwrap(), file, "{path:?}");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = local;
        assert_eq!(fs::metadata(control).unwrap().mode() & 0o777, 0o700);
        for path in files {
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        }
    }
}

#[test]
fn creates_a_private_control_folder() {
    let Some(dir) = alone(
        "supervisor::tests::control_folder::creates_a_private_control_folder",
        |dir| {
            let local = Identity::current().unwrap();
            assert_private(&dir.join("control"), &config(), &local);
        },
    ) else {
        return;
    };
    let control = dir.0.join("control");
    let settings = config();
    let local = Identity::current().unwrap();
    fs::create_dir_all(&dir.0).unwrap();
    ControlDir::open(&control, &local).unwrap();
    run_with_interrupt(
        &settings,
        &control,
        fixture(None),
        fixture(None),
        None,
        SystemTime::now(),
        || true,
    )
    .unwrap();
    assert_private(&control, &settings, &local);
    // The folder, lock and state now exist: a second run reuses and keeps them private.
    run_with_interrupt(
        &settings,
        &control,
        fixture(None),
        fixture(None),
        None,
        SystemTime::now(),
        || true,
    )
    .unwrap();
    assert_private(&control, &settings, &local);
}

/// A folder whose single entry is not inherited: the files still get the private list,
/// set when they are created rather than taken from the folder.
#[cfg(windows)]
#[test]
fn creates_private_files_in_a_folder_without_inherited_entries() {
    let dir = TestDir::new();
    let settings = config();
    let local = Identity::current().unwrap();
    let user = format!("*{}", local.user);
    icacls(&dir.0, &["/remove:g", &user]);
    icacls(&dir.0, &["/grant", &format!("{user}:F")]);
    let folder = private::access_list_text(&dir.0).unwrap();
    assert!(!folder.contains("OI") && !folder.contains("CI"), "{folder}");
    run_with_interrupt(
        &settings,
        &dir.0,
        fixture(None),
        fixture(None),
        None,
        SystemTime::now(),
        || true,
    )
    .unwrap();
    let file = private::canonical_access_list(&format!("D:P(A;;FA;;;{})", local.user)).unwrap();
    for name in [&settings.lock_file, &settings.state_file] {
        assert_eq!(private::access_list_text(&dir.0.join(name)).unwrap(), file);
    }
}

#[test]
fn refuses_a_control_folder_other_accounts_can_use() {
    let dir = TestDir::new();
    let settings = config();
    open_to_everyone(&dir.0);
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    let daemon = Command::new(dir.0.join("missing-daemon"));
    let host = Command::new(dir.0.join("missing-host"));
    let error = run(&settings, &dir.0, daemon, host, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("another account"), "{error}");
    assert!(stop.exists());
    assert!(!dir.0.join(&settings.lock_file).exists());
    assert!(!dir.0.join(&settings.state_file).exists());
}

#[test]
fn refuses_a_lock_file_other_accounts_can_use() {
    let dir = TestDir::new();
    let settings = config();
    let lock = dir.0.join(&settings.lock_file);
    fs::write(&lock, []).unwrap();
    open_to_everyone(&lock);
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    let daemon = Command::new(dir.0.join("missing-daemon"));
    let host = Command::new(dir.0.join("missing-host"));
    let error = run(&settings, &dir.0, daemon, host, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("another account"), "{error}");
    assert!(stop.exists());
    assert!(!dir.0.join(&settings.state_file).exists());
}

#[test]
fn refuses_a_daemon_lock_other_accounts_can_use() {
    let dir = TestDir::new();
    let settings = config();
    let lock = dir.0.join(crate::DAEMON_LOCK_FILE);
    fs::write(&lock, []).unwrap();
    open_to_everyone(&lock);
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    let daemon = Command::new(dir.0.join("missing-daemon"));
    let host = Command::new(dir.0.join("missing-host"));
    let error = run(&settings, &dir.0, daemon, host, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("another account"), "{error}");
    assert!(stop.exists());
    assert!(!dir.0.join(&settings.state_file).exists());
}

/// A lock the daemon created by path, still held by a daemon that outlived its launcher,
/// does not keep a new launcher from starting. The options mirror the daemon's.
#[test]
fn accepts_a_daemon_lock_held_by_a_running_daemon() {
    let dir = TestDir::new();
    let settings = config();
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let held = options.open(dir.0.join(crate::DAEMON_LOCK_FILE)).unwrap();
    held.try_lock().unwrap();
    fs::write(dir.0.join(&settings.stop_file), []).unwrap();
    let daemon = Command::new(dir.0.join("missing-daemon"));
    let host = Command::new(dir.0.join("missing-host"));
    run(&settings, &dir.0, daemon, host, None).unwrap();
    drop(held);
}

/// A link or junction in place of the folder is refused, never followed to its target.
#[test]
fn refuses_a_link_in_place_of_the_control_folder() {
    let dir = TestDir::new();
    let target = TestDir::new();
    let link = dir.0.join("control");
    folder_link(&link, &target.0);
    let error = ControlDir::open(&link, &Identity::current().unwrap())
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("not a plain folder"), "{error}");
}

/// Once open, the folder checked is the one used: replacing it by name changes nothing.
#[test]
fn keeps_using_the_folder_it_checked() {
    let dir = TestDir::new();
    let path = dir.0.join("control");
    let local = Identity::current().unwrap();
    let control = ControlDir::open(&path, &local).unwrap();
    let moved = dir.0.join("moved");
    #[cfg(windows)]
    {
        // The handle holds the folder and the folders above it where they are.
        assert!(fs::rename(&path, &moved).is_err());
        let parent_moved = dir.0.with_extension("moved");
        assert!(fs::rename(&dir.0, &parent_moved).is_err());
        assert!(!parent_moved.exists());
        drop(control);
        fs::rename(&path, &moved).unwrap();
    }
    #[cfg(unix)]
    {
        fs::rename(&path, &moved).unwrap();
        private::create_dir(&path, &local).unwrap();
        let planted = path.join("restart");
        fs::write(&planted, []).unwrap();
        assert_eq!(control.signal("restart", true).unwrap(), Signal::Absent);
        assert!(planted.exists());
        fs::write(moved.join("restart"), []).unwrap();
        assert_eq!(control.signal("restart", true).unwrap(), Signal::Accepted);
        assert!(!moved.join("restart").exists());
    }
}

/// Another account, derived from the current one and different from it: a second account
/// cannot be created here, so the files are checked against this identity instead.
fn another_account(local: &Identity) -> Identity {
    let shift = |id: &str, by: u32| -> String {
        #[cfg(windows)]
        {
            let (domain, rid) = id.rsplit_once('-').unwrap();
            format!("{domain}-{}", rid.parse::<u32>().unwrap().wrapping_add(by))
        }
        #[cfg(unix)]
        {
            id.parse::<u32>().unwrap().wrapping_add(by).to_string()
        }
    };
    let user = (1..)
        .map(|by| shift(&local.user, by))
        .find(|id| !local.owns(id))
        .unwrap();
    let other = Identity {
        user: user.clone(),
        default_owner: user,
    };
    assert!(!local.owns(&other.user));
    assert!(!other.owns(&local.user) && !other.owns(&local.default_owner));
    other
}

#[test]
fn ignores_a_signal_file_owned_by_another_account() {
    let dir = TestDir::new();
    let signal = dir.0.join("restart");
    fs::write(&signal, []).unwrap();
    let local = Identity::current().unwrap();
    let control = ControlDir::open(&dir.0, &local).unwrap();
    let as_other = ControlDir::open(&dir.0, &local)
        .unwrap()
        .judged_as(another_account(&local));
    assert_eq!(as_other.signal("restart", true).unwrap(), Signal::Foreign);
    assert!(signal.exists());
    assert_eq!(control.signal("restart", false).unwrap(), Signal::Accepted);
    assert!(signal.exists());
    assert_eq!(control.signal("restart", true).unwrap(), Signal::Accepted);
    assert!(!signal.exists());
    assert_eq!(control.signal("restart", true).unwrap(), Signal::Absent);
}

#[cfg(windows)]
#[test]
fn ignores_a_signal_file_other_accounts_can_use() {
    let dir = TestDir::new();
    let signal = dir.0.join("restart");
    fs::write(&signal, []).unwrap();
    open_to_everyone(&signal);
    let control = ControlDir::open(&dir.0, &Identity::current().unwrap()).unwrap();
    assert_eq!(control.signal("restart", true).unwrap(), Signal::Foreign);
    assert!(signal.exists());
}

/// The entry removed is the one checked, even if the name is reused in between.
#[test]
fn removes_only_the_signal_it_checked() {
    let dir = TestDir::new();
    let signal = dir.0.join("restart");
    fs::write(&signal, []).unwrap();
    let control = ControlDir::open(&dir.0, &Identity::current().unwrap()).unwrap();
    let moved = dir.0.join("moved");
    let swap = {
        let (signal, moved) = (signal.clone(), moved.clone());
        move || {
            if fs::rename(&signal, &moved).is_ok() {
                fs::write(&signal, b"replacement").unwrap();
            }
        }
    };
    private::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
    let outcome = control.signal("restart", true);
    #[cfg(windows)]
    {
        // The signal is open without sharing the right to delete: the swap is refused.
        assert_eq!(outcome.unwrap(), Signal::Accepted);
        assert!(!moved.exists());
        assert!(!signal.exists());
    }
    #[cfg(unix)]
    {
        // The swap goes through; the name now points elsewhere, so nothing is removed.
        assert!(outcome.is_err());
        assert!(moved.exists());
        assert_eq!(fs::read(&signal).unwrap(), b"replacement");
    }
}
