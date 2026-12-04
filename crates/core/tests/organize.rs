use std::path::Path;

use ads_contracts::{CommonTimestampV1, CommonUlidV1, RecordOrganizePlanV1};
use ads_core::organize::{
    ConsentError, Entry, EntryKind, OrganizePolicy, PlanError, PolicyError, executable,
    grant_consent, leave_dry_run, plan,
};

const ROOT: &str = "C:\\Users\\me\\Downloads";

fn id() -> CommonUlidV1 {
    CommonUlidV1::new("01JD0000000000000000000001").unwrap()
}

fn ts() -> CommonTimestampV1 {
    CommonTimestampV1::new("2026-12-03T12:00:00Z").unwrap()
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
        "images",
        "OTHER",
        ".ads-backup",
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
