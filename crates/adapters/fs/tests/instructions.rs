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
    for list in [vec![claude.clone(), codex.clone()], vec![codex, claude]] {
        assert!(matches!(
            Targets::new(list, Settings::defaults()),
            Err(Error::NestedTarget)
        ));
    }
}

/// ADR 0031 allows one instructions file per folder: a second tool registered in the same
/// folder would have another file, and its copies, created in a tool's folder.
#[test]
fn two_targets_in_one_folder_are_refused() {
    let sandbox = Sandbox::new("instructions-shared-folder");
    let dir = sandbox.dir("profile");
    let other_case = PathBuf::from(dir.to_str().unwrap().replace("profile", "PROFILE"));
    let claude = (Tool::Claude, dir.join("CLAUDE.md"));
    for other in [dir.join("AGENTS.md"), other_case.join("AGENTS.md")] {
        let codex = (Tool::Codex, other.clone());
        for list in [
            vec![claude.clone(), codex.clone()],
            vec![codex.clone(), claude.clone()],
        ] {
            let result = Targets::new(list, Settings::defaults());
            if other.starts_with(&dir) || cfg!(windows) {
                assert!(matches!(result, Err(Error::SharedFolder)), "{other:?}");
            } else {
                assert!(
                    result.is_ok(),
                    "two folders on a system that tells case apart"
                );
            }
        }
    }
    assert!(sandbox.sentinel_is_intact());
}

/// `real` and `alias` are two paths of one folder: neither target may be planned, and a plan
/// made while only one of them was registered may not be applied.
fn one_folder_under_two_paths_is_refused(real: &Path, alias: &Path) {
    let claude = real.join("CLAUDE.md");
    let codex = alias.join("AGENTS.md");
    fs::write(&claude, BLOCK_V1).unwrap();
    assert!(
        alias.join("CLAUDE.md").is_file(),
        "the two paths have to reach one folder"
    );
    let before = snapshot(real);
    let alone = targets(&[(Tool::Claude, &claude)]);
    let plan = alone.plan(&claude, BLOCK_V2).unwrap();
    for list in [
        [(Tool::Claude, &*claude), (Tool::Codex, &*codex)],
        [(Tool::Codex, &*codex), (Tool::Claude, &*claude)],
    ] {
        let both = targets(&list);
        for file in [&claude, &codex] {
            let planned = both.plan(file, BLOCK_V2);
            assert!(
                matches!(planned, Err(Error::SharedFolder)),
                "{}: {planned:?}",
                file.display()
            );
        }
        let applied = both.apply(&plan, DAY, |_| panic!("the gate was asked"));
        assert!(matches!(applied, Err(Error::SharedFolder)), "{applied:?}");
    }
    assert_eq!(snapshot(real), before);
}

/// A link is never followed, so the folder behind it stays unknown: here it is the folder of
/// the other target, and only a refusal keeps a second file out of it.
#[test]
fn a_target_next_to_one_with_an_unknown_folder_is_refused() {
    let sandbox = Sandbox::new("instructions-unknown-folder");
    let dir = sandbox.dir("profile");
    let link = sandbox.path("alias");
    let file = dir.join("CLAUDE.md");
    let other = link.join("AGENTS.md");
    let targets = targets(&[(Tool::Claude, &file), (Tool::Codex, &other)]);
    // Not there yet: no folder at all is not this one.
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    if !folder_link(&link, &dir) {
        return;
    }

    let planned = targets.plan(&file, BLOCK_V2);
    assert!(matches!(planned, Err(Error::UnknownFolder)), "{planned:?}");
    let applied = targets.apply(&plan, DAY, |_| panic!("the gate was asked"));
    assert!(matches!(applied, Err(Error::UnknownFolder)), "{applied:?}");
    assert!(names(&dir).is_empty());
}

#[test]
fn a_target_next_to_one_with_a_missing_folder_is_written() {
    let sandbox = Sandbox::new("instructions-missing-neighbour");
    let file = sandbox.dir("profile").join("CLAUDE.md");
    let absent = sandbox.path("absent");
    let other = absent.join("AGENTS.md");
    let targets = targets(&[(Tool::Claude, &file), (Tool::Codex, &other)]);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    targets.apply(&plan, DAY, allow).unwrap();
    assert!(file.is_file());
    assert!(matches!(
        targets.plan(&other, BLOCK_V2),
        Err(Error::BadFolder)
    ));
    assert!(!absent.exists());
}

/// A drive letter mapped to a folder, removed when dropped. Needs no privilege.
#[cfg(windows)]
struct MappedDrive(String);

#[cfg(windows)]
impl MappedDrive {
    fn new(folder: &Path) -> Self {
        let folder = folder.to_str().unwrap().replace('/', "\\");
        let free = ('G'..='Y').rev().map(|letter| format!("{letter}:"));
        for drive in free.filter(|drive| !Path::new(&format!("{drive}\\")).exists()) {
            let mapped = std::process::Command::new("subst")
                .args([&drive, &folder])
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            if mapped.success() {
                return Self(drive);
            }
        }
        panic!("no free drive letter");
    }
}

#[cfg(windows)]
impl Drop for MappedDrive {
    fn drop(&mut self) {
        let _ = std::process::Command::new("subst")
            .args([&self.0, "/D"])
            .status();
    }
}

#[cfg(windows)]
#[test]
fn one_folder_reached_through_a_mapped_drive_is_refused() {
    let sandbox = Sandbox::new("instructions-mapped-drive");
    let real = sandbox.dir("profile");
    let drive = MappedDrive::new(real.parent().unwrap());
    let alias = PathBuf::from(format!("{}\\profile", drive.0));
    one_folder_under_two_paths_is_refused(&real, &alias);
    assert!(sandbox.sentinel_is_intact());
}

/// Runs the next test in a mount namespace of its own, where a bind mount needs no privilege.
#[cfg(target_os = "linux")]
#[test]
fn one_folder_reached_through_a_bind_mount_is_refused() {
    let own_mounts = || {
        let mut command = std::process::Command::new("unshare");
        command.args(["--user", "--map-root-user", "--mount"]);
        command
    };
    if !own_mounts()
        .arg("true")
        .status()
        .is_ok_and(|status| status.success())
    {
        eprintln!("SKIPPED: this system refused a mount namespace");
        return;
    }
    let output = own_mounts()
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "bind_mount_in_its_own_namespace", "--ignored"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by one_folder_reached_through_a_bind_mount_is_refused"]
fn bind_mount_in_its_own_namespace() {
    let sandbox = Sandbox::new("instructions-bind-mount");
    let real = sandbox.dir("profile");
    let alias = sandbox.dir("alias");
    let mounted = std::process::Command::new("mount")
        .arg("--bind")
        .args([&real, &alias])
        .status()
        .unwrap();
    assert!(mounted.success(), "mount --bind failed");
    one_folder_under_two_paths_is_refused(&real, &alias);
    assert!(sandbox.sentinel_is_intact());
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

/// Alone in the list, a target in the folder of another tool shares it with no other target,
/// but its file and its copies would still be created among the files of that tool.
#[test]
fn a_target_in_the_folder_of_another_tool_is_refused() {
    let sandbox = Sandbox::new("instructions-other-tool");
    let homes = [
        (Tool::Claude, ".claude"),
        (Tool::Codex, ".codex"),
        (Tool::Antigravity, ".gemini"),
    ];
    for (owner, home) in homes {
        for folder in [home.to_owned(), home.to_uppercase()] {
            for (tool, _) in homes {
                let file = sandbox.path(&folder).join(tool.file_name());
                let result = Targets::new(vec![(tool, file.clone())], Settings::defaults());
                if tool == owner {
                    assert!(result.is_ok(), "{file:?}");
                } else {
                    assert!(
                        matches!(result, Err(Error::OtherToolFolder)),
                        "{file:?} accepted or refused for another reason"
                    );
                }
            }
        }
    }
    assert!(sandbox.sentinel_is_intact());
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
fn a_byte_order_mark_before_the_block_is_kept() {
    let sandbox = Sandbox::new("instructions-bom");
    let (file, targets) = claude(&sandbox);
    let before = format!("\u{feff}{BLOCK_V1}\nmine\n");
    fs::write(&file, &before).unwrap();

    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(plan.change(), Change::Replace);
    let applied = targets.apply(&plan, DAY, allow).unwrap();

    let written = fs::read(&file).unwrap();
    assert!(written.starts_with(b"\xef\xbb\xbf<!--"));
    let expected = format!("\u{feff}{}\nmine\n", BLOCK_V2.trim_end());
    assert_eq!(written, expected.into_bytes());
    assert_eq!(
        fs::read(applied.backup.unwrap()).unwrap(),
        before.into_bytes()
    );
    let again = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(again.change(), Change::Unchanged);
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
        (
            "mine\n\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "byte order mark past the start",
        ),
        (
            "\u{feff}\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "two byte order marks",
        ),
        (
            "\u{feff}text <!-- ads:begin instructions v1 -->\n<!-- ads:end -->\n",
            "inside a line after a byte order mark",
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
        "\u{feff}<!-- ads:begin instructions v1 -->\n<!-- ads:end -->",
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

fn block_of(bytes: usize) -> String {
    let frame = "<!-- ads:begin instructions v1 -->\n\n<!-- ads:end -->".len();
    format!(
        "<!-- ads:begin instructions v1 -->\n{}\n<!-- ads:end -->\n",
        "x".repeat(bytes - frame)
    )
}

#[test]
fn a_block_above_the_cap_is_refused_and_nothing_is_written() {
    let sandbox = Sandbox::new("instructions-block-cap");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let before = snapshot(file.parent().unwrap());

    let plan = targets.plan(&file, &block_of(8192)).unwrap();
    assert_eq!((plan.block_bytes(), plan.max_block_bytes()), (8192, 8192));

    let result = targets.plan(&file, &block_of(8193));
    assert!(
        matches!(
            result,
            Err(Error::BlockTooLarge {
                bytes: 8193,
                cap: 8192
            })
        ),
        "{result:?}"
    );
    assert_eq!(snapshot(file.parent().unwrap()), before);
}

#[test]
fn apply_checks_the_block_against_its_own_cap() {
    let sandbox = Sandbox::new("instructions-block-cap-apply");
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let small = Settings::from_toml_str("max_block_bytes = 32").unwrap();
    let strict = Targets::new(vec![(Tool::Claude, file.clone())], small).unwrap();

    let result = strict.apply(&plan, DAY, |step| panic!("nothing to ask: {step:?}"));
    assert!(
        matches!(result, Err(Error::BlockTooLarge { cap: 32, .. })),
        "{result:?}"
    );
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
        Settings::from_toml_str("max_block_bytes = 0"),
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
            defaults.max_diff_cells,
            defaults.max_block_bytes
        ),
        (1_048_576, 99, 1_000_000, 8192)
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

/// A created file is private to its owner; a replaced one keeps the mode it had.
#[cfg(unix)]
#[test]
fn a_created_file_is_private_and_a_replaced_one_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("instructions-file-mode");
    let (file, targets) = claude(&sandbox);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

    targets
        .apply(&targets.plan(&file, BLOCK_V1).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o600, "created");

    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o644, "replaced");
}

#[cfg(windows)]
fn sddl(path: &Path) -> String {
    use std::process::Command;
    let script = format!("(Get-Acl -LiteralPath '{}').Sddl", path.display());
    // A module path inherited from a newer PowerShell breaks `Get-Acl` in this one.
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{error}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The copy takes nothing the folder grants others; the file written keeps its own access
/// list, the one it had before.
#[cfg(windows)]
#[test]
fn the_copy_takes_no_access_from_the_folder_and_the_file_keeps_its_own() {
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
    let before = sddl(&file);
    assert!(before.contains(";WD)"), "{before}");

    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();

    let copy = sddl(&applied.backup.unwrap());
    assert!(copy.contains("D:P") && !copy.contains(";WD)"), "{copy}");
    assert_eq!(sddl(&file), before);
}

/// The names of `dir`, without opening any of its entries.
fn entry_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A process stopped in the middle of `apply` (here a panic in the gate, which runs no
/// cleanup, as a killed process runs none) leaves in the tool folder only the instructions
/// file and its copies: never a file that a later run could not find without listing it.
#[test]
fn an_interrupted_apply_leaves_no_other_file_in_the_folder() {
    let sandbox = Sandbox::new("instructions-interrupted");
    let (file, targets) = claude(&sandbox);
    let before = format!("mine\n{BLOCK_V1}\n");
    fs::write(&file, &before).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();

    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        targets.apply(&plan, DAY, |step| match step {
            Step::Backup { .. } => panic!("the process stops here"),
            _ => Decision::Allowed,
        })
    }));

    assert!(stopped.is_err());
    assert_eq!(entry_names(file.parent().unwrap()), ["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
}

/// Files the tool keeps next to its instructions file, each one closed to the test process
/// while `apply` runs: opening one to read or write fails, so touching it fails the run.
struct Sentinels {
    dir: PathBuf,
    kept: BTreeMap<String, (Vec<u8>, SystemTime)>,
    #[cfg(windows)]
    held: Vec<fs::File>,
}

const SENTINELS: [&str; 3] = [".credentials.json", "settings.json", "AGENTS.override.md"];

impl Sentinels {
    fn put(dir: &Path) -> Self {
        let mut kept = BTreeMap::new();
        for name in SENTINELS {
            let path = dir.join(name);
            fs::write(&path, format!("sentinel {name}")).unwrap();
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            kept.insert(name.to_owned(), (fs::read(&path).unwrap(), modified));
        }
        let mut sentinels = Self {
            dir: dir.to_path_buf(),
            kept,
            #[cfg(windows)]
            held: Vec::new(),
        };
        sentinels.close();
        sentinels
    }

    #[cfg(windows)]
    fn close(&mut self) {
        use std::os::windows::fs::OpenOptionsExt;
        for name in SENTINELS {
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(self.dir.join(name))
                .unwrap();
            self.held.push(held);
        }
    }

    #[cfg(unix)]
    fn close(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for name in SENTINELS {
            fs::set_permissions(self.dir.join(name), fs::Permissions::from_mode(0o000)).unwrap();
        }
    }

    /// Opens them again and says whether each one still has its bytes and its time.
    fn intact(mut self) -> bool {
        #[cfg(windows)]
        self.held.clear();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in SENTINELS {
                fs::set_permissions(self.dir.join(name), fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
        }
        let now: BTreeMap<_, _> = SENTINELS
            .iter()
            .map(|name| {
                let path = self.dir.join(name);
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                (name.to_string(), (fs::read(&path).unwrap(), modified))
            })
            .collect();
        std::mem::take(&mut self.kept) == now
    }
}

/// The sentinel of ADR 0031: across create, append, replace, an unchanged plan, a file changed
/// after the plan and a refused gate, nothing in the folder but the instructions file and its
/// copies is opened, written or left behind.
#[test]
fn nothing_but_the_file_and_its_copies_is_touched_in_the_folder() {
    let sandbox = Sandbox::new("instructions-sentinel");
    let (file, targets) = claude(&sandbox);
    let dir = file.parent().unwrap().to_path_buf();
    let sentinels = Sentinels::put(&dir);
    let expected = |extra: &[&str]| {
        let mut names: Vec<String> = SENTINELS.iter().map(|name| name.to_string()).collect();
        names.extend(extra.iter().map(|name| name.to_string()));
        names.sort();
        names
    };

    targets
        .apply(&targets.plan(&file, BLOCK_V1).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "create");

    let unchanged = targets.plan(&file, BLOCK_V1).unwrap();
    assert_eq!(unchanged.change(), Change::Unchanged);
    targets.apply(&unchanged, DAY, allow).unwrap();
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "unchanged");

    let replace = targets.plan(&file, BLOCK_V2).unwrap();
    let refused = targets.apply(&replace, DAY, |_| Decision::Denied);
    assert!(matches!(refused, Err(Error::NotAuthorized)), "{refused:?}");
    let backup_refused = targets.apply(&replace, DAY, |step| match step {
        Step::Backup { .. } => Decision::Denied,
        _ => Decision::Allowed,
    });
    assert!(matches!(backup_refused, Err(Error::NotAuthorized)));
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "refused");

    fs::write(&file, format!("edited\n{BLOCK_V1}\n")).unwrap();
    let changed = targets.apply(&replace, DAY, allow);
    assert!(matches!(changed, Err(Error::Changed)), "{changed:?}");
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "changed");

    let replace = targets.plan(&file, BLOCK_V2).unwrap();
    targets.apply(&replace, DAY, allow).unwrap();
    let copy = "CLAUDE.md.antes-2026-12-03";
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md", copy]), "replace");

    fs::write(&file, "no markers\n").unwrap();
    let append = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(append.change(), Change::Append);
    targets.apply(&append, DAY, allow).unwrap();
    let second = "CLAUDE.md.antes-2026-12-03-2";
    assert_eq!(
        entry_names(&dir),
        expected(&["CLAUDE.md", copy, second]),
        "append"
    );

    assert!(sentinels.intact());
    assert!(sandbox.sentinel_is_intact());
}

/// Applies a replace plan while the gate, at `at`, gives the file a second name outside.
fn hard_link_at_gate(test: &str, at: fn(&Step<'_>) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let alias = sandbox.outside.join("alias.md");
    let result = targets.apply(&plan, DAY, |step| {
        if at(&step) {
            fs::hard_link(&file, &alias).unwrap();
        }
        Decision::Allowed
    });
    assert!(matches!(result, Err(Error::NotPlainFile)), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V1);
    assert_eq!(fs::read_to_string(&alias).unwrap(), BLOCK_V1);
}

#[test]
fn a_hard_link_made_while_the_write_is_decided_is_refused_before_writing() {
    hard_link_at_gate("instructions-hard-link-at-write", |step| {
        matches!(step, Step::Write { .. })
    });
}

#[test]
fn a_hard_link_made_while_the_copy_is_decided_is_refused_before_writing() {
    hard_link_at_gate("instructions-hard-link-at-copy", |step| {
        matches!(step, Step::Backup { .. })
    });
}

/// Applies a create plan while the gate puts `plant` at the name, pointing to a missing
/// entry outside: the file is not created there.
fn link_at_gate_on_create(test: &str, plant: fn(&Path, &Path) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let planted = sandbox.outside.join("planted.md");
    let mut linked = false;
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Write { into } = step {
            linked = plant(into, &planted);
        }
        Decision::Allowed
    });
    if !linked {
        return;
    }
    assert!(!planted.exists(), "created through the link");
    assert!(matches!(result, Err(Error::Changed)), "{result:?}");
}

/// Applies a replace plan while the gate puts `plant` at the first name of the copy,
/// pointing to a missing entry outside: the copy takes the next name instead.
fn link_at_gate_on_copy(test: &str, plant: fn(&Path, &Path) -> bool) {
    let sandbox = Sandbox::new(test);
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();
    let planted = sandbox.outside.join("planted-copy.md");
    let (mut asked, mut linked) = (0, false);
    let result = targets.apply(&plan, DAY, |step| {
        if let Step::Backup { into, .. } = step {
            asked += 1;
            if asked == 1 {
                linked = plant(into, &planted);
            }
        }
        Decision::Allowed
    });
    if !linked {
        return;
    }
    assert!(!planted.exists(), "copy created through the link");
    let backup = result.unwrap().backup.unwrap();
    assert_eq!(backup.file_name().unwrap(), "CLAUDE.md.antes-2026-12-03-2");
    assert_eq!(fs::read_to_string(&backup).unwrap(), BLOCK_V1);
    assert_eq!(fs::read_to_string(&file).unwrap(), BLOCK_V2.trim_end());
}

#[test]
fn a_dangling_file_link_put_while_the_gate_decides_is_not_followed_on_create() {
    link_at_gate_on_create("instructions-file-link-create", common::symlink);
}

#[test]
fn a_dangling_file_link_put_while_the_gate_decides_is_not_followed_on_copy() {
    link_at_gate_on_copy("instructions-file-link-copy", common::symlink);
}
