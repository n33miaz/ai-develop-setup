//! Links that may lead into a restricted folder.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{Sandbox, link};

#[test]
fn a_link_below_a_repository_into_a_restricted_folder_stops_the_rewrite() {
    let sandbox = Sandbox::new("link-below");
    for folder in ["open/kept", "open/deep", "elsewhere"] {
        fs::create_dir_all(sandbox.root.join(folder)).unwrap();
    }
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    link(&at("elsewhere"), &at("open/deep/out"));
    link(&at("open"), &at("elsewhere/back"));
    let restricted = at("restricted/repo");
    let commands = [
        "git status --short",
        "git -C sub status",
        "git log",
        "git log --stat",
    ];

    // Where a tracked folder was, and behind a link that leads out of the repository.
    for place in ["open/data", "elsewhere/data"] {
        link(&at("open/kept"), &at(place));
        for command in commands {
            sandbox.rewritten(command, "open");
        }
        link(&restricted, &at(place));
        for command in commands {
            sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
        }
        link(&at("open/kept"), &at(place));
    }
}

/// `ls` names such a link and does not enter it, so only the links it is given count.
#[test]
fn a_link_below_the_folder_ls_lists_does_not_stop_the_rewrite() {
    let sandbox = Sandbox::new("link-below-ls");
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    fs::create_dir_all(at("open/deep")).unwrap();
    link(&at("restricted/repo"), &at("open/deep/data"));

    for command in ["ls", "ls -la deep", "ls -R"] {
        sandbox.rewritten(command, "open");
    }
    // What the link leads to is shown without entering it.
    for command in ["ls -lL deep", "ls -lF deep", "ls -l --color deep"] {
        sandbox.unchanged(command, "open", "Refused(Unrecognized)");
    }
    sandbox.unchanged("ls deep/data", "open", "Refused(RestrictedFolder)");
}

#[test]
fn a_link_inside_a_git_folder_into_a_restricted_folder_stops_the_rewrite() {
    let sandbox = Sandbox::new("link-inside");
    for repository in ["restricted/repo", "main"] {
        sandbox.git_folder(&format!("{repository}/.git"), "[core]\n\tbare = false\n");
    }
    sandbox.linked_worktree("linked", "main/.git");
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    for folder in ["restricted/repo/.git/objects/pack", "kept"] {
        fs::create_dir_all(sandbox.root.join(folder)).unwrap();
    }
    for (place, target) in [
        (
            "main/.git/objects/pack",
            "restricted/repo/.git/objects/pack",
        ),
        ("main/.git/refs/heads", "restricted/repo/.git/refs"),
    ] {
        for (target, restricted) in [("kept", false), (target, true), ("kept", false)] {
            link(&at(target), &at(place));
            for cwd in ["main", "linked"] {
                for command in ["git log", "git status"] {
                    if restricted {
                        sandbox.unchanged(command, cwd, "Refused(RestrictedFolder)");
                    } else {
                        sandbox.rewritten(command, cwd);
                    }
                }
            }
        }
    }
}

#[test]
fn a_missing_worktree_below_a_link_is_compared_by_where_the_link_leads() {
    let sandbox = Sandbox::new("missing-below-link");
    sandbox.git_folder("main/.git", "[core]\n\tbare = false\n");
    let gitdir = sandbox.path("moved/deleted/wt/.git");
    sandbox.write("main/.git/worktrees/wt/gitdir", &gitdir);
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    link(&at("open"), &at("moved"));
    sandbox.rewritten("git log", "main");
    link(&at("restricted"), &at("moved"));
    sandbox.unchanged("git log", "main", "Refused(RestrictedFolder)");
}

#[cfg(unix)]
#[test]
fn a_link_to_a_restricted_folder_is_followed() {
    let sandbox = Sandbox::new("link");
    let link = sandbox.root.join("open/link");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(sandbox.root.join("restricted/repo"), &link).unwrap();
    sandbox.unchanged("git status", "open/link", "Refused(RestrictedFolder)");
    for command in ["ls link", "git -C link status"] {
        sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
    }

    // The link itself is the configured path, and the command names the folder behind it.
    sandbox.restrict(&["open/link"]);
    sandbox.unchanged("ls", "restricted/repo", "Refused(RestrictedFolder)");
}

/// The values and the folders that only an option names.
#[test]
fn a_link_in_the_value_of_an_option_is_followed() {
    let sandbox = Sandbox::new("option-link");
    fs::create_dir_all(sandbox.root.join("open/kept")).unwrap();
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    for (target, restricted) in [("open/kept", false), ("restricted/repo", true)] {
        link(&at(target), &at("open/link"));
        link(&at(target), &at("open/sub/inner"));
        // None of the files exists, so only the folder they would be in tells where they are.
        for command in [
            "git log -Olink/order",
            "git log -wOlink/order",
            "git log --output=link/out",
            "git log --output=link/new/file",
            "git log topic:link/file",
            "git -C sub log -Oinner/order",
            "git -C sub log --output=inner/out",
            "git -C sub log inner/file",
        ] {
            if restricted {
                sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
            } else if cfg!(windows) && command.contains("O") {
                // Any of the letters may be the option, and `/order` alone names no drive.
                sandbox.unchanged(command, "open", "Folder");
            } else {
                sandbox.rewritten(command, "open");
            }
        }
    }
}
