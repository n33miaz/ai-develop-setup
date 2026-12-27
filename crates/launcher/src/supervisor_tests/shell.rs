use super::*;

const BOOTSTRAP_SENTINEL: &str = "desktop-pipe-sentinel";

#[test]
fn shell_pipe_fixture() {
    if std::env::var_os("ADS_TEST_SHELL_PIPE").is_some() {
        let mut input = String::new();
        io::stdin().read_line(&mut input).unwrap();
        assert!(input.trim_end() == format!("12345 {BOOTSTRAP_SENTINEL}"));
        println!("bootstrap received");
    }
}

#[test]
fn passes_bootstrap_only_through_inherited_pipe() {
    use io::Write;
    let (read, mut write) = io::pipe().unwrap();
    writeln!(write, "12345 {BOOTSTRAP_SENTINEL}").unwrap();
    drop(write);
    let mut shell = Command::new(std::env::current_exe().unwrap());
    shell
        .args(["shell_pipe_fixture", "--nocapture"])
        .env("ADS_TEST_SHELL_PIPE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = start_shell(&mut shell, read)
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("bootstrap received"));
    for bytes in [output.stdout, output.stderr] {
        assert!(!String::from_utf8_lossy(&bytes).contains(BOOTSTRAP_SENTINEL));
    }
}

#[test]
fn desktop_daemon_fixture() {
    if let Some(release) = std::env::var_os("ADS_TEST_DESKTOP_RELEASE") {
        println!("{} {BOOTSTRAP_SENTINEL}", std::process::id());
        wait_for_release(Path::new(&release));
    }
}

#[test]
fn desktop_window_fixture() {
    if let Some(directory) = std::env::var_os("ADS_TEST_DESKTOP_DIRECTORY") {
        use io::BufRead;
        let daemon = io::stdin()
            .lock()
            .lines()
            .map_while(Result::ok)
            .find_map(|line| {
                let (daemon, token) = line.split_once(' ')?;
                (token == BOOTSTRAP_SENTINEL).then(|| daemon.parse::<u32>().unwrap())
            })
            .unwrap();
        let directory = Path::new(&directory);
        let lock = window_lock(&directory.join(format!("window-lock-{daemon}")));
        lock.lock().unwrap();
        fs::write(directory.join(format!("window-{daemon}")), []).unwrap();
        wait_for_release(&directory.join("release-window"));
    }
}

#[test]
fn run_reconnects_desktop_to_restarted_daemon() {
    let dir = TestDir::new();
    let host_release = dir.0.join("release-host");
    let mut daemon = Command::new(std::env::current_exe().unwrap());
    daemon
        .args([
            "desktop_daemon_fixture",
            "--quiet",
            "--nocapture",
            "--format",
            "terse",
        ])
        .env("ADS_TEST_DESKTOP_RELEASE", dir.0.join("release-daemon"))
        .stderr(Stdio::null());
    let mut shell = Command::new(std::env::current_exe().unwrap());
    shell
        .args(["desktop_window_fixture", "--quiet"])
        .env("ADS_TEST_DESKTOP_DIRECTORY", &dir.0)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let control = dir.0.clone();
    let host = fixture(Some(&host_release));
    let worker = thread::spawn(move || run(&config(), &control, daemon, host, Some(shell)));
    let connected = |restarts| {
        until(|| {
            let state: Value =
                serde_json::from_slice(&fs::read(dir.0.join("state.json")).ok()?).unwrap();
            let daemon = state["daemon"]["pid"].as_u64()?;
            let host = state["ptyhost"]["pid"].as_u64()?;
            (state["daemon"]["requested_restarts"] == restarts
                && dir.0.join(format!("window-{daemon}")).is_file())
            .then_some((daemon, host))
        })
    };
    let (first, host) = connected(0);
    fs::write(dir.0.join("restart"), []).unwrap();
    let (second, same_host) = connected(1);
    let previous_closed = window_lock(&dir.0.join(format!("window-lock-{first}")))
        .try_lock()
        .is_ok();
    fs::write(dir.0.join("stop"), []).unwrap();
    fs::write(dir.0.join("release-window"), []).unwrap();
    fs::write(host_release, []).unwrap();
    worker.join().unwrap().unwrap();
    assert_ne!(first, second);
    assert_eq!(host, same_host);
    assert!(
        previous_closed,
        "the replacement started before the previous shell exited"
    );
}

/// Runs a desktop installation whose window is `shell` until `state.json` satisfies
/// `published`, then stops it and returns that state.
fn shell_state(shell: Command, published: impl Fn(&Value) -> bool) -> Value {
    let dir = TestDir::new();
    // These shells never read the bootstrap pipe. A test harness writing to it can exit
    // on a broken pipe and trigger a daemon restart before the state is observed.
    #[cfg(windows)]
    let (program, args) = (
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 120",
        ][..],
    );
    #[cfg(unix)]
    let (program, args) = ("sleep", &["120"][..]);
    let mut daemon = Command::new(program);
    daemon.args(args);
    let settings = config();
    let state_file = dir.0.join(&settings.state_file);
    let mut observed = None;
    let start = Instant::now();
    run_with_interrupt(
        &settings,
        &dir.0,
        daemon,
        fixture(None),
        Some(shell),
        SystemTime::now(),
        || {
            let state = state_value(&state_file).expect("published supervisor state");
            if published(&state) {
                observed = Some(state);
                return true;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "{state}");
            false
        },
    )
    .unwrap();
    observed.expect("state before shutdown")
}

#[test]
fn publishes_a_shell_that_fails_to_start() {
    let missing = Command::new(TestDir::new().0.join("missing-shell"));
    let state = shell_state(missing, |state| state["shell"]["starts"] == 1);
    assert!(state["shell"]["pid"].is_null(), "{state}");
    assert!(state["shell"]["last_error"].is_string(), "{state}");
    assert!(state["daemon"]["pid"].is_u64(), "{state}");
}

#[test]
fn publishes_the_exit_of_the_shell() {
    let state = shell_state(fixture(None), |state| {
        state["shell"]["last_exit"].is_object()
    });
    assert_eq!(state["shell"]["starts"], 1, "{state}");
    assert!(state["shell"]["pid"].is_null(), "{state}");
    assert_eq!(state["shell"]["last_exit"]["code"], 0, "{state}");
}

#[test]
fn a_successful_start_clears_the_previous_shell_error() {
    let mut window = Window::new(&config());
    let mut missing = Command::new(TestDir::new().0.join("missing-shell"));
    assert!(window.start(&mut missing, Stdio::null()).is_err());
    assert!(window.state.last_error.is_some());
    window.start(&mut fixture(None), Stdio::null()).unwrap();
    assert!(window.state.pid.is_some());
    assert!(window.state.last_error.is_none());
    assert_eq!(window.state.starts, 2);
}

#[test]
fn publishes_no_shell_in_browser_mode() {
    let dir = TestDir::new();
    let settings = config();
    fs::write(dir.0.join(&settings.stop_file), []).unwrap();
    let daemon = Command::new(dir.0.join("missing-daemon"));
    let host = Command::new(dir.0.join("missing-host"));
    run(&settings, &dir.0, daemon, host, None).unwrap();
    let state = state_value(&dir.0.join(&settings.state_file)).unwrap();
    assert_eq!(state.get("shell"), Some(&Value::Null), "{state}");
}
