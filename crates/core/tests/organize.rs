use std::path::Path;

use ads_contracts::{CommonTimestampV1, CommonUlidV1, RecordOrganizePlanV1};
use ads_core::gate::{AbsPath, GatePolicy, HostFacts, Protection};
use ads_core::organize::portable::{self, PortableError};
use ads_core::organize::{
    ConsentError, Entry, EntryKind, Fence, OrganizePolicy, PlanError, PolicyError, VerifyError,
    grant_consent, leave_dry_run, verify,
};

const ROOT: &str = "C:\\Users\\me\\Downloads";

fn id() -> CommonUlidV1 {
    CommonUlidV1::new("01JD0000000000000000000001").unwrap()
}

fn ts() -> CommonTimestampV1 {
    CommonTimestampV1::new("2026-12-03T12:00:00Z").unwrap()
}

/// A gate whose allowed roots hold the folders these tests plan for.
fn gate(user_home: &str) -> GatePolicy {
    let roots = if user_home.starts_with('/') {
        r#"["/home/me/inbox"]"#
    } else {
        r#"['C:\Users\me\Downloads', 'D:\inbox', 'D:\proj', 'D:\work']"#
    };
    let text = format!("allowed_roots = {roots}");
    GatePolicy::from_toml_str(&text, &HostFacts { user_home }).unwrap()
}

/// [`ads_core::organize::executable`] under the recommended policy and the gate of [`plan`].
fn executable(p: &RecordOrganizePlanV1) -> Vec<&ads_contracts::RecordOrganizePlanV1MovesItem> {
    let home = if p.root.as_str().starts_with('/') {
        "/home/me"
    } else {
        r"C:\Users\me"
    };
    let gate = gate(home);
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    ads_core::organize::executable(p, &OrganizePolicy::recommended(), &fence)
        .expect("the plan verifies")
}

/// [`ads_core::organize::plan`] for a user whose home matches the style of `root`.
fn plan(
    policy: &OrganizePolicy,
    root: &str,
    plan_id: CommonUlidV1,
    created_at: CommonTimestampV1,
    entries: &[Entry],
) -> Result<RecordOrganizePlanV1, PlanError> {
    let home = if root.starts_with('/') {
        "/home/me"
    } else {
        r"C:\Users\me"
    };
    let gate = gate(home);
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    ads_core::organize::plan(policy, &fence, root, plan_id, created_at, entries)
}

fn entry(name: &str, kind: EntryKind) -> Entry {
    Entry {
        name: name.to_owned(),
        kind,
    }
}

fn file(name: &str) -> Entry {
    entry(name, EntryKind::File)
}

fn make(entries: &[Entry]) -> RecordOrganizePlanV1 {
    plan(&OrganizePolicy::recommended(), ROOT, id(), ts(), entries).unwrap()
}

fn sources(p: &RecordOrganizePlanV1) -> Vec<&str> {
    p.moves
        .as_slice()
        .iter()
        .map(|m| m.source.as_str())
        .collect()
}

fn within(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\\')
        && !rel.contains(':')
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

#[test]
fn recommended_policy_is_a_dry_run() {
    assert!(OrganizePolicy::recommended().dry_run());
    let p = make(&[file("a.jpg")]);
    assert!(p.dry_run);
}

#[test]
fn plans_by_category_with_backup_per_item() {
    let p = make(&[
        file("Photo.JPG"),
        file("notes.txt"),
        file("data.bin"),
        file("noext"),
    ]);
    let by: Vec<_> = p
        .moves
        .as_slice()
        .iter()
        .map(|m| (m.source.as_str(), m.destination.as_str(), m.backup.as_str()))
        .collect();
    assert_eq!(
        by,
        [
            (
                "Photo.JPG",
                "images/Photo.JPG",
                ".ads-backup/01JD0000000000000000000001/Photo.JPG"
            ),
            (
                "data.bin",
                "other/data.bin",
                ".ads-backup/01JD0000000000000000000001/data.bin"
            ),
            (
                "noext",
                "other/noext",
                ".ads-backup/01JD0000000000000000000001/noext"
            ),
            (
                "notes.txt",
                "documents/notes.txt",
                ".ads-backup/01JD0000000000000000000001/notes.txt"
            ),
        ]
    );
}

#[test]
fn output_does_not_depend_on_listing_order() {
    let a = make(&[file("a.jpg"), file("b.pdf"), file("c.mp3")]);
    let b = make(&[file("c.mp3"), file("a.jpg"), file("b.pdf")]);
    assert_eq!(a, b);
}

#[test]
fn nothing_is_planned_outside_the_chosen_folder() {
    let names = [
        "a.jpg",
        "report final.pdf",
        ".hidden",
        "..x",
        "x..",
        "COM1.txt",
        "nul",
        "a~1.txt",
        "caf\u{e9}.png",
        "trailing.",
        "trailing ",
        "100%.txt",
        "$HOME.txt",
        "~tmp.txt",
        "a*b.jpg",
    ];
    let entries: Vec<_> = names.iter().map(|n| file(n)).collect();
    let p = make(&entries);
    for m in p.moves.as_slice() {
        for rel in [
            m.destination.as_str(),
            m.backup.as_str(),
            m.source.as_str(),
            m.category.as_str(),
        ] {
            assert!(within(rel), "{rel}");
        }
        assert!(m.destination.as_str().ends_with(&format!("/{}", m.source)));
        assert!(m.backup.as_str().ends_with(&format!("/{}", m.source)));
        assert!(
            m.backup
                .as_str()
                .starts_with(".ads-backup/01JD0000000000000000000001/")
        );
    }
    assert_eq!(
        p.moves.as_slice().len() + p.skipped.as_slice().len(),
        names.len()
    );
    assert_eq!(p.root.as_str(), ROOT);
    let skipped: Vec<_> = p
        .skipped
        .as_slice()
        .iter()
        .map(|s| (s.name.as_str(), s.reason.as_str()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("$HOME.txt", "unsafe_name"),
            ("..x", "hidden"),
            (".hidden", "hidden"),
            ("100%.txt", "unsafe_name"),
            ("COM1.txt", "unsafe_name"),
            ("a*b.jpg", "unsafe_name"),
            ("a~1.txt", "unsafe_name"),
            ("nul", "unsafe_name"),
            ("trailing ", "unsafe_name"),
            ("trailing.", "unsafe_name"),
            ("x..", "unsafe_name"),
            ("~tmp.txt", "unsafe_name"),
        ]
    );
}

#[test]
fn names_that_clash_with_target_folders_or_each_other_are_skipped() {
    let p = make(&[
        file("images"),
        file("Other"),
        file(".ads-backup"),
        file("a.jpg"),
        file("A.JPG"),
    ]);
    assert!(p.moves.as_slice().is_empty());
    assert_eq!(p.skipped.as_slice().len(), 5);
}

#[test]
fn conflicting_names_are_skipped_in_either_listing_order() {
    for entries in [
        [file("a.jpg"), file("A.JPG")],
        [file("A.JPG"), file("a.jpg")],
    ] {
        let p = make(&entries);
        assert!(p.moves.as_slice().is_empty());
        assert_eq!(
            p.skipped
                .as_slice()
                .iter()
                .map(|s| s.reason.as_str())
                .collect::<Vec<_>>(),
            ["name_conflict", "name_conflict"]
        );
    }
}

#[test]
fn hidden_files_follow_the_policy() {
    assert_eq!(sources(&make(&[file(".env.txt")])), Vec::<&str>::new());
    let text =
        ads_core::organize::DEFAULT_POLICY.replace("skip_hidden = true", "skip_hidden = false");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let p = plan(&policy, ROOT, id(), ts(), &[file(".env.txt")]).unwrap();
    assert_eq!(sources(&p), [".env.txt"]);
}

#[test]
fn symlinks_folders_and_special_entries_are_never_moved() {
    let p = make(&[
        entry("link.jpg", EntryKind::Symlink),
        entry("dir.pdf", EntryKind::Directory),
        entry("pipe.txt", EntryKind::Other),
        file("ok.jpg"),
    ]);
    assert_eq!(sources(&p), ["ok.jpg"]);
    let reasons: Vec<_> = p
        .skipped
        .as_slice()
        .iter()
        .map(|s| (s.name.as_str(), s.reason.as_str()))
        .collect();
    assert_eq!(
        reasons,
        [
            ("dir.pdf", "directory"),
            ("link.jpg", "symlink"),
            ("pipe.txt", "special")
        ]
    );
    let p = leave_dry_run(p).unwrap();
    let p = grant_consent(&p, &["ok.jpg"]).unwrap();
    assert!(matches!(
        grant_consent(&p, &["link.jpg"]),
        Err(ConsentError::UnknownItem(_))
    ));
    assert_eq!(executable(&p).len(), 1);
}

#[test]
fn escaping_names_refuse_the_whole_listing() {
    for bad in [
        "",
        ".",
        "..",
        "../x",
        "..\\x",
        "a/b",
        "a\\b",
        "/etc/passwd",
        "C:\\x",
        "x/..",
        "a\u{0}b",
        "a\nb",
    ] {
        let r = plan(
            &OrganizePolicy::recommended(),
            ROOT,
            id(),
            ts(),
            &[file("fine.jpg"), file(bad)],
        );
        assert!(
            matches!(r, Err(PlanError::InvalidName { index: 1 })),
            "{bad:?}"
        );
    }
}

#[test]
fn escaping_roots_are_refused() {
    let policy = OrganizePolicy::recommended();
    for bad in [
        "C:\\Users\\me\\..\\other",
        "/home/me/../other",
        "..",
        "relative/dir",
        "",
        "~",
        "%USERPROFILE%\\x",
        "$HOME/x",
        "\\\\server\\share\\x",
        "C:\\dir\\*",
    ] {
        assert!(
            matches!(plan(&policy, bad, id(), ts(), &[]), Err(PlanError::Root(_))),
            "{bad:?}"
        );
    }
    for root in ["C:\\", "/"] {
        assert!(matches!(
            plan(&policy, root, id(), ts(), &[]),
            Err(PlanError::RootIsFilesystemRoot)
        ));
    }
}

#[test]
fn oversized_listing_is_refused_whole() {
    let text = ads_core::organize::DEFAULT_POLICY.replace("max_entries = 10000", "max_entries = 2");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let r = plan(
        &policy,
        ROOT,
        id(),
        ts(),
        &[file("a"), file("b"), file("c")],
    );
    assert!(matches!(
        r,
        Err(PlanError::TooManyEntries { found: 3, limit: 2 })
    ));
}

#[test]
fn every_item_starts_without_consent_and_nothing_is_executable() {
    let p = make(&[file("a.jpg"), file("b.pdf")]);
    assert!(p.moves.as_slice().iter().all(|m| !m.consent));
    assert!(executable(&p).is_empty());
    let p = leave_dry_run(p).unwrap();
    assert!(!p.dry_run);
    assert!(p.moves.as_slice().iter().all(|m| !m.consent));
    assert!(executable(&p).is_empty());
}

#[test]
fn consent_is_refused_during_the_dry_run() {
    let p = make(&[file("a.jpg")]);
    assert!(matches!(
        grant_consent(&p, &["a.jpg"]),
        Err(ConsentError::DryRun)
    ));
    assert!(executable(&p).is_empty());
}

#[test]
fn consent_is_given_per_item() {
    let p = leave_dry_run(make(&[file("a.jpg"), file("b.pdf"), file("c.mp3")])).unwrap();
    let granted = grant_consent(&p, &["b.pdf"]).unwrap();
    let ready: Vec<_> = executable(&granted)
        .iter()
        .map(|m| m.source.as_str())
        .collect();
    assert_eq!(ready, ["b.pdf"]);
    assert!(executable(&p).is_empty(), "the given plan is not changed");
    let more = grant_consent(&granted, &["a.jpg"]).unwrap();
    assert_eq!(executable(&more).len(), 2);
}

#[test]
fn an_unknown_item_grants_nothing() {
    let p = leave_dry_run(make(&[file("a.jpg"), file("b.pdf")])).unwrap();
    let r = grant_consent(&p, &["a.jpg", "missing.jpg"]);
    assert!(matches!(r, Err(ConsentError::UnknownItem(n)) if n == "missing.jpg"));
    assert!(executable(&p).is_empty());
}

#[test]
fn a_policy_that_starts_outside_the_dry_run_still_needs_consent() {
    let text = ads_core::organize::DEFAULT_POLICY.replace("dry_run = true", "dry_run = false");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let p = plan(&policy, ROOT, id(), ts(), &[file("a.jpg")]).unwrap();
    assert!(!p.dry_run);
    assert!(executable(&p).is_empty());
}

#[test]
fn posix_root_plans_the_same_way() {
    let p = plan(
        &OrganizePolicy::recommended(),
        "/home/me//inbox/",
        id(),
        ts(),
        &[file("a.jpg")],
    )
    .unwrap();
    assert_eq!(p.root.as_str(), "/home/me/inbox");
    assert_eq!(sources(&p), ["a.jpg"]);
}

#[test]
fn policy_refuses_unsafe_or_ambiguous_settings() {
    let base = ads_core::organize::DEFAULT_POLICY;
    for bad in [
        "C:x", "a:b", "nul", "CON", "x.", "PROGRA~1", "$HOME", "~x", "a*",
    ] {
        let setting = format!("other_folder = \"{bad}\"");
        let text = base.replace("other_folder = \"other\"", &setting);
        let e = OrganizePolicy::parse(&text).unwrap_err();
        assert!(matches!(e, PolicyError::FolderName(_)), "{bad}: {e}");
    }
    let cases = [
        (
            base.replace("backup_dir = \".ads-backup\"", "backup_dir = \"../x\""),
            "folder",
        ),
        (
            base.replace("backup_dir = \".ads-backup\"", "backup_dir = \"a/b\""),
            "folder",
        ),
        (
            base.replace("backup_dir = \".ads-backup\"", "backup_dir = \"images\""),
            "clash",
        ),
        (
            base.replace("other_folder = \"other\"", "other_folder = \"IMAGES\""),
            "clash",
        ),
        (
            base.replace("max_entries = 10000", "max_entries = 10001"),
            "max",
        ),
        (
            base.replace("max_entries = 10000", "max_entries = 0"),
            "max",
        ),
        (base.replace("\"jpg\", ", "\"jpg\", \"pdf\", "), "dup"),
        (base.replace("\"jpg\", ", "\"\", "), "empty"),
        (format!("{base}\nsurprise = 1\n"), "syntax"),
        (base.replace("dry_run = true\n", ""), "syntax"),
    ];
    for (text, what) in cases {
        let e = OrganizePolicy::parse(&text).unwrap_err();
        let ok = match what {
            "folder" => matches!(e, PolicyError::FolderName(_)),
            "clash" => matches!(e, PolicyError::FolderClash(_)),
            "max" => matches!(e, PolicyError::MaxEntries(_)),
            "dup" => matches!(e, PolicyError::DuplicateExtension(_)),
            "empty" => matches!(e, PolicyError::EmptyExtension(_)),
            _ => matches!(e, PolicyError::Syntax(_)),
        };
        assert!(ok, "{what}: {e}");
    }
}

#[test]
fn policy_accepts_folder_names_the_planner_can_contractually_use() {
    let text = ads_core::organize::DEFAULT_POLICY
        .replace("other_folder = \"other\"", "other_folder = \"work files\"");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let p = plan(&policy, ROOT, id(), ts(), &[file("notes.bin")]).unwrap();
    assert_eq!(
        p.moves.as_slice()[0].destination.as_str(),
        "work files/notes.bin"
    );
}

fn golden(name: &str) -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/golden/record.organize-plan.v1/valid")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn planner_output_matches_the_golden_file() {
    let p = make(&[file("photo.jpg"), entry("link.lnk", EntryKind::Symlink)]);
    assert_eq!(serde_json::to_value(&p).unwrap(), golden("01-dry-run.json"));
}

#[test]
fn consented_plan_matches_the_golden_file() {
    let policy = OrganizePolicy::recommended();
    let id = CommonUlidV1::new("01JD0000000000000000000002").unwrap();
    let at = CommonTimestampV1::new("2026-12-03T12:05:00Z").unwrap();
    let entries = [file("report final.pdf"), file("song.mp3")];
    let p = plan(&policy, "/home/me/inbox", id, at, &entries).unwrap();
    let p = grant_consent(&leave_dry_run(p).unwrap(), &["report final.pdf"]).unwrap();
    assert_eq!(
        serde_json::to_value(&p).unwrap(),
        golden("02-consented.json")
    );
}

#[test]
fn no_move_goes_into_a_target_folder_that_is_not_a_directory() {
    for kind in [EntryKind::Symlink, EntryKind::File, EntryKind::Other] {
        let p = make(&[entry("Images", kind), file("a.jpg"), file("b.pdf")]);
        assert_eq!(sources(&p), ["b.pdf"], "{kind:?}");
        let p = make(&[entry("other", kind), file("noext"), file("b.pdf")]);
        assert_eq!(sources(&p), ["b.pdf"], "{kind:?}");
        let p = make(&[entry(".ads-backup", kind), file("a.jpg"), file("b.pdf")]);
        assert_eq!(sources(&p), Vec::<&str>::new(), "{kind:?}");
    }
    let p = make(&[
        entry("images", EntryKind::Directory),
        entry(".ads-backup", EntryKind::Directory),
        file("a.jpg"),
    ]);
    assert_eq!(sources(&p), ["a.jpg"]);
}

#[test]
fn contract_paths_refuse_colons() {
    use ads_contracts::{RecordOrganizePlanV1EntryName, RecordOrganizePlanV1EntryPath};
    for bad in ["D:x/a.jpg", ":", "images/a.jpg:s", "D:/x"] {
        assert!(RecordOrganizePlanV1EntryPath::new(bad).is_err(), "{bad}");
    }
    for bad in [":", "D:x", "a.jpg:s"] {
        assert!(RecordOrganizePlanV1EntryName::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn denied_and_cli_config_folders_are_refused() {
    let policy = OrganizePolicy::recommended();
    let refused = |root: &str, listing: &[Entry]| plan(&policy, root, id(), ts(), listing);
    for bad in [
        r"C:\Users\me",
        r"C:\Users",
        r"C:\Windows",
        r"C:\Windows\System32",
        r"C:\Users\other",
        "/etc",
        "/home/me",
    ] {
        let r = refused(bad, &[file("a.jpg")]);
        assert!(matches!(r, Err(PlanError::RootProtected(_))), "{bad}");
    }
    for bad in [
        r"C:\Users\me\.codex",
        r"C:\Users\me\.Claude\projects",
        r"D:\work\.gemini",
        "/home/me/.qwen",
        "/home/me/.copilot/logs",
    ] {
        let r = refused(bad, &[file("auth.json")]);
        assert!(matches!(r, Err(PlanError::RootIsCliConfig)), "{bad}");
    }
    for (root, listed) in [
        (r"D:\work\repo", entry(".git", EntryKind::Directory)),
        (r"D:\work\tree", file(".GIT")),
        (r"D:\work\repo\.git\hooks", file("a.jpg")),
    ] {
        let r = refused(root, &[listed]);
        assert!(matches!(r, Err(PlanError::RootIsRepository)), "{root}");
    }
}

#[test]
fn configured_profiles_and_product_paths_are_refused() {
    let policy = OrganizePolicy::recommended();
    let abs = |raw: &str| AbsPath::parse(raw).unwrap();
    let gate = gate(r"C:\Users\me").with_product_paths([abs(r"D:\product\state")]);
    let profiles = [abs(r"D:\profiles\main")];
    let fence = Fence {
        gate: &gate,
        cli_profiles: &profiles,
    };
    let run =
        |root: &str| ads_core::organize::plan(&policy, &fence, root, id(), ts(), &[file("a.jpg")]);
    for bad in [r"D:\profiles\main", r"d:\Profiles\MAIN\sub", r"D:\profiles"] {
        let r = run(bad);
        assert!(matches!(r, Err(PlanError::RootIsCliConfig)), "{bad}");
    }
    for bad in [r"D:\product\state", r"D:\product"] {
        let r = run(bad);
        assert!(
            matches!(r, Err(PlanError::RootProtected(Protection::ProductData))),
            "{bad}"
        );
    }
    assert!(run(r"D:\inbox").is_ok());
}

#[test]
fn a_root_is_judged_by_its_text_before_any_listing() {
    use ads_core::organize::admit_root;
    let policy = OrganizePolicy::recommended();
    let abs = |raw: &str| AbsPath::parse(raw).unwrap();
    let gate = gate(r"C:\Users\me").with_product_paths([abs(r"D:\product\state")]);
    let profiles = [abs(r"D:\profiles\main")];
    let fence = Fence {
        gate: &gate,
        cli_profiles: &profiles,
    };
    let admit = |root: &str| admit_root(&policy, &fence, root);
    for bad in [r"D:\profiles\main\sub", r"D:\work\.codex-work"] {
        assert!(
            matches!(admit(bad), Err(PlanError::RootIsCliConfig)),
            "{bad}"
        );
    }
    assert!(matches!(
        admit(r"D:\product\state"),
        Err(PlanError::RootProtected(Protection::ProductData))
    ));
    assert!(matches!(
        admit(r"D:\work\repo\.git"),
        Err(PlanError::RootIsRepository)
    ));
    assert!(matches!(
        admit(r"E:\elsewhere"),
        Err(PlanError::RootOutsideAllowedRoots)
    ));
    assert!(matches!(admit(r"D:\work\..\x"), Err(PlanError::Root(_))));
    assert_eq!(admit(r"D:\inbox").unwrap().to_string(), r"D:\inbox");
    // Only a listing can show these: the root passes here and the plan refuses it.
    assert!(admit(r"D:\work\tree").is_ok());
    let listed = ads_core::organize::plan(
        &policy,
        &fence,
        r"D:\work\tree",
        id(),
        ts(),
        &[file("auth.json")],
    );
    assert!(matches!(listed, Err(PlanError::RootIsCliConfig)));
}

#[test]
fn a_posix_name_with_a_colon_refuses_the_listing() {
    let policy = OrganizePolicy::recommended();
    let r = plan(&policy, "/home/me/inbox", id(), ts(), &[file("10:30.txt")]);
    assert!(matches!(r, Err(PlanError::InvalidName { index: 0 })));
}

#[test]
fn contract_paths_refuse_windows_aliases() {
    use ads_contracts::{RecordOrganizePlanV1EntryName, RecordOrganizePlanV1EntryPath};
    for bad in [
        ".. ",
        "... ",
        ". ",
        "x.",
        "x ",
        "CON",
        "nul.txt",
        "COM1 .log",
        "a~1",
        "A~12.txt",
        "a\u{85}b",
    ] {
        assert!(RecordOrganizePlanV1EntryName::new(bad).is_err(), "{bad:?}");
        for path in [bad.to_owned(), format!("{bad}/a"), format!("images/{bad}")] {
            assert!(
                RecordOrganizePlanV1EntryPath::new(path.as_str()).is_err(),
                "{path:?}"
            );
        }
    }
    for good in ["console", "COM10", "my.NUL", "v~1x", "..x", " a", "a b.txt"] {
        assert!(RecordOrganizePlanV1EntryName::new(good).is_ok(), "{good:?}");
    }
}

#[test]
fn windows_aliases_are_skipped_under_a_posix_root_too() {
    let names = ["CON", "x.", "x ", "a~1", ".. "];
    let entries: Vec<_> = names.iter().map(|n| file(n)).collect();
    let policy = OrganizePolicy::recommended();
    let p = plan(&policy, "/home/me/inbox", id(), ts(), &entries).unwrap();
    assert!(p.moves.as_slice().is_empty());
    assert_eq!(p.skipped.as_slice().len(), names.len());
}

#[test]
fn a_tampered_record_runs_nothing() {
    let consented = grant_consent(&leave_dry_run(make(&[file("a.jpg")])).unwrap(), &["a.jpg"]);
    let good = serde_json::to_value(consented.unwrap()).unwrap();
    let mut accepted = Vec::new();
    for (pointer, value) in [
        ("/root", r"C:\Users\me"),
        ("/root", r"C:\Users\me\AppData\Roaming\App"),
        ("/moves/0/destination", "images/b.jpg"),
        ("/moves/0/destination", "elsewhere/a.jpg"),
        ("/moves/0/category", "audio"),
        (
            "/moves/0/backup",
            ".ads-backup/01JD0000000000000000000002/a.jpg",
        ),
        ("/moves/0/source", "b.jpg"),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(pointer).unwrap() = value.into();
        let bad: RecordOrganizePlanV1 = serde_json::from_value(bad).unwrap();
        let gate = gate(r"C:\Users\me");
        let fence = Fence {
            gate: &gate,
            cli_profiles: &[],
        };
        let policy = OrganizePolicy::recommended();
        let ready = ads_core::organize::executable(&bad, &policy, &fence);
        if !ready.unwrap_or_default().is_empty() {
            accepted.push((pointer, value));
        }
    }
    assert_eq!(accepted, Vec::<(&str, &str)>::new());
}

#[test]
fn backup_quarantine_and_unlisted_folders_are_refused() {
    let policy = OrganizePolicy::recommended();
    let mut accepted = Vec::new();
    for bad in [
        r"D:\inbox\.ads-backup",
        r"D:\inbox\.ads-backup\01JD0000000000000000000001",
        r"D:\proj\.ads\quarantine",
        r"D:\proj\.ADS\Quarantine\0123",
        r"C:\Users\me\AppData\Roaming\App",
    ] {
        if plan(&policy, bad, id(), ts(), &[file("a.jpg")]).is_ok() {
            accepted.push(bad);
        }
    }
    assert_eq!(accepted, Vec::<&str>::new());
}

#[test]
fn renamed_cli_profiles_and_credential_files_are_refused() {
    let policy = OrganizePolicy::recommended();
    for (root, name) in [
        (r"C:\Users\me\Downloads\.claude-alt", "a.jpg"),
        (r"C:\Users\me\Downloads\.codex-work\x", "a.jpg"),
        (ROOT, "auth.json"),
        (ROOT, "OAuth_Creds.json"),
    ] {
        let r = plan(&policy, root, id(), ts(), &[file(name)]);
        assert!(
            matches!(r, Err(PlanError::RootIsCliConfig)),
            "{root} {name}"
        );
    }
}

#[test]
fn verify_names_what_it_refuses() {
    let policy = OrganizePolicy::recommended();
    let p = make(&[file("a.jpg"), file("b.pdf")]);
    let work = gate(r"C:\Users\me").with_work_roots(vec![AbsPath::parse(ROOT).unwrap()]);
    let bare = GatePolicy::defaults(&HostFacts {
        user_home: r"C:\Users\me",
    })
    .unwrap();
    let fence = |gate| Fence {
        gate,
        cli_profiles: &[],
    };
    assert!(verify(&p, &policy, &fence(&work)).is_ok());
    assert!(matches!(
        verify(&p, &policy, &fence(&bare)),
        Err(VerifyError::Root(PlanError::RootOutsideAllowedRoots))
    ));
    let in_work_root = bare
        .clone()
        .with_work_roots(vec![AbsPath::parse(ROOT).unwrap()]);
    assert!(verify(&p, &policy, &fence(&in_work_root)).is_ok());
    let mut twice = serde_json::to_value(&p).unwrap();
    twice["moves"][1] = twice["moves"][0].clone();
    let twice: RecordOrganizePlanV1 = serde_json::from_value(twice).unwrap();
    assert!(matches!(
        verify(&twice, &policy, &fence(&work)),
        Err(VerifyError::Move { index: 1 })
    ));
}

#[test]
fn verify_refuses_a_source_the_planner_never_moves() {
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    for (source, category) in [
        ("auth.json", "other"),
        (".env.txt", "documents"),
        ("images", "other"),
        ("100%.txt", "documents"),
    ] {
        let mut record = serde_json::to_value(make(&[file("a.jpg")])).unwrap();
        record["dry_run"] = false.into();
        record["moves"][0] = serde_json::json!({
            "source": source,
            "destination": format!("{category}/{source}"),
            "backup": format!(".ads-backup/01JD0000000000000000000001/{source}"),
            "category": category,
            "consent": true,
        });
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        let r = verify(&record, &OrganizePolicy::recommended(), &fence);
        assert!(matches!(r, Err(VerifyError::Move { index: 0 })), "{source}");
    }
}

// A dotless i (U+0131) differs from "i" in lower case only; a sharp s (U+00DF) is "SS" in upper.
#[test]
fn listed_names_equal_in_upper_case_conflict() {
    let p = make(&[file("stra\u{df}e.txt"), file("STRASSE.txt")]);
    assert_eq!(sources(&p), Vec::<&str>::new());
    assert!(
        p.skipped
            .as_slice()
            .iter()
            .all(|s| s.reason.as_str() == "name_conflict")
    );
}

#[test]
fn target_folder_names_equal_in_upper_case_are_reserved() {
    for kind in [EntryKind::File, EntryKind::Symlink, EntryKind::Other] {
        let p = make(&[entry("\u{131}mages", kind), file("a.jpg"), file("b.pdf")]);
        assert_eq!(sources(&p), ["b.pdf"], "{kind:?}");
    }
}

#[test]
fn verify_compares_names_in_either_case() {
    let policy = OrganizePolicy::recommended();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let item = |source: &str, category: &str| {
        serde_json::json!({
            "source": source,
            "destination": format!("{category}/{source}"),
            "backup": format!(".ads-backup/01JD0000000000000000000001/{source}"),
            "category": category,
            "consent": true,
        })
    };
    for (moves, refused) in [
        (vec![item("\u{131}mages", "other")], 0),
        (
            vec![
                item("stra\u{df}e.txt", "documents"),
                item("STRASSE.txt", "documents"),
            ],
            1,
        ),
    ] {
        let mut record = serde_json::to_value(make(&[file("a.jpg")])).unwrap();
        record["dry_run"] = false.into();
        record["moves"] = moves.into();
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        let r = verify(&record, &policy, &fence);
        assert!(
            matches!(r, Err(VerifyError::Move { index }) if index == refused),
            "{refused}: {r:?}"
        );
    }
}

#[test]
fn policy_folders_equal_in_upper_case_clash() {
    let text = ads_core::organize::DEFAULT_POLICY.replace(
        "other_folder = \"other\"",
        "other_folder = \"\u{131}mages\"",
    );
    let r = OrganizePolicy::parse(&text);
    assert!(matches!(r, Err(PolicyError::FolderClash(_))), "{r:?}");
}

#[test]
fn verify_and_executable_refuse_git_source_even_when_hidden_files_are_allowed() {
    let text =
        ads_core::organize::DEFAULT_POLICY.replace("skip_hidden = true", "skip_hidden = false");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    for source in [".git", ".GIT"] {
        let mut record = serde_json::to_value(make(&[file("a.jpg")])).unwrap();
        record["dry_run"] = false.into();
        record["moves"][0] = serde_json::json!({
            "source": source,
            "destination": format!("other/{source}"),
            "backup": format!(".ads-backup/01JD0000000000000000000001/{source}"),
            "category": "other",
            "consent": true,
        });
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        let v = verify(&record, &policy, &fence);
        assert!(
            matches!(v, Err(VerifyError::Root(PlanError::RootIsRepository))),
            "{source}: {v:?}"
        );
        let e = ads_core::organize::executable(&record, &policy, &fence);
        assert!(
            matches!(e, Err(VerifyError::Root(PlanError::RootIsRepository))),
            "{source}: {e:?}"
        );
    }
}

#[test]
fn verify_refuses_repository_and_credential_names_in_skipped_entries() {
    let policy = OrganizePolicy::recommended();
    let gate = gate("/home/me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let planned = plan(
        &policy,
        "/home/me/inbox",
        id(),
        ts(),
        &[file("a.jpg"), entry("sub", EntryKind::Directory)],
    )
    .unwrap();
    let results = [".GIT", "Auth.JSON"].map(|name| {
        let mut record = serde_json::to_value(&planned).unwrap();
        record["skipped"][0]["name"] = name.into();
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        verify(&record, &policy, &fence)
    });
    assert!(
        matches!(
            results,
            [
                Err(VerifyError::Root(PlanError::RootIsRepository)),
                Err(VerifyError::Root(PlanError::RootIsCliConfig)),
            ]
        ),
        "{results:?}"
    );
}

#[test]
fn verify_and_executable_refuse_plans_exceeding_max_entries() {
    let text = ads_core::organize::DEFAULT_POLICY.replace("max_entries = 10000", "max_entries = 2");
    let policy = OrganizePolicy::parse(&text).unwrap();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };

    let at_limit = make(&[file("a.jpg"), entry("sub", EntryKind::Directory)]);
    assert!(verify(&at_limit, &policy, &fence).is_ok());

    let three_moves = leave_dry_run(make(&[file("a.jpg"), file("b.jpg"), file("c.jpg")])).unwrap();
    let three_moves = grant_consent(&three_moves, &["a.jpg", "b.jpg", "c.jpg"]).unwrap();
    assert!(matches!(
        verify(&three_moves, &policy, &fence),
        Err(VerifyError::Root(PlanError::TooManyEntries {
            found: 3,
            limit: 2
        }))
    ));
    assert!(matches!(
        ads_core::organize::executable(&three_moves, &policy, &fence),
        Err(VerifyError::Root(PlanError::TooManyEntries {
            found: 3,
            limit: 2
        }))
    ));

    let moves_plus_skipped = leave_dry_run(make(&[
        file("a.jpg"),
        file("b.jpg"),
        entry("sub", EntryKind::Directory),
    ]))
    .unwrap();
    let moves_plus_skipped = grant_consent(&moves_plus_skipped, &["a.jpg", "b.jpg"]).unwrap();
    assert!(matches!(
        verify(&moves_plus_skipped, &policy, &fence),
        Err(VerifyError::Root(PlanError::TooManyEntries {
            found: 3,
            limit: 2
        }))
    ));
    assert!(matches!(
        ads_core::organize::executable(&moves_plus_skipped, &policy, &fence),
        Err(VerifyError::Root(PlanError::TooManyEntries {
            found: 3,
            limit: 2
        }))
    ));
}

#[test]
fn verify_accepts_exactly_max_entries_and_refuses_one_more() {
    let policy = OrganizePolicy::recommended();
    let limit = 10_000;
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let entries: Vec<Entry> = (0..limit).map(|i| file(&format!("f{i}.jpg"))).collect();
    let at_limit = make(&entries);
    assert_eq!(at_limit.moves.as_slice().len(), limit);
    assert!(verify(&at_limit, &policy, &fence).is_ok());

    let mut record = serde_json::to_value(&at_limit).unwrap();
    record["skipped"] = serde_json::json!([{ "name": "extra", "reason": "directory" }]);
    let over: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
    assert!(matches!(
        verify(&over, &policy, &fence),
        Err(VerifyError::Root(PlanError::TooManyEntries { found, limit: l }))
            if found == limit + 1 && l == limit
    ));
}

#[test]
fn policy_refuses_repository_and_cli_config_folder_names() {
    let base = ads_core::organize::DEFAULT_POLICY;
    let other = |name: &str| {
        base.replace(
            "other_folder = \"other\"",
            &format!("other_folder = \"{name}\""),
        )
    };
    let backup = |name: &str| {
        base.replace(
            "backup_dir = \".ads-backup\"",
            &format!("backup_dir = \"{name}\""),
        )
    };
    let category = |name: &str| format!("{base}\"{name}\" = [\"cfg\"]\n");
    for text in [
        other(".git"),
        other(".GIT"),
        backup(".git"),
        category(".git"),
        other(".claude"),
        backup(".Codex"),
        category(".claude"),
        category(".gemini-work"),
        other(".copilot"),
        backup(".qwen"),
    ] {
        let e = OrganizePolicy::parse(&text).unwrap_err();
        assert!(matches!(e, PolicyError::FolderName(_)), "{e}");
    }
    for name in ["git", "claude", "my.codex", ".github"] {
        assert!(OrganizePolicy::parse(&other(name)).is_ok(), "{name}");
    }
}

#[test]
fn policy_refuses_folder_names_that_would_refuse_the_folder_afterwards() {
    let base = ads_core::organize::DEFAULT_POLICY;
    for name in [
        "auth.json",
        "OAuth_Creds.JSON",
        ".credentials.json",
        ".claude.json",
    ] {
        // Once such a folder exists, its parent is refused as one that holds a CLI login.
        let organized = [entry(name, EntryKind::Directory), file("photo.jpg")];
        assert!(matches!(
            plan(&OrganizePolicy::recommended(), ROOT, id(), ts(), &organized),
            Err(PlanError::RootIsCliConfig)
        ));
        for text in [
            base.replace("\"other\"", &format!("\"{name}\"")),
            base.replace("\".ads-backup\"", &format!("\"{name}\"")),
            format!("{base}\"{name}\" = [\"cfg\"]\n"),
        ] {
            assert_eq!(
                OrganizePolicy::parse(&text),
                Err(PolicyError::FolderName(name.to_owned()))
            );
        }
    }
    let near = base.replace("\"other\"", "\"auth.json.old\"");
    assert!(OrganizePolicy::parse(&near).is_ok());
}

#[test]
fn no_target_folder_overlaps_a_quarantine() {
    let base = ads_core::organize::DEFAULT_POLICY;
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let judge = |root: &str, text: &str| {
        let policy = OrganizePolicy::parse(text).unwrap();
        let planned =
            ads_core::organize::plan(&policy, &fence, root, id(), ts(), &[file("photo.jpg")]);
        // A record made for another folder is judged by the same rule.
        let mut record = serde_json::to_value(make(&[])).unwrap();
        record["root"] = root.into();
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        (planned, verify(&record, &policy, &fence))
    };
    for (root, name) in [
        (r"D:\proj", ".ads"),
        (r"D:\proj", ".ADS"),
        (r"D:\proj\.ads", "quarantine"),
    ] {
        for text in [
            base.replace("\"other\"", &format!("\"{name}\"")),
            base.replace("\".ads-backup\"", &format!("\"{name}\"")),
            format!("{base}\"{name}\" = [\"cfg\"]\n"),
        ] {
            let (planned, verified) = judge(root, &text);
            assert!(
                matches!(planned, Err(PlanError::RootIsQuarantine)),
                "{root} {name}"
            );
            assert!(
                matches!(
                    verified,
                    Err(VerifyError::Root(PlanError::RootIsQuarantine))
                ),
                "{root} {name}"
            );
        }
    }
    for (root, name) in [(r"D:\proj", "quarantine"), (r"D:\proj", ".ads2")] {
        let (planned, verified) = judge(root, &base.replace("\"other\"", &format!("\"{name}\"")));
        assert!(planned.is_ok() && verified.is_ok(), "{root} {name}");
    }
}

#[test]
fn verify_refuses_a_move_into_a_folder_listed_as_not_a_directory() {
    let policy = OrganizePolicy::recommended();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let with_skipped = |skipped: serde_json::Value| {
        let mut record = serde_json::to_value(make(&[file("photo.jpg")])).unwrap();
        record["skipped"] = skipped;
        serde_json::from_value::<RecordOrganizePlanV1>(record).unwrap()
    };
    for (name, reason) in [
        ("images", "symlink"),
        ("Images", "special"),
        ("IMAGES", "name_conflict"),
        (".ads-backup", "hidden"),
        (".ADS-BACKUP", "symlink"),
    ] {
        let record = with_skipped(serde_json::json!([{ "name": name, "reason": reason }]));
        assert!(
            matches!(
                verify(&record, &policy, &fence),
                Err(VerifyError::Move { index: 0 })
            ),
            "{name} {reason}"
        );
    }
    let folder = with_skipped(serde_json::json!([{ "name": "images", "reason": "directory" }]));
    assert!(verify(&folder, &policy, &fence).is_ok());

    // Two folders that differ only in case are as ambiguous a target as a file under that name.
    let twins = make(&[
        entry("images", EntryKind::Directory),
        entry("IMAGES", EntryKind::Directory),
        file("photo.jpg"),
        file("notes.pdf"),
    ]);
    assert_eq!(sources(&twins), ["notes.pdf"]);
    assert!(verify(&twins, &policy, &fence).is_ok());
}

#[test]
fn verify_refuses_case_twin_folders_both_labelled_directory() {
    let policy = OrganizePolicy::recommended();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    let mut record = serde_json::to_value(make(&[file("photo.jpg")])).unwrap();
    record["skipped"] = serde_json::json!([
        { "name": "images", "reason": "directory" },
        { "name": "IMAGES", "reason": "directory" }
    ]);
    let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
    assert!(matches!(
        verify(&record, &policy, &fence),
        Err(VerifyError::Move { index: 0 })
    ));
    assert!(ads_core::organize::executable(&record, &policy, &fence).is_err());
}

#[test]
fn verify_refuses_a_move_whose_source_is_also_skipped() {
    let policy = OrganizePolicy::recommended();
    let gate = gate(r"C:\Users\me");
    let fence = Fence {
        gate: &gate,
        cli_profiles: &[],
    };
    for (name, reason) in [
        ("photo.jpg", "symlink"),
        ("PHOTO.JPG", "name_conflict"),
        ("Photo.jpg", "directory"),
    ] {
        let mut record =
            serde_json::to_value(make(&[file("photo.jpg"), file("notes.pdf")])).unwrap();
        record["skipped"] = serde_json::json!([{ "name": name, "reason": reason }]);
        let record: RecordOrganizePlanV1 = serde_json::from_value(record).unwrap();
        assert!(
            matches!(
                verify(&record, &policy, &fence),
                Err(VerifyError::Move { index: 1 })
            ),
            "{name} {reason}"
        );
    }
}

fn fenced<T>(run: impl FnOnce(&Fence<'_>) -> T) -> T {
    let gate = gate("C:\\Users\\me");
    run(&Fence {
        gate: &gate,
        cli_profiles: &[],
    })
}

#[test]
fn a_portable_record_keeps_only_approved_names_and_categories() {
    let policy = OrganizePolicy::recommended();
    let plan = make(&[file("photo.jpg"), file("notes.txt")]);
    let record = fenced(|f| portable::export(&plan, &policy, f, &["photo.jpg"])).unwrap();
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        serde_json::json!({"version": 1, "items": [{"source": "photo.jpg", "category": "images"}]})
    );
    assert!(matches!(
        fenced(|f| portable::export(&plan, &policy, f, &[])),
        Err(PortableError::NoApproval)
    ));
    assert!(matches!(
        fenced(|f| portable::export(&plan, &policy, f, &["other.txt"])),
        Err(PortableError::UnknownItem(_))
    ));
}

#[test]
fn matching_follows_the_category_and_case_parameter() {
    let record = serde_json::from_value(serde_json::json!({"version": 1, "items": [
        {"source": "Photo.JPG", "category": "images"},
        {"source": "notes.txt", "category": "archives"},
    ]}))
    .unwrap();
    let plan = make(&[file("photo.jpg"), file("notes.txt")]);

    let exact = portable::matching(&record, &plan, &OrganizePolicy::recommended());
    assert!(exact.approvable.is_empty());
    assert_eq!(exact.unmatched, ["Photo.JPG", "notes.txt"]);

    let loose = ads_core::organize::DEFAULT_POLICY
        .replace("portable_match_case = true", "portable_match_case = false");
    let loose = portable::matching(&record, &plan, &OrganizePolicy::parse(&loose).unwrap());
    assert_eq!(loose.approvable, ["photo.jpg"]);
    assert_eq!(loose.unmatched, ["notes.txt"]);
}

#[test]
fn matching_never_approves_a_source_that_collides_with_another_record_item() {
    let plan = make(&[file("photo.jpg")]);

    // The same source under two categories cannot probe which one the local plan picks.
    let record = serde_json::from_value(serde_json::json!({"version": 1, "items": [
        {"source": "photo.jpg", "category": "images"},
        {"source": "photo.jpg", "category": "archives"},
    ]}))
    .unwrap();
    let matched = portable::matching(&record, &plan, &OrganizePolicy::recommended());
    assert!(matched.approvable.is_empty());
    assert_eq!(matched.unmatched, ["photo.jpg", "photo.jpg"]);

    // Under loose case matching, case variants of one source collide the same way.
    let record = serde_json::from_value(serde_json::json!({"version": 1, "items": [
        {"source": "Photo.JPG", "category": "images"},
        {"source": "photo.jpg", "category": "images"},
    ]}))
    .unwrap();
    let loose = ads_core::organize::DEFAULT_POLICY
        .replace("portable_match_case = true", "portable_match_case = false");
    let matched = portable::matching(&record, &plan, &OrganizePolicy::parse(&loose).unwrap());
    assert!(matched.approvable.is_empty());
    assert_eq!(matched.unmatched, ["Photo.JPG", "photo.jpg"]);
}

#[test]
fn exported_rules_leave_out_machine_settings_and_refuse_unsafe_values() {
    use ads_core::organize::rules::{self, RulesError};

    let text = rules::render(&OrganizePolicy::recommended()).unwrap();
    let file: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(file["version"].as_integer(), Some(1));
    assert!(!file.contains_key("dry_run") && !file.contains_key("max_entries"));

    // The exported keys plus the machine settings are a policy with the same rules.
    let restored = format!("dry_run = true\nmax_entries = 10000\n{text}");
    let restored = OrganizePolicy::parse(&restored.replace("version = 1\n", "")).unwrap();
    assert_eq!(restored, OrganizePolicy::recommended());

    for (from, to) in [
        ("images =", "\"someone@example.com\" ="),
        // Assembled at build time so secret scanners see no token in the source.
        (
            "images =",
            concat!("ghp", "_0123456789abcdefghijklmnopqrstuvwxyz ="),
        ),
        ("\"heic\"", "\"token=hunter2hunter2\""),
    ] {
        let policy =
            OrganizePolicy::parse(&ads_core::organize::DEFAULT_POLICY.replace(from, to)).unwrap();
        assert_eq!(rules::render(&policy), Err(RulesError::Unsafe), "{to}");
    }
}

#[test]
fn imported_rules_keep_machine_settings_and_refuse_untrusted_values() {
    use ads_core::organize::rules::{self, RulesError};

    let local = OrganizePolicy::recommended();
    let text = rules::render(&local).unwrap();
    assert_eq!(rules::parse(text.as_bytes(), &local), Ok(local.clone()));

    let looser = text
        .replace("skip_hidden = true", "skip_hidden = false")
        .replace(".ads-backup", "elsewhere");
    assert_ne!(looser, text);
    assert_eq!(rules::parse(looser.as_bytes(), &local), Ok(local.clone()));

    let large = format!("{text}#{}", "x".repeat(rules::MAX_BYTES));
    for (file, error) in [
        (large, RulesError::TooLarge),
        (
            text.replace("version = 1", "version = 2"),
            RulesError::Version,
        ),
        (format!("dry_run = false\n{text}"), RulesError::Syntax),
        (format!("max_entries = 1\n{text}"), RulesError::Syntax),
        (text.replace("images =", "\"..\" ="), RulesError::Refused),
        (text.replace("images =", "\"a/b\" ="), RulesError::Refused),
        (text.replace("images =", "\"C:\" ="), RulesError::Refused),
        (text.replace("images =", "\".git\" ="), RulesError::Refused),
        (
            text.replace("images =", "\".claude\" ="),
            RulesError::Refused,
        ),
        (
            text.replace("images =", "\".ads-backup\" ="),
            RulesError::Refused,
        ),
        (
            text.replace("images =", "\"someone@example.com\" ="),
            RulesError::Unsafe,
        ),
        (text.replace("\"heic\"", "\"a/b\""), RulesError::Unsafe),
    ] {
        assert_ne!(file, text);
        assert_eq!(rules::parse(file.as_bytes(), &local), Err(error));
    }
    assert_eq!(rules::parse(&[0xff], &local), Err(RulesError::Syntax));
}
