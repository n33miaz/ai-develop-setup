use std::path::PathBuf;

use super::*;
use crate::first_run::{FolderCheck, Plan};
use crate::shortcuts::ShortcutPlan;

const DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

fn settings(consent: bool) -> Settings {
    Settings {
        dry_run: true,
        consent_before_creating_folders: consent,
        first_run_tools: Vec::new(),
    }
}

fn folder(path: &str, state: FolderState) -> FolderCheck {
    FolderCheck {
        path: PathBuf::from(path),
        state,
    }
}

fn first_run(folders: Vec<FolderCheck>) -> Plan {
    Plan {
        folders,
        tools: Vec::new(),
        vault: None,
    }
}

#[test]
fn shipped_defaults_are_dry_run_without_consent() {
    let settings = Settings::parse(DEFAULTS).unwrap();
    assert!(settings.dry_run);
    assert!(!settings.consent_before_creating_folders);
}

#[test]
fn overlay_replaces_both_booleans_and_keeps_other_defaults() {
    let settings = Settings::parse_with_overlay(
        DEFAULTS,
        Some(
            "dry_run = false
consent_before_creating_folders = true
",
        ),
    )
    .unwrap();
    assert!(!settings.dry_run);
    assert!(settings.consent_before_creating_folders);
    let partial = Settings::parse_with_overlay(
        DEFAULTS,
        Some(
            "consent_before_creating_folders = true
",
        ),
    )
    .unwrap();
    assert!(partial.dry_run);
    assert!(partial.consent_before_creating_folders);
    let none = Settings::parse_with_overlay(DEFAULTS, None).unwrap();
    assert!(none.dry_run && !none.consent_before_creating_folders);
}

#[test]
fn malformed_overlay_is_an_error() {
    assert!(Settings::parse_with_overlay(DEFAULTS, Some("dry_run = \"no\"")).is_err());
}

#[test]
fn no_inputs_give_an_empty_plan() {
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: None,
            ..Default::default()
        },
        &settings(true),
    );
    assert!(report.steps.is_empty());
    assert_eq!(serde_json::to_string(&report).unwrap(), r#"{"steps":[]}"#);
}

#[test]
fn a_complete_first_run_adds_no_steps() {
    let plan = first_run(vec![folder("/a", FolderState::Present)]);
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: Some(&plan),
            ..Default::default()
        },
        &settings(true),
    );
    assert!(report.steps.is_empty());
}

#[test]
fn steps_keep_the_order_verify_then_folders() {
    let plan = first_run(vec![
        folder("/one", FolderState::Missing),
        folder("/two", FolderState::Present),
        folder("/three", FolderState::Missing),
    ]);
    let report = compose(
        &Inputs {
            package_root: Some(Path::new("/pkg")),
            first_run: Some(&plan),
            ..Default::default()
        },
        &settings(false),
    );
    let ids: Vec<_> = report.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        ["verify_package", "first_run.folder.0", "first_run.folder.2"]
    );
    let actions: Vec<_> = report.steps.iter().map(|s| s.action).collect();
    assert_eq!(
        actions,
        [
            Action::VerifyPackage,
            Action::CreatePrivateFolder,
            Action::CreatePrivateFolder
        ]
    );
    assert_eq!(
        report.steps[1].target,
        PathBuf::from("/one").display().to_string()
    );
}

#[test]
fn consent_follows_the_setting_and_only_for_folder_creation() {
    let plan = first_run(vec![
        folder("/new", FolderState::Missing),
        folder("/bad", FolderState::Unusable("not a folder".into())),
    ]);
    let inputs = Inputs {
        package_root: Some(Path::new("/pkg")),
        first_run: Some(&plan),
        ..Default::default()
    };
    let flags = |consent| {
        compose(&inputs, &settings(consent))
            .steps
            .iter()
            .map(|s| s.needs_consent)
            .collect::<Vec<_>>()
    };
    assert_eq!(flags(true), [false, true, false]);
    assert_eq!(flags(false), [false, false, false]);
}

#[test]
fn no_step_needs_a_backup_because_none_replaces_existing_data() {
    let plan = first_run(vec![
        folder("/new", FolderState::Missing),
        folder("/bad", FolderState::Unusable("x".into())),
    ]);
    let report = compose(
        &Inputs {
            package_root: Some(Path::new("/pkg")),
            first_run: Some(&plan),
            ..Default::default()
        },
        &settings(true),
    );
    assert_eq!(report.steps.len(), 3);
    assert!(report.steps.iter().all(|s| !s.needs_backup));
}

#[test]
fn json_names_every_field_in_snake_case() {
    let plan = first_run(vec![folder("/new", FolderState::Missing)]);
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: Some(&plan),
            ..Default::default()
        },
        &settings(true),
    );
    let json: serde_json::Value = serde_json::to_value(&report).unwrap();
    let step = &json["steps"][0];
    assert_eq!(step["id"], "first_run.folder.0");
    assert_eq!(step["action"], "create_private_folder");
    assert_eq!(step["needs_backup"], false);
    assert_eq!(step["needs_consent"], true);
    assert!(step["target"].is_string());
}

fn with_tools(names: &[&str]) -> Settings {
    Settings {
        first_run_tools: names.iter().map(|name| name.to_string()).collect(),
        ..settings(false)
    }
}

#[test]
fn shipped_defaults_check_two_tools() {
    let settings = Settings::parse(DEFAULTS).unwrap();
    assert_eq!(settings.first_run_tools, ["claude", "codex"]);
}

#[test]
fn each_configured_tool_adds_a_status_step_after_the_folders() {
    let plan = first_run(vec![folder("/new", FolderState::Missing)]);
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: Some(&plan),
            ..Default::default()
        },
        &with_tools(&["tool-a", "tool-b"]),
    );
    let ids: Vec<_> = report.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        ["first_run.folder.0", "first_run.tool.0", "first_run.tool.1"]
    );
    let tool = &report.steps[2];
    assert_eq!(tool.action, Action::CheckToolStatus);
    assert_eq!(tool.target, "tool-b");
    assert!(!tool.needs_backup && !tool.needs_consent);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["steps"][1]["action"], "check_tool_status");
}

#[test]
fn tool_steps_do_not_depend_on_consent_and_need_the_first_run_input() {
    let plan = first_run(Vec::new());
    let mut consenting = with_tools(&["tool-a"]);
    consenting.consent_before_creating_folders = true;
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: Some(&plan),
            ..Default::default()
        },
        &consenting,
    );
    assert_eq!(report.steps.len(), 1);
    assert!(!report.steps[0].needs_consent);
    let none = compose(
        &Inputs {
            package_root: None,
            first_run: None,
            ..Default::default()
        },
        &consenting,
    );
    assert!(none.steps.is_empty());
}

#[test]
fn no_configured_tools_add_no_steps() {
    let plan = first_run(Vec::new());
    let report = compose(
        &Inputs {
            package_root: None,
            first_run: Some(&plan),
            ..Default::default()
        },
        &with_tools(&[]),
    );
    assert!(report.steps.is_empty());
}

#[test]
fn overlay_can_replace_the_tool_list_and_rejects_bad_names() {
    let settings =
        Settings::parse_with_overlay(DEFAULTS, Some("first_run_tools = [\"tool-a\"]")).unwrap();
    assert_eq!(settings.first_run_tools, ["tool-a"]);
    for bad in [
        "[\"\"]",
        "[\"a\", \"a\"]",
        "[\"A\"]",
        "[\"../x\"]",
        "[\"a b\"]",
        "[\"1a\"]",
    ] {
        let overlay = format!("first_run_tools = {bad}");
        assert!(
            Settings::parse_with_overlay(DEFAULTS, Some(&overlay)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn layout_and_shortcuts_come_after_the_package_and_before_first_use() {
    let layout = first_run(vec![
        folder("/root", FolderState::Missing),
        folder("/root/done", FolderState::Present),
        folder("/root/blocked", FolderState::Unusable("a file".into())),
    ]);
    let shortcuts = ShortcutPlan {
        shortcuts: vec![crate::shortcuts::Shortcut {
            location: crate::shortcuts::ShortcutLocation::StartMenu,
            path: PathBuf::from("/menu/app.lnk"),
            target: PathBuf::from("/root/current/app.exe"),
        }],
    };
    let first = first_run(vec![folder("/control", FolderState::Missing)]);
    let report = compose(
        &Inputs {
            package_root: Some(Path::new("/pkg")),
            package_failure: None,
            layout: Some(&layout),
            shortcuts: Some(&shortcuts),
            first_run: Some(&first),
        },
        &settings(true),
    );
    let seen: Vec<_> = report
        .steps
        .iter()
        .map(|s| (s.id.as_str(), s.action, s.needs_consent))
        .collect();
    assert_eq!(
        seen,
        [
            ("verify_package", Action::VerifyPackage, false),
            ("layout.folder.0", Action::CreatePrivateFolder, true),
            ("layout.folder.2", Action::BlockedFolder, false),
            ("shortcut.0", Action::CreateShortcut, false),
            ("first_run.folder.0", Action::CreatePrivateFolder, true),
        ]
    );
    assert_eq!(
        report.steps[3].target,
        PathBuf::from("/menu/app.lnk").display().to_string()
    );
}

#[test]
fn an_empty_shortcut_plan_adds_no_step() {
    let report = compose(
        &Inputs {
            shortcuts: Some(&ShortcutPlan::default()),
            ..Default::default()
        },
        &settings(false),
    );
    assert!(report.steps.is_empty());
}

#[test]
fn a_failed_package_check_is_reported_with_its_reason() {
    let report = |failure| {
        let inputs = Inputs {
            package_root: Some(Path::new("/pkg")),
            package_failure: failure,
            ..Default::default()
        };
        compose(&inputs, &settings(true))
    };

    let blocked = report(Some("x"));
    assert_eq!(blocked.steps[0].action, Action::BlockedPackage);
    assert!(!blocked.steps[0].needs_backup && !blocked.steps[0].needs_consent);
    let json = serde_json::to_value(&blocked).unwrap();
    assert_eq!(json["steps"][0]["action"], "blocked_package");
    assert_eq!(json["steps"][0]["reason"], "x");

    let json = serde_json::to_value(report(None)).unwrap();
    assert!(json["steps"][0].get("reason").is_none());
}

#[test]
fn the_dry_run_lists_the_profile_slot_folders_without_creating_them() {
    let dir = crate::supervisor::tests::TestDir::new();
    let env = UserEnv {
        local_app_data: Some(dir.0.clone().into_os_string()),
        ..Default::default()
    };

    let (layout, _) = layout_and_shortcuts(env).unwrap();
    let layout = layout.unwrap();

    let targets: Vec<_> = layout
        .folders
        .iter()
        .map(|folder| folder.path.clone())
        .collect();
    let profiles = dir.0.join("ai-develop-setup").join("profiles");
    assert!(targets.contains(&profiles.join("claude-main")));
    assert!(targets.contains(&profiles.join("codex-main")));
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn the_shortcut_target_is_the_launcher_in_the_product_root() {
    let base = std::env::temp_dir();
    let root = base.join("ai-develop-setup");
    let user = |name: &str| Some(base.join(name).into_os_string());

    let plan = configured_shortcuts(root.clone(), user("roaming"), user("home"));

    let plan = plan.unwrap().unwrap();
    assert_eq!(plan.shortcuts[0].target, root.join("ads-launcher.exe"));
}
