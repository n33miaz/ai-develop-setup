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
}

#[derive(Default)]
struct Memory(Vec<StepResult>);

impl Journal for Memory {
    fn record(&mut self, result: &StepResult) -> io::Result<()> {
        self.0.push(result.clone());
        Ok(())
    }
}

fn local_app_data(dir: &TestDir) -> Option<OsString> {
    Some(dir.0.clone().into_os_string())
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

    let results = apply(&steps, &mut runner, &mut journal).unwrap();

    assert_eq!(
        runner.ran,
        ["install_folder", "folder:private", "folder:profiles"]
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

    let failure = apply(&steps, &mut runner, &mut journal).unwrap_err();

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
            "folder:profiles: done"
        ]
    );
    assert_eq!(
        second,
        [
            "install_folder: already_done",
            "folder:private: already_done",
            "folder:profiles: already_done"
        ]
    );
    assert_eq!(fs::read(&marker).unwrap(), b"unchanged");
}

#[test]
fn each_step_result_is_appended_to_the_journal_file() {
    let dir = TestDir::new();
    run_command(true, local_app_data(&dir)).unwrap();
    run_command(true, local_app_data(&dir)).unwrap();

    let root = dir.0.join(config().install_dir_relative);
    let text = fs::read_to_string(root.join(config().apply_journal_file)).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0]["step"], "install_folder");
    assert_eq!(lines[0]["outcome"], "done");
    assert_eq!(lines[5]["step"], "folder:profiles");
    assert_eq!(lines[5]["outcome"], "already_done");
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

    let results = apply(&steps, &mut runner, &mut journal).unwrap();

    assert!(!runner.ran.contains(&"organize_files".to_string()));
    assert_eq!(results.last().unwrap().outcome, Outcome::SkippedNeedsBackup);
}

#[test]
fn needs_an_absolute_data_folder() {
    let config = config();
    assert!(install_root(&config, None).is_none());
    assert!(install_root(&config, Some(OsString::new())).is_none());
    assert!(install_root(&config, Some("relative".into())).is_none());
    let error = run_command(true, None).unwrap_err();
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

    assert!(error.contains("progress journal not written"), "{error}");
    assert!(error.contains("line 1 is corrupt"), "{error}");
    assert!(!root.join("private").exists());
    assert_eq!(fs::read(root.join(&file)).unwrap(), old);
}
