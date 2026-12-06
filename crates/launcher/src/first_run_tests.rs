use super::*;
use crate::supervisor::tests::TestDir;
use ads_private_dir::{self as private, Identity};
use serde_json::json;

struct Reported(&'static str, Option<bool>);

impl StatusSource for Reported {
    fn harness(&self) -> &str {
        self.0
    }

    fn read(&self) -> Option<EventAccountStatusObservedV1Data> {
        self.1.map(|logged_in| {
            serde_json::from_value(json!({
                "harness": self.0,
                "account_alias": "primary",
                "logged_in": logged_in,
            }))
            .unwrap()
        })
    }
}

fn sources(list: &[Reported]) -> Vec<&dyn StatusSource> {
    list.iter().map(|tool| tool as &dyn StatusSource).collect()
}

#[test]
fn clean_profile_lists_everything_and_creates_nothing_on_a_dry_run() {
    let dir = TestDir::new();
    let folders = vec![dir.0.join("product"), dir.0.join("profiles/tool-a")];
    let tools = [Reported("tool-a", Some(false)), Reported("tool-b", None)];

    let plan = plan(&folders, &sources(&tools));

    assert!(!plan.is_complete());
    assert_eq!(plan.missing_folders().len(), 2);
    assert_eq!(plan.tools_to_attend(), ["tool-a", "tool-b"]);
    assert!(folders.iter().all(|path| !path.exists()));
}

#[test]
fn applying_to_a_clean_profile_creates_private_folders() {
    let dir = TestDir::new();
    let folders = vec![dir.0.join("product"), dir.0.join("profiles/tool-a")];
    let tools = [Reported("tool-a", Some(true))];

    let plan = apply(&folders, &sources(&tools));

    assert!(plan.is_complete());
    for path in &folders {
        ControlDir::open_user_owned(path, false).unwrap();
    }
}

#[test]
fn partial_profile_creates_only_what_is_missing_and_keeps_existing_contents() {
    let dir = TestDir::new();
    let existing = dir.0.join("tool-a");
    private::create_dir(&existing, &Identity::current().unwrap()).unwrap();
    let marker = existing.join("marker.bin");
    fs::write(&marker, b"unchanged").unwrap();
    let missing = dir.0.join("tool-b");
    let folders = vec![existing.clone(), missing.clone()];
    let tools = [
        Reported("tool-a", Some(true)),
        Reported("tool-b", Some(false)),
    ];

    let before = plan(&folders, &sources(&tools));
    assert_eq!(before.missing_folders(), [missing.as_path()]);
    assert_eq!(before.tools_to_attend(), ["tool-b"]);

    let after = apply(&folders, &sources(&tools));
    assert!(after.missing_folders().is_empty());
    assert_eq!(after.tools_to_attend(), ["tool-b"]);
    assert_eq!(fs::read(&marker).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(&existing).unwrap().count(), 1);
}

#[test]
fn tool_without_status_is_reported_and_does_not_stop_the_plan() {
    let dir = TestDir::new();
    let folders = vec![dir.0.join("product")];
    let tools = [Reported("tool-a", None), Reported("tool-b", Some(true))];

    let plan = apply(&folders, &sources(&tools));

    assert_eq!(plan.tools[0].state, ToolState::NoStatus);
    assert_eq!(plan.tools[1].state, ToolState::LoggedIn);
    assert!(plan.missing_folders().is_empty());
    assert!(!plan.is_complete());
}

#[test]
fn missing_ancestors_are_created_private_before_their_descendants() {
    let dir = TestDir::new();
    let target = dir.0.join("profiles/tool-a/data");
    let ancestor = dir.0.join("profiles");
    let middle = dir.0.join("profiles/tool-a");

    let applied = apply(std::slice::from_ref(&target), &[]);

    assert!(applied.is_complete(), "{applied:?}");
    for path in [&ancestor, &middle, &target] {
        ControlDir::open_user_owned(path, false).unwrap();
    }
    #[cfg(windows)]
    {
        let local = Identity::current().unwrap();
        let expected =
            private::canonical_access_list(&format!("D:P(A;OICI;FA;;;{})", local.user)).unwrap();
        assert_eq!(private::access_list_text(&ancestor).unwrap(), expected);
        assert_eq!(private::access_list_text(&middle).unwrap(), expected);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [&ancestor, &middle] {
            let mode = fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{path:?}");
        }
    }
}

#[test]
fn relative_and_non_folder_paths_are_left_alone() {
    let dir = TestDir::new();
    let file = dir.0.join("not-a-folder");
    fs::write(&file, b"data").unwrap();
    let folders = vec![PathBuf::from("relative/folder"), file.clone()];

    let plan = apply(&folders, &[]);

    assert!(
        plan.folders
            .iter()
            .all(|folder| matches!(folder.state, FolderState::Unusable(_)))
    );
    assert!(!Path::new("relative/folder").exists());
    assert_eq!(fs::read(&file).unwrap(), b"data");
}

#[test]
fn creation_failure_is_kept_for_its_path_and_other_folders_are_still_created() {
    let dir = TestDir::new();
    let blocker = dir.0.join("blocker");
    fs::write(&blocker, b"data").unwrap();
    let blocked = blocker.join("child");
    let healthy = dir.0.join("product");
    let folders = vec![blocked.clone(), healthy.clone()];

    plan(&folders, &[]);
    assert!(!healthy.exists());

    let applied = apply(&folders, &[]);

    assert_eq!(applied.folders[0].path, blocked);
    let FolderState::Unusable(reason) = &applied.folders[0].state else {
        panic!("creation failure was lost: {:?}", applied.folders[0].state);
    };
    assert!(!reason.is_empty());
    // Unix already rejects this path on inspection; Windows reports it missing until creation.
    #[cfg(windows)]
    assert!(
        reason.starts_with("could not create parent folder: "),
        "{reason}"
    );
    assert_eq!(applied.folders[1].state, FolderState::Present);
    ControlDir::open_user_owned(&healthy, false).unwrap();
    assert_eq!(fs::read(&blocker).unwrap(), b"data");
}
