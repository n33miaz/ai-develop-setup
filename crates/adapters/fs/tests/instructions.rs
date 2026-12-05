//! The managed block of the instructions files, on real temporary folders.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ads_adapter_fs::instructions::{Change, Error, Settings, Step, Targets, Tool};
use ads_adapter_fs::{Midway, Mutation};
use ads_core::gate::Decision;
use common::{Hook, Moment, Sandbox};

const DAY: &str = "2026-12-03";
const BLOCK_V1: &str = "<!-- ads:begin instructions v1 -->\nold rule\n<!-- ads:end -->";
const BLOCK_V2: &str =
    "<!-- ads:begin instructions v2 -->\nnew rule\nsecond rule\n<!-- ads:end -->\n";

/// Names, bytes and modification times of every entry of `dir`, for "nothing was written".
fn snapshot(dir: &Path) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            let bytes = if meta.is_file() {
                fs::read(entry.path()).unwrap()
            } else {
                Vec::new()
            };
            let name = entry.file_name().into_string().unwrap();
            (name, (bytes, meta.modified().unwrap()))
        })
        .collect()
}

fn allow(_: Step<'_>) -> Decision {
    Decision::Allowed
}

fn targets(list: &[(Tool, &Path)]) -> Targets {
    let list = list
        .iter()
        .map(|(tool, path)| (*tool, path.to_path_buf()))
        .collect();
    Targets::new(list, Settings::defaults()).unwrap()
}

fn claude(sandbox: &Sandbox) -> (PathBuf, Targets) {
    let file = sandbox.dir("profile").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    (file, targets)
}

#[test]
fn text_outside_the_markers_is_kept_byte_for_byte() {
    let sandbox = Sandbox::new("instructions-outside");
    let (file, targets) = claude(&sandbox);
    let head = "# mine\r\nsecret-outside line\n\n";
    let tail = "\n\ntail without newline at the end";
    fs::write(&file, format!("{head}{BLOCK_V1}{tail}")).unwrap();

    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Replace);
    assert!(
        !plan.diff().contains("secret-outside"),
        "the diff shows only the block"
    );
    assert!(plan.diff().contains("- old rule") && plan.diff().contains("+ new rule"));
    let applied = targets.apply(&plan, DAY, allow).unwrap();

    let written = fs::read_to_string(&file).unwrap();
    assert_eq!(written, format!("{head}{}{tail}", BLOCK_V2.trim_end()));
    let backup = applied.backup.unwrap();
    assert_eq!(backup, file.with_file_name("CLAUDE.md.antes-2026-12-03"));
    assert_eq!(
        fs::read_to_string(backup).unwrap(),
        format!("{head}{BLOCK_V1}{tail}")
    );
}

#[test]
fn plan_writes_nothing() {
    let sandbox = Sandbox::new("instructions-plan");
    let profile = sandbox.dir("profile");
    let codex = sandbox.dir("codex");
    let gemini = sandbox.dir("gemini");
    fs::write(profile.join("CLAUDE.md"), format!("keep\n{BLOCK_V1}\n")).unwrap();
    fs::write(codex.join("AGENTS.md"), "no markers here").unwrap();
    let targets = targets(&[
        (Tool::Claude, &profile.join("CLAUDE.md")),
        (Tool::Codex, &codex.join("AGENTS.md")),
        (Tool::Antigravity, &gemini.join("GEMINI.md")),
    ]);
    let before: Vec<_> = [&profile, &codex, &gemini].map(|dir| snapshot(dir)).into();

    let changes: Vec<Change> = [
        profile.join("CLAUDE.md"),
        codex.join("AGENTS.md"),
        gemini.join("GEMINI.md"),
    ]
    .iter()
    .map(|file| targets.plan(file, BLOCK_V2).unwrap().change())
    .collect();

    assert_eq!(changes, [Change::Replace, Change::Append, Change::Create]);
    let after: Vec<_> = [&profile, &codex, &gemini].map(|dir| snapshot(dir)).into();
    assert_eq!(before, after);
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn a_path_outside_the_targets_is_refused_and_untouched() {
    let sandbox = Sandbox::new("instructions-outside-targets");
    let (_, targets) = claude(&sandbox);
    let other = sandbox.dir("other").join("CLAUDE.md");
    fs::write(&other, "other").unwrap();
    let before = snapshot(other.parent().unwrap());

    assert!(matches!(
        targets.plan(&other, BLOCK_V2),
        Err(Error::NotListed)
    ));
    let empty = Targets::new(Vec::new(), Settings::defaults()).unwrap();
    assert!(matches!(
        empty.plan(&other, BLOCK_V2),
        Err(Error::NotListed)
    ));

    assert_eq!(before, snapshot(other.parent().unwrap()));
}

#[test]
fn a_plan_for_another_target_list_is_refused_on_apply() {
    let sandbox = Sandbox::new("instructions-foreign-plan");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let empty = Targets::new(Vec::new(), Settings::defaults()).unwrap();
    assert!(matches!(
        empty.apply(&plan, DAY, allow),
        Err(Error::NotListed)
    ));
    assert!(!file.exists());
}

#[test]
fn only_the_documented_file_name_of_the_tool_is_accepted() {
    let sandbox = Sandbox::new("instructions-names");
    let dir = sandbox.dir("profile");
    let refused =
        |tool, path: PathBuf| Targets::new(vec![(tool, path)], Settings::defaults()).err();
    assert!(matches!(
        refused(Tool::Claude, dir.join("claude.md")),
        Some(Error::WrongFileName)
    ));
    assert!(matches!(
        refused(Tool::Claude, dir.join("AGENTS.md")),
        Some(Error::WrongFileName)
    ));
    assert!(matches!(
        refused(Tool::Codex, dir.join("settings.json")),
        Some(Error::WrongFileName)
    ));
    assert!(matches!(
        refused(Tool::Claude, PathBuf::from("CLAUDE.md")),
        Some(Error::NotAbsolute)
    ));
    let twice = vec![
        (Tool::Claude, dir.join("CLAUDE.md")),
        (Tool::Claude, dir.join("CLAUDE.md")),
    ];
    assert!(matches!(
        Targets::new(twice, Settings::defaults()),
        Err(Error::DuplicateTarget)
    ));
}

#[test]
fn a_folder_inside_another_registered_folder_is_refused() {
    let sandbox = Sandbox::new("instructions-nested");
    let outer = sandbox.dir("profile");
    let inner = sandbox.dir("profile/nested");
    let claude = (Tool::Claude, outer.join("CLAUDE.md"));
    let codex = (Tool::Codex, inner.join("AGENTS.md"));
    for list in [
        vec![claude.clone(), codex.clone()],
        vec![codex.clone(), claude.clone()],
    ] {
        assert!(matches!(
            Targets::new(list, Settings::defaults()),
            Err(Error::NestedTarget)
        ));
    }
    let same_folder = vec![claude, (Tool::Codex, outer.join("AGENTS.md"))];
    assert!(Targets::new(same_folder, Settings::defaults()).is_ok());
}

/// A profile below an unregistered tool folder would have that folder listed on Windows,
/// where every folder above the target is listed to check its spelling.
#[test]
fn a_folder_below_a_tool_folder_is_refused() {
    let sandbox = Sandbox::new("instructions-tool-home");
    let below = [
        (
            Tool::Codex,
            sandbox.path(".codex/profiles/p").join("AGENTS.md"),
        ),
        (Tool::Codex, sandbox.path(".CODEX/p").join("AGENTS.md")),
        (Tool::Claude, sandbox.path(".claude/p").join("CLAUDE.md")),
        (
            Tool::Antigravity,
            sandbox.path(".gemini/config").join("GEMINI.md"),
        ),
    ];
    for (tool, file) in below {
        assert!(
            matches!(
                Targets::new(vec![(tool, file.clone())], Settings::defaults()),
                Err(Error::InsideToolFolder)
            ),
            "{file:?}"
        );
    }
    let accepted = [
        (Tool::Codex, sandbox.path(".codex").join("AGENTS.md")),
        (Tool::Claude, sandbox.path(".claude").join("CLAUDE.md")),
        (Tool::Codex, sandbox.path(".codex-work/p").join("AGENTS.md")),
        (Tool::Claude, sandbox.path("p.claude/p").join("CLAUDE.md")),
    ];
    for (tool, file) in accepted {
        assert!(
            Targets::new(vec![(tool, file.clone())], Settings::defaults()).is_ok(),
            "{file:?}"
        );
    }
}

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
                (Moment::Midway(Midway::Moved), Mutation::Rename { to, .. }) if *to == hooked => {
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
                Moment::Midway(Midway::Moved) => Err(std::io::Error::other("no confirmation")),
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
fn applying_twice_changes_nothing_the_second_time() {
    let sandbox = Sandbox::new("instructions-idempotent");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, "mine\n").unwrap();

    let first = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(first.change(), Change::Append);
    targets.apply(&first, DAY, allow).unwrap();
    let once = fs::read(&file).unwrap();
    assert_eq!(once, format!("mine\n\n{BLOCK_V2}").into_bytes());
    let folder = snapshot(file.parent().unwrap());

    let second = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(second.change(), Change::Unchanged);
    let applied = targets.apply(&second, DAY, allow).unwrap();
    assert!(applied.backup.is_none());
    assert_eq!(folder, snapshot(file.parent().unwrap()));
}

#[test]
fn a_missing_file_is_created_with_only_the_block() {
    let sandbox = Sandbox::new("instructions-create");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Create);
    assert!(plan.before().is_none());
    let applied = targets.apply(&plan, DAY, allow).unwrap();
    assert!(applied.backup.is_none());
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V2);
    let names: Vec<_> = snapshot(file.parent().unwrap()).into_keys().collect();
    assert_eq!(names, ["CLAUDE.md"]);
}

#[test]
fn the_folder_is_never_created() {
    let sandbox = Sandbox::new("instructions-no-folder");
    let file = sandbox.path("missing").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(!sandbox.path("missing").exists());
}

#[test]
fn invalid_markers_in_the_file_are_refused_without_writing() {
    let sandbox = Sandbox::new("instructions-markers");
    let (file, targets) = claude(&sandbox);
    let cases = [
        (
            "<!-- ads:begin instructions v1 -->\nno end\n",
            "unpaired begin",
        ),
        ("<!-- ads:end -->\n", "lone end"),
        (
            "<!-- ads:end -->\n<!-- ads:begin instructions v1 -->\n",
            "out of order",
        ),
        (&*format!("{BLOCK_V1}\n{BLOCK_V1}\n"), "repeated"),
        (
            "text <!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "inside a line",
        ),
    ];
    for (content, case) in cases {
        fs::write(&file, content).unwrap();
        let result = targets.plan(&file, BLOCK_V2);
        assert!(
            matches!(result, Err(Error::BadMarkers)),
            "{case}: {result:?}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), content, "{case}");
    }
    fs::write(
        &file,
        "<!-- ads:begin instructions v9 -->\nfuture\n<!-- ads:end -->\n",
    )
    .unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::UnknownVersion)
    ));
    let names: Vec<_> = snapshot(file.parent().unwrap()).into_keys().collect();
    assert_eq!(names, ["CLAUDE.md"]);
}

#[test]
fn rendered_text_that_is_not_one_block_is_refused() {
    let sandbox = Sandbox::new("instructions-rendered");
    let (file, targets) = claude(&sandbox);
    for rendered in [
        "no markers",
        "<!-- ads:begin instructions v1 -->\nno end",
        "prefix\n<!-- ads:begin instructions v1 -->\n<!-- ads:end -->",
        "<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\nsuffix",
    ] {
        assert!(
            matches!(targets.plan(&file, rendered), Err(Error::BadRendered)),
            "{rendered}"
        );
    }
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
fn a_plan_larger_than_the_limit_of_apply_writes_nothing() {
    let sandbox = Sandbox::new("instructions-apply-limit");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let small = Settings::from_toml_str("max_file_bytes = 32").unwrap();
    let strict = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();

    let result = strict.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));
    assert!(matches!(result, Err(Error::TooLarge)), "{result:?}");
    assert!(names(file.parent().unwrap()).is_empty());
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
fn a_bad_day_is_refused_before_anything() {
    let sandbox = Sandbox::new("instructions-day");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    for day in [
        "2026-12-3",
        "../x/../12",
        "2026/12/03",
        "20261203xx",
        "2026é1203",
    ] {
        assert!(
            matches!(targets.apply(&plan, day, allow), Err(Error::BadDay)),
            "{day}"
        );
    }
    assert!(!file.exists());
}

#[test]
fn a_hard_linked_file_is_refused() {
    let sandbox = Sandbox::new("instructions-hard-link");
    let (file, targets) = claude(&sandbox);
    let elsewhere = sandbox.outside.join("other.md");
    fs::write(&elsewhere, BLOCK_V1).unwrap();
    fs::hard_link(&elsewhere, &file).unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::NotPlainFile)
    ));
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), BLOCK_V1);
}

#[test]
fn a_linked_file_is_refused() {
    let sandbox = Sandbox::new("instructions-file-link");
    let (file, targets) = claude(&sandbox);
    let elsewhere = sandbox.outside.join("other.md");
    fs::write(&elsewhere, BLOCK_V1).unwrap();
    if !common::symlink(&file, &elsewhere) {
        return;
    }
    assert!(targets.plan(&file, BLOCK_V2).is_err());
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), BLOCK_V1);
}

#[cfg(windows)]
#[test]
fn a_registered_folder_that_is_a_junction_is_refused() {
    let sandbox = Sandbox::new("instructions-junction");
    let link = sandbox.path("profile");
    common::junction(&link, &sandbox.outside);
    let file = link.join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(!sandbox.outside.join("CLAUDE.md").exists());
    assert!(sandbox.sentinel_is_intact());
}

#[cfg(unix)]
#[test]
fn a_registered_folder_that_is_a_symlink_is_refused() {
    let sandbox = Sandbox::new("instructions-folder-link");
    let link = sandbox.path("profile");
    assert!(common::symlink(&link, &sandbox.outside));
    let file = link.join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(sandbox.sentinel_is_intact());
}

#[cfg(unix)]
#[test]
fn the_copy_is_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("instructions-copy-mode");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    let mode = fs::metadata(applied.backup.unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn settings_refuse_zero_and_unknown_keys() {
    assert!(matches!(
        Settings::from_toml_str("max_backups = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("max_file_bytes = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("max_diff_cells = 0"),
        Err(Error::BadSettings)
    ));
    assert!(matches!(
        Settings::from_toml_str("other = 1"),
        Err(Error::BadSettings)
    ));
    let defaults = Settings::defaults();
    assert_eq!(
        (
            defaults.max_file_bytes,
            defaults.max_backups,
            defaults.max_diff_cells
        ),
        (1_048_576, 99, 1_000_000)
    );
}

#[test]
fn a_file_larger_than_the_limit_is_refused() {
    let sandbox = Sandbox::new("instructions-large");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    fs::write(&file, "x".repeat(64)).unwrap();
    let small = Settings::from_toml_str("max_file_bytes = 32").unwrap();
    let targets = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::TooLarge)
    ));
}

#[test]
fn nothing_is_moved_or_written_without_an_allowed_decision() {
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
        assert_eq!(asked, [format!("{:?}", Step::Move { into: &file })]);
        assert_eq!(folder, snapshot(file.parent().unwrap()), "no copy, no temp");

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
fn the_move_is_asked_on_create_and_on_replace() {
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
    let mv = format!("{:?}", Step::Move { into: &file });
    let copy = file.with_file_name("CLAUDE.md.antes-2026-12-03");
    let backup = format!(
        "{:?}",
        Step::Backup {
            of: &file,
            into: &copy
        }
    );
    assert_eq!(steps, [mv.clone(), mv, backup]);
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

    // A copy that does not reach its name, here because the gate refuses the move.
    let mut asked = Vec::new();
    let result = targets.apply(&plan, DAY, |step| {
        asked.push(format!("{step:?}"));
        match step {
            Step::Backup { .. } => Decision::Denied,
            _ => Decision::Allowed,
        }
    });
    assert!(matches!(result, Err(Error::NotAuthorized)), "{result:?}");
    assert_eq!(asked.len(), 3, "{asked:?}");
    let backup = Step::Backup {
        of: &file,
        into: &copy,
    };
    assert_eq!(asked[1], format!("{backup:?}"));
    assert!(asked[2].starts_with("RemoveTemp"), "{asked:?}");
    assert_eq!(names(file.parent().unwrap()), ["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V1);

    let applied = targets.apply(&plan, DAY, allow).unwrap();
    assert_eq!(applied.backup.unwrap(), copy, "the only name of the day");
    assert_eq!(fs::read_to_string(&copy).unwrap(), BLOCK_V1);
}

/// A folder link to `target`: a junction on Windows, a symbolic link elsewhere.
fn folder_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        common::junction(link, target);
        true
    }
    #[cfg(not(windows))]
    {
        common::symlink(link, target)
    }
}

fn names(dir: &Path) -> Vec<String> {
    snapshot(dir).into_keys().collect()
}

#[test]
fn a_refused_cleanup_leaves_the_temporary_file() {
    let sandbox = Sandbox::new("instructions-gate-cleanup");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    // The file appears after the move is allowed and the temporary file is written.
    let mut left = None;
    let result = targets.apply(&plan, DAY, |step| match step {
        Step::Move { .. } => {
            fs::write(&file, "mine").unwrap();
            Decision::Allowed
        }
        Step::Backup { .. } => unreachable!("a create makes no copy"),
        Step::RemoveTemp { of, temp } => {
            assert_eq!(of, file);
            left = Some(temp.to_path_buf());
            Decision::Denied
        }
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    let left = left.expect("the cleanup was asked with the path of the temporary file");
    assert_eq!(left.parent(), file.parent());
    let temp_name = left.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(temp_name.starts_with(".CLAUDE.md.tmp-"), "{temp_name}");
    assert_eq!(fs::read_to_string(&left).unwrap(), BLOCK_V2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&left).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the temporary file is private");
    }
    assert_eq!(
        names(file.parent().unwrap()),
        [temp_name.clone(), "CLAUDE.md".to_owned()]
    );

    fs::remove_file(&file).unwrap();
    let mut asked = Vec::new();
    let result = targets.apply(&plan, DAY, |step| {
        match step {
            Step::Move { into } => {
                fs::write(into, "mine again").unwrap();
                asked.push("move".to_owned());
            }
            Step::Backup { .. } => unreachable!("a create makes no copy"),
            Step::RemoveTemp { of, temp } => {
                assert_eq!(of, file);
                assert_ne!(temp, left, "another temporary file");
                asked.push("remove".to_owned());
            }
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)));
    assert_eq!(asked, ["move", "remove"]);
    assert_eq!(
        names(file.parent().unwrap()),
        [temp_name, "CLAUDE.md".to_owned()],
        "the allowed cleanup removed only its own temporary file"
    );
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
            Step::Move { .. } => Decision::Allowed,
            Step::Backup { .. } => unreachable!("a create makes no copy"),
            Step::RemoveTemp { .. } => Decision::Denied,
        }
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(
        names(file.parent().unwrap()),
        ["CLAUDE.md"],
        "no temporary file"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[test]
fn an_unchanged_plan_succeeds_on_a_read_only_file() {
    let sandbox = Sandbox::new("instructions-read-only");
    let (file, targets) = claude(&sandbox);
    let text = format!("mine\n\n{BLOCK_V2}");
    fs::write(&file, &text).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Unchanged);
    let original = fs::metadata(&file).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&file, read_only).unwrap();
    let folder = snapshot(file.parent().unwrap());

    let result = targets.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));

    fs::set_permissions(&file, original.clone()).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().permissions(), original);
    let applied = result.unwrap();
    assert_eq!(applied.change, Change::Unchanged);
    assert!(applied.backup.is_none());
    assert_eq!(folder, snapshot(file.parent().unwrap()));
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn paths_with_parent_steps_are_refused() {
    let sandbox = Sandbox::new("instructions-parent-step");
    let dir = sandbox.dir("profile");
    let file = dir.join("..").join("profile").join("CLAUDE.md");
    assert!(matches!(
        Targets::new(vec![(Tool::Claude, file)], Settings::defaults()),
        Err(Error::BadPath)
    ));
}

#[cfg(windows)]
#[test]
fn network_and_device_paths_are_refused() {
    for path in [
        r"\\server\share\profile\CLAUDE.md",
        r"\\?\C:\profile\CLAUDE.md",
        r"\\.\C:\profile\CLAUDE.md",
        r"\\?\UNC\server\share\CLAUDE.md",
    ] {
        let result = Targets::new(
            vec![(Tool::Claude, PathBuf::from(path))],
            Settings::defaults(),
        );
        assert!(matches!(result, Err(Error::BadPath)), "{path}");
    }
}

#[test]
fn a_duplicate_target_is_found_as_the_system_compares_names() {
    let sandbox = Sandbox::new("instructions-duplicate-case");
    let dir = sandbox.dir("profile");
    let other_case = PathBuf::from(dir.to_str().unwrap().replace("profile", "PROFILE"));
    let list = vec![
        (Tool::Claude, dir.join("CLAUDE.md")),
        (Tool::Claude, other_case.join("CLAUDE.md")),
    ];
    let result = Targets::new(list, Settings::defaults());
    if cfg!(windows) {
        assert!(matches!(result, Err(Error::DuplicateTarget)));
    } else {
        assert!(
            result.is_ok(),
            "two folders on a system that tells case apart"
        );
    }
}

#[test]
fn a_link_above_the_registered_folder_is_refused() {
    let sandbox = Sandbox::new("instructions-ancestor-link");
    let deep = sandbox.outside.join("deep");
    fs::create_dir(&deep).unwrap();
    let link = sandbox.path("chain");
    if !folder_link(&link, &sandbox.outside) {
        return;
    }
    let file = link.join("deep").join("CLAUDE.md");
    let targets = targets(&[(Tool::Claude, &file)]);
    assert!(matches!(
        targets.plan(&file, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(names(&deep).is_empty());
    assert!(sandbox.sentinel_is_intact());
}

#[test]
fn a_link_put_above_the_folder_after_the_plan_is_refused_on_apply() {
    let sandbox = Sandbox::new("instructions-ancestor-swap");
    let real = sandbox.dir("chain/deep");
    let file = real.join("CLAUDE.md");
    fs::write(&file, BLOCK_V1).unwrap();
    let targets = targets(&[(Tool::Claude, &file)]);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    // The same text elsewhere: only the walk from the root tells the two folders apart.
    let deep = sandbox.outside.join("deep");
    fs::create_dir(&deep).unwrap();
    fs::write(deep.join("CLAUDE.md"), BLOCK_V1).unwrap();
    fs::rename(sandbox.path("chain"), sandbox.path("chain-real")).unwrap();
    if !folder_link(&sandbox.path("chain"), &sandbox.outside) {
        return;
    }

    assert!(matches!(
        targets.apply(&plan, DAY, allow),
        Err(Error::BadFolder)
    ));
    assert_eq!(names(&deep), ["CLAUDE.md"]);
    assert_eq!(
        fs::read_to_string(deep.join("CLAUDE.md")).unwrap(),
        BLOCK_V1
    );
    assert!(sandbox.sentinel_is_intact());
}

#[cfg(unix)]
#[test]
fn a_file_swapped_by_rename_before_the_replace_is_kept() {
    let sandbox = Sandbox::new("instructions-swapped");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let edited = file.with_file_name("edited-elsewhere");
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Backup { of, .. } = step {
            // An editor saving by rename, after the copy is staged and before the replace.
            fs::write(&edited, "saved by an editor\n").unwrap();
            fs::rename(&edited, of).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "saved by an editor\n");
    assert_eq!(
        names(file.parent().unwrap()),
        ["CLAUDE.md", "CLAUDE.md.antes-2026-12-03"],
        "the temporary files are removed"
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
        if let Step::Move { into } = step {
            fs::write(&edited, "saved by an editor\n").unwrap();
            fs::rename(&edited, into).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "saved by an editor\n");
    assert_eq!(
        names(file.parent().unwrap()),
        ["CLAUDE.md"],
        "no copy, no temporary file"
    );
}

#[cfg(unix)]
#[test]
fn the_written_file_is_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("instructions-file-mode");
    let (file, targets) = claude(&sandbox);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

    targets
        .apply(&targets.plan(&file, BLOCK_V1).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o600, "created");

    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o600, "replaced");
}

#[cfg(windows)]
#[test]
fn the_copy_and_the_written_file_take_no_access_from_the_folder() {
    use std::process::Command;
    let sandbox = Sandbox::new("instructions-access-list");
    let (file, targets) = claude(&sandbox);
    // Everyone may read what is created in the folder from now on.
    let granted = Command::new("icacls")
        .arg(file.parent().unwrap())
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(granted.status.success(), "{granted:?}");
    fs::write(&file, BLOCK_V1).unwrap();

    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();

    for path in [applied.backup.unwrap(), file] {
        let script = format!("(Get-Acl -LiteralPath '{}').Sddl", path.display());
        // A module path inherited from a newer PowerShell breaks `Get-Acl` in this one.
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env_remove("PSModulePath")
            .output()
            .unwrap();
        let sddl = String::from_utf8_lossy(&out.stdout);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && sddl.contains("D:P"),
            "{sddl}{error}"
        );
        assert!(!sddl.contains(";WD)"), "{}: {sddl}", path.display());
    }
}
