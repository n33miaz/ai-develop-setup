use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use ads_private_dir::ControlDir;

use crate::first_run::{self, FolderState, Plan, StatusSource};
use crate::plan::{self, Action, Inputs, Report, Settings};
use crate::supervisor::tests::TestDir;

const DEFAULTS: &str = include_str!("../../../defaults/installer.toml");
const CONSENT_OVERLAY: &str = "dry_run = false\nconsent_before_creating_folders = true\n";

/// Every path under `root` with its content (`None` for folders).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(path: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                out.insert(path.clone(), None);
                walk(&path, out)?;
            } else {
                out.insert(path.clone(), Some(fs::read(&path)?));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, &mut out).unwrap();
    out
}

struct Layout {
    _root: TestDir,
    home: PathBuf,
    neighbour: PathBuf,
    folders: Vec<PathBuf>,
}

/// One user's profile folder next to another user's folder and a loose file; only `home` may change.
fn layout() -> Layout {
    let root = TestDir::new();
    let home = root.0.join("user-a");
    let neighbour = root.0.join("user-b");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(neighbour.join("data")).unwrap();
    fs::write(neighbour.join("data/notes.txt"), b"other user").unwrap();
    fs::write(root.0.join("loose.txt"), b"outside").unwrap();
    let folders = vec![home.join("product"), home.join("profiles/tool-a")];
    Layout {
        _root: root,
        home,
        neighbour,
        folders,
    }
}

fn report(plan: &Plan, settings: &Settings) -> Report {
    plan::compose(
        &Inputs {
            package_root: None,
            first_run: Some(plan),
            ..Default::default()
        },
        settings,
    )
}

fn outside(layout: &Layout) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let root = layout.home.parent().unwrap();
    snapshot(root)
        .into_iter()
        .filter(|(path, _)| !path.starts_with(&layout.home))
        .collect()
}

#[test]
fn dry_run_lists_the_steps_and_changes_nothing() {
    let layout = layout();
    let settings = Settings::parse_with_overlay(DEFAULTS, None).unwrap();
    assert!(settings.dry_run);
    let before = snapshot(layout.home.parent().unwrap());

    let plan = first_run::plan(&layout.folders, &[]);
    let report = report(&plan, &settings);

    let actions: Vec<_> = report.steps.iter().map(|step| step.action).collect();
    assert_eq!(
        actions,
        [
            Action::CreatePrivateFolder,
            Action::CreatePrivateFolder,
            Action::CheckToolStatus,
            Action::CheckToolStatus
        ]
    );
    assert_eq!(snapshot(layout.home.parent().unwrap()), before);
    assert!(layout.folders.iter().all(|path| !path.exists()));
}

#[test]
fn consent_setting_marks_every_folder_creation_step() {
    let layout = layout();
    let plan = first_run::plan(&layout.folders, &[]);
    let with = Settings::parse_with_overlay(DEFAULTS, Some(CONSENT_OVERLAY)).unwrap();
    let without = Settings::parse_with_overlay(DEFAULTS, None).unwrap();

    let creations = |settings: &Settings| -> Vec<bool> {
        report(&plan, settings)
            .steps
            .iter()
            .filter(|s| s.action == Action::CreatePrivateFolder)
            .map(|s| s.needs_consent)
            .collect()
    };
    assert_eq!(creations(&with), [true, true]);
    assert_eq!(creations(&without), [false, false]);
}

#[test]
fn apply_creates_private_folders_and_a_second_run_changes_nothing() {
    let layout = layout();
    let settings = Settings::parse_with_overlay(DEFAULTS, Some(CONSENT_OVERLAY)).unwrap();
    assert!(!settings.dry_run);
    let outside_before = outside(&layout);

    let first = first_run::apply(&layout.folders, &[]);
    assert!(first.missing_folders().is_empty());
    for path in &layout.folders {
        ControlDir::open_user_owned(path, false).unwrap();
    }
    assert!(
        report(&first, &settings)
            .steps
            .iter()
            .all(|s| s.action == Action::CheckToolStatus)
    );
    let after_first = snapshot(&layout.home);

    let second = first_run::apply(&layout.folders, &[]);
    assert_eq!(second, first);
    assert_eq!(snapshot(&layout.home), after_first);
    assert_eq!(outside(&layout), outside_before);
    assert!(layout.neighbour.join("data/notes.txt").is_file());
}

#[test]
fn apply_keeps_existing_contents_and_never_follows_a_file_in_the_way() {
    let layout = layout();
    let kept = layout.folders[0].clone();
    first_run::apply(std::slice::from_ref(&kept), &[]);
    fs::write(kept.join("keep.bin"), b"unchanged").unwrap();
    let blocker = layout.home.join("blocker");
    fs::write(&blocker, b"a file, not a folder").unwrap();
    let mut folders = layout.folders.clone();
    folders.push(blocker.clone());
    let settings = Settings::parse_with_overlay(DEFAULTS, Some(CONSENT_OVERLAY)).unwrap();

    let planned = first_run::plan(&folders, &[]);
    let steps = report(&planned, &settings).steps;
    let blocked: Vec<_> = steps
        .iter()
        .filter(|s| s.action == Action::BlockedFolder)
        .collect();
    assert_eq!(blocked.len(), 1);
    assert!(!blocked[0].needs_consent);
    let outside_before = outside(&layout);

    let applied = first_run::apply(&folders, &[]);

    assert!(matches!(applied.folders[2].state, FolderState::Unusable(_)));
    assert_eq!(fs::read(kept.join("keep.bin")).unwrap(), b"unchanged");
    assert_eq!(fs::read(&blocker).unwrap(), b"a file, not a folder");
    assert!(layout.folders[1].is_dir());
    assert_eq!(outside(&layout), outside_before);
}

/// Removes the probe folders (never recursively) even when an assertion fails.
struct ProbeCleanup(PathBuf);

impl Drop for ProbeCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir(self.0.join("folder"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn relative_paths_are_never_created_anywhere() {
    let layout = layout();
    let outside_before = outside(&layout);
    let probe = PathBuf::from(format!("installer-e2e-probe-{}", std::process::id()));
    assert!(!probe.exists());
    let _cleanup = ProbeCleanup(probe.clone());
    let relative = probe.join("folder");

    let applied = first_run::apply(std::slice::from_ref(&relative), &[]);

    assert!(matches!(applied.folders[0].state, FolderState::Unusable(_)));
    assert!(!relative.exists());
    assert!(!probe.exists());
    assert_eq!(outside(&layout), outside_before);
}

struct NoStatus;

impl StatusSource for NoStatus {
    fn harness(&self) -> &str {
        "tool-a"
    }

    fn read(&self) -> Option<ads_contracts::EventAccountStatusObservedV1Data> {
        None
    }
}

#[test]
fn a_tool_without_status_does_not_block_folder_creation() {
    let layout = layout();
    let tool = NoStatus;

    let applied = first_run::apply(&layout.folders, &[&tool]);

    assert!(applied.missing_folders().is_empty());
    assert_eq!(applied.tools_to_attend(), ["tool-a"]);
}

fn user_env(root: &Path) -> plan::UserEnv {
    plan::UserEnv {
        local_app_data: Some(root.join("local").into()),
        app_data: Some(root.join("roaming").into()),
        user_profile: Some(root.join("profile").into()),
    }
}

#[test]
fn the_full_dry_run_report_names_every_change_and_writes_nothing() {
    let layout = layout();
    let root = layout.home.clone();
    let before = snapshot(layout.home.parent().unwrap());
    let settings = Settings::parse_with_overlay(DEFAULTS, None).unwrap();

    let (install, shortcuts) = plan::layout_and_shortcuts(user_env(&root)).unwrap();
    let first_run = first_run::plan(&layout.folders, &[]);
    let report = plan::compose(
        &Inputs {
            layout: install.as_ref(),
            shortcuts: shortcuts.as_ref(),
            first_run: Some(&first_run),
            ..Default::default()
        },
        &settings,
    );

    let ids: Vec<_> = report.steps.iter().map(|step| step.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "layout.folder.0",
            "layout.folder.1",
            "layout.folder.2",
            "layout.folder.3",
            "layout.folder.4",
            "shortcut.0",
            "first_run.folder.0",
            "first_run.folder.1",
            "first_run.tool.0",
            "first_run.tool.1"
        ]
    );
    let shortcut = &report.steps[5];
    assert_eq!(shortcut.action, Action::CreateShortcut);
    assert!(
        shortcut.target.ends_with("ai-develop-setup.lnk"),
        "{shortcut:?}"
    );
    assert!(report.steps.iter().all(|step| !step.needs_backup));
    assert_eq!(snapshot(layout.home.parent().unwrap()), before);
    assert!(!root.join("local").exists() && !root.join("roaming").exists());
}

#[test]
fn without_the_user_locations_the_layout_and_shortcut_steps_are_left_out() {
    let (install, shortcuts) = plan::layout_and_shortcuts(plan::UserEnv::default()).unwrap();
    assert!(install.is_none() && shortcuts.is_none());
    let root = TestDir::new();
    let (install, shortcuts) = plan::layout_and_shortcuts(plan::UserEnv {
        local_app_data: Some(root.0.join("local").into()),
        ..Default::default()
    })
    .unwrap();
    assert!(install.is_some() && shortcuts.is_none());
}
