//! How the folders of an event are judged against the policy.

mod common;

use ads_adapter_memory_import::rules::{LeftOut, Rules};
use common::{Fixture, JANUARY, KEEP, NO_FOLDER, OPEN, left_out, policy, project, records, rules};
use rusqlite::types::Value;
use std::collections::BTreeMap;

#[test]
fn an_event_that_cites_a_work_folder_does_not_take_its_session_along() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "before");
    fixture.event(OPEN, "user-prompt", "/corp/app", "in the title");
    fixture.event(OPEN, "post-tool-use", "shell", "cat \\\\corp\\\\app");
    fixture.event(OPEN, "user-prompt", "", "after /corporate");
    let records = records(&fixture.open(rules(&[])));
    let bodies: Vec<_> = records.iter().map(|record| record.body.as_str()).collect();
    assert_eq!(bodies, ["before", "after /corporate"]);
}

#[test]
fn a_session_without_folder_follows_the_policy_and_its_text_is_still_checked() {
    let mut fixture = Fixture::new();
    fixture.event(NO_FOLDER, "user-prompt", "", "kept");
    fixture.event(NO_FOLDER, "user-prompt", "", "see /corp/app");
    assert!(records(&fixture.open(rules(&[]))).is_empty());
    let source = fixture.open(rules(&[KEEP]));
    let kept = records(&source);
    assert_eq!(kept.len(), 1);
    let folder = kept[0].folder.as_deref();
    assert_eq!((kept[0].body.as_str(), folder), ("kept", Some("")));
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::CitesWorkFolder, 1)]));
}

#[test]
fn the_folder_of_the_project_is_judged_like_the_one_of_the_session() {
    let mut fixture = Fixture::new();
    for project in [1, 2] {
        fixture.event_at(project, OPEN, "user-prompt", JANUARY, "", "with");
        fixture.event_at(project, NO_FOLDER, "user-prompt", JANUARY, "", "without");
    }
    let folders = |changes: &[_]| {
        let source = fixture.open(rules(changes));
        let plan = source.plan().unwrap();
        let folders = records(&source).into_iter().map(|r| r.folder.unwrap());
        (project(&plan, "beta").left_out.clone(), folders.collect())
    };
    for (folder, reason) in [
        ("/corp/app", LeftOut::WorkFolder),
        ("/other/app", LeftOut::FolderNotAllowed),
        ("app", LeftOut::WorkFolder),
    ] {
        fixture.project_folder(2, folder.to_owned());
        let (left_out, kept): (_, Vec<_>) = folders(&[]);
        let expected = BTreeMap::from([(reason, 1), (LeftOut::FolderMissing, 1)]);
        assert_eq!((left_out, kept), (expected, vec!["/dev/alpha".into()]));
        // The project of the other two events has no folder.
        let (left_out, kept): (_, Vec<_>) = folders(&[KEEP]);
        assert_eq!(left_out, BTreeMap::from([(reason, 2)]));
        assert_eq!(kept, ["/dev/alpha", ""]);
    }
    // The record keeps the folder of the session.
    for folder in [
        Value::Null,
        String::new().into(),
        " ".to_owned().into(),
        "/dev/beta".to_owned().into(),
    ] {
        fixture.project_folder(2, folder);
        let (left_out, kept): (_, Vec<_>) = folders(&[KEEP]);
        assert!(left_out.is_empty());
        assert_eq!(kept, ["/dev/alpha", "", "/dev/alpha", ""]);
    }
    fixture.project_folder(2, vec![0xff]);
    let (left_out, _): (_, Vec<_>) = folders(&[]);
    assert_eq!(left_out, BTreeMap::from([(LeftOut::Unreadable, 2)]));
}

#[test]
fn the_case_of_a_drive_follows_the_policy_on_every_system() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "text");
    fixture.run("UPDATE sessions SET cwd = 'C:\\Dev\\mono\\app'");
    fixture.project_folder(1, "c:/Dev/mono".to_owned());
    let policy = policy(&[]).replace("['/dev']", "['C:/Dev/mono/app']");
    let exact = policy.replace("case_sensitive = false", "case_sensitive = true");
    assert_ne!(exact, policy);
    for (policy, reason) in [(policy, None), (exact, Some(LeftOut::FolderNotAllowed))] {
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let expected: BTreeMap<_, _> = reason.map(|reason| (reason, 1)).into_iter().collect();
        assert_eq!(left_out(&source.plan().unwrap()), expected);
    }
}

#[test]
fn the_file_of_a_tool_is_judged_when_the_source_has_its_path() {
    let mut fixture = Fixture::new();
    for body in ["corp/a.rs", "app/a.rs", "", "none", "secret/a.rs"] {
        fixture.event(OPEN, "post-tool-use", "shell", body);
    }
    fixture.event_at(
        2,
        OPEN,
        "post-tool-use",
        JANUARY,
        "shell",
        "app/secret/a.rs",
    );
    fixture.project_folder(2, "/dev".to_owned());
    let policy = policy(&[]).replace(
        "['/corp']",
        "['/dev/alpha/corp', '/dev/app/secret', '/dev/secret']",
    );
    let count = || records(&fixture.open(Rules::from_toml(&policy).unwrap())).len();
    assert_eq!(count(), 6);
    fixture.run(
        "ALTER TABLE observations ADD COLUMN file_path TEXT;
         UPDATE observations SET file_path = body WHERE body <> 'none';",
    );
    assert_eq!(count(), 3);
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    assert_eq!(reasons, BTreeMap::from([(LeftOut::WorkFolder, 3)]));
}

#[test]
fn the_path_of_a_file_is_judged_whole() {
    const ANY: Option<&str> = None;
    let beta = Some("/dev/beta");
    let cases = [
        // An absolute path needs no folder.
        (NO_FOLDER, ANY, "/corp/a.rs", false),
        (NO_FOLDER, ANY, "D:\\work\\a.rs", false),
        (NO_FOLDER, ANY, "d:/work/a.rs", false),
        (NO_FOLDER, ANY, "/d/work/a.rs", false),
        (NO_FOLDER, ANY, "/mnt/d/work/a.rs", false),
        (NO_FOLDER, ANY, "/cygdrive/d/work/a.rs", false),
        (NO_FOLDER, beta, "/corp/a.rs", false),
        (NO_FOLDER, beta, "D:\\work\\a.rs", false),
        (NO_FOLDER, beta, "/d/work/a.rs", false),
        (NO_FOLDER, beta, "/mnt/d/work/a.rs", false),
        (NO_FOLDER, beta, "/cygdrive/d/work/a.rs", false),
        (OPEN, ANY, "D:\\work\\a.rs", false),
        // A relative one is never proven outside with `..`.
        (NO_FOLDER, ANY, "../a.rs", false),
        (NO_FOLDER, ANY, "src/../a.rs", false),
        (NO_FOLDER, beta, "src/../a.rs", false),
        // The folder of the project is compared without its last space.
        (NO_FOLDER, Some("/dev/mono "), "secret/a.rs", false),
        (NO_FOLDER, Some("/dev/mono "), "src/a.rs", true),
        (NO_FOLDER, ANY, "", true),
        (NO_FOLDER, ANY, "src/a.rs", true),
        (NO_FOLDER, ANY, "/dev/a.rs", true),
        (NO_FOLDER, ANY, "/corporate/a.rs", true),
        (NO_FOLDER, ANY, "D:\\dev\\a.rs", true),
        (NO_FOLDER, beta, "src/a.rs", true),
        (NO_FOLDER, beta, "/dev/beta/a.rs", true),
        (OPEN, ANY, "/dev/alpha/a.rs", true),
    ];
    let work = "['/corp', 'D:/work', '/dev/mono/secret']";
    let allowed = policy(&[KEEP]).replace("['/corp']", work);
    let mut wrong = Vec::new();
    for (session, project, file, comes_in) in cases {
        let mut fixture = Fixture::new();
        fixture.event(session, "post-tool-use", "shell", "text");
        fixture.run("ALTER TABLE observations ADD COLUMN file_path TEXT");
        let sql = "UPDATE observations SET file_path = ?1";
        fixture.connect().execute(sql, [file]).unwrap();
        fixture.project_folder(1, project.map(str::to_owned));
        let source = fixture.open(Rules::from_toml(&allowed).unwrap());
        let reason = (!comes_in).then_some((LeftOut::WorkFolder, 1));
        if left_out(&source.plan().unwrap()) != reason.into_iter().collect() {
            wrong.push((session, project, file, comes_in));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // Without a drive, the path starts at the one of a known folder, in any of its forms.
    let on_drive = [
        "D:/dev",
        "D:\\dev",
        "/d/dev",
        "/mnt/d/dev",
        "/cygdrive/d/dev",
    ];
    let mut cases = Vec::new();
    for dev in on_drive {
        let known = [
            (Some(dev), ANY),
            (ANY, Some(dev)),
            (Some("/dev"), Some(dev)),
        ];
        for (session, project) in known {
            cases.extend([
                ("D:/work", session, project, "/work/a.rs", false),
                ("D:/work", session, project, "\\work\\a.rs", false),
                ("D:/a", session, project, "/a/b.rs", false),
                ("D:/dev/secret", session, project, "/secret/a.rs", false),
                ("D:/work", session, project, "/dev/a.rs", true),
                ("D:/work", session, project, "/workshop/a.rs", true),
                ("D:/work", session, project, "D:/dev/a.rs", true),
                ("C:/work", session, project, "/work/a.rs", true),
            ]);
        }
    }
    cases.extend([
        // With no drive, only the path itself counts.
        ("D:/work", Some("/dev"), ANY, "/work/a.rs", true),
        ("/dev/secret", Some("/dev"), ANY, "/secret/a.rs", true),
        // Each known folder may be on another drive.
        (
            "C:/work",
            Some("D:/dev"),
            Some("C:/dev"),
            "/work/a.rs",
            false,
        ),
    ]);
    let any_folder = ("capture_mode = \"allow\"", "capture_mode = \"deny\"");
    let mut wrong = Vec::new();
    for (work, session, project, file, comes_in) in cases {
        let policy = policy(&[KEEP, any_folder]);
        let policy = policy.replace("['/corp']", &format!("['{work}']"));
        let policy = policy.replace("['/dev']", "[]");
        let mut fixture = Fixture::new();
        fixture.event(OPEN, "post-tool-use", "shell", "text");
        fixture.run("ALTER TABLE observations ADD COLUMN file_path TEXT");
        let connection = fixture.connect();
        let set = |sql, value: Option<&str>| connection.execute(sql, [value]).unwrap();
        set("UPDATE observations SET file_path = ?1", Some(file));
        set("UPDATE sessions SET cwd = ?1", session);
        fixture.project_folder(1, project.map(str::to_owned));
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let reason = (!comes_in).then_some((LeftOut::WorkFolder, 1));
        if left_out(&source.plan().unwrap()) != reason.into_iter().collect() {
            wrong.push((work, session, project, file, comes_in));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_session_in_an_allowed_part_of_its_project_comes_in() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "text");
    let text = |work: &str| {
        let text = policy(&[]).replace("['/dev']", "['/dev/mono/app']");
        text.replace("work_folders = ['/corp']", work)
    };
    for (session, project, work, reason) in [
        ("/dev/mono/app", "/dev/mono", "/corp", None),
        ("/dev/mono/app/src", "/dev/mono/", "/corp", None),
        ("/dev/mono/app", "/dev/mono", "/dev/mono/other", None),
        (
            "/dev/mono/app",
            "/dev/mon",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
        (
            "/dev/mono/app",
            "/dev/other",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
        ("/dev/mono/app", "/corp", "/corp", Some(LeftOut::WorkFolder)),
        (
            "/dev/mono/app",
            "/corp/mono",
            "/corp",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono/app",
            "/dev/mono",
            "/dev/mono",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono/app",
            "/dev/mono",
            "/dev",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono",
            "/dev/mono",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
    ] {
        fixture.project_folder(1, project.to_owned());
        let sql = "UPDATE sessions SET cwd = ?1";
        fixture.connect().execute(sql, [session]).unwrap();
        let policy = text(&format!("work_folders = ['{work}']"));
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let expected: BTreeMap<_, _> = reason.map(|reason| (reason, 1)).into_iter().collect();
        assert_eq!(
            left_out(&source.plan().unwrap()),
            expected,
            "{project} {work}"
        );
    }
}
