//! Guards for fixed launcher defects, through its command line.
#![cfg(windows)]

use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Issue #633: a readiness check ends at its deadline with a failure. Every program here is the
/// launcher itself, made to refuse its arguments and exit, so no daemon ever becomes ready.
#[test]
fn readiness_check_fails_at_its_deadline_instead_of_supervising() {
    let launcher = env!("CARGO_BIN_EXE_ads-launcher");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("readiness-deadline-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let control = dir.join("control");
    // Without arguments the host would start a real installation. This missing file gives it a
    // `--config` it cannot read.
    let missing = dir.join("missing.toml");
    let config = dir.join("launcher.toml");
    fs::write(
        &config,
        format!(
            "daemon_program = '{launcher}'\nptyhost_program = '{launcher}'\n\
             shell_program = '{launcher}'\ncontrol_dir = '{}'\nptyhost_config = '{}'\n",
            control.display(),
            missing.display()
        ),
    )
    .unwrap();
    let errors = dir.join("stderr.txt");
    let mut child = Command::new(launcher)
        .args(["--check-ready", "1", "--config"])
        .arg(&config)
        // Children inherit this, which keeps them away from the user's own profile.
        .env("LOCALAPPDATA", &dir)
        .stdout(Stdio::null())
        .stderr(fs::File::create(&errors).unwrap())
        .spawn()
        .unwrap();

    let limit = Instant::now() + Duration::from_secs(20);
    let mut status = None;
    while status.is_none() && Instant::now() < limit {
        status = child.try_wait().unwrap();
        thread::sleep(Duration::from_millis(20));
    }
    // Stop the launcher before asserting so a failure leaves no process behind.
    if status.is_none() {
        child.kill().unwrap();
    }
    child.wait().unwrap();
    let message = fs::read_to_string(&errors).unwrap();
    // Only the files this run creates, one by one.
    for entry in fs::read_dir(&control).into_iter().flatten() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let _ = fs::remove_dir(&control);
    fs::remove_file(&errors).unwrap();
    fs::remove_file(&config).unwrap();
    fs::remove_dir(&dir).unwrap();

    let status = status.expect("the readiness check outlived its deadline");
    assert!(!status.success());
    assert!(
        message.contains("daemon readiness check failed"),
        "{message}"
    );
}
