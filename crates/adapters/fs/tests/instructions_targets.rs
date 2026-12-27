//! Which paths and folders the managed instructions block accepts as targets.

mod common;
mod instructions_support;

use std::fs;
use std::path::{Path, PathBuf};

use ads_adapter_fs::instructions::{Error, Settings, Targets, Tool};
use common::{Sandbox, folder_link};
use instructions_support::{BLOCK_V1, BLOCK_V2, DAY, allow, claude, names, snapshot, targets};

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
