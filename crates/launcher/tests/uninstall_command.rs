//! `ads-launcher --uninstall` driven from the command line, with user data pointed into a
//! scratch folder.

use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use ads_private_dir::ControlDir;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("uninstall-cmd-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_with_stdin(local: &Path, args: &[&str], stdin_data: Option<&[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-launcher"))
        .args(args)
        .env("LOCALAPPDATA", local)
        .env("APPDATA", "")
        .env("USERPROFILE", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(bytes) = stdin_data {
        if let Err(error) = child.stdin.take().unwrap().write_all(bytes) {
            assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{error}");
        }
    } else {
        drop(child.stdin.take());
    }
    child.wait_with_output().unwrap()
}

fn seed_install_folder_only(local: &Path) -> PathBuf {
    let root = local.join("ai-develop-setup");
    let dir = ControlDir::open_user_owned(&root, true).unwrap();
    dir.publish(
        "installer-apply.jsonl",
        b"{\"schema_version\":1,\"step\":\"install_folder\",\"outcome\":\"done\",\"detail\":null}\n",
    )
    .unwrap();
    root
}

#[test]
fn declined_or_closed_stdin_exits_nonzero_without_removing_anything() {
    let local = scratch("declined");
    let root = seed_install_folder_only(&local);

    let closed = run_with_stdin(&local, &["--uninstall"], None);
    assert!(!closed.status.success(), "{closed:?}");
    assert!(
        String::from_utf8_lossy(&closed.stderr).contains("consent not given, nothing was removed"),
        "{closed:?}"
    );
    assert!(root.join("installer-apply.jsonl").exists());

    let declined = run_with_stdin(&local, &["--uninstall"], Some(b"n\n"));
    assert!(!declined.status.success(), "{declined:?}");
    assert!(root.join("installer-apply.jsonl").exists());

    fs::remove_file(root.join("installer-apply.jsonl")).unwrap();
    fs::remove_dir(&root).unwrap();
    fs::remove_dir(&local).unwrap();
}

#[test]
fn accepted_consent_removes_clean_recorded_folder_and_prints_summary() {
    let local = scratch("clean");
    let root = seed_install_folder_only(&local);

    let output = run_with_stdin(&local, &["--uninstall"], Some(b"yes\n"));

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("[y/N]").count(), 1, "{stdout}");
    assert!(stdout.contains("removed: install_folder: "), "{stdout}");
    assert!(
        stdout
            .trim_end()
            .ends_with("summary: uninstall finished; 1 removed, 0 preserved, 0 blocked"),
        "{stdout}"
    );
    assert!(!root.exists());
    fs::remove_dir(&local).unwrap();
}

#[test]
fn preserves_user_folders_and_unrecorded_files_after_installer_apply() {
    let local = scratch("preserved");
    let applied = run_with_stdin(&local, &["--installer-apply", "--consent"], None);
    assert!(applied.status.success(), "{applied:?}");

    let root = local.join("ai-develop-setup");
    let note = root.join("private").join("keep.txt");
    let extra = root.join("untracked.txt");
    fs::write(&note, b"user-data").unwrap();
    fs::write(&extra, b"extra").unwrap();

    let output = run_with_stdin(&local, &["--uninstall"], Some(b"y\n"));

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.matches("[y/N]").count(), 1, "{stdout}");
    assert!(stdout.contains("preserved: folder:private: "), "{stdout}");
    assert!(stdout.contains("preserved: folder:profiles: "), "{stdout}");
    assert!(
        stdout.contains("preserved: profile:claude-main: "),
        "{stdout}"
    );
    assert!(
        stdout.contains("preserved: profile:codex-main: "),
        "{stdout}"
    );
    assert!(stdout.contains("preserved: install_folder: "), "{stdout}");
    assert!(
        stdout
            .trim_end()
            .ends_with("summary: uninstall finished; 0 removed, 5 preserved, 0 blocked"),
        "{stdout}"
    );
    assert_eq!(fs::read(&note).unwrap(), b"user-data");
    assert_eq!(fs::read(&extra).unwrap(), b"extra");

    fs::remove_file(&note).unwrap();
    fs::remove_file(&extra).unwrap();
    fs::remove_file(root.join("installer-apply.jsonl")).unwrap();
    fs::remove_dir(root.join("private")).unwrap();
    fs::remove_dir(root.join("profiles").join("claude-main")).unwrap();
    fs::remove_dir(root.join("profiles").join("codex-main")).unwrap();
    fs::remove_dir(root.join("profiles")).unwrap();
    fs::remove_dir(&root).unwrap();
    fs::remove_dir(&local).unwrap();
}

#[test]
fn blocked_uninstall_prints_summary_and_exits_nonzero_without_deleting_files() {
    let local = scratch("blocked");
    let root = seed_install_folder_only(&local);
    let stranger = root.join("stranger.txt");
    fs::write(&stranger, b"keep").unwrap();

    let output = run_with_stdin(&local, &["--uninstall"], Some(b"y\n"));

    assert!(!output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("blocked: install_folder: "), "{stdout}");
    assert!(
        stdout
            .trim_end()
            .ends_with("summary: uninstall incomplete; 0 removed, 0 preserved, 1 blocked"),
        "{stdout}"
    );
    assert_eq!(fs::read(&stranger).unwrap(), b"keep");
    assert!(root.join("installer-apply.jsonl").exists());

    fs::remove_file(&stranger).unwrap();
    fs::remove_file(root.join("installer-apply.jsonl")).unwrap();
    fs::remove_dir(&root).unwrap();
    fs::remove_dir(&local).unwrap();
}

#[test]
fn rejects_extra_arguments() {
    let local = scratch("args");

    let output = run_with_stdin(&local, &["--uninstall", "--consent"], Some(b"y\n"));

    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("usage"),
        "{output:?}"
    );
    fs::remove_dir(&local).unwrap();
}

#[test]
fn tolerates_stdin_closed_by_an_early_exit() {
    let local = scratch("early-exit");
    let input = vec![b'y'; 1 << 20];

    let output = run_with_stdin(&local, &["--uninstall", "--consent"], Some(&input));

    assert!(!output.status.success(), "{output:?}");
    fs::remove_dir(&local).unwrap();
}
