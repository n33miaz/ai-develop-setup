//! Guards for fixed launcher defects, through its command line.
#![cfg(windows)]

use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Stays alive, ignoring its arguments, until the `release` file appears next to it. The time
/// limit covers a test that stops before releasing it.
const HOLD_SOURCE: &str = r#"
fn main() {
    let release = std::env::current_exe().unwrap().with_file_name("release");
    let start = std::time::Instant::now();
    while !release.is_file() && start.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
"#;

/// Issue #633: a readiness check ends at its deadline with a failure. Every child stays alive
/// without becoming ready, so no exit or crash limit can end the check first.
#[test]
fn readiness_check_fails_at_its_deadline_instead_of_supervising() {
    let launcher = env!("CARGO_BIN_EXE_ads-launcher");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("readiness-deadline-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("hold.rs");
    fs::write(&source, HOLD_SOURCE).unwrap();
    let hold = dir.join("hold.exe");
    let compiled = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition", "2024", "-o"])
        .arg(&hold)
        .arg(&source)
        .status()
        .unwrap();
    assert!(compiled.success());
    let control = dir.join("control");
    let mut settings = toml::Table::new();
    for (key, path) in [
        ("daemon_program", &hold),
        ("ptyhost_program", &hold),
        ("shell_program", &hold),
        ("control_dir", &control),
    ] {
        settings.insert(key.into(), path.to_str().unwrap().into());
    }
    let config = dir.join("launcher.toml");
    fs::write(&config, toml::to_string(&settings).unwrap()).unwrap();
    let errors = dir.join("stderr.txt");
    let deadline = Duration::from_secs(1);
    let start = Instant::now();
    let mut child = Command::new(launcher)
        .arg("--check-ready")
        .arg(deadline.as_secs().to_string())
        .arg("--config")
        .arg(&config)
        // Children inherit this, which keeps them away from the user's own profile.
        .env("LOCALAPPDATA", &dir)
        .stdout(Stdio::null())
        .stderr(fs::File::create(&errors).unwrap())
        .spawn()
        .unwrap();

    let limit = start + Duration::from_secs(20);
    let mut status = None;
    while status.is_none() && Instant::now() < limit {
        status = child.try_wait().unwrap();
        thread::sleep(Duration::from_millis(20));
    }
    let elapsed = start.elapsed();
    // Stop the launcher before asserting so a failure leaves no process behind.
    if status.is_none() {
        child.kill().unwrap();
    }
    child.wait().unwrap();
    let release = dir.join("release");
    fs::write(&release, "").unwrap();
    // Windows refuses to remove a running program, so retry until every holder has exited.
    let removal_limit = Instant::now() + Duration::from_secs(10);
    while let Err(error) = fs::remove_file(&hold) {
        assert!(Instant::now() < removal_limit, "{error}");
        thread::sleep(Duration::from_millis(20));
    }
    let message = fs::read_to_string(&errors).unwrap();
    // Only the files this run creates, one by one.
    for entry in fs::read_dir(&control).into_iter().flatten() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let _ = fs::remove_dir(&control);
    // Only some toolchains write debug symbols next to the program.
    let _ = fs::remove_file(dir.join("hold.pdb"));
    for file in [&release, &source, &errors, &config] {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(&dir).unwrap();

    let status = status.expect("the readiness check outlived its deadline");
    assert!(!status.success());
    assert!(
        message.contains("daemon readiness check failed"),
        "{message}"
    );
    assert!(
        elapsed >= deadline && elapsed < deadline + Duration::from_secs(5),
        "ended after {elapsed:?}"
    );
}
