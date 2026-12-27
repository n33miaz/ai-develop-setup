use super::*;

#[test]
fn consumes_stop_when_console_interrupt_arrives() {
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    let state = dir.0.join(&settings.state_file);
    run_with_interrupt(
        &settings,
        &dir.0,
        fixture(None),
        fixture(None),
        None,
        SystemTime::now(),
        || {
            fs::write(&stop, []).unwrap();
            true
        },
    )
    .unwrap();
    assert_eq!(state_value(&state).unwrap()["stopped"], true);
    assert!(!stop.exists());
}

#[test]
fn discards_abandoned_stop_before_starting_children() {
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    let state = dir.0.join(&settings.state_file);
    fs::write(&stop, []).unwrap();
    let modified = fs::metadata(&stop).unwrap().modified().unwrap();
    let started = modified + STALE_SIGNAL_MARGIN + Duration::from_secs(1);
    let host_release = dir.0.join("release-host");
    let daemon_release = dir.0.join("release-daemon");
    let daemon = fixture(Some(&daemon_release));
    let host = fixture(Some(&host_release));
    let (interrupt, interrupted) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        run_with_interrupt(&settings, &dir.0, daemon, host, None, started, || {
            interrupted.try_recv().is_ok()
        })
    });
    let active = until(|| {
        state_value(&state)
            .filter(|state| state["daemon"]["pid"].is_u64() && state["ptyhost"]["pid"].is_u64())
    });
    assert_eq!(active["stop_pending_at_startup"], true);
    assert!(!stop.exists());
    interrupt.send(()).unwrap();
    worker.join().unwrap().unwrap();
    fs::write(host_release, []).unwrap();
}

#[test]
fn honors_stop_created_after_instance_start() {
    let dir = TestDir::new();
    let settings = config();
    let started = SystemTime::now() - Duration::from_secs(1);
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    let mut checked = false;
    run_with_interrupt(
        &settings,
        &dir.0,
        fixture(None),
        fixture(None),
        None,
        started,
        || {
            assert!(!checked, "the first poll must honor the startup stop");
            checked = true;
            false
        },
    )
    .unwrap();
    let state = state_value(&dir.0.join(&settings.state_file)).unwrap();
    assert_eq!(state["stopped"], true);
    assert_eq!(state["stop_pending_at_startup"], false);
    assert_eq!(state["ptyhost"]["pid"], Value::Null);
    assert!(!stop.exists());
}

#[test]
fn honors_stop_dated_just_before_instance_start() {
    // File times may lag the start time (coarse clock or rounding to the second).
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    fs::write(&stop, []).unwrap();
    let metadata = fs::metadata(&stop).unwrap();
    let modified = metadata.modified().unwrap();
    let dated = modified.max(metadata.created().unwrap_or(modified));
    let started = dated + Duration::from_millis(500);
    let mut checked = false;
    run_with_interrupt(
        &settings,
        &dir.0,
        fixture(None),
        fixture(None),
        None,
        started,
        || {
            assert!(!checked, "the first poll must honor the recent stop");
            checked = true;
            false
        },
    )
    .unwrap();
    let state = state_value(&dir.0.join(&settings.state_file)).unwrap();
    assert_eq!(state["stopped"], true);
    assert_eq!(state["stop_pending_at_startup"], false);
    assert!(!stop.exists());
}

#[test]
fn honors_stop_dated_before_start_found_while_running() {
    // A clock stepped back after the start, or a file moved into the folder, dates a new
    // request before this run.
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    let state = dir.0.join(&settings.state_file);
    let started = SystemTime::now() + STALE_SIGNAL_MARGIN + Duration::from_secs(60);
    let host_release = dir.0.join("release-host");
    let daemon = fixture(Some(&dir.0.join("release-daemon")));
    let host = fixture(Some(&host_release));
    let (interrupt, interrupted) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        run_with_interrupt(&settings, &dir.0, daemon, host, None, started, || {
            interrupted.try_recv().is_ok()
        })
    });
    until(|| {
        state_value(&state)
            .filter(|state| state["daemon"]["pid"].is_u64() && state["ptyhost"]["pid"].is_u64())
    });
    fs::write(&stop, []).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !worker.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let honored = worker.is_finished();
    // Release everything before asserting so a failure leaves no process behind.
    let _ = interrupt.send(());
    worker.join().unwrap().unwrap();
    fs::write(host_release, []).unwrap();
    assert!(honored, "a stop found while running must stop the launcher");
    assert_eq!(state_value(&state).unwrap()["stopped"], true);
    assert!(!stop.exists());
}

/// Stops the launcher of a test and releases its children when the test ends, also when an
/// assertion fails midway: the fixtures would otherwise wait for their release forever.
struct Release {
    interrupt: std::sync::mpsc::Sender<()>,
    files: Vec<PathBuf>,
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.interrupt.send(());
        for file in &self.files {
            let _ = fs::write(file, []);
        }
    }
}

/// A leftover `stop` that startup could not remove: `prepare` runs on the launcher thread
/// before it starts, and `unblock` once both children run. The leftover must be discarded,
/// with a record the next error cannot replace, and a new `stop` must still be honored.
fn leftover_stop_is_discarded_then_new_one_honored(
    dir: &Path,
    prepare: impl FnOnce() + Send + 'static,
    unblock: impl FnOnce(),
) {
    let settings = config();
    let stop = dir.join(&settings.stop_file);
    let state = dir.join(&settings.state_file);
    let started = SystemTime::now() + STALE_SIGNAL_MARGIN + Duration::from_secs(60);
    let (daemon_release, host_release) = (dir.join("release-daemon"), dir.join("release-host"));
    let daemon = fixture(Some(&daemon_release));
    let host = fixture(Some(&host_release));
    let (interrupt, interrupted) = std::sync::mpsc::channel();
    let release = Release {
        interrupt,
        files: vec![daemon_release, host_release],
    };
    let control = dir.to_path_buf();
    let worker = thread::spawn(move || {
        prepare();
        run_with_interrupt(&settings, &control, daemon, host, None, started, || {
            interrupted.try_recv().is_ok()
        })
    });
    until(|| {
        state_value(&state)
            .filter(|state| state["daemon"]["pid"].is_u64() && state["ptyhost"]["pid"].is_u64())
    });
    unblock();
    let discarded = until(|| {
        state_value(&state).filter(|state| {
            state["last_error"]
                .as_str()
                .is_some_and(|error| error.starts_with("discard stale stop signal: removed"))
        })
    });
    assert_eq!(
        discarded["stop_pending_at_startup"], true,
        "the discard must stay recorded after the next error: {discarded}"
    );
    let still_running = !worker.is_finished();
    fs::write(&stop, []).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !worker.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let honored = worker.is_finished();
    drop(release);
    worker.join().unwrap().unwrap();
    assert!(
        still_running,
        "the leftover stop must not stop the launcher"
    );
    assert_eq!(discarded["stopped"], false);
    assert!(honored, "a new stop must stop the launcher");
    let stopped = state_value(&state).unwrap();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["stop_pending_at_startup"], true);
    assert!(!stop.exists());
}

#[cfg(windows)]
#[test]
fn reports_leftover_stop_removed_while_running_then_honors_new_one() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TestDir::new();
    // Without delete sharing the leftover cannot be removed at startup.
    let blocked_signal = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(3)
        .open(dir.0.join(config().stop_file))
        .unwrap();
    leftover_stop_is_discarded_then_new_one_honored(&dir.0, || {}, || drop(blocked_signal));
}

#[cfg(unix)]
#[test]
fn reports_leftover_stop_removed_while_running_then_honors_new_one() {
    let dir = TestDir::new();
    let stop = dir.0.join(config().stop_file);
    fs::write(&stop, []).unwrap();
    // Swapping the file between its check and its removal makes the startup removal fail;
    // the replacement is as old as the leftover for this run.
    let moved = dir.0.join("moved-stop");
    let swap = move || {
        fs::rename(&stop, &moved).unwrap();
        fs::write(&stop, []).unwrap();
    };
    let prepare = move || {
        private::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
    };
    leftover_stop_is_discarded_then_new_one_honored(&dir.0, prepare, || {});
}

#[test]
fn consumes_stop_arriving_during_shutdown() {
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    fs::write(dir.0.join(&settings.restart_file), []).unwrap();
    let late_stop = stop.clone();
    private::BEFORE_REMOVE.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || fs::write(late_stop, []).unwrap()));
    });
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
    assert!(!stop.exists());
}

#[cfg(windows)]
#[test]
fn locked_stop_allows_startup_and_console_shutdown() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TestDir::new();
    let settings = config();
    let stop = dir.0.join(&settings.stop_file);
    let state = dir.0.join(&settings.state_file);
    let blocked_signal = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(3)
        .open(&stop)
        .unwrap();
    let started = SystemTime::now();
    let host_release = dir.0.join("release-host");
    let daemon = fixture(Some(&dir.0.join("release-daemon")));
    let host = fixture(Some(&host_release));
    let (interrupt, interrupted) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        run_with_interrupt(&settings, &dir.0, daemon, host, None, started, || {
            interrupted.try_recv().is_ok()
        })
    });
    until(|| {
        assert!(
            !worker.is_finished(),
            "launcher exited before starting its children"
        );
        state_value(&state)
            .filter(|state| state["daemon"]["pid"].is_u64() && state["ptyhost"]["pid"].is_u64())
    });
    interrupt.send(()).unwrap();
    until(|| worker.is_finished().then_some(()));
    worker.join().unwrap().unwrap();
    let stopped = state_value(&state).unwrap();
    assert_eq!(stopped["stopped"], true);
    assert!(
        stopped["last_error"]
            .as_str()
            .unwrap()
            .contains(&*stop.to_string_lossy())
    );
    assert!(stop.exists());
    drop(blocked_signal);
    fs::write(host_release, []).unwrap();
}

#[cfg(windows)]
#[test]
fn retries_locked_signal_without_restarting_the_daemon() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ_WRITE: u32 = 3;
    let dir = TestDir::new();
    let settings = config();
    let state = dir.0.join(&settings.state_file);
    let restart = dir.0.join(&settings.restart_file);
    let stop = dir.0.join(&settings.stop_file);
    let daemon_release = dir.0.join("release-daemon");
    let host_release = dir.0.join("release-host");
    let daemon = fixture(Some(&daemon_release));
    let host = fixture(Some(&host_release));
    let control = dir.0.clone();
    let worker = thread::spawn(move || run(&settings, &control, daemon, host, None).unwrap());
    let read = || state_value(&state);
    let initial = until(|| read().filter(|value| value["daemon"]["pid"].is_u64()));
    let blocked_signal = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .open(&restart)
        .unwrap();
    let recovered = until(|| {
        read().filter(|value| {
            value["last_error"]
                .as_str()
                .is_some_and(|error| error.starts_with("consume restart signal"))
        })
    });
    assert_eq!(recovered["daemon"]["pid"], initial["daemon"]["pid"]);
    drop(blocked_signal);
    until(|| read().filter(|value| value["daemon"]["requested_restarts"] == 1));
    fs::write(stop, []).unwrap();
    until(|| read().filter(|value| value["stopped"] == true));
    worker.join().unwrap();
    fs::write(host_release, []).unwrap();
}
