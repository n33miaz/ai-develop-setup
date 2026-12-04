use std::path::PathBuf;

use super::*;
use crate::first_run::{FolderCheck, Plan};

const DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

fn settings(consent: bool) -> Settings {
    Settings {
        dry_run: true,
        consent_before_creating_folders: consent,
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
