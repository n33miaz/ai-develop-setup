use super::*;

#[test]
fn readiness_deadline_includes_a_shell_waiting_for_daemon_startup() {
    let dir = TestDir::new();
    let release = dir.0.join("hold");
    let mut settings = config();
    settings.poll_ms = 60_000;
    let start = Instant::now();
    settings.readiness_deadline = Some(start + Duration::from_millis(250));
    let result = run(
        &settings,
        &dir.0,
        fixture(Some(&release)),
        fixture(Some(&release)),
        Some(fixture(Some(&release))),
    );
    assert!(result.is_err());
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// Runs a readiness check whose probe succeeds while the supervisor is in its last sleep.
fn probe_finishing_in_the_last_sleep(interrupted: impl FnMut() -> bool) -> io::Result<()> {
    let dir = TestDir::new();
    let [daemon, host, probe] = ["daemon", "host", "probe"].map(|name| dir.0.join(name));
    let mut settings = config();
    // One poll outlasts the deadline: only a read after that sleep can see the probe's exit.
    settings.poll_ms = 60_000;
    settings.readiness_deadline = Some(Instant::now() + Duration::from_secs(5));
    let finish_probe = thread::spawn({
        let probe = probe.clone();
        move || {
            thread::sleep(Duration::from_secs(1));
            fs::write(probe, []).unwrap();
        }
    });
    let result = run_with_interrupt(
        &settings,
        &dir.0,
        fixture(Some(&daemon)),
        fixture(Some(&host)),
        Some(fixture(Some(&probe))),
        SystemTime::now(),
        interrupted,
    );
    finish_probe.join().unwrap();
    for release in [daemon, host] {
        fs::write(release, []).unwrap();
    }
    result
}

#[test]
fn readiness_reached_during_the_last_sleep_is_not_a_failure() {
    let result = probe_finishing_in_the_last_sleep(|| false);
    assert!(result.is_ok(), "the probe succeeded: {result:?}");
}

#[test]
fn an_interrupt_during_the_last_sleep_still_fails_readiness() {
    let mut polled = false;
    // False on the first poll, true from the one that follows the sleep.
    let result = probe_finishing_in_the_last_sleep(|| std::mem::replace(&mut polled, true));
    assert!(result.is_err());
}

#[test]
fn readiness_daemon_fixture() {
    if let Some(directory) = std::env::var_os("ADS_TEST_READINESS_DAEMON") {
        let restarted = Path::new(&directory).join("restarted");
        if restarted.is_file() {
            println!("probe: accept");
            wait_for_release(&restarted.with_file_name("release"));
        } else {
            println!("probe: refuse");
            fs::write(restarted, []).unwrap();
            // The probe has failed by now, while this process is still ending.
            thread::sleep(Duration::from_millis(400));
            std::process::exit(HOST_UNAVAILABLE.into());
        }
    }
}

#[test]
fn readiness_probe_fixture() {
    if std::env::var_os("ADS_TEST_READINESS_PROBE").is_some() {
        let accepted = io::stdin()
            .lines()
            .map_while(Result::ok)
            .find_map(|line| Some(line.split_once("probe: ")?.1 == "accept"));
        std::process::exit(i32::from(accepted != Some(true)));
    }
}

/// Runs a readiness check whose first probe fails. With `ending`, the daemon behind it exits
/// right after because of the host, and the next one answers; otherwise it keeps running.
fn readiness_after_a_failed_probe(ending: bool) -> io::Result<()> {
    let dir = TestDir::new();
    let mut settings = config();
    settings.readiness_deadline = Some(Instant::now() + Duration::from_secs(30));
    let command = |name: &str, variable: &str| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .env(variable, &dir.0)
            .stderr(Stdio::null());
        command
    };
    let daemon = if ending {
        command(
            "supervisor::tests::readiness::readiness_daemon_fixture",
            "ADS_TEST_READINESS_DAEMON",
        )
    } else {
        fixture(Some(&dir.0.join("release")))
    };
    let probe = if ending {
        command(
            "supervisor::tests::readiness::readiness_probe_fixture",
            "ADS_TEST_READINESS_PROBE",
        )
    } else {
        // An unknown argument makes the test harness fail at once.
        let mut probe = Command::new(std::env::current_exe().unwrap());
        probe.arg("--unknown-argument").stderr(Stdio::null());
        probe
    };
    let host = fixture(Some(&dir.0.join("release")));
    run(&settings, &dir.0, daemon, host, Some(probe))
}

#[test]
fn a_probe_that_fails_because_its_daemon_is_ending_is_not_a_refusal() {
    let result = readiness_after_a_failed_probe(true);
    assert!(result.is_ok(), "the next daemon answered: {result:?}");
}

#[test]
fn a_probe_refused_by_a_running_daemon_fails_before_the_deadline() {
    let start = Instant::now();
    let error = readiness_after_a_failed_probe(false).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(start.elapsed() < Duration::from_secs(20));
}

/// Runs a readiness check while another process holds the probe program without sharing it,
/// as a scan would, letting go after `hold`.
#[cfg(windows)]
fn readiness_with_a_held_shell(hold: Duration, timeout: Duration) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TestDir::new();
    let program = dir.0.join("shell.exe");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    // Makes the daemon fixture answer at once.
    fs::write(dir.0.join("restarted"), []).unwrap();
    let command = |program: &Path, name: &str, variable: &str| {
        let mut command = Command::new(program);
        command
            .args(["--exact", name, "--nocapture"])
            .env(variable, &dir.0)
            .stderr(Stdio::null());
        command
    };
    let daemon = command(
        &std::env::current_exe().unwrap(),
        "supervisor::tests::readiness::readiness_daemon_fixture",
        "ADS_TEST_READINESS_DAEMON",
    );
    let probe = command(
        &program,
        "supervisor::tests::readiness::readiness_probe_fixture",
        "ADS_TEST_READINESS_PROBE",
    );
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&program)
        .unwrap();
    let release = thread::spawn(move || {
        thread::sleep(hold);
        drop(held);
    });
    let mut settings = config();
    settings.readiness_deadline = Some(Instant::now() + timeout);
    let host = fixture(Some(&dir.0.join("release")));
    let result = run(&settings, &dir.0, daemon, host, Some(probe));
    fs::write(dir.0.join("release"), []).unwrap();
    release.join().unwrap();
    result
}

#[cfg(windows)]
#[test]
fn a_shell_held_for_a_moment_does_not_fail_readiness() {
    let result = readiness_with_a_held_shell(Duration::from_millis(500), Duration::from_secs(30));
    assert!(result.is_ok(), "the hold ended in time: {result:?}");
}

#[cfg(windows)]
#[test]
fn a_shell_held_past_the_deadline_times_out_with_its_cause() {
    let error =
        readiness_with_a_held_shell(Duration::from_secs(3), Duration::from_secs(1)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    let cause = io::Error::from_raw_os_error(32).to_string();
    assert!(error.to_string().contains(&cause), "{error}");
}

#[test]
fn a_missing_shell_fails_readiness_at_once() {
    let dir = TestDir::new();
    let mut settings = config();
    let start = Instant::now();
    settings.readiness_deadline = Some(start + Duration::from_secs(30));
    let release = dir.0.join("release");
    let error = run(
        &settings,
        &dir.0,
        fixture(Some(&release)),
        fixture(Some(&release)),
        Some(Command::new(dir.0.join("missing-shell"))),
    )
    .unwrap_err();
    fs::write(release, []).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(start.elapsed() < Duration::from_secs(20));
}
