use super::*;

fn desktop_daemon(dir: &Path) -> Command {
    let mut daemon = Command::new(std::env::current_exe().unwrap());
    daemon
        .args([
            "desktop_daemon_fixture",
            "--quiet",
            "--nocapture",
            "--format",
            "terse",
        ])
        .env("ADS_TEST_DESKTOP_RELEASE", dir.join("release-daemon"))
        .stderr(Stdio::null());
    daemon
}

/// A window that reads only its first line, so the daemon's end alone never closes it,
/// and holds a lock on `window.lock` while it runs.
#[test]
fn held_window_fixture() {
    if let Some(directory) = std::env::var_os("ADS_TEST_HELD_WINDOW") {
        let directory = Path::new(&directory);
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        let lock = window_lock(&directory.join("window.lock"));
        lock.lock().unwrap();
        #[cfg(windows)]
        {
            use io::Read;
            use std::os::windows::io::AsHandle;
            let mut pipe = File::from(io::stderr().as_handle().try_clone_to_owned().unwrap());
            let mut command = [0];
            if pipe.read_exact(&mut command).is_ok() {
                assert_eq!(command, *b"Q");
                fs::write(directory.join("close-request"), []).unwrap();
                if !directory.join("ignore-close").exists() {
                    return;
                }
            }
        }
        wait_for_release(&directory.join("release-window"));
    }
}

fn held_window(dir: &Path) -> Command {
    let mut shell = Command::new(std::env::current_exe().unwrap());
    shell
        .args([
            "--exact",
            "supervisor::tests::window_close::held_window_fixture",
        ])
        .env("ADS_TEST_HELD_WINDOW", dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    shell
}

fn window_running(dir: &Path) -> bool {
    match window_lock(&dir.join("window.lock")).try_lock() {
        Ok(()) => false,
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(error)) => panic!("check window lock: {error}"),
    }
}

fn wait_for_window(dir: &Path, running: bool) -> bool {
    let start = Instant::now();
    while window_running(dir) != running {
        if start.elapsed() > Duration::from_secs(2) {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn closes_the_window_on_stop() {
    let dir = TestDir::new();
    let host_release = dir.0.join("release-host");
    let (control, daemon, shell) = (dir.0.clone(), desktop_daemon(&dir.0), held_window(&dir.0));
    let host = fixture(Some(&host_release));
    let worker = thread::spawn(move || run(&config(), &control, daemon, host, Some(shell)));
    until(|| window_running(&dir.0).then_some(()));
    fs::write(dir.0.join("stop"), []).unwrap();
    worker.join().unwrap().unwrap();
    let ended = wait_for_window(&dir.0, false);
    fs::write(dir.0.join("release-window"), []).unwrap();
    fs::write(host_release, []).unwrap();
    assert!(ended, "the window outlived the stop signal");
    #[cfg(windows)]
    assert!(dir.0.join("close-request").is_file());
}

#[test]
fn closes_the_window_when_giving_up_on_the_daemon() {
    let dir = TestDir::new();
    let host_release = dir.0.join("release-host");
    let (control, shell) = (dir.0.clone(), held_window(&dir.0));
    let daemon = desktop_daemon(&dir.0);
    let host = fixture(Some(&host_release));
    let worker = thread::spawn(move || {
        let mut config = config();
        config.crash_window_limit = 1;
        run(&config, &control, daemon, host, Some(shell))
    });
    if !wait_for_window(&dir.0, true) {
        fs::write(dir.0.join("stop"), []).unwrap();
        fs::write(host_release, []).unwrap();
        worker.join().unwrap().unwrap();
        panic!("the window never became ready");
    }
    fs::write(dir.0.join("release-daemon"), []).unwrap();
    until(|| {
        state_value(&dir.0.join("state.json")).filter(|state| state["daemon"]["gave_up"] == true)
    });
    let ended = wait_for_window(&dir.0, false);
    fs::write(dir.0.join("stop"), []).unwrap();
    worker.join().unwrap().unwrap();
    fs::write(dir.0.join("release-window"), []).unwrap();
    fs::write(host_release, []).unwrap();
    assert!(ended, "the window outlived the daemon it was opened for");
}

#[cfg(windows)]
#[test]
fn console_interrupt_closes_a_running_window() {
    const CHILD: &str = "ADS_TEST_OWN_CONSOLE";
    const NAME: &str = "supervisor::tests::window_close::console_interrupt_closes_a_running_window";
    if std::env::var_os(CHILD).is_none() {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env(CHILD, "1")
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }

    assert!(
        !ads_testkit::console_window_visible(),
        "the Ctrl+C test process created a visible console"
    );
    console::install_console_handler().unwrap();
    let dir = TestDir::new();
    let control = dir.0.clone();
    let host_release = dir.0.join("release-host");
    let host = fixture(Some(&host_release));
    let daemon = desktop_daemon(&dir.0);
    let shell = held_window(&dir.0);
    let worker = thread::spawn(move || run(&config(), &control, daemon, host, Some(shell)));
    until(|| window_running(&dir.0).then_some(()));
    console::generate_console_interrupt().unwrap();
    let now = Instant::now();
    while !worker.is_finished() && now.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(5));
    }
    let stopped = worker.is_finished();
    if !stopped {
        fs::write(dir.0.join("stop"), []).unwrap();
    }
    worker.join().unwrap().unwrap();
    fs::write(host_release, []).unwrap();
    assert!(stopped, "Ctrl+C did not stop the supervisor");
    assert!(dir.0.join("close-request").is_file());
    assert!(!window_running(&dir.0));
}

#[cfg(windows)]
fn start_held_window(dir: &Path, timeout_ms: u64) -> Window {
    use io::Write;
    let mut config = config();
    config.shell_close_timeout_ms = timeout_ms;
    let (reader, mut writer) = io::pipe().unwrap();
    writer.write_all(b"bootstrap\n").unwrap();
    let mut window = Window::new(&config);
    window.start(&mut held_window(dir), reader).unwrap();
    until(|| window_running(dir).then_some(()));
    window
}

#[cfg(windows)]
#[test]
fn window_drop_only_requests_its_own_child() {
    let owned = TestDir::new();
    let independent = TestDir::new();
    let window = start_held_window(&owned.0, 2000);
    let mut other = start_held_window(&independent.0, 2000);
    drop(window);
    assert!(owned.0.join("close-request").is_file());
    assert!(!window_running(&owned.0));
    assert!(other.child.as_mut().unwrap().try_wait().unwrap().is_none());
    assert!(!independent.0.join("close-request").exists());
}

#[cfg(windows)]
#[test]
fn forces_unresponsive_window_only_after_the_deadline() {
    let dir = TestDir::new();
    fs::write(dir.0.join("ignore-close"), []).unwrap();
    let mut window = start_held_window(&dir.0, 1000);
    let start = Instant::now();
    window.close(|error| panic!("{error}")).unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert!(dir.0.join("close-request").is_file());
    assert!(!window_running(&dir.0));
}

#[cfg(windows)]
#[test]
fn zero_deadline_skips_the_close_request() {
    let dir = TestDir::new();
    let mut window = start_held_window(&dir.0, 0);
    window.close(|error| panic!("{error}")).unwrap();
    assert!(!dir.0.join("close-request").exists());
    assert!(!window_running(&dir.0));
}

#[cfg(windows)]
#[test]
fn failed_request_is_reported_even_when_forced_close_succeeds() {
    let dir = TestDir::new();
    let mut window = start_held_window(&dir.0, 2000);
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    window.close_pipe = Some(writer);
    let mut publication = Publication::default();
    assert!(publication.close_shell(&mut window));
    assert!(
        publication
            .last_error
            .unwrap()
            .starts_with("request shell close: ")
    );
    assert!(!window_running(&dir.0));
}
