use std::path::{Path, PathBuf};

use super::*;

const INSTALLER_DEFAULTS: &str = include_str!("../../../../defaults/installer.toml");

fn base() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Users\someone")
    } else {
        PathBuf::from("/home/someone")
    }
}

fn folders() -> UserFolders {
    UserFolders {
        start_menu_programs: base().join("start-menu").join("programs"),
        desktop: base().join("desktop"),
        install_root: base().join("local").join("ai-develop-setup"),
    }
}

fn settings(start_menu: bool, desktop: bool, name: &str) -> ShortcutSettings {
    let mut table: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    table.insert("create_start_menu_shortcut".into(), start_menu.into());
    table.insert("create_desktop_shortcut".into(), desktop.into());
    table.insert("shortcut_name".into(), name.into());
    ShortcutSettings::from_installer_toml(&table.to_string()).unwrap()
}

fn record(location: ShortcutLocation, file_name: &str) -> ShortcutRecord {
    ShortcutRecord {
        location,
        file_name: file_name.into(),
    }
}

#[test]
fn shipped_defaults_plan_only_the_start_menu_shortcut() {
    let settings = ShortcutSettings::from_installer_toml(INSTALLER_DEFAULTS).unwrap();
    let plan = plan_shortcuts(&settings, &folders(), "current/ads-launcher.exe").unwrap();
    assert_eq!(
        plan.shortcuts,
        vec![Shortcut {
            location: ShortcutLocation::StartMenu,
            path: folders().start_menu_programs.join("ai-develop-setup.lnk"),
            target: folders()
                .install_root
                .join("current")
                .join("ads-launcher.exe"),
        }]
    );
}

#[test]
fn both_switches_plan_both_locations() {
    let plan = plan_shortcuts(&settings(true, true, "tool"), &folders(), "launcher.exe").unwrap();
    let locations: Vec<_> = plan.shortcuts.iter().map(|s| s.location).collect();
    assert_eq!(
        locations,
        [ShortcutLocation::StartMenu, ShortcutLocation::Desktop]
    );
}

#[test]
fn disabled_shortcuts_yield_an_empty_plan() {
    let plan = plan_shortcuts(&settings(false, false, "tool"), &folders(), "launcher.exe").unwrap();
    assert_eq!(plan, ShortcutPlan::default());
    assert!(plan.records().is_empty());
}

#[test]
fn disabled_shortcuts_ignore_the_target() {
    let plan = plan_shortcuts(&settings(false, false, "tool"), &folders(), "../escape").unwrap();
    assert!(plan.shortcuts.is_empty());
}

#[test]
fn planned_paths_stay_inside_their_folders() {
    let folders = folders();
    let plan = plan_shortcuts(&settings(true, true, "tool"), &folders, "bin/app.exe").unwrap();
    for shortcut in &plan.shortcuts {
        let parent = shortcut.path.parent().unwrap();
        assert_eq!(parent, folders.folder(shortcut.location));
        assert!(shortcut.target.starts_with(&folders.install_root));
        assert!(
            shortcut
                .path
                .components()
                .all(|c| !matches!(c, std::path::Component::ParentDir))
        );
    }
}

#[test]
fn rejects_names_that_could_leave_the_folder() {
    let mut table: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for name in [
        "",
        "..",
        "../up",
        "a/b",
        r"a\b",
        "C:evil",
        "con",
        "prn",
        "aux",
        "nul",
        "com1",
        "com9",
        "com\u{b9}",
        "com\u{b2}",
        "lpt\u{b3}",
        "lpt1",
        "lpt9",
        "name.",
        "name ",
        "name...",
        "name\t",
        "bad?",
        "bad\u{1}",
    ] {
        table.insert("shortcut_name".into(), name.into());
        let error = ShortcutSettings::from_installer_toml(&table.to_string()).unwrap_err();
        assert_eq!(error, ShortcutError::InvalidName(name.into()), "{name:?}");
    }
}

#[test]
fn rejects_targets_outside_the_install_root() {
    let settings = settings(true, false, "tool");
    for target in [
        "",
        "../x.exe",
        "a/../../x.exe",
        "/abs.exe",
        r"..\x.exe",
        "C:/x.exe",
        "a//b.exe",
    ] {
        let error = plan_shortcuts(&settings, &folders(), target).unwrap_err();
        assert_eq!(
            error,
            ShortcutError::UnsafeTarget(target.into()),
            "{target}"
        );
    }
}

#[test]
fn rejects_relative_user_folders() {
    let mut relative = folders();
    relative.desktop = Path::new("desktop").into();
    let settings = settings(true, true, "tool");
    assert!(matches!(
        plan_shortcuts(&settings, &relative, "a.exe"),
        Err(ShortcutError::RelativeFolder(_))
    ));
    assert!(matches!(
        plan_removal(&[], &relative),
        Err(ShortcutError::RelativeFolder(_))
    ));
}

#[test]
fn rejects_missing_or_mistyped_shortcut_settings() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for key in [
        "create_start_menu_shortcut",
        "create_desktop_shortcut",
        "shortcut_name",
    ] {
        let mut table = defaults.clone();
        table.remove(key);
        let error = ShortcutSettings::from_installer_toml(&table.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
        table.insert(key.into(), 42.into());
        let error = ShortcutSettings::from_installer_toml(&table.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn removal_lists_exactly_what_the_install_recorded() {
    let folders = folders();
    let plan = plan_shortcuts(&settings(true, true, "tool"), &folders, "a.exe").unwrap();
    let removal = plan_removal(&plan.records(), &folders).unwrap();
    let planned: Vec<_> = plan.shortcuts.iter().map(|s| s.path.clone()).collect();
    assert_eq!(removal.remove, planned);
    assert!(removal.rejected.is_empty());
}

#[test]
fn removal_of_nothing_recorded_is_empty() {
    assert_eq!(
        plan_removal(&[], &folders()).unwrap(),
        RemovalPlan::default()
    );
}

#[test]
fn removal_never_lists_foreign_files() {
    let folders = folders();
    let recorded = [record(ShortcutLocation::StartMenu, "tool.lnk")];
    let removal = plan_removal(&recorded, &folders).unwrap();
    assert_eq!(
        removal.remove,
        vec![folders.start_menu_programs.join("tool.lnk")]
    );
    for foreign in [
        folders.start_menu_programs.join("other.lnk"),
        folders.desktop.join("tool.lnk"),
        folders.start_menu_programs.join("notes.txt"),
    ] {
        assert!(!removal.remove.contains(&foreign), "{}", foreign.display());
    }
}

#[test]
fn removal_rejects_records_that_escape_or_are_not_shortcuts() {
    let folders = folders();
    let bad = [
        record(ShortcutLocation::Desktop, "../tool.lnk"),
        record(ShortcutLocation::Desktop, "sub/tool.lnk"),
        record(ShortcutLocation::Desktop, r"..\tool.lnk"),
        record(ShortcutLocation::Desktop, "tool.exe"),
        record(ShortcutLocation::Desktop, "tool"),
        record(ShortcutLocation::Desktop, ".lnk"),
        record(ShortcutLocation::Desktop, "con.lnk"),
        record(ShortcutLocation::Desktop, "com\u{b2}.lnk"),
        record(ShortcutLocation::Desktop, "C:tool.lnk"),
    ];
    let removal = plan_removal(&bad, &folders).unwrap();
    assert!(removal.remove.is_empty(), "{:?}", removal.remove);
    assert_eq!(removal.rejected, bad);
}

#[test]
fn removal_ignores_duplicate_records() {
    let recorded = [
        record(ShortcutLocation::StartMenu, "tool.lnk"),
        record(ShortcutLocation::StartMenu, "tool.lnk"),
    ];
    let removal = plan_removal(&recorded, &folders()).unwrap();
    assert_eq!(removal.remove.len(), 1);
}

#[test]
fn existing_shortcut_is_not_removed_when_it_is_not_in_the_install_record() {
    let folders = folders();
    let recorded = [record(ShortcutLocation::StartMenu, "tool.lnk")];
    let removal = plan_removal(&recorded, &folders).unwrap();

    let existing = folders.desktop.join("tool.lnk");
    assert_eq!(
        removal.remove,
        vec![folders.start_menu_programs.join("tool.lnk")]
    );
    assert!(!removal.remove.contains(&existing));
}

#[test]
fn missing_start_menu_folder_still_produces_only_a_folder_relative_plan() {
    let mut folders = folders();
    folders.start_menu_programs = folders
        .start_menu_programs
        .join("folder-that-does-not-exist");

    let plan = plan_shortcuts(
        &settings(true, false, "tool"),
        &folders,
        "current/ads-launcher.exe",
    )
    .unwrap();

    assert_eq!(plan.shortcuts.len(), 1);
    assert_eq!(
        plan.shortcuts[0].path,
        folders.start_menu_programs.join("tool.lnk")
    );
    assert!(
        plan.shortcuts
            .iter()
            .all(|shortcut| shortcut.path.parent() == Some(folders.start_menu_programs.as_path()))
    );
}

#[test]
fn repeated_execution_produces_the_same_shortcut_and_removal_plan() {
    let folders = folders();
    let settings = settings(true, true, "tool");
    let first_shortcuts = plan_shortcuts(&settings, &folders, "launcher.exe").unwrap();
    let second_shortcuts = plan_shortcuts(&settings, &folders, "launcher.exe").unwrap();
    assert_eq!(first_shortcuts, second_shortcuts);

    let first_removal = plan_removal(&first_shortcuts.records(), &folders).unwrap();
    let second_removal = plan_removal(&second_shortcuts.records(), &folders).unwrap();
    assert_eq!(first_removal, second_removal);
    assert_eq!(first_removal.remove.len(), 2);
}
