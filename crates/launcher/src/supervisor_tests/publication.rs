use super::*;

#[test]
fn a_later_error_replaces_the_discard_message_but_not_its_record() {
    let mut publication = Publication {
        stop_pending_at_startup: true,
        ..Publication::default()
    };
    publication.report("discard stale stop signal: removed stop".to_owned());
    publication.dirty = false;
    let failed: io::Result<()> = Err(io::Error::other("busy"));
    assert!(
        publication
            .attempt("consume restart signal", failed)
            .is_none()
    );
    assert_eq!(
        publication.last_error.as_deref(),
        Some("consume restart signal: busy")
    );
    assert!(publication.dirty);
    assert!(
        publication.stop_pending_at_startup,
        "the discard stays recorded after the next error"
    );
}

#[test]
fn initial_state_write_failure_is_fatal_and_clears_stop() {
    let dir = TestDir::new();
    let settings = config();
    let started = SystemTime::now() - Duration::from_secs(1);
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    fs::create_dir(dir.0.join(&settings.state_file)).unwrap();
    CHILD_SPAWN_ATTEMPTS.set(0);
    assert!(
        run_with_interrupt(
            &settings,
            &dir.0,
            fixture(None),
            fixture(None),
            None,
            started,
            || panic!("initial publication must fail before polling"),
        )
        .is_err()
    );
    assert!(!stop.exists());
    assert_eq!(
        CHILD_SPAWN_ATTEMPTS.take(),
        0,
        "neither daemon nor host may spawn when initial publication fails"
    );
}

#[test]
fn retries_publication_after_the_state_path_becomes_writable() {
    let dir = TestDir::new();
    let settings = config();
    let state = dir.0.join(&settings.state_file);
    let restart = dir.0.join(&settings.restart_file);
    let stop = dir.0.join(&settings.stop_file);
    let daemon = fixture(Some(&dir.0.join("release-daemon")));
    let host_release = dir.0.join("release-host");
    let host = fixture(Some(&host_release));
    let control = dir.0.clone();
    let worker = thread::spawn(move || run(&settings, &control, daemon, host, None).unwrap());
    let read = || state_value(&state);
    let initial = until(|| read().filter(|value| value["daemon"]["pid"].is_u64()));
    fs::rename(&state, dir.0.join("parked-state")).unwrap();
    fs::create_dir(&state).unwrap();
    for _ in 0..2 {
        fs::write(&restart, []).unwrap();
        until(|| (!restart.exists()).then_some(()));
    }
    // The second signal can only be consumed after the first failed publication.
    fs::rename(&state, dir.0.join("parked-directory")).unwrap();
    let recovered = until(|| read().filter(|value| value["daemon"]["requested_restarts"] == 2));
    assert!(recovered["state_write_error"].is_string());
    assert!(recovered["daemon"]["pid"].is_u64());
    assert_eq!(recovered["ptyhost"]["pid"], initial["ptyhost"]["pid"]);
    fs::write(stop, []).unwrap();
    until(|| read().filter(|value| value["stopped"] == true));
    worker.join().unwrap();
    fs::write(host_release, []).unwrap();
}

#[test]
fn publishes_state_consumes_signals_and_keeps_the_same_host() {
    let name =
        "supervisor::tests::publication::publishes_state_consumes_signals_and_keeps_the_same_host";
    let Some(dir) = alone(name, |dir| {
        let state = state_value(&dir.join("state.json")).unwrap();
        assert_eq!(state["stopped"], true);
    }) else {
        return;
    };
    let daemon_release = dir.0.join("release-daemon");
    let host_release = dir.0.join("release-host");
    let state_path = dir.0.join("state.json");
    let read_state = || {
        fs::read(&state_path)
            .ok()
            .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let control = dir.0.clone();
    let daemon = fixture(Some(&daemon_release));
    let host = fixture(Some(&host_release));
    let worker = thread::spawn(move || run(&config(), &control, daemon, host, None).unwrap());
    let initial = until(|| {
        read_state()
            .filter(|value| value["daemon"]["pid"].is_u64() && value["ptyhost"]["pid"].is_u64())
    });
    let lock = run(&config(), &dir.0, fixture(None), fixture(None), None).unwrap_err();
    assert_eq!(lock.kind(), io::ErrorKind::AlreadyExists);
    assert!(lock.to_string().contains("another launcher"));
    let restart = dir.0.join("restart");
    fs::write(&restart, []).unwrap();
    let restarted = until(|| {
        read_state().filter(|value| {
            value["daemon"]["requested_restarts"] == 1
                && value["daemon"]["restarts"] == 1
                && value["daemon"]["pid"].is_u64()
        })
    });
    assert!(!restart.exists());
    assert_eq!(restarted["ptyhost"]["pid"], initial["ptyhost"]["pid"]);
    assert!(restarted["daemon"]["last_exit"].is_object());
    assert_ne!(restarted["daemon"]["last_exit"]["code"], 0);

    let stop = dir.0.join("stop");
    fs::write(&stop, []).unwrap();
    let stopped = until(|| read_state().filter(|value| value["stopped"] == true));
    worker.join().unwrap();
    assert!(!stop.exists());
    assert!(stopped["daemon"]["pid"].is_null());
    assert_eq!(stopped["ptyhost"]["pid"], initial["ptyhost"]["pid"]);
    let control = ControlDir::open(&dir.0, &Identity::current().unwrap()).unwrap();
    assert!(open_lock(&control, &config().lock_file).is_ok());
    fs::write(host_release, []).unwrap();
}
