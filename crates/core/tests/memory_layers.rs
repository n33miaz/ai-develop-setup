use ads_core::memory_layers::{
    BackupError, Breach, CaptureDecision, CaptureEvent, DEFAULT_POLICY, DropReason, ImportPages,
    ImportWithoutFolder, MemoryLayersPolicy, RecoveryCode, SearchEngine, SessionRecord,
    StoreCounts, exit_code,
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
    assert!(!policy.in_work_folder("C:/work/a"));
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
            id: "in-4",
            cwd: "C:/corp/../personal",
        },
        SessionRecord {
            id: "in-5",
            cwd: "\\\\?\\C:\\corp\\app",
        },
        SessionRecord {
            id: "in-6",
            cwd: "/c/corp",
        },
        SessionRecord {
            id: "in-7",
            cwd: "\\\\localhost\\c$\\corp",
        },
        SessionRecord {
            id: "out-2",
            cwd: "D:/clients/y",
        },
    ];
    assert_eq!(
        policy.isolation_violations(&stored),
        ["in-1", "in-2", "in-3", "in-4", "in-5", "in-6", "in-7"]
    );
}

#[test]
fn unresolvable_cwd_fails_closed_only_when_folders_exist() {
    let policy = isolated("['C:/corp']");
    assert!(policy.in_work_folder("relative/dir"));
    assert!(policy.in_work_folder(""));
    assert!(!defaults().in_work_folder("relative/dir"));
}

#[test]
fn case_sensitivity_is_a_parameter() {
    let text = replaced("work_folders = []", "work_folders = ['/srv/Corp']")
        .replace("case_sensitive = false", "case_sensitive = true");
    let policy = parse(&text).unwrap();
    assert!(policy.in_work_folder("/srv/Corp/a"));
    assert!(!policy.in_work_folder("/srv/corp/a"));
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

const WORK: &str = "C:\\work\\Acme";

/// Recorder on, with the given `isolation` values in TOML.
fn recording(mode: &str, capture: &str, work: &str) -> MemoryLayersPolicy {
    on(&[
        ("directory = \"\"", "directory = \"D:/b\""),
        (
            "capture_mode = \"allow\"",
            &format!("capture_mode = \"{mode}\""),
        ),
        (
            "capture_folders = []",
            &format!("capture_folders = {capture}"),
        ),
        ("work_folders = []", &format!("work_folders = {work}")),
    ])
}

fn guarded() -> MemoryLayersPolicy {
    recording("allow", "['D:/dev']", "['C:\\work\\Acme']")
}

fn dropped(reason: DropReason) -> CaptureDecision {
    CaptureDecision::Drop(reason)
}

#[test]
fn the_default_file_records_nothing() {
    for folder in ["C:/dev", "/srv/dev", "relative", ""] {
        assert_eq!(
            defaults().capture_decision(folder, "text"),
            dropped(DropReason::RecorderOff)
        );
    }
    let enabled = on(&[("directory = \"\"", "directory = \"D:/b\"")]);
    assert_eq!(
        enabled.capture_decision("C:/dev", "text"),
        dropped(DropReason::FolderNotAllowed)
    );
}

#[test]
fn allow_mode_records_only_listed_folders() {
    let policy = guarded();
    for folder in ["D:/dev", "d:\\DEV\\app", "D:/dev/./app/"] {
        assert_eq!(
            policy.capture_decision(folder, "text"),
            CaptureDecision::Keep,
            "{folder}"
        );
    }
    for folder in ["D:/development", "D:/", "E:/dev"] {
        assert_eq!(
            policy.capture_decision(folder, "text"),
            dropped(DropReason::FolderNotAllowed),
            "{folder}"
        );
    }
}

#[test]
fn deny_mode_records_everything_but_the_listed_folders() {
    let policy = recording("deny", "['D:/private']", "[]");
    assert_eq!(
        policy.capture_decision("D:/dev", "text"),
        CaptureDecision::Keep
    );
    for folder in ["D:/private/x", "/mnt/d/private", "relative", "D:/dev/.."] {
        assert_eq!(
            policy.capture_decision(folder, "text"),
            dropped(DropReason::FolderNotAllowed),
            "{folder}"
        );
    }
    assert!(parse(&replaced("\"allow\"", "\"ask\"")).is_err());
}

#[test]
fn a_folder_in_both_lists_is_dropped() {
    for mode in ["allow", "deny"] {
        let policy = recording(mode, "['C:/work']", "['C:/work/Acme']");
        assert_eq!(
            policy.capture_decision("C:/work/Acme/src", "text"),
            dropped(DropReason::WorkFolder)
        );
    }
    let same = recording("allow", "['C:/work']", "['C:/work']");
    assert_eq!(
        same.capture_decision("C:/work", "text"),
        dropped(DropReason::WorkFolder)
    );
}

#[test]
fn a_folder_that_cannot_be_resolved_is_dropped() {
    for folder in ["", "  "] {
        assert_eq!(
            guarded().capture_decision(folder, "text"),
            dropped(DropReason::FolderMissing)
        );
    }
    let open = recording("allow", "['D:/dev']", "[]");
    for folder in ["dev", "D:dev", "..", "../dev", "D:/dev/../dev", "D:/.."] {
        assert_eq!(
            guarded().capture_decision(folder, "text"),
            dropped(DropReason::WorkFolder),
            "{folder}"
        );
        assert_eq!(
            open.capture_decision(folder, "text"),
            dropped(DropReason::FolderNotAllowed),
            "{folder}"
        );
    }
}

/// The same table as in `tools/test_memory_capture_guard.py`.
const CITED: [&str; 24] = [
    "see C:\\work\\Acme\\src\\a.py",
    "C:/work/Acme/src",
    r#"{"cwd": "C:\\work\\Acme\\src"}"#,
    r#"{"cwd": "\u0043:/work/Acme"}"#,
    "/c/work/Acme/x",
    "/mnt/c/work/Acme",
    "/cygdrive/c/work/acme/x",
    "\\\\host\\c$\\work\\Acme\\x",
    "\\\\wsl$\\Ubuntu\\mnt\\c\\work\\Acme",
    "\\\\wsl.localhost\\Ubuntu\\mnt\\c\\work\\Acme",
    "/run/desktop/mnt/host/c/work/Acme",
    "/home/u/.tool/projects/-mnt-c-work-Acme/s.jsonl",
    "/home/u/.tool/projects/C--work-Acme/s.jsonl",
    "/home/u/.tool/projects/C--work-Acme-src/s.jsonl",
    "c:\\WORK\\acme",
    "file:///C:/work/Acme",
    "it is in C:\\work\\Acme.",
    "C:/work./Acme/src",
    r#"{"cwd": "C:\\work.\\Acme"}"#,
    "/mnt/c/work./Acme",
    "C:/work/./Acme/src",
    "C:/work /Acme/src",
    r#"{"cwd": "C:\\work . \\Acme"}"#,
    "/mnt/c/work /Acme",
];

const LOOKALIKES: [&str; 12] = [
    "C:\\work\\Acme2\\x",
    "C:/work/Acme-old/x",
    "C:\\\\work\\\\Acme_copy",
    "/mnt/c/work/Acmeish",
    "\\\\host\\c$\\work\\Acmeish",
    "/srv/c/work/Acme",
    "/home/u/.tool/projects/C--work-Acme2/s.jsonl",
    "XC:\\work\\Acme",
    "C:/work/Acme.old",
    "C:/work.old/Acme",
    "C:/work old/Acme",
    "C:/work/../Acme",
];

#[test]
fn text_that_cites_a_work_folder_is_dropped() {
    for text in CITED {
        assert_eq!(
            guarded().capture_decision("D:/dev", text),
            dropped(DropReason::CitesWorkFolder),
            "{text}"
        );
    }
    for text in LOOKALIKES {
        assert_eq!(
            guarded().capture_decision("D:/dev", text),
            CaptureDecision::Keep,
            "{text}"
        );
    }
}

fn assert_cited(policy: &MemoryLayersPolicy, text: &str) {
    assert_eq!(
        policy.capture_decision("D:/dev", text),
        dropped(DropReason::CitesWorkFolder),
        "{text}"
    );
}

#[test]
fn escapes_are_decoded_in_text_that_is_not_one_json_document() {
    let policy = recording("allow", "['D:/dev']", "['C:/work']");
    assert_cited(&policy, r#"session log: {"p":"C:\u002fwork\u002fproj"}"#);
    assert_cited(&policy, r#"session log: {"p":"first\nC:/work/proj"}"#);
    assert_cited(&policy, r#"log: "{\"p\":\"\\u0043:\\\\work\"}""#);
    assert_eq!(
        policy.capture_decision("D:/dev", r#"log: {"p":"D:\u002fwork\nnext"}"#),
        CaptureDecision::Keep
    );
}

#[test]
fn a_repeated_json_key_does_not_hide_a_mention() {
    assert_cited(&guarded(), r#"{"cwd":"\u0043:/work/Acme","cwd":"D:/dev"}"#);
}

#[test]
fn deep_nesting_does_not_hide_a_mention() {
    for depth in [1, 129] {
        let (open, close) = ("[".repeat(depth), "]".repeat(depth));
        assert_cited(&guarded(), &format!(r#"{open}"\u0043:/work/Acme"{close}"#));
    }
}

#[test]
fn text_escaped_beyond_the_limit_is_dropped() {
    assert_cited(&guarded(), &"\\".repeat(1024));
    assert_eq!(
        guarded().capture_decision("D:/dev", &"\\".repeat(16)),
        CaptureDecision::Keep
    );
}

#[test]
fn escapes_outside_ascii_are_decoded() {
    let policy = recording("allow", "['D:/dev']", "['C:/work/\u{e9}\u{1f600}']");
    assert_cited(&policy, r#"log: "C:/work/\u00e9\ud83d\ude00/x""#);
}

#[test]
fn a_raw_path_that_looks_like_an_escape_is_recognized() {
    let policy = recording("allow", "['D:/dev']", "['C:/new/uface']");
    assert_cited(&policy, r"see C:\new\uface\x");
}

#[test]
fn dot_components_do_not_hide_a_mention() {
    for configured in ["C:/work/./Acme", "C:/work/Acme"] {
        let policy = recording("allow", "['D:/dev']", &format!("['{configured}']"));
        for text in [
            "C:/work/./Acme/file",
            "C:/work/Acme/file",
            r"C:\.\work\.\.\Acme",
            r#"{"p":"C:\\work\\.\\Acme"}"#,
            "/mnt/c/./work/Acme",
        ] {
            assert_cited(&policy, text);
        }
        assert_eq!(
            policy.capture_decision("D:/dev", "C:/work/.Acme"),
            CaptureDecision::Keep
        );
    }
}

#[test]
fn an_overlapping_earlier_match_does_not_hide_a_mention() {
    let policy = recording("allow", "['D:/dev']", "['/a-/a-']");
    assert_eq!(
        policy.capture_decision("D:/dev", "x/a-/a-/a-"),
        dropped(DropReason::CitesWorkFolder)
    );
}

#[test]
fn every_work_folder_is_checked() {
    let policy = recording("allow", "['D:/dev']", "['C:/work/Acme', 'D:/clients/Beta']");
    for text in [WORK, "D:/clients/Beta/x", "/d/clients/Beta"] {
        assert_eq!(
            policy.capture_decision("D:/dev", text),
            dropped(DropReason::CitesWorkFolder)
        );
    }
    assert_eq!(
        policy.capture_decision("D:/dev", "E:\\other"),
        CaptureDecision::Keep
    );
}

#[test]
fn a_work_folder_is_recognized_in_every_spelling() {
    let deny = recording("deny", "[]", "['C:/work/Acme']");
    for folder in [
        "C:\\work\\Acme\\app",
        "/c/work/Acme",
        "/c/./work//Acme",
        "/mnt/c/work/Acme/x",
        "/cygdrive/c/work/acme",
        "\\\\?\\C:\\work\\Acme",
        "/home/u/.tool/projects/C--work-Acme",
    ] {
        assert_eq!(
            deny.capture_decision(folder, "text"),
            dropped(DropReason::WorkFolder),
            "{folder}"
        );
    }
    assert_eq!(
        deny.capture_decision("C:/work/Acme2", "text"),
        CaptureDecision::Keep
    );
    let mounted = recording("deny", "[]", "['/mnt/c/work/Acme']");
    assert_eq!(
        mounted.capture_decision(WORK, "text"),
        dropped(DropReason::WorkFolder)
    );
    let root = recording("deny", "[]", "['/']");
    assert_eq!(
        root.capture_decision("D:/dev", "text"),
        dropped(DropReason::WorkFolder)
    );
}

/// Folders judged with the entry `/corp`, which names no drive. The same table as in
/// `tools/test_memory_capture_guard.py`.
const WITHOUT_DRIVE: [(&str, bool); 11] = [
    ("/corp", true),
    ("/corp/app", true),
    ("C:/corp", true),
    ("d:\\Corp\\app", true),
    ("C:/corp./app", true),
    ("\\\\?\\C:\\corp\\app", true),
    ("C:/corp2", false),
    ("C:/corp-old/app", false),
    ("C:/dev/corp", false),
    ("/srv/corp", false),
    ("/mnt/c/dev/corp", false),
];

#[test]
fn a_listed_folder_without_a_drive_covers_that_folder_on_any_drive() {
    let work = recording("deny", "[]", "['/corp']");
    for (folder, inside) in WITHOUT_DRIVE {
        assert_eq!(work.in_work_folder(folder), inside, "{folder}");
        assert_eq!(work.drops_mention(folder), inside, "{folder}");
    }
    // With the entry in the list of the capture, a network path is compared by its names.
    let listed = recording("deny", "['/corp']", "[]");
    for (folder, inside) in [
        ("C:/corp/app", true),
        ("/c/corp", true),
        ("/mnt/c/corp/app", true),
        ("/mnt/host/c/corp", true),
        ("/cygdrive/d/corp", true),
        ("/run/desktop/mnt/host/c/corp", true),
        ("\\\\host\\c$\\corp\\app", true),
        ("/cc/corp", false),
        ("/srv/c/corp", false),
        ("C:/d/corp", false),
        ("/mnt/data/corp", false),
        ("/mnt/host/corp", false),
    ] {
        let expected = if inside {
            dropped(DropReason::FolderNotAllowed)
        } else {
            CaptureDecision::Keep
        };
        assert_eq!(
            listed.capture_decision(folder, "text"),
            expected,
            "{folder}"
        );
    }
    // An entry on a drive stays on that drive.
    let drive = recording("deny", "[]", "['C:/corp']");
    for folder in ["D:/corp", "/corp", "D:/c/corp"] {
        assert!(!drive.in_work_folder(folder), "{folder}");
    }
}

/// Spellings of one folder as an entry of a list.
const ENTRIES: [&str; 11] = [
    "C:/work/Acme",
    " c:\\WORK\\.\\acme\\ ",
    "\\\\?\\C:\\work\\Acme",
    " \\\\?\\c:\\work\\acme\\",
    "//?/C:/work/Acme",
    "/c/work/Acme",
    "/mnt/c/work/Acme",
    "/cygdrive/c/work/Acme",
    "/mnt/host/c/work/Acme",
    "C:\\work.\\Acme.",
    "C:\\work \\Acme",
];

#[test]
fn a_folder_name_that_ends_in_a_space_matches_itself() {
    for folder in ["/srv/a /corp", "/srv/a . /corp"] {
        let policy = recording("deny", "[]", &format!("['{folder}']"));
        for text in [folder, "/srv/a /corp/app", "/srv/a/corp"] {
            assert!(policy.in_work_folder(text), "{folder} {text}");
            assert!(policy.drops_mention(text), "{folder} {text}");
        }
        assert!(!policy.drops_mention("/srv/a b/corp"), "{folder}");
    }
}

/// A folder, a text and whether the text has the dashed name of the folder, as written or without
/// the final dots and spaces. The same table as in `tools/test_memory_capture_guard.py`.
const DASHED: [(&str, &str, bool); 9] = [
    (
        "/home/u/Acme Inc./app",
        "/home/u/.tool/projects/-home-u-Acme-Inc--app",
        true,
    ),
    (
        "/home/u/Acme Inc./app",
        "/home/u/.tool/projects/-home-u-Acme-Inc-app",
        true,
    ),
    ("/srv/a /corp", "-srv-a--corp", true),
    ("/srv/a /corp", "-srv-a-corp", true),
    ("/srv/a /corp", "-srv-a--corp-src", true),
    ("C:/work./Acme", "D:/projects/C--work--Acme", true),
    ("/srv/a /corp", "-srv-a--corp2", false),
    ("/srv/a /corp", "-srv-a---corp", false),
    ("/srv/a/corp", "-srv-a--corp", false),
];

#[test]
fn the_dashed_name_of_a_folder_is_read_as_written_and_without_final_dots() {
    for (folder, text, cited) in DASHED {
        let work = recording("deny", "[]", &format!("['{folder}']"));
        assert_eq!(work.drops_mention(text), cited, "{folder} {text}");
        // A session folder is absolute.
        let session = format!("/projects/{}", text.rsplit('/').next().unwrap());
        assert_eq!(work.in_work_folder(&session), cited, "{folder} {session}");
        let listed = recording("deny", &format!("['{folder}']"), "[]");
        let expected = if cited {
            dropped(DropReason::FolderNotAllowed)
        } else {
            CaptureDecision::Keep
        };
        assert_eq!(
            listed.capture_decision(&session, "text"),
            expected,
            "{folder} {session}"
        );
    }
}

/// The folder is judged alone: the recorder and the capture list do not change the answer.
#[test]
fn a_work_folder_is_judged_with_the_recorder_on_and_off() {
    let table = [
        ("C:\\work\\Acme\\app", true),
        ("c:/WORK/acme", true),
        ("C:/work/./Acme/.", true),
        ("/c/work/Acme", true),
        ("/c/./work//Acme", true),
        ("/mnt/c/work/Acme/x", true),
        ("/cygdrive/c/work/acme", true),
        ("\\\\?\\C:\\work\\Acme", true),
        ("//?/C:/work/Acme", true),
        ("\\\\?\\D:\\link\\..\\x", true),
        ("\\\\?\\D:dev", true),
        ("\\\\localhost\\c$\\work\\Acme", true),
        ("\\\\server\\share", true),
        ("//server/share/dev", true),
        (" \\\\server\\share", true),
        ("\\\\.\\D:\\dev", true),
        ("\\\\.\\Volume{0}\\dev", true),
        ("\\\\?\\Volume{0}\\dev", true),
        ("\\\\?\\UNC\\server\\share", true),
        ("//?/UNC/server/share", true),
        ("\\??\\UNC\\server\\share", true),
        ("/home/u/.tool/projects/C--work-Acme", true),
        ("C:/work./Acme/x", true),
        ("C:\\work\\Acme.\\x", true),
        ("/mnt/c/work./Acme", true),
        ("C:/work/Acme /x", true),
        ("C:/work/Acme:stream", true),
        ("/run/desktop/mnt/host/c/work/Acme", true),
        ("D:/projects/C--work-Acme-src/x", true),
        ("C--work-Acme-src", true),
        ("D:/dev/link/../x", true),
        ("/srv/link/../x", true),
        ("C:/..", true),
        ("..", true),
        ("dev", true),
        ("D:dev", true),
        ("", true),
        ("  ", true),
        ("C:/work/Acme2", false),
        ("C:/work/Acme-old", false),
        ("C:/work/Acme backup/x", false),
        ("C:/work/Acme (old)", false),
        ("C:/work/Acme, old/x", false),
        ("/mnt/c/work/Acme backup", false),
        ("C:/work.old/Acme", false),
        ("/mnt/c/work/Acmeish", false),
        ("/home/u/.tool/projects/C--work-Acme2", false),
        ("D:/dev", false),
        ("\\\\?\\D:\\dev", false),
        ("//?/D:/dev", false),
        ("\\\\?\\C:\\work\\Acme2", false),
        ("/srv/dev", false),
    ];
    for (entry, (folder, inside)) in ENTRIES
        .iter()
        .flat_map(|entry| table.map(|row| (entry, row)))
    {
        let deny = recording("deny", "[]", &format!("['{entry}']"));
        let expected = match (folder.trim(), inside) {
            ("", _) => dropped(DropReason::FolderMissing),
            (_, true) => dropped(DropReason::WorkFolder),
            (_, false) => CaptureDecision::Keep,
        };
        let decision = deny.capture_decision(folder, "text");
        assert_eq!(decision, expected, "{entry} {folder}");
    }
    for enabled in [true, false] {
        let with = |work: &str| {
            let text = replaced("enabled = false", &format!("enabled = {enabled}"))
                .replace("directory = \"\"", "directory = \"D:/b\"")
                .replace("work_folders = []", &format!("work_folders = {work}"));
            parse(&text).unwrap()
        };
        for entry in ENTRIES {
            let listed = with(&format!("['{entry}']"));
            for (folder, inside) in table {
                let answer = listed.in_work_folder(folder);
                assert_eq!(answer, inside, "{enabled} {entry} {folder}");
                let stored = [SessionRecord {
                    id: "s1",
                    cwd: folder,
                }];
                let violation = !listed.isolation_violations(&stored).is_empty();
                assert_eq!(violation, inside, "{enabled} {entry} {folder}");
            }
        }
        let empty = with("[]");
        for (folder, _) in table {
            assert!(!empty.in_work_folder(folder), "{enabled} {folder}");
        }
    }
}

#[test]
fn a_long_path_prefix_in_a_list_does_not_change_the_folder() {
    for entry in &ENTRIES[..5] {
        let list = format!("['{entry}']");
        let work = recording("deny", "[]", &list);
        for text in CITED {
            assert!(work.drops_mention(text), "{entry} {text}");
        }
        for folder in ["C:/work/Acme/app", "\\\\?\\C:\\work\\Acme\\app"] {
            for (mode, expected) in [
                ("allow", CaptureDecision::Keep),
                ("deny", dropped(DropReason::FolderNotAllowed)),
            ] {
                let policy = recording(mode, &list, "[]");
                let decision = policy.capture_decision(folder, "text");
                assert_eq!(decision, expected, "{mode} {entry} {folder}");
            }
        }
    }
}

#[test]
fn a_list_refuses_a_device_path() {
    for key in ["work_folders", "capture_folders"] {
        for entry in [
            "\\\\.\\C:\\corp",
            "//./C:/corp",
            "\\??\\C:\\corp",
            "\\\\?\\UNC\\server\\share",
            "\\\\?\\Volume{0}\\corp",
            "\\\\?\\/:corp",
        ] {
            let list = format!("{key} = ['{entry}']");
            let error = parse(&replaced(&format!("{key} = []"), &list)).unwrap_err();
            assert!(error.message().contains("device"), "{entry}: {error}");
        }
    }
}

#[test]
fn a_work_folder_may_be_a_network_path() {
    let policy = recording("deny", "[]", "['\\\\server\\share']");
    for folder in ["\\\\server\\share", "//server/share/app"] {
        assert!(policy.in_work_folder(folder), "{folder}");
    }
    assert!(policy.drops_mention("see \\\\server\\share\\a.txt"));
    assert_eq!(
        policy.capture_decision("D:/dev", "text"),
        CaptureDecision::Keep
    );
}

#[test]
fn a_mention_is_judged_with_the_recorder_on_and_off() {
    for enabled in [true, false] {
        for drop_mentions in [true, false] {
            let text = replaced("enabled = false", &format!("enabled = {enabled}"))
                .replace("directory = \"\"", "directory = \"D:/b\"")
                .replace("work_folders = []", "work_folders = ['C:/work/Acme']")
                .replace(
                    "drop_mentions = true",
                    &format!("drop_mentions = {drop_mentions}"),
                );
            let policy = parse(&text).unwrap();
            for text in CITED {
                assert_eq!(policy.drops_mention(text), drop_mentions, "{text}");
            }
            for text in LOOKALIKES {
                assert!(!policy.drops_mention(text), "{text}");
            }
        }
    }
    assert!(CITED.iter().all(|text| !defaults().drops_mention(text)));
}

#[test]
fn case_sensitive_comparison_also_covers_the_capture_check() {
    let text = replaced("enabled = false", "enabled = true")
        .replace("directory = \"\"", "directory = \"D:/b\"")
        .replace("capture_mode = \"allow\"", "capture_mode = \"deny\"")
        .replace("work_folders = []", "work_folders = ['C:/Corp']")
        .replace("case_sensitive = false", "case_sensitive = true");
    let policy = parse(&text).unwrap();
    for folder in ["C:/Corp/a", "c:/Corp/a", "/mnt/c/Corp"] {
        assert_eq!(
            policy.capture_decision(folder, "text"),
            dropped(DropReason::WorkFolder),
            "{folder}"
        );
    }
    assert_eq!(
        policy.capture_decision("C:/corp", "text"),
        CaptureDecision::Keep
    );
}

#[test]
fn the_mention_check_can_be_turned_off_but_not_the_folder_check() {
    let text = replaced("enabled = false", "enabled = true")
        .replace("directory = \"\"", "directory = \"D:/b\"")
        .replace("capture_folders = []", "capture_folders = ['D:/dev']")
        .replace("work_folders = []", "work_folders = ['C:/work/Acme']")
        .replace("drop_mentions = true", "drop_mentions = false");
    let policy = parse(&text).unwrap();
    assert_eq!(
        policy.capture_decision("D:/dev", WORK),
        CaptureDecision::Keep
    );
    assert_eq!(
        policy.capture_decision(WORK, "text"),
        dropped(DropReason::WorkFolder)
    );
}

#[test]
fn recorder_defaults() {
    use CaptureEvent::*;
    let policy = defaults();
    assert_eq!(
        policy.capture.events,
        [Start, Prompt, Tool, Failure, Stop, End]
    );
    assert!(policy.capture.assistant);
    assert!(policy.capture.redact);
    assert_eq!(policy.capture.max_body_bytes, 16384);
    assert_eq!(policy.capture.busy_timeout_ms, 200);
    assert_eq!(policy.capture.spool_max_mib, 64);
    assert_eq!(policy.store_path(), None);
    assert_eq!(policy.search.engine, SearchEngine::Scan);
    assert_eq!(policy.search.time_limit_ms, 3000);
    assert_eq!(policy.search.limit, 20);
    assert_eq!(policy.retention.imported_days, 3650);
    assert_eq!(policy.recovery_code(), RecoveryCode::Required);
    assert_eq!(policy.delete.keep_tombstones_days, 3650);
    assert_eq!(policy.import.without_folder, ImportWithoutFolder::Skip);
    assert_eq!(policy.import.pages, ImportPages::Archive);
}

#[test]
fn recorder_ranges_are_enforced() {
    for (key, default, min, max) in [
        ("max_body_bytes", 16384, 256, 1_048_576),
        ("busy_timeout_ms", 200, 0, 5000),
        ("spool_max_mib", 64, 0, 1024),
        ("time_limit_ms", 3000, 100, 60000),
        ("\nlimit", 20, 1, 500),
        ("imported_days", 3650, 1, 3650),
        ("keep_tombstones_days", 3650, 7, 3650),
    ] {
        let with = |value: i64| {
            parse(&replaced(
                &format!("{key} = {default}"),
                &format!("{key} = {value}"),
            ))
        };
        for value in [min, max] {
            assert!(with(value).is_ok(), "{key} = {value} must be accepted");
        }
        for value in [min - 1, max + 1] {
            assert!(with(value).is_err(), "{key} = {value} must be rejected");
        }
    }
}

#[test]
fn recorder_choices_accept_only_the_listed_values() {
    for (key, default, other) in [
        ("capture_mode", "allow", "deny"),
        ("engine", "scan", "memory"),
        ("recovery_code", "required", "off"),
        ("without_folder", "skip", "keep"),
        ("pages", "archive", "skip"),
    ] {
        let from = format!("{key} = \"{default}\"");
        assert!(parse(&replaced(&from, &format!("{key} = \"{other}\""))).is_ok());
        assert!(parse(&replaced(&from, &format!("{key} = \"other\""))).is_err());
    }
    for key in ["drop_mentions", "assistant", "redact"] {
        let from = format!("{key} = true");
        assert!(parse(&replaced(&from, &format!("{key} = false"))).is_ok());
        assert!(parse(&replaced(&from, &format!("{key} = 1"))).is_err());
    }
}

#[test]
fn capture_events_are_a_subset_without_repeats() {
    let all = r#"["start", "prompt", "tool", "failure", "stop", "end"]"#;
    let with = |events: &str| parse(&replaced(all, events));
    assert!(with("[]").unwrap().capture.events.is_empty());
    assert_eq!(
        with(r#"["stop", "prompt"]"#).unwrap().capture.events,
        [CaptureEvent::Stop, CaptureEvent::Prompt]
    );
    assert!(with(r#"["stop", "stop"]"#).is_err());
    assert!(with(r#"["compact"]"#).is_err());
}

#[test]
fn recorder_paths_must_be_absolute_and_the_store_local() {
    let store = |path: &str| parse(&replaced("path = \"\"", &format!("path = '{path}'")));
    assert_eq!(
        store("D:/data/memory.db").unwrap().store_path(),
        Some("D:/data/memory.db")
    );
    assert!(store("/srv/memory.db").is_ok());
    for bad in [
        "memory.db",
        "D:memory.db",
        "//server/share/memory.db",
        "\\\\server\\share\\memory.db",
        "\\\\?\\UNC\\server\\share",
        "\\/server/share",
    ] {
        assert!(store(bad).is_err(), "{bad} must be rejected");
    }
    for bad in ["['dev']", "['C:dev']", "['']"] {
        let text = replaced("capture_folders = []", &format!("capture_folders = {bad}"));
        assert!(parse(&text).is_err(), "{bad} must be rejected");
    }
}

fn case_sensitive() -> MemoryLayersPolicy {
    parse(&replaced("case_sensitive = false", "case_sensitive = true")).unwrap()
}

#[test]
fn spellings_of_one_folder_give_one_folder_name() {
    for (name, spellings) in [
        (
            "c:/work/acme",
            &[
                "C:\\work\\Acme",
                "c:/WORK/acme",
                "C:/work\\Acme/",
                "C:\\\\work\\\\Acme\\\\",
                " C:/work/Acme ",
                "C:/work/./Acme/.",
                "C:/work/other/../Acme",
                "\\\\?\\C:\\work\\Acme",
                "\\\\?\\c:\\work\\acme\\",
                "//?/C:/work/Acme",
            ][..],
        ),
        (
            "/srv/dev",
            &["/srv/dev", "/SRV/Dev/", "//srv//dev", "/srv/./x/../dev"][..],
        ),
        ("c:/", &["C:/", "c:\\", "C:/dev/..", "\\\\?\\C:\\"][..]),
        ("/", &["/", "\\", "/srv/.."][..]),
    ] {
        for folder in spellings {
            assert_eq!(
                defaults().folder_name(folder).as_deref(),
                Some(name),
                "{folder}"
            );
        }
        assert_eq!(defaults().folder_name(name).as_deref(), Some(name));
    }
}

#[test]
fn folder_name_follows_the_case_parameter() {
    let policy = case_sensitive();
    assert_eq!(
        policy.folder_name("/srv/Corp/").as_deref(),
        Some("/srv/Corp")
    );
    assert_ne!(
        policy.folder_name("/srv/Corp"),
        policy.folder_name("/srv/corp")
    );
    assert_eq!(
        policy.folder_name("\\\\?\\C:\\Corp"),
        policy.folder_name("C:/Corp")
    );
}

#[test]
fn different_folders_have_different_names() {
    let folders = [
        "C:/",
        "C:/corp",
        "C:/corp2",
        "C:/corp-old",
        "C:/corp.old",
        "C:/corp/app",
        "D:/corp",
        "/",
        "/corp",
        "/corp/app",
        "/c/corp",
        "\\\\server\\share",
        "\\\\?\\UNC\\server\\share",
    ];
    for (at, one) in folders.iter().enumerate() {
        for other in &folders[at + 1..] {
            let names = [one, other].map(|folder| defaults().folder_name(folder).unwrap());
            assert_ne!(names[0], names[1], "{one} and {other}");
        }
    }
}

#[test]
fn a_long_path_prefix_is_removed_only_before_a_drive_letter() {
    let listed = isolated("['C:/work/Acme']");
    for folder in ["\\\\?\\/:name", "\\\\?\\\\:name", "\\\\?\\1:\\name"] {
        assert!(listed.in_work_folder(folder), "{folder}");
        assert_eq!(listed.folder_name(folder), None, "{folder}");
    }
    assert!(!listed.in_work_folder("\\\\?\\D:\\name"));
    assert_eq!(
        listed.folder_name("\\\\?\\D:\\name").as_deref(),
        Some("d:/name")
    );
}

#[test]
fn a_folder_that_is_empty_or_not_absolute_has_no_name() {
    for folder in [
        "",
        "  ",
        ".",
        "..",
        "dev",
        "./dev",
        "../dev",
        "C:",
        "C:dev",
        "C:/..",
        "/..",
        "\\\\?\\C:",
        "\\\\?\\C:dev",
        "\\\\?\\C:\\..",
    ] {
        for policy in [defaults(), case_sensitive()] {
            assert_eq!(policy.folder_name(folder), None, "{folder}");
        }
    }
}

#[test]
fn other_case_spellings_of_a_folder_are_still_refused() {
    // Long s and final sigma only meet "s" and "σ" in uppercase.
    let policy = recording("deny", "['D:/sessions/κοσ']", "['C:/work/secrets']");
    for folder in [
        "C:/work/ſecrets",
        "C:/WORK/Secretſ/app",
        "/mnt/c/work/ſecrets:stream",
    ] {
        assert!(policy.in_work_folder(folder), "{folder}");
    }
    assert!(policy.drops_mention("see C:/work/ſecrets/a.txt"));
    assert_eq!(
        policy.capture_decision("D:/sessions/κος", "text"),
        dropped(DropReason::FolderNotAllowed)
    );
    assert_eq!(
        backup_at("C:/Users/ſomeone/b").check_backup_location("C:/Users/someone", "D:/v"),
        Err(BackupError::InsideProfile)
    );
}

#[test]
fn a_case_variant_never_widens_the_allow_list() {
    let policy = recording("allow", "['D:/dev/apps']", "[]");
    assert_eq!(
        policy.capture_decision("D:/dev/appſ", "text"),
        dropped(DropReason::FolderNotAllowed)
    );
}
