use super::*;
use crate::supervisor::tests::TestDir;
use std::fs;

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

#[derive(Default)]
struct Recording {
    ran: Vec<String>,
    fail_on: Option<&'static str>,
    verified: Vec<String>,
    invalid: Option<&'static str>,
}

impl Runner for Recording {
    fn run(&mut self, step: &Step) -> Result<Outcome, String> {
        self.ran.push(step.id.clone());
        if self.fail_on == Some(step.id.as_str()) {
            Err("boom".into())
        } else {
            Ok(Outcome::Done)
        }
    }

    fn still_valid(&mut self, step: &Step) -> bool {
        self.verified.push(step.id.clone());
        self.invalid != Some(step.id.as_str())
    }
}

#[derive(Default)]
struct Memory(Vec<StepResult>);

impl Journal for Memory {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        self.0.push(result.clone());
        Ok(())
    }
}

fn local_app_data(dir: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: Some(dir.0.clone().into_os_string()),
        ..Default::default()
    }
}

#[test]
fn refuses_without_explicit_consent_and_touches_nothing() {
    let dir = TestDir::new();

    let error = run_command(false, local_app_data(&dir)).unwrap_err();

    assert!(error.contains(CONSENT_FLAG), "{error}");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn runs_the_steps_in_plan_order() {
    let dir = TestDir::new();
    let steps = plan(&config(), &dir.0.join("app"));
    let mut runner = Recording::default();
    let mut journal = Memory::default();

    let results = apply(&steps, &[], &mut runner, &mut journal).unwrap();

    assert_eq!(
        runner.ran,
        [
            "install_folder",
            "folder:private",
            "folder:profiles",
            "profile:claude-main",
            "profile:codex-main",
            "powershell_check",
            "tool_status:claude",
            "tool_status:codex"
        ]
    );
    let journaled: Vec<_> = journal.0.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(journaled, runner.ran);
    assert_eq!(results, journal.0);
}

#[test]
fn stops_at_the_first_failure_and_journals_it() {
    let dir = TestDir::new();
    let steps = plan(&config(), &dir.0.join("app"));
    let mut runner = Recording {
        fail_on: Some("folder:private"),
        ..Recording::default()
    };
    let mut journal = Memory::default();

    let failure = apply(&steps, &[], &mut runner, &mut journal).unwrap_err();

    assert_eq!(runner.ran, ["install_folder", "folder:private"]);
    assert_eq!(failure.results.len(), 2);
    assert_eq!(failure.results[1].outcome, Outcome::Failed);
    assert!(
        failure.reason.contains("folder:private"),
        "{}",
        failure.reason
    );
    assert_eq!(journal.0[1].outcome, Outcome::Failed);
}

#[test]
fn a_folder_that_cannot_be_used_fails_the_command_and_skips_later_steps() {
    let dir = TestDir::new();
    let root = dir.0.join(config().install_dir_relative);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    fs::write(root.join("private"), b"a file, not a folder").unwrap();

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("step folder:private failed"), "{error}");
    assert!(!root.join("profiles").exists());
    assert_eq!(
        fs::read(root.join("private")).unwrap(),
        b"a file, not a folder"
    );
}

#[test]
fn running_twice_changes_nothing_the_second_time() {
    let dir = TestDir::new();

    let first = run_command(true, local_app_data(&dir)).unwrap();
    let root = dir.0.join(config().install_dir_relative);
    let marker = root.join("private").join("marker.bin");
    fs::write(&marker, b"unchanged").unwrap();
    let second = run_command(true, local_app_data(&dir)).unwrap();

    assert_eq!(
        first,
        [
            "install_folder: done",
            "folder:private: done",
            "folder:profiles: done",
            "profile:claude-main: done",
            "profile:codex-main: done",
            "powershell_check: done",
            "tool_status:claude: done",
            "tool_status:codex: done"
        ]
    );
    assert_eq!(
        second,
        [
            "install_folder: already_done",
            "folder:private: already_done",
            "folder:profiles: already_done",
            "profile:claude-main: already_done",
            "profile:codex-main: already_done",
            "powershell_check: already_done",
            "tool_status:claude: already_done",
            "tool_status:codex: already_done"
        ]
    );
    assert_eq!(fs::read(&marker).unwrap(), b"unchanged");
}

#[test]
fn only_the_steps_that_ran_are_appended_to_the_journal_file() {
    let dir = TestDir::new();
    run_command(true, local_app_data(&dir)).unwrap();
    run_command(true, local_app_data(&dir)).unwrap();

    let root = dir.0.join(config().install_dir_relative);
    let text = fs::read_to_string(root.join(config().apply_journal_file)).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0]["step"], "install_folder");
    assert_eq!(lines[0]["outcome"], "done");
    assert_eq!(lines[2]["step"], "folder:profiles");
    assert_eq!(lines[2]["outcome"], "done");
}

#[test]
fn steps_that_need_a_backup_are_skipped_not_run() {
    let dir = TestDir::new();
    let mut config = config();
    config.file_organization_enabled = true;
    let steps = plan(&config, &dir.0.join("app"));
    assert_eq!(steps.last().unwrap().id, "organize_files");
    let mut runner = Recording::default();
    let mut journal = Memory::default();

    let results = apply(&steps, &[], &mut runner, &mut journal).unwrap();

    assert!(!runner.ran.contains(&"organize_files".to_string()));
    assert_eq!(results.last().unwrap().outcome, Outcome::SkippedNeedsBackup);
}

#[test]
fn needs_an_absolute_data_folder() {
    let config = config();
    assert!(install_root(&config, None).is_none());
    assert!(install_root(&config, Some(OsString::new())).is_none());
    assert!(install_root(&config, Some("relative".into())).is_none());
    let error = run_command(true, UserEnv::default()).unwrap_err();
    assert!(error.contains("LOCALAPPDATA"), "{error}");
}

#[test]
fn a_failed_step_is_journaled_with_its_reason_and_not_completed() {
    let dir = TestDir::new();
    let root = dir.0.join(config().install_dir_relative);
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    fs::write(root.join("private"), b"a file, not a folder").unwrap();

    run_command(true, local_app_data(&dir)).unwrap_err();

    let folder = journal::open(&root).unwrap();
    let file = config().apply_journal_file;
    let text = fs::read_to_string(root.join(&file)).unwrap();
    let last: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last["schema_version"], 1);
    assert_eq!(last["step"], "folder:private");
    assert_eq!(last["outcome"], "failed");
    assert!(last["detail"].is_string(), "{last}");
    assert_eq!(
        journal::completed(&folder, &file).unwrap(),
        ["install_folder"]
    );
}

#[test]
fn a_damaged_journal_stops_the_command_and_is_left_unchanged() {
    let dir = TestDir::new();
    let root = dir.0.join(config().install_dir_relative);
    let file = config().apply_journal_file;
    // A line without a schema version, as written before the journal had one.
    let old = b"{\"step\":\"install_folder\",\"outcome\":\"done\",\"detail\":null}\n";
    ads_private_dir::ControlDir::open_user_owned(&root, true)
        .unwrap()
        .publish(&file, old)
        .unwrap();

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("nothing was changed"), "{error}");
    assert!(error.contains("line 1 is corrupt"), "{error}");
    assert!(!root.join("private").exists());
    assert_eq!(fs::read(root.join(&file)).unwrap(), old);
}

/// The install folder with a journal holding `content`, as an earlier run would leave it.
fn seeded(dir: &TestDir, content: &[u8]) -> PathBuf {
    let root = dir.0.join(config().install_dir_relative);
    ads_private_dir::ControlDir::open_user_owned(&root, true)
        .unwrap()
        .publish(&config().apply_journal_file, content)
        .unwrap();
    root
}

fn done_line(step: &str) -> String {
    format!("{{\"schema_version\":1,\"step\":\"{step}\",\"outcome\":\"done\",\"detail\":null}}\n")
}

fn journal_text(root: &Path) -> String {
    fs::read_to_string(root.join(config().apply_journal_file)).unwrap()
}

/// Records in memory until `capacity` results, then fails as an interrupted run would.
struct Interrupted {
    folder: FileJournal,
    capacity: usize,
}

impl Journal for Interrupted {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        if self.capacity == 0 {
            return Err(io::Error::other("interrupted"));
        }
        self.capacity -= 1;
        self.folder.record(result)
    }
}

#[test]
fn a_resumed_run_verifies_completed_steps_and_runs_only_the_rest() {
    let dir = TestDir::new();
    let steps = plan(&config(), &dir.0.join("app"));
    let completed = ["install_folder".to_string(), "folder:private".to_string()];
    let mut runner = Recording::default();
    let mut journal = Memory::default();

    let results = apply(&steps, &completed, &mut runner, &mut journal).unwrap();

    assert_eq!(runner.verified, completed);
    assert_eq!(
        runner.ran,
        [
            "folder:profiles",
            "profile:claude-main",
            "profile:codex-main",
            "powershell_check",
            "tool_status:claude",
            "tool_status:codex"
        ]
    );
    let outcomes: Vec<_> = results.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        [
            Outcome::AlreadyDone,
            Outcome::AlreadyDone,
            Outcome::Done,
            Outcome::Done,
            Outcome::Done,
            Outcome::Done,
            Outcome::Done,
            Outcome::Done
        ]
    );
    assert_eq!(journal.0, results[2..]);
}

#[test]
fn a_completed_step_that_is_no_longer_valid_runs_again_and_is_journaled() {
    let dir = TestDir::new();
    let steps = plan(&config(), &dir.0.join("app"));
    let completed: Vec<String> = steps.iter().map(|step| step.id.clone()).collect();
    let mut runner = Recording {
        invalid: Some("folder:private"),
        ..Recording::default()
    };
    let mut journal = Memory::default();

    apply(&steps, &completed, &mut runner, &mut journal).unwrap();

    assert_eq!(runner.ran, ["folder:private"]);
    assert_eq!(journal.0.len(), 1);
    assert_eq!(journal.0[0].id, "folder:private");
}

#[test]
fn a_run_interrupted_before_a_step_was_recorded_is_finished_by_the_next_one() {
    let dir = TestDir::new();
    let root = dir.0.join(config().install_dir_relative);
    let steps = plan(&config(), &root);
    let mut journal = Interrupted {
        folder: FileJournal {
            folder: root.clone(),
            file: config().apply_journal_file,
        },
        capacity: 1,
    };
    let failure = apply(&steps, &[], &mut FolderRunner::default(), &mut journal).unwrap_err();
    assert_eq!(failure.reason, "progress journal not written: interrupted");
    assert!(root.join("private").is_dir());
    assert!(!root.join("profiles").exists());
    assert_eq!(journal_text(&root), done_line("install_folder"));

    let resumed = run_command(true, local_app_data(&dir)).unwrap();

    assert_eq!(
        resumed,
        [
            "install_folder: already_done",
            "folder:private: already_done",
            "folder:profiles: done",
            "profile:claude-main: done",
            "profile:codex-main: done",
            "powershell_check: done",
            "tool_status:claude: done",
            "tool_status:codex: done"
        ]
    );
    assert!(root.join("profiles").is_dir());
    // The unrecorded step ran again and is recorded now.
    let text = journal_text(&root);
    assert_eq!(text.lines().count(), 8, "{text}");
    assert!(
        text.contains("\"folder:private\",\"outcome\":\"already_done\""),
        "{text}"
    );
}

#[test]
fn journal_file_sync_failure_is_reported_and_the_written_step_is_resumed() {
    let dir = TestDir::new();
    let root = dir.0.join(config().install_dir_relative);
    journal::SYNC_FILE_FAILURE.set(Some(io::Error::other("injected I/O error")));

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert_eq!(journal_text(&root), done_line("install_folder"));
    assert!(!root.join("private").exists());
    assert_eq!(
        error.lines().last(),
        Some("progress journal file sync failed: injected I/O error")
    );

    let resumed = run_command(true, local_app_data(&dir)).unwrap();

    assert_eq!(
        resumed,
        [
            "install_folder: already_done",
            "folder:private: done",
            "folder:profiles: done",
            "profile:claude-main: done",
            "profile:codex-main: done",
            "powershell_check: done",
            "tool_status:claude: done",
            "tool_status:codex: done"
        ]
    );
    assert_eq!(journal_text(&root).lines().count(), 8);
}

#[test]
fn a_completed_folder_that_was_removed_is_created_again() {
    let dir = TestDir::new();
    run_command(true, local_app_data(&dir)).unwrap();
    let root = dir.0.join(config().install_dir_relative);
    fs::remove_dir(root.join("private")).unwrap();

    let resumed = run_command(true, local_app_data(&dir)).unwrap();

    assert_eq!(
        resumed,
        [
            "install_folder: already_done",
            "folder:private: done",
            "folder:profiles: already_done",
            "profile:claude-main: already_done",
            "profile:codex-main: already_done",
            "powershell_check: already_done",
            "tool_status:claude: already_done",
            "tool_status:codex: already_done"
        ]
    );
    assert!(root.join("private").is_dir());
    assert_eq!(journal_text(&root).lines().count(), 9);
}

#[test]
fn a_completed_folder_replaced_by_a_file_fails_and_becomes_pending() {
    let dir = TestDir::new();
    run_command(true, local_app_data(&dir)).unwrap();
    let root = dir.0.join(config().install_dir_relative);
    fs::remove_dir(root.join("private")).unwrap();
    fs::write(root.join("private"), b"a file, not a folder").unwrap();

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("step folder:private failed"), "{error}");
    assert_eq!(
        fs::read(root.join("private")).unwrap(),
        b"a file, not a folder"
    );
    let folder = journal::open(&root).unwrap();
    assert_eq!(
        journal::completed(&folder, &config().apply_journal_file).unwrap(),
        [
            "install_folder",
            "folder:profiles",
            "profile:claude-main",
            "profile:codex-main",
            "powershell_check",
            "tool_status:claude",
            "tool_status:codex"
        ]
    );
}

#[test]
fn a_journal_of_another_plan_is_refused_and_nothing_changes() {
    let dir = TestDir::new();
    let content = done_line("install_folder") + &done_line("folder:other");
    let root = seeded(&dir, content.as_bytes());

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("another plan"), "{error}");
    assert!(error.contains("folder:other"), "{error}");
    assert_eq!(journal_text(&root), content);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn a_run_cut_in_the_middle_of_a_record_is_finished_by_the_next_one() {
    let dir = TestDir::new();
    let content = done_line("install_folder") + "{\"schema_version\":1,";
    let root = seeded(&dir, content.as_bytes());
    let preview = run_install_with(
        false,
        true,
        local_app_data(&dir),
        None,
        &[],
        |_| Ok(Vec::new()),
        Some(ready_probe()),
    )
    .unwrap();
    assert_eq!(preview[0], "install_folder: already_done");
    assert_eq!(journal_text(&root), content);

    let lines = run_command(true, local_app_data(&dir)).unwrap();

    assert_eq!(lines[0], "install_folder: already_done");
    assert!(lines[1].ends_with(": done"), "{lines:?}");
    let folder = journal::open(&root).unwrap();
    let completed = journal::completed(&folder, &config().apply_journal_file).unwrap();
    assert_eq!(completed.len(), lines.len());
}

#[test]
fn a_package_run_cut_in_any_record_is_finished_without_repeating_what_is_on_disk() {
    let data = TestDir::new();
    let package = launcher_package(V1, b"launcher one");
    install(&data, &package).unwrap();
    let text = journal_text(&root_of(&data));
    let path = root_of(&data).join(config().apply_journal_file);
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let cut = &text[..start + line.len() / 2];
        start += line.len();
        fs::write(&path, cut).unwrap();

        let lines = install(&data, &package).unwrap();

        for step in ["install_folder", PACKAGE_STEP, LAUNCHER_STEP] {
            assert!(
                lines.contains(&format!("{step}: already_done")),
                "{lines:?}"
            );
        }
        assert_eq!(launcher_records(&data).len(), 1);
        let dir = journal::open(&root_of(&data)).unwrap();
        let completed = journal::completed(&dir, &config().apply_journal_file).unwrap();
        assert_eq!(completed.len(), text.lines().count());
    }
}

#[test]
fn an_activation_whose_record_was_cut_still_enters_the_rollback_history() {
    const V3: &str = "dev-20300104-0123458";
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    let second = package_of(V2, b"daemon two");
    install(&data, &second).unwrap();
    let text = journal_text(&root_of(&data));
    let path = root_of(&data).join(config().apply_journal_file);
    fs::write(&path, &text[..text.len() - 10]).unwrap();

    let lines = install(&data, &second).unwrap();

    assert!(lines.contains(&format!("{PACKAGE_STEP}: already_done")));
    let resumed = journal_text(&root_of(&data));
    install(&data, &second).unwrap();
    assert_eq!(journal_text(&root_of(&data)), resumed);
    install(&data, &package_of(V3, b"daemon three")).unwrap();
    let dir = journal::open(&root_of(&data)).unwrap();
    let history =
        journal::completion_details(&dir, &config().apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history, [V1, V2, V3]);
}

#[test]
fn an_update_repair_resumes_a_journal_with_a_cut_record() {
    let data = TestDir::new();
    install(&data, &launcher_package(V1, b"launcher one")).unwrap();
    let text = journal_text(&root_of(&data));
    let path = root_of(&data).join(config().apply_journal_file);
    fs::write(&path, &text[..text.len() - 10]).unwrap();

    let lines = repair_start(data_env(&data), &[]).unwrap();

    assert_eq!(lines, ["root_launcher: already_done"]);
    assert_eq!(launcher_records(&data).len(), 1);
}

#[test]
fn resuming_still_needs_consent() {
    let dir = TestDir::new();
    let content = done_line("install_folder");
    let root = seeded(&dir, content.as_bytes());

    let error = run_command(false, local_app_data(&dir)).unwrap_err();

    assert!(error.contains(CONSENT_FLAG), "{error}");
    assert_eq!(journal_text(&root), content);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn an_install_folder_other_accounts_can_use_is_refused_before_any_step() {
    let dir = TestDir::new();
    let content = done_line("install_folder");
    let root = seeded(&dir, content.as_bytes());
    crate::supervisor::tests::open_to_everyone(&root);

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("nothing was changed"), "{error}");
    assert_eq!(journal_text(&root), content);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

const V1: &str = "dev-20300102-0123456";
const V2: &str = "dev-20300103-0123457";
const PACKAGE_LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

/// A package folder `pkg` of `build` holding `bin/daemon`, with its signed manifest next to it.
fn package_of(build: &str, content: &[u8]) -> TestDir {
    package_with(build, &[("bin/daemon", content)])
}

fn package_with(build: &str, files: &[(&str, &[u8])]) -> TestDir {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    for (name, content) in files {
        fs::write(dir.0.join("pkg").join(name), content).unwrap();
    }
    let manifest = crate::verify::tests::manifest_for(build, files);
    fs::write(
        dir.0.join("pkg.update.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    crate::verify::tests::sign(&dir.0.join("pkg.update.json"));
    dir
}

/// The test folder without `..`, as a product root must be normalized.
fn data_of(data: &TestDir) -> PathBuf {
    let mut out = PathBuf::new();
    for part in data.0.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn data_env(data: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: Some(data_of(data).into_os_string()),
        ..Default::default()
    }
}

fn request(package: &TestDir) -> Option<PackageRequest> {
    Some(PackageRequest {
        root: package.0.join("pkg"),
        manifest: None,
        limits: PACKAGE_LIMITS,
        trust: crate::verify::tests::test_trust(&package.0),
    })
}

fn install(data: &TestDir, package: &TestDir) -> Result<Vec<String>, String> {
    run_install_with(
        true,
        false,
        data_env(data),
        request(package),
        &[],
        |_| Ok(Vec::new()),
        Some(ready_probe()),
    )
}

fn product(data: &TestDir) -> ProductRoot {
    let config = config();
    install::Layout::from_settings(
        &config.product_dir_name,
        &config.versions_dir_name,
        &config.current_file_name,
        config.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data_of(data), &[]))
    .unwrap()
}

fn installed_file(data: &TestDir, version: &str) -> Vec<u8> {
    let config = config();
    fs::read(
        data_of(data)
            .join(&config.product_dir_name)
            .join(&config.versions_dir_name)
            .join(version)
            .join("bin/daemon"),
    )
    .unwrap()
}

#[test]
fn a_checked_package_is_installed_and_made_current() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");

    let lines = install(&data, &package).unwrap();

    assert_eq!(lines.last().unwrap(), "install_package: done");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    assert_eq!(installed_file(&data, V1), b"daemon one");
    let root = data_of(&data).join(config().install_dir_relative);
    assert!(journal_text(&root).ends_with(&format!(
        "{{\"schema_version\":1,\"step\":\"{PACKAGE_STEP}\",\"outcome\":\"done\",\"detail\":\"{V1}\"}}\n"
    )));
}

#[test]
fn a_blocked_package_writes_nothing_and_fails() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");
    fs::write(package.0.join("pkg/bin/daemon"), b"daemon two").unwrap();

    let error = install(&data, &package).unwrap_err();

    assert!(
        error.starts_with("package blocked, nothing was changed: digest does not match"),
        "{error}"
    );
    assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0);
}

#[test]
fn a_package_whose_manifest_signature_does_not_match_writes_nothing_and_fails() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");
    let mut request = request(&package).unwrap();
    request.trust = crate::verify::tests::trust_with(&package.0, [8; 32]);

    let error = run_install(true, false, data_env(&data), Some(request), &[]).unwrap_err();

    assert_eq!(
        error,
        "package blocked, nothing was changed: manifest signature does not match the public key"
    );
    assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0);
}

#[test]
fn a_package_with_a_folder_link_is_blocked_and_writes_nothing() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");
    let outside = TestDir::new();
    fs::write(outside.0.join("daemon"), b"daemon one").unwrap();
    fs::remove_file(package.0.join("pkg/bin/daemon")).unwrap();
    fs::remove_dir(package.0.join("pkg/bin")).unwrap();
    crate::supervisor::tests::folder_link(&package.0.join("pkg/bin"), &outside.0);

    let error = install(&data, &package).unwrap_err();

    assert!(error.starts_with("package blocked"), "{error}");
    assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0);
}

#[test]
fn installing_the_same_package_again_changes_nothing() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");
    install(&data, &package).unwrap();
    let root = data_of(&data).join(config().install_dir_relative);
    let journal = journal_text(&root);

    let lines = install(&data, &package).unwrap();

    assert!(
        lines.iter().all(|line| line.ends_with("already_done")),
        "{lines:?}"
    );
    assert_eq!(journal_text(&root), journal);
}

#[test]
fn a_run_interrupted_after_the_switch_is_finished_without_copying_again() {
    let data = TestDir::new();
    let package = package_of(V1, b"daemon one");
    run_command(true, data_env(&data)).unwrap();
    product(&data)
        .install_version(V1, |dir| {
            fs::create_dir(dir.join("bin"))?;
            fs::write(dir.join("bin/daemon"), b"daemon one")
        })
        .unwrap();

    let lines = install(&data, &package).unwrap();

    assert_eq!(lines.last().unwrap(), "install_package: already_done");
    let root = data_of(&data).join(config().install_dir_relative);
    assert!(journal_text(&root).contains(&format!("\"step\":\"{PACKAGE_STEP}\"")));
}

#[test]
fn a_later_run_without_a_package_accepts_the_package_step_in_the_journal() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();

    let lines = run_command(true, data_env(&data)).unwrap();

    assert!(
        lines.iter().all(|line| line.ends_with("already_done")),
        "{lines:?}"
    );
}

#[test]
fn a_newer_package_becomes_current_and_keeps_the_older_folder() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();

    let lines = install(&data, &package_of(V2, b"daemon two")).unwrap();

    assert_eq!(lines.last().unwrap(), "install_package: done");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V2)
    );
    assert_eq!(installed_file(&data, V1), b"daemon one");
    assert_eq!(installed_file(&data, V2), b"daemon two");
}

#[test]
fn a_package_changed_after_its_check_keeps_the_previous_version() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    let package = package_of(V2, b"daemon two");
    let manifest = crate::verify::checked_manifest(
        &package.0.join("pkg"),
        None,
        PACKAGE_LIMITS,
        &crate::verify::tests::test_trust(&package.0),
    )
    .unwrap();
    fs::write(package.0.join("pkg/bin/daemon"), b"daemon 2!!").unwrap();
    let mut runner = PackageRunner(
        CheckedPackage {
            product: product(&data),
            manifest,
            source: package.0.join("pkg"),
            limits: PACKAGE_LIMITS,
            journal: FileJournal {
                folder: root_of(&data),
                file: config().apply_journal_file,
            },
        },
        FolderRunner::default(),
    );
    let step = Step {
        id: PACKAGE_STEP.into(),
        kind: StepKind::InstallPackage(V2.into()),
    };

    let error = runner.run(&step).unwrap_err();

    assert!(error.contains("copied package does not match"), "{error}");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    // The refused copy stays for the user to inspect; the next attempt says so and changes nothing.
    let again = runner.run(&step).unwrap_err();
    assert!(
        again.contains("left from an interrupted install"),
        "{again}"
    );
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
}

#[test]
fn profile_folders_are_created_private_and_journaled() {
    let dir = TestDir::new();

    let lines = run_command(true, local_app_data(&dir)).unwrap();

    assert!(
        lines.contains(&"profile:claude-main: done".to_owned()),
        "{lines:?}"
    );
    let profiles = dir.0.join("ai-develop-setup/profiles");
    for slot in ["claude-main", "codex-main"] {
        assert!(first_run::is_private_folder(&profiles.join(slot)));
        assert_eq!(fs::read_dir(profiles.join(slot)).unwrap().count(), 0);
    }
    assert!(journal_text(&dir.0.join("ai-develop-setup")).contains("profile:codex-main"));
}

#[test]
fn an_existing_profile_folder_is_never_opened_or_changed() {
    let dir = TestDir::new();
    let slot = dir.0.join("ai-develop-setup/profiles/claude-main");
    run_command(true, local_app_data(&dir)).unwrap();
    fs::write(slot.join("sentinel"), b"keep").unwrap();

    let lines = run_command(true, local_app_data(&dir)).unwrap();

    assert!(
        lines.contains(&"profile:claude-main: already_done".to_owned()),
        "{lines:?}"
    );
    assert_eq!(fs::read(slot.join("sentinel")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&slot).unwrap().count(), 1);
}

#[test]
fn a_profile_slot_that_is_a_file_fails_the_step() {
    let dir = TestDir::new();
    let root = dir.0.join("ai-develop-setup");
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    let profiles = root.join("profiles");
    ads_private_dir::ControlDir::open_user_owned(&profiles, true).unwrap();
    fs::write(profiles.join("claude-main"), b"x").unwrap();

    let error = run_command(true, local_app_data(&dir)).unwrap_err();

    assert!(error.contains("profile:claude-main"), "{error}");
    assert!(!profiles.join("codex-main").exists());
}

#[test]
fn the_profile_root_is_added_when_it_is_not_an_apply_folder() {
    let mut config = config();
    config.apply_folders = vec!["private".into()];
    config.profile_root = "accounts".into();
    config.profile_accounts = vec!["codex-work".into()];

    let ids: Vec<_> = plan(&config, Path::new("/app"))
        .into_iter()
        .map(|s| s.id)
        .collect();

    assert_eq!(
        ids,
        [
            "install_folder",
            "folder:private",
            "folder:accounts",
            "profile:codex-work",
            "powershell_check",
            "tool_status:claude",
            "tool_status:codex"
        ]
    );
}

struct Reports(&'static str, Option<bool>);

impl StatusSource for Reports {
    fn harness(&self) -> &str {
        self.0
    }

    fn read(&self) -> Option<ads_contracts::EventAccountStatusObservedV1Data> {
        self.1.map(|logged_in| {
            serde_json::from_value(serde_json::json!({
                "harness": self.0,
                "account_alias": "primary",
                "logged_in": logged_in,
            }))
            .unwrap()
        })
    }
}

fn journal_lines(dir: &TestDir) -> Vec<serde_json::Value> {
    let root = dir.0.join(config().install_dir_relative);
    journal_text(&root)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn each_tool_status_is_journaled_and_never_fails_the_command() {
    let dir = TestDir::new();
    let root = dir.0.join("app");
    ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
    let steps = plan(&config(), &root);
    let mut runner = FolderRunner {
        sources: vec![Box::new(Reports("claude", Some(false)))],
        powershell: Some(ready_probe()),
        ..Default::default()
    };
    let mut journal = Memory::default();

    let results = apply(&steps, &[], &mut runner, &mut journal).unwrap();

    let tools: Vec<_> = results
        .iter()
        .filter(|result| result.id.starts_with(TOOL_STEP_PREFIX))
        .map(|result| (result.id.as_str(), result.outcome, result.detail.as_deref()))
        .collect();
    assert_eq!(
        tools,
        [
            ("tool_status:claude", Outcome::Done, Some("not_logged_in")),
            ("tool_status:codex", Outcome::Done, Some("no_status")),
        ]
    );
    assert_eq!(results, journal.0);
}

#[test]
fn a_logged_in_tool_is_reported_as_such() {
    let mut runner = FolderRunner {
        sources: vec![Box::new(Reports("codex", Some(true)))],
        ..Default::default()
    };
    let step = Step {
        id: "tool_status:codex".into(),
        kind: StepKind::ToolStatus("codex".into()),
    };

    assert_eq!(runner.run(&step), Ok(Outcome::Done));
    assert_eq!(runner.detail(&step).as_deref(), Some("logged_in"));
}

#[test]
fn the_status_query_comes_after_the_folders_and_runs_without_a_package_check() {
    let ids: Vec<_> = plan(&config(), Path::new("/x"))
        .into_iter()
        .map(|step| step.id)
        .collect();
    assert_eq!(
        ids,
        [
            "install_folder",
            "folder:private",
            "folder:profiles",
            "profile:claude-main",
            "profile:codex-main",
            "powershell_check",
            "tool_status:claude",
            "tool_status:codex"
        ]
    );
}

#[test]
fn the_command_journals_a_status_line_for_each_first_run_tool() {
    let dir = TestDir::new();

    run_command(true, local_app_data(&dir)).unwrap();

    let lines = journal_lines(&dir);
    let tools: Vec<_> = lines
        .iter()
        .filter(|line| line["step"].as_str().unwrap().starts_with(TOOL_STEP_PREFIX))
        .collect();
    assert_eq!(tools.len(), 2);
    assert!(tools.iter().all(|line| line["outcome"] == "done"));
    assert!(tools.iter().all(|line| line["detail"] == "no_status"));
}

#[test]
fn a_dry_run_reports_every_step_and_writes_nothing() {
    let dir = TestDir::new();

    let lines = run_install(false, true, local_app_data(&dir), None, &[]).unwrap();

    assert_eq!(
        &lines[..8],
        [
            "install_folder: would_run",
            "folder:private: would_run",
            "folder:profiles: would_run",
            "profile:claude-main: would_run",
            "profile:codex-main: would_run",
            "powershell_check: would_run",
            "tool_status:claude: would_run",
            "tool_status:codex: would_run"
        ]
    );
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn a_dry_run_after_an_apply_reports_everything_as_already_done_and_adds_no_line() {
    let dir = TestDir::new();
    run_command(true, local_app_data(&dir)).unwrap();
    let before = journal_lines(&dir).len();

    let lines = run_install(true, true, local_app_data(&dir), None, &[]).unwrap();

    assert!(
        lines
            .iter()
            .take(8)
            .all(|line| line.ends_with("already_done"))
    );
    assert_eq!(journal_lines(&dir).len(), before);
}

#[test]
fn a_dry_run_does_not_query_any_tool() {
    let dir = TestDir::new();
    let steps = plan(&config(), &dir.0.join("app"));
    let mut runner = Recording::default();

    let lines = dry_run_lines(&steps, &[], &ShortcutPlan::default(), &mut runner);

    assert!(runner.ran.is_empty());
    assert_eq!(lines.len(), steps.len());
}

const STORE_ALIAS_DIR: &str = "/u/AppData/Local/Microsoft/WindowsApps";

/// A PowerShell check over an injected `PATH` and set of existing files; `Program Files` is `/pf`.
fn powershell_probe(path: &[&str], files: &[PathBuf]) -> PowershellProbe {
    let path_var = std::env::join_paths(path).unwrap();
    let files = files.to_vec();
    Box::new(move || {
        powershell_check::check(&powershell_check::Probe {
            path_var: Some(path_var.clone()),
            program_files: vec![PathBuf::from("/pf")],
            is_file: &|candidate| files.iter().any(|file| file == candidate),
        })
    })
}

pub(crate) fn ready_probe() -> PowershellProbe {
    let real = Path::new("/tools").join("pwsh.exe");
    powershell_probe(&["/tools"], &[real])
}

fn apply_with(dir: &TestDir, probe: PowershellProbe) -> Result<Vec<String>, String> {
    run_install_with(
        true,
        false,
        local_app_data(dir),
        None,
        &[],
        |_| Ok(Vec::new()),
        Some(probe),
    )
}

fn powershell_journal_line(dir: &TestDir) -> serde_json::Value {
    let lines = journal_lines(dir);
    let mut checks = lines.iter().filter(|line| line["step"] == POWERSHELL_STEP);
    let line = checks.next().expect("the check is journaled").clone();
    assert!(checks.next().is_none(), "{lines:?}");
    line
}

#[test]
fn a_store_alias_only_powershell_warns_and_the_install_still_succeeds() {
    let dir = TestDir::new();
    let alias = Path::new(STORE_ALIAS_DIR).join("pwsh.exe");

    let lines = apply_with(&dir, powershell_probe(&[STORE_ALIAS_DIR, "/bin"], &[alias])).unwrap();

    let at = lines
        .iter()
        .position(|line| line == "powershell_check: done")
        .unwrap();
    let warning = &lines[at + 1];
    assert!(
        warning.starts_with("warning: powershell_check: "),
        "{warning}"
    );
    assert!(
        warning.contains(powershell_check::STORE_ALIAS_MESSAGE),
        "{warning}"
    );
    assert!(warning.contains(POWERSHELL_FIX), "{warning}");
    assert!(
        lines[at + 2..]
            .iter()
            .all(|line| !line.starts_with("warning:"))
    );
    let line = powershell_journal_line(&dir);
    assert_eq!(line["outcome"], "done");
    assert_eq!(line["detail"], "store_alias_only");
}

#[test]
fn a_real_powershell_is_journaled_as_ready_without_a_warning() {
    let dir = TestDir::new();
    let alias = Path::new(STORE_ALIAS_DIR).join("pwsh.exe");
    let real = Path::new("/tools").join("pwsh.exe");

    let lines = apply_with(
        &dir,
        powershell_probe(&[STORE_ALIAS_DIR, "/tools"], &[alias, real]),
    )
    .unwrap();

    assert!(lines.contains(&"powershell_check: done".to_owned()));
    assert!(
        lines.iter().all(|line| !line.starts_with("warning:")),
        "{lines:?}"
    );
    let line = powershell_journal_line(&dir);
    assert_eq!(line["outcome"], "done");
    assert_eq!(line["detail"], "ready");
}

#[test]
fn a_missing_powershell_is_journaled_as_not_found_without_failing_or_warning() {
    let dir = TestDir::new();

    let lines = apply_with(&dir, powershell_probe(&["/bin"], &[])).unwrap();

    assert!(lines.contains(&"powershell_check: done".to_owned()));
    assert!(
        lines.iter().all(|line| !line.starts_with("warning:")),
        "{lines:?}"
    );
    let line = powershell_journal_line(&dir);
    assert_eq!(line["outcome"], "done");
    assert_eq!(line["detail"], "not_found");
}

#[test]
fn the_powershell_check_is_not_repeated_on_resume() {
    let dir = TestDir::new();
    let alias = Path::new(STORE_ALIAS_DIR).join("pwsh.exe");
    apply_with(&dir, powershell_probe(&[STORE_ALIAS_DIR], &[alias])).unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = calls.clone();

    let lines = apply_with(
        &dir,
        Box::new(move || {
            counted.set(counted.get() + 1);
            ready_probe()()
        }),
    )
    .unwrap();

    assert_eq!(calls.get(), 0);
    assert!(lines.contains(&"powershell_check: already_done".to_owned()));
    assert!(
        lines.iter().all(|line| !line.starts_with("warning:")),
        "{lines:?}"
    );
    assert_eq!(powershell_journal_line(&dir)["detail"], "store_alias_only");
}

#[test]
fn a_dry_run_lists_the_powershell_check_without_running_it() {
    let dir = TestDir::new();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = calls.clone();

    let lines = run_install_with(
        false,
        true,
        local_app_data(&dir),
        None,
        &[],
        |_| Ok(Vec::new()),
        Some(Box::new(move || {
            counted.set(counted.get() + 1);
            ready_probe()()
        })),
    )
    .unwrap();

    assert_eq!(calls.get(), 0);
    assert_eq!(lines[5], "powershell_check: would_run");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn the_journal_detail_matches_the_status_of_the_command_report() {
    for status in [
        powershell_check::Status::Ready,
        powershell_check::Status::StoreAliasOnly,
        powershell_check::Status::NotFound,
    ] {
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::Value::from(status.label())
        );
    }
}

fn launcher_package(build: &str, launcher: &[u8]) -> TestDir {
    package_with(
        build,
        &[
            ("bin/daemon", b"daemon"),
            (install::LAUNCHER_FILE, launcher),
        ],
    )
}

fn root_of(data: &TestDir) -> PathBuf {
    data_of(data).join(config().install_dir_relative)
}

fn root_launcher(data: &TestDir) -> PathBuf {
    root_of(data).join(install::LAUNCHER_FILE)
}

fn launcher_records(data: &TestDir) -> Vec<String> {
    let dir = journal::open(&root_of(data)).unwrap();
    journal::completion_details(&dir, &config().apply_journal_file, LAUNCHER_STEP).unwrap()
}

#[test]
fn a_package_install_places_and_records_the_launcher_the_shortcut_points_to() {
    let data = TestDir::new();
    let package = launcher_package(V1, b"launcher one");

    let lines = install(&data, &package).unwrap();

    assert_eq!(lines.last().unwrap(), "root_launcher: done");
    let user = |name: &str| Some(data_of(&data).join(name).into_os_string());
    let plan = crate::plan::configured_shortcuts(root_of(&data), user("roaming"), user("home"));
    let target = plan.unwrap().unwrap().shortcuts.remove(0).target;
    assert_eq!(fs::read(target).unwrap(), b"launcher one");
    assert_eq!(launcher_records(&data).len(), 1);
    let journal = journal_text(&root_of(&data));

    let again = install(&data, &package).unwrap();

    assert_eq!(again.last().unwrap(), "root_launcher: already_done");
    assert_eq!(journal_text(&root_of(&data)), journal);
    run_command(true, data_env(&data)).unwrap();
}

#[test]
fn a_newer_install_replaces_the_launcher_and_a_missing_one_is_placed_again() {
    let data = TestDir::new();
    install(&data, &launcher_package(V1, b"launcher one")).unwrap();
    let newer = launcher_package(V2, b"launcher two");

    install(&data, &newer).unwrap();

    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher two");
    assert_eq!(launcher_records(&data).len(), 2);
    fs::remove_file(root_launcher(&data)).unwrap();
    install(&data, &newer).unwrap();
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher two");
}

#[test]
fn a_file_the_installer_did_not_place_is_never_replaced() {
    let data = TestDir::new();
    run_command(true, data_env(&data)).unwrap();
    ads_private_dir::ControlDir::open_user_owned(&root_of(&data), false)
        .unwrap()
        .publish(install::LAUNCHER_FILE, b"mine")
        .unwrap();

    let error = install(&data, &launcher_package(V1, b"launcher one")).unwrap_err();

    assert!(error.contains("step root_launcher failed"), "{error}");
    assert!(error.contains(install::LAUNCHER_FILE), "{error}");
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"mine");
    assert!(launcher_records(&data).is_empty());
}

#[cfg(windows)]
#[test]
fn a_launcher_in_use_is_kept_with_a_warning() {
    use std::os::windows::fs::OpenOptionsExt;
    let data = TestDir::new();
    install(&data, &launcher_package(V1, b"launcher one")).unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(root_launcher(&data))
        .unwrap();
    let newer = launcher_package(V2, b"launcher two");

    let lines = install(&data, &newer).unwrap();

    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("warning: root_launcher: ")),
        "{lines:?}"
    );
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher one");
    drop(held);
    let lines = install(&data, &newer).unwrap();
    assert_eq!(lines.last().unwrap(), "root_launcher: done");
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher two");
}

#[test]
fn an_update_adds_a_missing_launcher_and_keeps_one_already_there() {
    let data = TestDir::new();
    install(&data, &launcher_package(V1, b"launcher one")).unwrap();
    // What an installation made before the launcher had its place looks like.
    fs::remove_file(root_launcher(&data)).unwrap();
    let journal = root_of(&data).join(config().apply_journal_file);
    let old: String = journal_text(&root_of(&data))
        .lines()
        .filter(|line| !line.contains(LAUNCHER_STEP))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(&journal, old).unwrap();
    let kept = root_of(&data).join("private/notes.txt");
    fs::write(&kept, b"user data").unwrap();

    let lines = repair_start(data_env(&data), &[]).unwrap();

    assert_eq!(lines, ["root_launcher: done"]);
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher one");
    assert_eq!(launcher_records(&data).len(), 1);
    assert_eq!(fs::read(&kept).unwrap(), b"user data");
    product(&data)
        .install_version(V2, |dir| {
            fs::write(dir.join(install::LAUNCHER_FILE), b"launcher two")
        })
        .unwrap();
    assert!(repair_start(data_env(&data), &[]).unwrap().is_empty());
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher one");
}

#[test]
fn a_run_interrupted_before_the_launcher_was_recorded_is_recorded_by_the_next_one() {
    let data = TestDir::new();
    install(&data, &launcher_package(V1, b"launcher one")).unwrap();
    let newer = launcher_package(V2, b"launcher two");
    install(&data, &newer).unwrap();
    let journal = journal_text(&root_of(&data));
    let last = journal.lines().last().unwrap();
    assert!(last.contains(LAUNCHER_STEP), "{last}");
    let interrupted = journal.strip_suffix(&format!("{last}\n")).unwrap();
    fs::write(
        root_of(&data).join(config().apply_journal_file),
        interrupted,
    )
    .unwrap();
    assert_eq!(launcher_records(&data).len(), 1);

    install(&data, &newer).unwrap();

    assert_eq!(launcher_records(&data).len(), 2);
    assert_eq!(fs::read(root_launcher(&data)).unwrap(), b"launcher two");
}

#[cfg(windows)]
#[test]
fn a_repair_finishes_an_interrupted_replacement_but_respects_a_user_deletion() {
    let data = TestDir::new();
    let env = || UserEnv {
        local_app_data: Some(data_of(&data).into_os_string()),
        app_data: Some(data_of(&data).join("roaming").into_os_string()),
        user_profile: Some(data_of(&data).join("home").into_os_string()),
    };
    for folder in ["roaming", "home"] {
        fs::create_dir(data_of(&data).join(folder)).unwrap();
    }
    let package = launcher_package(V1, b"launcher one");
    let probe = Some(ready_probe());
    let none = |_: &InstallerConfig| Ok(Vec::new());
    run_install_with(true, false, env(), request(&package), &[], none, probe).unwrap();
    let UserEnv {
        app_data,
        user_profile,
        ..
    } = env();
    let plan = crate::plan::configured_shortcuts(root_of(&data), app_data, user_profile);
    let link = plan.unwrap().unwrap().shortcuts.remove(0);
    fs::remove_file(&link.path).unwrap();

    assert!(repair_start(env(), &[]).unwrap().is_empty());
    assert!(!link.path.exists());

    // What a replacement stopped between the removal and the creation leaves.
    let dir = journal::open(&root_of(&data)).unwrap();
    let file = config().apply_journal_file;
    let (step, outcome) = (link.step_id(), Outcome::Failed);
    journal::append(&dir, &file, &step, outcome, Some(REPLACING)).unwrap();
    assert_eq!(repair_start(env(), &[]).unwrap().len(), 1);
    assert!(link.path.is_file());
}

/// A failed removal leaves the shortcut in place: it is tried again, unless the user deletes it.
#[cfg(windows)]
#[test]
fn a_failed_removal_is_retried_but_a_later_user_deletion_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    for deleted in [true, false] {
        let data = TestDir::new();
        let user = |name: &str| Some(data_of(&data).join(name).into_os_string());
        let env = || UserEnv {
            local_app_data: Some(data_of(&data).into_os_string()),
            app_data: user("roaming"),
            user_profile: user("home"),
        };
        for folder in ["roaming", "home"] {
            fs::create_dir(data_of(&data).join(folder)).unwrap();
        }
        install(&data, &launcher_package(V1, b"launcher one")).unwrap();
        let plan = crate::plan::configured_shortcuts(root_of(&data), user("roaming"), user("home"));
        let mut link = plan.unwrap().unwrap().shortcuts.remove(0);
        link.target = root_of(&data).join("current").join(install::LAUNCHER_FILE);
        let file = config().apply_journal_file;
        let dir = journal::open(&root_of(&data)).unwrap();
        crate::shortcuts::win::apply(&link, &dir, &file).unwrap();
        // Others may read the shortcut, but not delete it.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&link.path)
            .unwrap();
        assert!(repair_start(env(), &[]).is_err());
        assert!(link.path.is_file());
        drop(held);
        if deleted {
            fs::remove_file(&link.path).unwrap();
        }

        let lines = repair_start(env(), &[]).unwrap();

        assert_eq!(lines.is_empty(), deleted, "{lines:?}");
        assert_eq!(link.path.is_file(), !deleted);
        if !deleted {
            let target = crate::doctor::shortcut_target(&link.path).unwrap();
            assert_eq!(crate::doctor::target_present(&target), Some(true));
        }
    }
}

/// An installation with one recorded shortcut, and what a repair of it needs.
#[cfg(windows)]
struct ShortcutInstall {
    data: TestDir,
    link: crate::shortcuts::Shortcut,
    file: String,
}

#[cfg(windows)]
impl ShortcutInstall {
    fn new() -> Self {
        let data = TestDir::new();
        for folder in ["roaming", "home"] {
            fs::create_dir(data_of(&data).join(folder)).unwrap();
        }
        install(&data, &launcher_package(V1, b"launcher one")).unwrap();
        let user = |name: &str| Some(data_of(&data).join(name).into_os_string());
        let plan = crate::plan::configured_shortcuts(root_of(&data), user("roaming"), user("home"));
        let link = plan.unwrap().unwrap().shortcuts.remove(0);
        let installed = Self {
            data,
            link,
            file: config().apply_journal_file,
        };
        installed.create().unwrap();
        installed
    }

    fn create(&self) -> Result<Outcome, crate::shortcuts::win::StepError> {
        let dir = journal::open(&root_of(&self.data)).unwrap();
        crate::shortcuts::win::apply(&self.link, &dir, &self.file)
    }

    fn repair(&self) -> Result<Vec<String>, String> {
        let user = |name: &str| Some(data_of(&self.data).join(name).into_os_string());
        repair_start(
            UserEnv {
                local_app_data: Some(data_of(&self.data).into_os_string()),
                app_data: user("roaming"),
                user_profile: user("home"),
            },
            &[],
        )
    }
}

#[cfg(windows)]
#[test]
fn a_repair_stopped_right_after_the_creation_failed_is_finished_by_the_next_one() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    // The replacement removed the shortcut, its creation failed, and the process stopped.
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some(REPLACING)).unwrap();
    fs::remove_file(&installed.link.path).unwrap();
    crate::shortcuts::win::WRITE_FAILURE.set(true);
    installed.create().unwrap_err();
    assert!(!installed.link.path.exists());

    assert_eq!(installed.repair().unwrap(), [format!("{step}: done")]);

    assert!(installed.link.path.is_file());
    fs::remove_file(&installed.link.path).unwrap();
    assert!(installed.repair().unwrap().is_empty());
    assert!(!installed.link.path.exists());
}

#[cfg(windows)]
#[test]
fn a_repair_records_a_shortcut_whose_record_was_cut_and_respects_a_later_deletion() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some(REPLACING)).unwrap();
    fs::remove_file(&installed.link.path).unwrap();
    installed.create().unwrap();
    let text = journal_text(&root_of(&installed.data));
    fs::write(
        root_of(&installed.data).join(&installed.file),
        &text[..text.len() - 10],
    )
    .unwrap();

    let lines = installed.repair().unwrap();

    assert_eq!(lines, [format!("{step}: already_done")]);
    assert!(installed.repair().unwrap().is_empty());
    fs::remove_file(&installed.link.path).unwrap();
    assert!(installed.repair().unwrap().is_empty());
    assert!(!installed.link.path.exists());
}

#[test]
fn an_interrupted_activation_stays_in_the_history_when_a_newer_package_resumes() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    install(&data, &package_of(V2, b"daemon two")).unwrap();
    // The pointer moved to the second version, but its journal line was never written.
    let text = journal_text(&root_of(&data));
    let kept: String = text
        .lines()
        .filter(|line| !(line.contains(PACKAGE_STEP) && line.contains(V2)))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(root_of(&data).join(config().apply_journal_file), kept).unwrap();

    let third = "dev-20300104-0123458";
    install(&data, &package_of(third, b"daemon three")).unwrap();

    let dir = journal::open(&root_of(&data)).unwrap();
    let history =
        journal::completion_details(&dir, &config().apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history, [V1, V2, third]);
}

/// Drops the last record of the journal, as a stop before that line was started leaves it.
#[cfg(windows)]
fn drop_last_record(installed: &ShortcutInstall) {
    let text = journal_text(&root_of(&installed.data));
    let end = text.trim_end().rfind('\n').unwrap() + 1;
    assert!(text[end..].contains(&installed.link.step_id()), "{text}");
    fs::write(root_of(&installed.data).join(&installed.file), &text[..end]).unwrap();
}

#[cfg(windows)]
impl ShortcutInstall {
    fn env_with(&self, app_data: &str) -> UserEnv {
        let user = |name: &str| Some(data_of(&self.data).join(name).into_os_string());
        UserEnv {
            local_app_data: Some(data_of(&self.data).into_os_string()),
            app_data: user(app_data),
            user_profile: user("home"),
        }
    }

    fn assert_uninstall_removes_the_shortcut(&self) {
        let env = self.env_with("roaming");
        let report = crate::uninstall_apply::run_command(true, env, &[]).unwrap();
        let step = self.link.step_id();
        let item = report.items.iter().find(|item| item.id == step);
        let item = item.unwrap_or_else(|| panic!("not reported: {report:?}"));
        assert_eq!(item.status, crate::uninstall_apply::Status::Removed);
        assert!(!self.link.path.exists());
    }
}

#[cfg(windows)]
#[test]
fn an_uninstall_removes_a_shortcut_that_was_announced_but_not_confirmed() {
    let installed = ShortcutInstall::new();
    drop_last_record(&installed);

    installed.assert_uninstall_removes_the_shortcut();
}

#[cfg(windows)]
#[test]
fn an_uninstall_removes_an_unconfirmed_replacement_of_a_shortcut() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some(REPLACING)).unwrap();
    fs::remove_file(&installed.link.path).unwrap();
    installed.create().unwrap();
    drop_last_record(&installed);

    installed.assert_uninstall_removes_the_shortcut();
}

#[cfg(windows)]
#[test]
fn an_uninstall_removes_a_shortcut_whose_replacement_could_not_remove_it() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some("access denied")).unwrap();

    installed.assert_uninstall_removes_the_shortcut();
}

#[cfg(windows)]
#[test]
fn a_repair_does_not_move_an_interrupted_replacement_to_another_folder() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    fs::create_dir(data_of(&installed.data).join("other")).unwrap();
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some(REPLACING)).unwrap();
    fs::remove_file(&installed.link.path).unwrap();

    let lines = repair_start(installed.env_with("other"), &[]).unwrap();

    assert!(lines.is_empty(), "{lines:?}");
    assert!(!data_of(&installed.data).join("other/Microsoft").exists());
    assert_eq!(installed.repair().unwrap(), [format!("{step}: done")]);
}

/// With a shortcut in two profile folders, only the one being replaced is created again.
#[cfg(windows)]
#[test]
fn a_replacement_belongs_to_the_folder_it_started_in() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    fs::create_dir(data_of(&installed.data).join("other")).unwrap();
    let env = installed.env_with("other");
    let plan =
        crate::plan::configured_shortcuts(root_of(&installed.data), env.app_data, env.user_profile);
    let other = plan.unwrap().unwrap().shortcuts.remove(0);
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    crate::shortcuts::win::apply(&other, &dir, &installed.file).unwrap();
    // The first one points nowhere, and its replacement stops after the removal.
    fs::remove_file(&installed.link.path).unwrap();
    let mut broken = installed.link.clone();
    broken.target = root_of(&installed.data).join("gone.exe");
    crate::shortcuts::win::apply(&broken, &dir, &installed.file).unwrap();
    crate::shortcuts::win::WRITE_FAILURE.set(true);
    installed.repair().unwrap_err();
    assert!(!installed.link.path.exists());
    fs::remove_file(&other.path).unwrap();

    let lines = repair_start(installed.env_with("other"), &[]).unwrap();

    assert!(lines.is_empty(), "{lines:?}");
    assert!(!other.path.exists());
    assert_eq!(installed.repair().unwrap(), [format!("{step}: done")]);
}

#[cfg(windows)]
#[test]
fn a_repair_reports_an_unconfirmed_shortcut_that_cannot_be_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let installed = ShortcutInstall::new();
    drop_last_record(&installed);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&installed.link.path)
        .unwrap();

    let error = installed.repair().unwrap_err();

    assert!(error.contains(&installed.link.step_id()), "{error}");
    drop(held);
    let step = installed.link.step_id();
    assert_eq!(
        installed.repair().unwrap(),
        [format!("{step}: already_done")]
    );
}

fn history(data: &TestDir) -> Vec<String> {
    let dir = journal::open(&root_of(data)).unwrap();
    journal::completion_details(&dir, &config().apply_journal_file, PACKAGE_STEP).unwrap()
}

const V3: &str = "dev-20300104-0123458";

#[test]
fn a_concurrent_install_cannot_enter_between_the_history_and_the_switch() {
    let data = std::rc::Rc::new(TestDir::new());
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    let (shared, second) = (data.clone(), package_of(V2, b"daemon two"));
    let concurrent = std::rc::Rc::new(std::cell::Cell::new(false));
    let succeeded = concurrent.clone();
    AFTER_CURRENT_READ.set(Some(Box::new(move || {
        succeeded.set(install(&shared, &second).is_ok());
    })));

    install(&data, &package_of(V3, b"daemon three")).unwrap();

    assert!(!concurrent.get(), "the second install must be refused");
    assert_eq!(history(&data), [V1, V3]);
}

#[test]
fn a_current_version_with_a_pending_receipt_stays_in_the_history() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    install(&data, &package_of(V2, b"daemon two")).unwrap();
    // The pointer moved, but neither the receipt was finalized nor the journal line written.
    let versions = root_of(&data).join(config().versions_dir_name);
    fs::rename(
        versions.join(format!(".{V2}.receipt")),
        versions.join(format!(".{V2}.pending")),
    )
    .unwrap();
    let text = journal_text(&root_of(&data));
    let kept: String = text
        .lines()
        .filter(|line| !(line.contains(PACKAGE_STEP) && line.contains(V2)))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::write(root_of(&data).join(config().apply_journal_file), kept).unwrap();

    install(&data, &package_of(V3, b"daemon three")).unwrap();

    assert_eq!(history(&data), [V1, V2, V3]);
    product(&data).check_installed(V2).unwrap();
}

#[cfg(windows)]
#[test]
fn an_install_stops_when_the_current_version_may_not_be_read() {
    let data = TestDir::new();
    install(&data, &package_of(V1, b"daemon one")).unwrap();
    let file = root_of(&data)
        .join(config().versions_dir_name)
        .join(V1)
        .join("bin")
        .join("daemon");
    let account = std::env::var("USERNAME").unwrap();
    let icacls = |args: &[&str]| {
        let mut command = std::process::Command::new("icacls");
        assert!(
            command
                .arg(&file)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    icacls(&["/deny", &format!("{account}:(RD)")]);

    let result = install(&data, &package_of(V2, b"daemon two"));

    icacls(&["/remove:d", &account]);
    let error = result.unwrap_err();
    assert!(error.contains("cannot be checked"), "{error}");
    assert_eq!(product(&data).current_version().unwrap().unwrap(), V1);
}

#[cfg(windows)]
impl ShortcutInstall {
    fn link_in(&self, app_data: &str) -> crate::shortcuts::Shortcut {
        let folder = data_of(&self.data).join(app_data);
        if !folder.exists() {
            fs::create_dir(folder).unwrap();
        }
        let env = self.env_with(app_data);
        let root = root_of(&self.data);
        let plan = crate::plan::configured_shortcuts(root, env.app_data, env.user_profile);
        plan.unwrap().unwrap().shortcuts.remove(0)
    }

    fn apply_link(&self, link: &crate::shortcuts::Shortcut) {
        let dir = journal::open(&root_of(&self.data)).unwrap();
        crate::shortcuts::win::apply(link, &dir, &self.file).unwrap();
    }

    /// What a replacement stopped between the removal and the creation leaves.
    fn interrupt_replacement(&self, link: &crate::shortcuts::Shortcut) {
        let dir = journal::open(&root_of(&self.data)).unwrap();
        let marker = crate::shortcuts::win::replacement_marker(link).unwrap();
        let (step, outcome) = (link.step_id(), Outcome::Failed);
        journal::append(&dir, &self.file, &step, outcome, Some(&marker)).unwrap();
        fs::remove_file(&link.path).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn a_shortcut_created_elsewhere_keeps_the_interrupted_replacement() {
    let installed = ShortcutInstall::new();
    installed.interrupt_replacement(&installed.link);
    installed.apply_link(&installed.link_in("other"));

    let step = installed.link.step_id();
    assert_eq!(installed.repair().unwrap(), [format!("{step}: done")]);
}

#[cfg(windows)]
#[test]
fn a_replacement_of_unknown_destination_is_not_recreated() {
    let installed = ShortcutInstall::new();
    let step = installed.link.step_id();
    // Receipts and markers of earlier versions name no destination.
    let path = root_of(&installed.data).join(&installed.file);
    let text: String = journal_text(&root_of(&installed.data))
        .lines()
        .map(|line| {
            let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
            if entry["step"] == step.as_str()
                && let Some(detail) = entry["detail"].as_str()
            {
                let short: Vec<&str> = detail.splitn(6, ':').take(5).collect();
                entry["detail"] = short.join(":").into();
            }
            format!("{entry}\n")
        })
        .collect();
    fs::write(path, text).unwrap();
    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let failed = Outcome::Failed;
    journal::append(&dir, &installed.file, &step, failed, Some(REPLACING)).unwrap();
    fs::remove_file(&installed.link.path).unwrap();
    let other = installed.link_in("other");

    let lines = repair_start(installed.env_with("other"), &[]).unwrap();

    assert!(lines.is_empty(), "{lines:?}");
    assert!(!other.path.exists());
}

#[cfg(windows)]
#[test]
fn a_folder_named_like_the_announcement_keeps_the_receipt() {
    let installed = ShortcutInstall::new();
    let link = installed.link_in("creating shortcut files");
    installed.apply_link(&link);
    installed.interrupt_replacement(&link);
    installed.apply_link(&link);
    drop_last_record(&installed);

    let dir = journal::open(&root_of(&installed.data)).unwrap();
    let outcome = crate::shortcuts::win::apply(&link, &dir, &installed.file).unwrap();

    assert_eq!(outcome, Outcome::AlreadyDone);
}

#[cfg(windows)]
#[test]
fn an_announcement_elsewhere_does_not_read_the_file_of_this_profile() {
    use std::os::windows::fs::OpenOptionsExt;
    let installed = ShortcutInstall::new();
    drop_last_record(&installed);
    let other = installed.link_in("other");
    fs::create_dir_all(other.path.parent().unwrap()).unwrap();
    fs::write(&other.path, b"a file of the user").unwrap();
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&other.path)
        .unwrap();

    let lines = repair_start(installed.env_with("other"), &[]).unwrap();

    assert!(lines.is_empty(), "{lines:?}");
}

#[cfg(windows)]
#[test]
fn an_uninstall_of_another_profile_reports_the_shortcut_left_behind() {
    let installed = ShortcutInstall::new();
    drop_last_record(&installed);
    installed.link_in("other");
    let env = installed.env_with("other");

    let report = crate::uninstall_apply::run_command(true, env, &[]).unwrap();

    let step = installed.link.step_id();
    let item = report.items.iter().find(|item| item.id == step).unwrap();
    assert_eq!(item.status, crate::uninstall_apply::Status::Blocked);
    assert!(installed.link.path.exists());
    installed.assert_uninstall_removes_the_shortcut();
}
