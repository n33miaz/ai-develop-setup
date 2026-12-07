use ads_core::memory_layers::{
    BackupError, Breach, DEFAULT_POLICY, MemoryLayersPolicy, SessionRecord, StoreCounts, exit_code,
};

fn parse(text: &str) -> Result<MemoryLayersPolicy, toml::de::Error> {
    MemoryLayersPolicy::from_toml(text)
}

fn defaults() -> MemoryLayersPolicy {
    parse(DEFAULT_POLICY).unwrap()
}

fn replaced(from: &str, to: &str) -> String {
    assert!(DEFAULT_POLICY.contains(from), "{from} not in defaults");
    DEFAULT_POLICY.replace(from, to)
}

fn on(extra: &[(&str, &str)]) -> MemoryLayersPolicy {
    let mut text = replaced("enabled = false", "enabled = true");
    for (from, to) in extra {
        text = text.replace(from, to);
    }
    parse(&text).unwrap()
}

#[test]
fn defaults_parse_and_keep_the_recorder_off() {
    let policy = defaults();
    assert!(!policy.recorder_enabled());
    assert!(!policy.injects_at_start(false));
    assert!(!policy.injects_at_start(true));
    assert!(!policy.may_generate_profile(true));
    assert!(!policy.paid_provider_allowed());
    assert_eq!(policy.backup_directory(), None);
}

#[test]
fn default_retention_values() {
    let retention = defaults().retention;
    assert_eq!(retention.observation_days, 90);
    assert_eq!(retention.log_days, 30);
    assert_eq!(retention.backups_kept, 4);
    assert_eq!(retention.max_store_gib, 4);
    assert_eq!(retention.health_check_days, 7);
}

#[test]
fn enabled_recorder_needs_a_backup_directory() {
    assert!(parse(&replaced("enabled = false", "enabled = true")).is_err());
    let text = replaced("enabled = false", "enabled = true")
        .replace("directory = \"\"", "directory = \"D:/backups/ads\"");
    assert_eq!(
        parse(&text).unwrap().backup_directory(),
        Some("D:/backups/ads")
    );
}

#[test]
fn no_injection_for_headless_sessions_by_default() {
    let policy = on(&[("directory = \"\"", "directory = \"D:/b\"")]);
    assert!(policy.injects_at_start(false));
    assert!(!policy.injects_at_start(true));
}

#[test]
fn inject_at_start_modes() {
    let backup = ("directory = \"\"", "directory = \"D:/b\"");
    let never = on(&[backup, ("\"interactive\"", "\"never\"")]);
    assert!(!never.injects_at_start(false));
    let all = on(&[backup, ("\"interactive\"", "\"all\"")]);
    assert!(all.injects_at_start(true));
    assert!(parse(&replaced("\"interactive\"", "\"sometimes\"")).is_err());
}

#[test]
fn profile_needs_a_model_unless_allowed() {
    let backup = ("directory = \"\"", "directory = \"D:/b\"");
    let policy = on(&[backup]);
    assert!(!policy.may_generate_profile(false));
    assert!(policy.may_generate_profile(true));
    let relaxed = on(&[
        backup,
        (
            "profile_without_model = false",
            "profile_without_model = true",
        ),
    ]);
    assert!(relaxed.may_generate_profile(false));
}

#[test]
fn paid_provider_is_off_by_default_and_switchable() {
    let backup = ("directory = \"\"", "directory = \"D:/b\"");
    assert!(!on(&[backup]).paid_provider_allowed());
    assert!(
        on(&[
            backup,
            ("allow_paid_provider = false", "allow_paid_provider = true")
        ])
        .paid_provider_allowed()
    );
}

#[test]
fn retention_ranges_are_enforced() {
    for (from, to) in [
        ("observation_days = 90", "observation_days = 0"),
        ("observation_days = 90", "observation_days = 3651"),
        ("log_days = 30", "log_days = 0"),
        ("backups_kept = 4", "backups_kept = 0"),
        ("backups_kept = 4", "backups_kept = 53"),
        ("max_store_gib = 4", "max_store_gib = 0"),
        ("max_store_gib = 4", "max_store_gib = 1025"),
        ("health_check_days = 7", "health_check_days = 0"),
        ("health_check_days = 7", "health_check_days = 91"),
    ] {
        assert!(parse(&replaced(from, to)).is_err(), "{to} must be rejected");
    }
}

#[test]
fn unknown_keys_are_rejected() {
    assert!(parse(&format!("{DEFAULT_POLICY}\n[extra]\nx = 1\n")).is_err());
    assert!(parse(&replaced("[backup]", "[backup]\nmode = \"copy\"")).is_err());
}

fn isolated(folders: &str) -> MemoryLayersPolicy {
    parse(&replaced(
        "work_folders = []",
        &format!("work_folders = {folders}"),
    ))
    .unwrap()
}

#[test]
fn empty_work_folder_list_isolates_nothing() {
    let policy = defaults();
    assert!(!policy.is_isolated("C:/work/a"));
    assert!(
        policy
            .isolation_violations(&[SessionRecord {
                id: "s1",
                cwd: "C:/work/a"
            }])
            .is_empty()
    );
}

#[test]
fn sessions_inside_a_work_folder_are_violations() {
    let policy = isolated("['C:\\\\corp', 'D:/clients/x/']");
    let stored = [
        SessionRecord {
            id: "in-1",
            cwd: "C:\\corp",
        },
        SessionRecord {
            id: "in-2",
            cwd: "c:/Corp/team/app",
        },
        SessionRecord {
            id: "in-3",
            cwd: "D:\\clients\\x\\sub\\..\\sub2",
        },
        SessionRecord {
            id: "out-1",
            cwd: "C:/corporate",
        },
        SessionRecord {
            id: "out-2",
            cwd: "C:/corp/../personal",
        },
        SessionRecord {
            id: "out-3",
            cwd: "D:/clients/y",
        },
    ];
    assert_eq!(
        policy.isolation_violations(&stored),
        ["in-1", "in-2", "in-3"]
    );
}

#[test]
fn unresolvable_cwd_fails_closed_only_when_folders_exist() {
    let policy = isolated("['C:/corp']");
    assert!(policy.is_isolated("relative/dir"));
    assert!(policy.is_isolated(""));
    assert!(!defaults().is_isolated("relative/dir"));
}

#[test]
fn case_sensitivity_is_a_parameter() {
    let text = replaced("work_folders = []", "work_folders = ['/srv/Corp']")
        .replace("case_sensitive = false", "case_sensitive = true");
    let policy = parse(&text).unwrap();
    assert!(policy.is_isolated("/srv/Corp/a"));
    assert!(!policy.is_isolated("/srv/corp/a"));
}

#[test]
fn work_folders_must_be_absolute() {
    for bad in ["['corp']", "['C:corp']", "['C:/a/../..']", "['']"] {
        assert!(
            parse(&replaced(
                "work_folders = []",
                &format!("work_folders = {bad}")
            ))
            .is_err(),
            "{bad} must be rejected"
        );
    }
}

#[test]
fn health_is_clean_at_the_limits_and_breaches_above_them() {
    let policy = defaults();
    let gib = 1024 * 1024 * 1024;
    let at_limit = StoreCounts {
        store_bytes: 4 * gib,
        backups: 4,
        ..StoreCounts::default()
    };
    assert!(policy.health(&at_limit).is_empty());
    assert_eq!(exit_code(&policy.health(&at_limit)), 0);

    let over = StoreCounts {
        store_bytes: 4 * gib + 1,
        observations_older_than_limit: 1,
        log_files_older_than_limit: 2,
        backups: 5,
    };
    let breaches = policy.health(&over);
    assert_eq!(
        breaches,
        [
            Breach::StoreTooLarge,
            Breach::StaleObservations,
            Breach::StaleLogs,
            Breach::TooManyBackups
        ]
    );
    assert_eq!(exit_code(&breaches), 1);
}

fn backup_at(dir: &str) -> MemoryLayersPolicy {
    parse(&replaced(
        "directory = \"\"",
        &format!("directory = '{dir}'"),
    ))
    .unwrap()
}

#[test]
fn backup_must_be_outside_profile_and_store_volume() {
    let profile = "C:/Users/someone";
    let volume = "D:/docker/volumes/store";
    assert_eq!(
        backup_at("E:/backups/ads").check_backup_location(profile, volume),
        Ok(())
    );
    assert_eq!(
        backup_at("c:\\users\\someone\\Documents\\b").check_backup_location(profile, volume),
        Err(BackupError::InsideProfile)
    );
    assert_eq!(
        backup_at("D:/docker/volumes/store/backup").check_backup_location(profile, volume),
        Err(BackupError::InsideStoreVolume)
    );
    assert_eq!(
        backup_at("C:/Users/someone2/b").check_backup_location(profile, volume),
        Ok(())
    );
}

#[test]
fn backup_directory_must_be_absolute() {
    assert!(parse(&replaced("directory = \"\"", "directory = 'backups'")).is_err());
    assert_eq!(
        defaults().check_backup_location("C:/Users/a", "D:/v"),
        Err(BackupError::NotAbsolute)
    );
}
