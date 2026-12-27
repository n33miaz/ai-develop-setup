//! Variables, settings and layouts of git that decide whether a command is rewritten.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use ads_adapter_claude::compaction_hook::{HARMLESS_SETTINGS, HARMLESS_VARIABLES};
use common::{
    Sandbox, answer, assert_unchanged, finish, payload, run_with, text, without_git_variables,
};

#[test]
fn the_configuration_of_every_worktree_is_checked() {
    let sandbox = Sandbox::new("worktree-configuration");
    let config = "[core]\n\tbare = false\n[extensions]\n\tworktreeConfig = true\n";
    sandbox.git_folder("main/.git", config);
    sandbox.linked_worktree("linked", "main/.git");
    let moved = sandbox.path("restricted/repo").replace('\\', "/");
    for name in [
        "main/.git/worktrees/wt/config.worktree",
        "main/.git/config.worktree",
    ] {
        for (text, kept) in [
            (String::new(), true),
            (format!("[core]\n\tworktree = {moved}\n"), false),
            ("[include]\n\tpath = other\n".to_owned(), false),
            (String::new(), true),
        ] {
            sandbox.write(name, &text);
            for cwd in ["main", "linked"] {
                if kept {
                    sandbox.rewritten("git log", cwd);
                } else {
                    sandbox.unchanged("git log", cwd, "Folder");
                }
            }
        }
    }
}

#[test]
fn a_variable_of_git_that_is_not_listed_stops_the_rewrite() {
    let sandbox = Sandbox::new("variables");
    let value = sandbox.path("restricted/repo");
    let call = |command: &str, variables: &[(&str, &str)]| {
        let input = payload(command, &sandbox.path("open")).to_string();
        run_with(&sandbox.args(), input.as_bytes(), variables)
    };
    for name in [
        "GIT_DIR",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_NOT_KNOWN",
        "XDG_CONFIG_HOME",
    ] {
        for command in ["git log", "git status"] {
            assert_unchanged(&call(command, &[(name, &value)]), "Environment");
        }
        answer(&call("ls", &[(name, &value)]));
    }
    for name in HARMLESS_VARIABLES {
        answer(&call("git log", &[(name, &value)]));
    }
    // The names have no case on Windows only.
    let lower = call("git log", &[("git_dir", &value)]);
    if cfg!(windows) {
        assert_unchanged(&lower, "Environment");
    } else {
        answer(&lower);
    }
    // The folder git uses when the variable is not set.
    let usual = text(&Path::new(&value).join(".config"));
    let home = ("HOME", value.as_str());
    answer(&call("git log", &[home, ("XDG_CONFIG_HOME", &usual)]));
    answer(&call("git log", &[("XDG_CONFIG_HOME", "")]));
    // Without restricted folders there is nothing to protect.
    sandbox.restrict(&[]);
    answer(&call("git log", &[("GIT_DIR", &value)]));
}

#[test]
fn a_setting_of_the_repository_that_is_not_listed_stops_the_rewrite() {
    let sandbox = Sandbox::new("settings");
    let write = |setting: &str| {
        let (section, key) = setting.rsplit_once('.').unwrap();
        let section = section.replace(".*", " \"a.b\"");
        let text = format!("# a comment\n[{section}] ; another\n\n\t{key} = x\n");
        sandbox.write("open/.git/config", &text);
    };
    for setting in HARMLESS_SETTINGS {
        write(setting);
        sandbox.rewritten("git log", "open");
        // The same key means something else, or nothing, in another section.
        write(&format!("other.{setting}"));
        sandbox.unchanged("git log", "open", "Folder");
    }
    for setting in [
        "mailmap.file",
        "core.attributesfile",
        "core.*.bare",
        "log.showsignature",
        "remote.*.promisor",
        "not.known",
    ] {
        write(setting);
        for command in ["git log", "git status"] {
            sandbox.unchanged(command, "open", "Folder");
        }
    }
}

fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    without_git_variables(&mut command);
    let user = ["-c", "user.name=a", "-c", "user.email=a@example.invalid"];
    let local = ["-c", "protocol.file.allow=always"];
    command
        .current_dir(folder)
        .args(user)
        .args(local)
        .args(args);
    command.env("GIT_CONFIG_NOSYSTEM", "1");
    command.env("GIT_CONFIG_GLOBAL", folder.join("no-such-file"));
    let output = finish(&mut command, b"");
    let reason = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {reason}");
}

/// What git itself writes, with the version of the machine.
#[test]
fn ordinary_repositories_go_through_the_compactor() {
    let sandbox = Sandbox::new("ordinary");
    let at = |name: &str| sandbox.root.join(name);
    // A previous run left the same ones.
    if !at("ready").exists() {
        git(&sandbox.root, &["init", "plain"]);
        git(&at("plain"), &["commit", "--allow-empty", "-m", "a"]);
        git(&sandbox.root, &["clone", "plain", "clone"]);
        git(&at("clone"), &["config", "user.name", "a"]);
        git(&at("clone"), &["config", "user.email", "a@example.invalid"]);
        git(
            &at("clone"),
            &["checkout", "-b", "topic", "--track", "@{u}"],
        );
        git(&at("clone"), &["worktree", "add", "../linked"]);
        git(&sandbox.root, &["clone", "plain", "around"]);
        git(&at("around"), &["submodule", "add", "../plain", "sub"]);
        git(&at("around"), &["commit", "-m", "b"]);
        git(&sandbox.root, &["clone", "around", "initialized"]);
        git(&at("initialized"), &["submodule", "init"]);
        sandbox.write("ready", "");
    }
    for cwd in ["plain", "clone", "linked", "initialized"] {
        for command in ["git log", "git status"] {
            sandbox.rewritten(command, cwd);
        }
    }
    sandbox.rewritten("git log", "around");
}

/// Each folder of a worktree costs three: the entry and the two files looked for in it.
#[test]
fn the_folders_of_the_worktrees_count_for_the_limit() {
    let sandbox = Sandbox::new("many-worktrees");
    let folders = |count: usize| {
        let folder = sandbox.root.join("open/.git/worktrees");
        (0..count).map(move |number| folder.join(number.to_string()))
    };
    let count = 33_400;
    for folder in folders(count) {
        fs::create_dir_all(folder).unwrap();
    }
    sandbox.unchanged("git log", "open", "Folder");
    for folder in folders(count).skip(10) {
        fs::remove_dir(folder).unwrap();
    }
    sandbox.rewritten("git log", "open");
}

/// A long section name and many lines: one copy for each would not fit in the memory given here.
#[cfg(target_os = "linux")]
#[test]
fn a_configuration_with_many_lines_does_not_take_more_memory() {
    let sandbox = Sandbox::new("memory");
    let (name, lines) = ("a".repeat(64 << 10), "\n# a".repeat(10_000));
    let config = format!("[remote \"{name}\"]{lines}\n\turl = a\n");
    sandbox.write("open/.git/config", &config);
    let mut command = Command::new("sh");
    without_git_variables(&mut command);
    command.args(["-c", "ulimit -v 262144 && exec \"$0\" \"$@\""]);
    command.arg(env!("CARGO_BIN_EXE_ads-compaction-hook"));
    command.args(sandbox.args());
    let input = payload("git log", &sandbox.path("open")).to_string();
    answer(&finish(&mut command, input.as_bytes()));
}

/// Git does not record where the main worktree of a git folder kept elsewhere is.
#[test]
fn a_git_folder_whose_main_worktree_is_unknown_is_not_rewritten() {
    let sandbox = Sandbox::new("separate");
    sandbox.linked_worktree("linked", "store/main.git");
    sandbox.git_folder("store/main.git", "[core]\n\tbare = true\n");
    for cwd in ["linked", "store/main.git"] {
        sandbox.rewritten("git log", cwd);
    }
    for config in [
        "[core]\n\tbare = false\n",
        "[core]\n\tbare = false\n[other]\n\tbare = true\n",
        "[other]\n\tbare = true\n",
        "[core \"other\"]\n\tbare = true\n",
        "[core]\n\tbare = true\n\tbare = false\n",
        "[core]\n\tbare = true\n[Core] Bare = no\n",
        // The value is `= true`, which git refuses.
        "[core]\n\tbare == true\n",
        // The last line is part of the value before it.
        "[core]\n\tbare = false\n\teditor = a\\\n\tbare = true\n",
    ] {
        sandbox.git_folder("store/main.git", config);
        for cwd in ["linked", "store/main.git"] {
            sandbox.unchanged("git log", cwd, "Folder");
        }
    }
}

#[test]
fn the_configuration_of_a_worktree_does_not_make_the_repository_bare() {
    let sandbox = Sandbox::new("separate-worktree");
    sandbox.linked_worktree("linked", "store/main.git");
    let folders = ["store/main.git", "store/main.git/worktrees/wt"];
    for (shared, own, kept) in [
        ("true", "", true),
        ("true", "[core]\n\tbare = false\n", false),
        ("false", "[core]\n\tbare = true\n", false),
    ] {
        sandbox.git_folder("store/main.git", &format!("[core]\n\tbare = {shared}\n"));
        for folder in folders {
            for other in folders {
                sandbox.write(&format!("{other}/config.worktree"), "");
            }
            sandbox.write(&format!("{folder}/config.worktree"), own);
            for cwd in ["linked", "store/main.git"] {
                if kept {
                    sandbox.rewritten("git log", cwd);
                } else {
                    sandbox.unchanged("git log", cwd, "Folder");
                }
            }
        }
    }
}

#[test]
fn a_repository_that_moves_its_worktree_is_not_rewritten() {
    let sandbox = Sandbox::new("moved-worktree");
    let git = sandbox.root.join("open/.git");
    let config = |name: &str, text: &str| {
        for other in ["config", "config.worktree"] {
            fs::write(git.join(other), "").unwrap();
        }
        fs::write(git.join(name), text).unwrap();
    };
    config(
        "config",
        "[core]\n\tbare = false\n[extensions]\n\tworktreeConfig = true\n",
    );
    sandbox.rewritten("git status", "open");

    let moved = sandbox.path("restricted/repo").replace('\\', "/");
    for (name, text) in [
        ("config", format!("[core]\n\tWorkTree = {moved}\n")),
        ("config", format!("\u{feff}[core] worktree={moved}\n")),
        ("config", "[include]\n\tpath = other\n".to_owned()),
        ("config.worktree", format!("[core]\r\nworktree={moved}\r\n")),
        ("config", format!("[x \"]\"] [core] worktree = {moved}\n")),
        (
            "config",
            format!("[x \"\\\"]\"] [core] worktree = {moved}\n"),
        ),
        ("config", "[core\n".to_owned()),
    ] {
        config(name, &text);
        sandbox.unchanged("git status", "open", "Folder");
    }
}
