//! The gate, the backup copies and files that change or fail while `apply` runs.

mod common;
mod instructions_support;

use std::fs;

use ads_adapter_fs::instructions::{Change, Error, Settings, Step, Targets, Tool};
use ads_adapter_fs::{Midway, Mutation};
use ads_core::gate::Decision;
use common::{Hook, Moment, Sandbox};
use instructions_support::{BLOCK_V1, BLOCK_V2, DAY, allow, claude, names, snapshot, targets};

/// A failure once the new text has taken the name of the file is not "nothing written": the
/// error says the file changed and names the copy of the text before.
#[test]
fn a_failure_after_the_write_tells_the_change_and_the_copy() {
    for tamper in [false, true] {
        let sandbox = Sandbox::new("instructions-unconfirmed");
        let file = sandbox.dir("profile").join("CLAUDE.md");
        let before = format!(
            "mine
{BLOCK_V1}
"
        );
        fs::write(&file, &before).unwrap();
        let hooked = file.clone();
        let targets = targets(&[(Tool::Claude, &file)]).with_probe(Box::new(Hook(
            move |moment, mutation: &Mutation| match (moment, mutation) {
                (Moment::Midway(Midway::Written), Mutation::WriteFile(path)) if *path == hooked => {
                    if tamper {
                        fs::write(
                            &hooked,
                            "edited meanwhile
",
                        )
                    } else {
                        Err(std::io::Error::other("the disk did not confirm"))
                    }
                }
                _ => Ok(()),
            },
        )));

        let plan = targets.plan(&file, BLOCK_V2).unwrap();
        let error = targets.apply(&plan, DAY, allow).unwrap_err();

        let Error::Unconfirmed {
            change,
            backup,
            cause,
        } = &error
        else {
            panic!("tamper {tamper}: {error:?}");
        };
        assert_eq!(*change, Change::Replace);
        let backup = backup.as_ref().expect("the copy is named");
        assert_eq!(*backup, file.with_file_name("CLAUDE.md.antes-2026-12-03"));
        assert_eq!(fs::read_to_string(backup).unwrap(), before);
        if tamper {
            assert!(matches!(**cause, Error::NotVerified), "{cause:?}");
        } else {
            assert!(matches!(**cause, Error::Io(_)), "{cause:?}");
            let written = fs::read_to_string(&file).unwrap();
            assert_eq!(
                written,
                format!(
                    "mine
{}
",
                    BLOCK_V2.trim_end()
                )
            );
        }
        assert!(error.to_string().contains("CLAUDE.md.antes-2026-12-03"));
    }

    let sandbox = Sandbox::new("instructions-unconfirmed-create");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    let targets =
        targets(&[(Tool::Claude, &file)]).with_probe(Box::new(Hook(|moment, _: &Mutation| {
            match moment {
                Moment::Midway(Midway::Written) => Err(std::io::Error::other("no confirmation")),
                _ => Ok(()),
            }
        })));
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let error = targets.apply(&plan, DAY, allow).unwrap_err();
    assert!(
        matches!(
            error,
            Error::Unconfirmed {
                change: Change::Create,
                backup: None,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V2);
}

#[test]
fn a_file_changed_after_the_plan_is_not_written() {
    let sandbox = Sandbox::new("instructions-changed");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    fs::write(&file, "edited by hand\n").unwrap();

    assert!(matches!(
        targets.apply(&plan, DAY, allow),
        Err(Error::Changed)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited by hand\n");
    let names: Vec<_> = snapshot(file.parent().unwrap()).into_keys().collect();
    assert_eq!(names, ["CLAUDE.md"], "no copy either");
}

#[test]
fn a_file_replaced_by_the_same_text_after_the_plan_is_not_written() {
    let sandbox = Sandbox::new("instructions-same-text");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    // Another object with the same bytes: only its identity tells it from the one read.
    let twin = file.with_file_name("twin");
    fs::write(&twin, BLOCK_V1).unwrap();
    fs::rename(&twin, &file).unwrap();

    let mut asked = Vec::new();
    let result = targets.apply(&plan, DAY, |step| {
        asked.push(format!("{step:?}"));
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V1);
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"], "no copy");
}

#[test]
fn a_file_that_appears_after_a_create_plan_is_not_overwritten() {
    let sandbox = Sandbox::new("instructions-appeared");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    fs::write(&file, "mine").unwrap();
    assert!(matches!(
        targets.apply(&plan, DAY, allow),
        Err(Error::Changed)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[test]
fn an_existing_copy_is_never_overwritten() {
    let sandbox = Sandbox::new("instructions-copies");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let first = file.with_file_name("CLAUDE.md.antes-2026-12-03");
    fs::write(&first, "earlier copy").unwrap();

    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(
        applied.backup.unwrap(),
        file.with_file_name("CLAUDE.md.antes-2026-12-03-2")
    );
    assert_eq!(fs::read_to_string(&first).unwrap(), "earlier copy");

    let one_copy = Settings::from_toml_str("max_backups = 1").unwrap();
    let strict = Targets::new(vec![(Tool::Claude, file.clone())], one_copy).unwrap();
    let plan = strict
        .plan(&file, BLOCK_V2.replace("second", "third").as_str())
        .unwrap();
    let before = fs::read(&file).unwrap();
    let folder = snapshot(file.parent().unwrap());
    assert!(matches!(
        strict.apply(&plan, DAY, allow),
        Err(Error::BackupsExhausted)
    ));
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(folder, snapshot(file.parent().unwrap()), "nothing written");
}

#[test]
fn nothing_is_written_without_an_allowed_decision() {
    for refusal in [Decision::Denied, Decision::RequiresApproval] {
        let sandbox = Sandbox::new("instructions-gate-refused");
        let (file, targets) = claude(&sandbox);
        fs::write(&file, BLOCK_V1).unwrap();
        let replace = targets.plan(&file, BLOCK_V2).unwrap();
        let folder = snapshot(file.parent().unwrap());
        let mut asked = Vec::new();
        let result = targets.apply(&replace, DAY, |step| {
            asked.push(format!("{step:?}"));
            refusal
        });
        assert!(matches!(result, Err(Error::NotAuthorized)), "{refusal:?}");
        assert_eq!(asked, [format!("{:?}", Step::Write { into: &file })]);
        assert_eq!(folder, snapshot(file.parent().unwrap()), "no copy");

        fs::remove_file(&file).unwrap();
        let create = targets.plan(&file, BLOCK_V2).unwrap();
        assert_eq!(create.change(), Change::Create);
        assert!(matches!(
            targets.apply(&create, DAY, |_| refusal),
            Err(Error::NotAuthorized)
        ));
        assert!(snapshot(file.parent().unwrap()).is_empty(), "{refusal:?}");
    }
}

#[test]
fn the_write_is_asked_on_create_and_on_replace() {
    let sandbox = Sandbox::new("instructions-gate-asked");
    let (file, targets) = claude(&sandbox);
    let mut steps = Vec::new();
    let mut record = |step: Step<'_>| {
        steps.push(format!("{step:?}"));
        Decision::Allowed
    };
    let create = targets.plan(&file, BLOCK_V1).unwrap();
    targets.apply(&create, DAY, &mut record).unwrap();
    let replace = targets.plan(&file, BLOCK_V2).unwrap();
    targets.apply(&replace, DAY, &mut record).unwrap();
    let unchanged = targets.plan(&file, BLOCK_V2).unwrap();
    targets.apply(&unchanged, DAY, &mut record).unwrap();
    let write = format!("{:?}", Step::Write { into: &file });
    let copy = file.with_file_name("CLAUDE.md.antes-2026-12-03");
    let backup = format!(
        "{:?}",
        Step::Backup {
            of: &file,
            into: &copy
        }
    );
    assert_eq!(steps, [write.clone(), write, backup]);
}

#[test]
fn a_refused_copy_takes_no_name_of_the_day() {
    let sandbox = Sandbox::new("instructions-copy-refused");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    fs::write(&file, BLOCK_V1).unwrap();
    let one_copy = Settings::from_toml_str("max_backups = 1").unwrap();
    let targets = Targets::new(vec![(Tool::Claude, file.clone())], one_copy).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let copy = file.with_file_name("CLAUDE.md.antes-2026-12-03");

    // A copy refused by the gate is never created.
    let mut asked = Vec::new();
    let result = targets.apply(&plan, DAY, |step| {
        asked.push(format!("{step:?}"));
        match step {
            Step::Backup { .. } => Decision::Denied,
            _ => Decision::Allowed,
        }
    });
    assert!(matches!(result, Err(Error::NotAuthorized)), "{result:?}");
    assert_eq!(asked.len(), 2, "{asked:?}");
    let backup = Step::Backup {
        of: &file,
        into: &copy,
    };
    assert_eq!(asked[1], format!("{backup:?}"));
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V1);

    let applied = targets.apply(&plan, DAY, allow).unwrap();
    assert_eq!(applied.backup.unwrap(), copy, "the only name of the day");
    assert_eq!(fs::read_to_string(&copy).unwrap(), BLOCK_V1);
}

#[test]
fn a_file_that_appears_while_the_gate_decides_is_kept() {
    let sandbox = Sandbox::new("instructions-gate-create");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let result = targets.apply(&plan, DAY, |step| match step {
        Step::Write { into } => {
            fs::write(into, "mine").unwrap();
            Decision::Allowed
        }
        Step::Backup { .. } => unreachable!("a create makes no copy"),
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"]);
}

#[test]
fn create_refuses_an_existing_target_before_writing_or_asking() {
    let sandbox = Sandbox::new("instructions-create-exists");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Create);
    fs::write(&file, "mine").unwrap();
    let mut asked = Vec::new();
    let result = targets.apply(&plan, DAY, |step| {
        asked.push(format!("{step:?}"));
        match step {
            Step::Write { .. } => Decision::Allowed,
            Step::Backup { .. } => unreachable!("a create makes no copy"),
        }
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[cfg(unix)]
#[test]
fn a_file_swapped_by_rename_before_the_write_is_kept() {
    let sandbox = Sandbox::new("instructions-swapped");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let edited = file.with_file_name("edited-elsewhere");
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Backup { of, .. } = step {
            // An editor saving by rename while the copy is made, before the write.
            fs::write(&edited, "saved by an editor\n").unwrap();
            fs::rename(&edited, of).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "saved by an editor\n");
    assert_eq!(
        names(file.parent().unwrap()),
        ["CLAUDE.md", "CLAUDE.md.antes-2026-12-03"]
    );
}

#[cfg(unix)]
#[test]
fn a_file_swapped_while_the_gate_decides_gets_no_copy() {
    let sandbox = Sandbox::new("instructions-swapped-at-gate");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let edited = file.with_file_name("edited-elsewhere");
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Write { into } = step {
            fs::write(&edited, "saved by an editor\n").unwrap();
            fs::rename(&edited, into).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "saved by an editor\n");
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"], "no copy");
}
