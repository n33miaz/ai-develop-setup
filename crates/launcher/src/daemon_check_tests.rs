use std::{collections::BTreeMap, fs, time::Duration};

use super::*;
use crate::supervisor::tests::TestDir;

#[path = "../tests/common/stub.rs"]
mod stub;

const LIMIT: Duration = Duration::from_secs(30);

/// A product folder whose `versions/new` holds the three stand-in programs.
fn installed(mode: &str) -> (TestDir, PathBuf) {
    let build = TestDir::new();
    let program = stub::program(&build.0);
    let root = TestDir::new();
    let version = root.0.join("versions/new");
    fs::create_dir_all(&version).unwrap();
    for name in stub::PROGRAMS {
        fs::write(version.join(name), program).unwrap();
    }
    fs::write(version.join("mode"), mode).unwrap();
    (root, version)
}

fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect()
}

/// Observes once and checks what every outcome must leave behind: the same version folder, no
/// temporary folder and no running program, which Windows would refuse to remove.
fn observed(mode: &str, remaining: Duration) -> (Observation, Duration) {
    let (root, version) = installed(mode);
    let before = files(&version);
    let start = Instant::now();
    let answer = observe(&version, &root.0, 20, remaining);
    let elapsed = start.elapsed();
    assert!(files(&version) == before, "the version folder changed");
    let left: Vec<_> = fs::read_dir(&root.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["versions"]);
    for name in stub::PROGRAMS {
        fs::remove_file(version.join(name)).unwrap();
    }
    (answer, elapsed)
}

#[test]
fn a_daemon_that_answers_is_healthy() {
    assert_eq!(observed("", LIMIT).0, Observation::IntactInTime);
}

#[test]
fn a_daemon_that_never_answers_is_pending_at_the_deadline() {
    let limit = Duration::from_secs(2);
    let (answer, elapsed) = observed("silent", limit);
    assert_eq!(answer, Observation::Pending);
    assert!(elapsed >= limit && elapsed < LIMIT, "{elapsed:?}");
}

#[test]
fn a_refused_answer_is_rejected_without_waiting_for_the_deadline() {
    let (answer, elapsed) = observed("refuse", LIMIT);
    assert_eq!(answer, Observation::Rejected);
    assert!(elapsed < LIMIT, "{elapsed:?}");
}

#[test]
fn a_daemon_that_keeps_exiting_is_rejected_at_the_crash_limit() {
    let (answer, elapsed) = observed("crash", LIMIT);
    assert_eq!(answer, Observation::Rejected);
    assert!(elapsed < LIMIT, "{elapsed:?}");
}

#[test]
fn a_version_without_a_program_is_rejected_before_anything_starts() {
    let (root, version) = installed("");
    fs::remove_file(version.join("ads-shell.exe")).unwrap();
    assert_eq!(observe(&version, &root.0, 20, LIMIT), Observation::Rejected);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

/// Keeps other programs, and this one, from opening `file` while the handle lives.
fn hold(file: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(file)
        .unwrap()
}

#[test]
fn a_control_file_held_for_a_moment_is_still_removed() {
    let root = TestDir::new();
    let control = ControlFolder::create(&root.0, "launcher.lock").unwrap();
    let held = hold(&control.write_host_config().unwrap());
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
    });
    drop(control);
    release.join().unwrap();
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn a_file_held_for_a_moment_does_not_condemn_the_version() {
    let (root, version) = installed("");
    let held = hold(&version.join("ads-shell.exe"));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        drop(held);
    });
    let answer = observe(&version, &root.0, 20, LIMIT);
    release.join().unwrap();
    assert_eq!(answer, Observation::IntactInTime);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn a_file_held_until_the_deadline_is_pending_and_its_cause_is_reported_once() {
    let (root, version) = installed("");
    let held = hold(&version.join("ads-shell.exe"));
    let mut causes = Vec::new();
    let answer = observe_with(&version, &root.0, 20, Duration::from_secs(2), |cause| {
        causes.push(cause.to_owned());
    });
    drop(held);
    assert_eq!(answer, Observation::Pending);
    let cause = io::Error::from_raw_os_error(32);
    assert_eq!(causes, [format!("daemon readiness check failed: {cause}")]);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

/// Longer than the crash limit takes with the shipped waits between attempts.
const PAST_THE_CRASH_LIMIT: Duration = Duration::from_secs(8);

/// Holds `program` past the crash limit, but not until the deadline.
fn observed_with_held(program: &str, mode: &str) -> Observation {
    let (root, version) = installed(mode);
    let held = hold(&version.join(program));
    let release = std::thread::spawn(move || {
        std::thread::sleep(PAST_THE_CRASH_LIMIT);
        drop(held);
    });
    let answer = observe(&version, &root.0, 20, LIMIT);
    release.join().unwrap();
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    answer
}

#[test]
fn a_daemon_program_held_past_the_crash_limit_does_not_condemn_the_version() {
    let answer = observed_with_held("ads-daemon.exe", "");
    assert_eq!(answer, Observation::IntactInTime);
}

#[test]
fn a_host_program_held_past_the_crash_limit_does_not_condemn_the_version() {
    let answer = observed_with_held("ads-ptyhost.exe", "needs-host");
    assert_eq!(answer, Observation::IntactInTime);
}

#[test]
fn a_shell_program_held_past_the_crash_limit_does_not_condemn_the_version() {
    let answer = observed_with_held("ads-shell.exe", "");
    assert_eq!(answer, Observation::IntactInTime);
}

#[test]
fn a_host_slow_to_answer_does_not_condemn_the_version() {
    let (answer, elapsed) = observed("slow-host", LIMIT);
    assert_eq!(answer, Observation::IntactInTime);
    assert!(elapsed >= PAST_THE_CRASH_LIMIT, "{elapsed:?}");
}

#[test]
fn a_host_that_keeps_exiting_is_rejected_before_the_deadline() {
    let (answer, elapsed) = observed("broken-host", LIMIT);
    assert_eq!(answer, Observation::Rejected);
    assert!(elapsed < LIMIT, "{elapsed:?}");
}

#[test]
fn a_daemon_program_held_until_the_deadline_is_pending_with_its_cause() {
    let (root, version) = installed("");
    let held = hold(&version.join("ads-daemon.exe"));
    let mut causes = Vec::new();
    let answer = observe_with(&version, &root.0, 20, PAST_THE_CRASH_LIMIT, |cause| {
        causes.push(cause.to_owned());
    });
    drop(held);
    assert_eq!(answer, Observation::Pending);
    let cause = io::Error::from_raw_os_error(32);
    assert_eq!(causes, [format!("daemon readiness check failed: {cause}")]);
}

#[test]
fn an_interrupt_is_never_retried() {
    assert!(!worth_retrying(&io::ErrorKind::Interrupted.into()));
    assert!(worth_retrying(&io::Error::from_raw_os_error(32)));
}
