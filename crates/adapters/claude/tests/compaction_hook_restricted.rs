//! Restricted folders reached through repositories, worktrees and borrowed objects.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{Sandbox, assert_unchanged, link};

#[test]
fn commands_that_touch_a_restricted_folder_are_not_rewritten() {
    let sandbox = Sandbox::new("restricted");
    for cwd in ["restricted", "restricted/repo", ""] {
        sandbox.unchanged("git status", cwd, "Refused(RestrictedFolder)");
    }
    for command in ["ls ../restricted", "git -C ../restricted/repo status"] {
        sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
    }
}

#[test]
fn a_restricted_work_folder_stops_every_command() {
    let mut sandbox = Sandbox::new("work-folder");
    sandbox.set("--work-folder", &sandbox.path("restricted/repo"));
    sandbox.unchanged("git status", "open", "Refused(RestrictedFolder)");
}

#[test]
fn a_repository_with_a_restricted_folder_is_not_rewritten_from_another_of_its_folders() {
    let mut sandbox = Sandbox::new("repository");
    fs::create_dir_all(sandbox.root.join("open/secret")).unwrap();
    fs::create_dir_all(sandbox.root.join("other/.git")).unwrap();
    sandbox.set("--work-folder", &sandbox.path("other"));
    sandbox.rewritten("git status", "open/sub");

    sandbox.restrict(&["open/secret"]);
    sandbox.unchanged("git status", "open/sub", "Refused(RestrictedFolder)");
    let through_option = "git -C ../open/sub status";
    sandbox.unchanged(through_option, "other", "Refused(RestrictedFolder)");
    sandbox.rewritten("git status", "other");
}

#[test]
fn git_metadata_in_a_restricted_folder_stops_the_rewrite() {
    let sandbox = Sandbox::new("metadata");
    let write = |name: &str, text: &str| sandbox.write(name, text);
    let pointer = |name: &str| format!("gitdir: {}\n", sandbox.path(name));

    // A linked worktree of a repository in a restricted folder.
    write("restricted/repo/.git/worktrees/wt/commondir", "../..\n");
    write(
        "open/wt/.git",
        &pointer("restricted/repo/.git/worktrees/wt"),
    );
    // Only the folder shared by the worktrees is restricted.
    write(
        "open/store/wt/commondir",
        &sandbox.path("restricted/repo/.git"),
    );
    write("open/shared/.git", &pointer("open/store/wt"));
    // Objects borrowed from a restricted repository, directly and through another one.
    fs::create_dir_all(sandbox.root.join("restricted/repo/objects")).unwrap();
    write(
        "open/borrows/.git/objects/info/alternates",
        &sandbox.path("restricted/repo/objects"),
    );
    write(
        "open/chain/.git/objects/info/alternates",
        "../../../borrows/.git/objects\n",
    );
    for cwd in ["open/wt", "open/shared", "open/borrows", "open/chain"] {
        sandbox.unchanged("git log", cwd, "Refused(RestrictedFolder)");
    }
    sandbox.unchanged("git -C wt log", "open", "Refused(RestrictedFolder)");

    write("open/kept/.git/worktrees/wt/commondir", "../..\n");
    write("open/linked/.git", &pointer("open/kept/.git/worktrees/wt"));
    sandbox.rewritten("git log", "open/linked");

    write("open/broken/.git", "not a pointer\n");
    sandbox.unchanged("git log", "open/broken", "Folder");
}

#[test]
fn a_bare_repository_that_borrows_restricted_objects_is_not_rewritten() {
    let sandbox = Sandbox::new("bare");
    sandbox.git_folder("open/bare.git", "[core]\n\tbare = true\n");
    fs::create_dir_all(sandbox.root.join("restricted/repo/objects")).unwrap();
    let alternates = "open/bare.git/objects/info/alternates";
    sandbox.write(alternates, "");
    sandbox.rewritten("git log --oneline", "open/bare.git");

    sandbox.write(alternates, &sandbox.path("restricted/repo/objects"));
    for cwd in ["open/bare.git", "open/bare.git/refs"] {
        sandbox.unchanged("git log --oneline", cwd, "Refused(RestrictedFolder)");
    }
    let through_option = "git -C bare.git log";
    sandbox.unchanged(through_option, "open", "Refused(RestrictedFolder)");
}

#[test]
fn what_looks_like_a_repository_does_not_hide_the_one_around_it() {
    let mut sandbox = Sandbox::new("around");
    fs::create_dir_all(sandbox.root.join("outer/secret")).unwrap();
    sandbox.git_folder("outer/.git", "[core]\n\tbare = false\n");
    // Git refuses both and goes on to `outer`.
    sandbox.git_folder("outer/fake", "[core]\n\tbare = true\n");
    sandbox.write("outer/fake/HEAD", "junk\n");
    fs::create_dir_all(sandbox.root.join("outer/empty/.git")).unwrap();
    sandbox.set("--work-folder", &sandbox.path("open"));

    let folders = ["outer/.git", "outer/.git/refs", "outer/fake", "outer/empty"];
    let through_option = "git -C ../outer/.git log --oneline --stat";
    for cwd in folders {
        sandbox.rewritten("git log --oneline --stat", cwd);
    }
    sandbox.rewritten(through_option, "open");

    sandbox.restrict(&["outer/secret"]);
    for cwd in folders {
        for command in ["git log --oneline --stat", "git status --short"] {
            sandbox.unchanged(command, cwd, "Refused(RestrictedFolder)");
        }
    }
    sandbox.unchanged(through_option, "open", "Refused(RestrictedFolder)");
}

#[test]
fn a_linked_worktree_shares_the_restrictions_of_the_other_worktrees() {
    let sandbox = Sandbox::new("linked");
    sandbox.git_folder("main/.git", "[core]\n\tbare = false\n");
    sandbox.linked_worktree("linked", "main/.git");
    for folder in ["main/secret", "linked/secret"] {
        fs::create_dir_all(sandbox.root.join(folder)).unwrap();
    }
    for cwd in ["main", "linked"] {
        sandbox.rewritten("git log --oneline --stat", cwd);
    }
    for restricted in ["main/secret", "linked/secret"] {
        sandbox.restrict(&[restricted]);
        for cwd in ["main", "linked", "main/.git/worktrees/wt"] {
            sandbox.unchanged("git log --oneline --stat", cwd, "Refused(RestrictedFolder)");
        }
    }
}

#[test]
fn git_status_checks_the_repositories_below_the_one_it_runs_in() {
    let sandbox = Sandbox::new("nested");
    sandbox.git_folder("restricted/repo/.git", "[core]\n\tbare = false\n");
    sandbox.git_folder("open/nested/.git", "[core]\n\tbare = false\n");
    let pointer = |name: &str| format!("gitdir: {}\n", sandbox.path(name));
    sandbox.write("open/file/.git", &pointer("open/nested/.git"));
    let alternates = "open/nested/.git/objects/info/alternates";
    sandbox.write(alternates, "");
    sandbox.rewritten("git status", "open");

    // The history of the nested repository is borrowed.
    sandbox.write(alternates, &sandbox.path("restricted/repo/.git/objects"));
    sandbox.unchanged("git status", "open", "Refused(RestrictedFolder)");
    // `git log` does not read it.
    sandbox.rewritten("git log", "open");
    sandbox.write(alternates, "");
    sandbox.rewritten("git status", "open");

    // The nested `.git` is a file that names a folder elsewhere.
    sandbox.write("open/file/.git", &pointer("restricted/repo/.git"));
    sandbox.unchanged("git status", "open", "Refused(RestrictedFolder)");
    sandbox.write("open/file/.git", &pointer("open/nested/.git"));
    sandbox.rewritten("git status", "open");

    // A submodule keeps its folder in the repository around it, and names its worktree there.
    let config = "[core]\n\tbare = false\n\tworktree = ../../../file\n";
    sandbox.git_folder("open/.git/modules/file", config);
    sandbox.write("open/file/.git", "gitdir: ../.git/modules/file\n");
    sandbox.unchanged("git status", "open", "Folder");
    sandbox.write("open/file/.git", &pointer("open/nested/.git"));

    // The nested `.git` is a link.
    fs::create_dir_all(sandbox.root.join("open/linked")).unwrap();
    let place = PathBuf::from(sandbox.path("open/linked/.git"));
    link(&PathBuf::from(sandbox.path("restricted/repo/.git")), &place);
    sandbox.unchanged("git status", "open", "Refused(RestrictedFolder)");
    link(&PathBuf::from(sandbox.path("open/nested/.git")), &place);
    sandbox.rewritten("git status", "open");
}

#[test]
fn a_worktree_that_is_not_on_the_disk_is_compared_by_its_text() {
    let sandbox = Sandbox::new("missing-worktree");
    sandbox.git_folder("main/.git", "[core]\n\tbare = false\n");
    sandbox.restrict(&["unmounted"]);
    let gitdir = "main/.git/worktrees/wt/gitdir";
    sandbox.write(gitdir, &sandbox.path("deleted/wt/.git"));
    sandbox.rewritten("git log", "main");
    // Git takes the white space off the end, and then `.git` only when it is there.
    for end in ["/ \n", "\n", " \t\r\n"] {
        sandbox.write(gitdir, &format!("{}{end}", sandbox.path("deleted")));
        sandbox.rewritten("git log", "main");
    }
    for pointer in [
        sandbox.path("unmounted/wt/.git"),
        "../../../../unmounted/wt/.git".to_owned(),
    ] {
        sandbox.write(gitdir, &pointer);
        sandbox.unchanged("git log", "main", "Refused(RestrictedFolder)");
    }
}

/// By the time of the last access, which the answer does not show.
#[test]
fn nothing_is_opened_in_a_restricted_folder_a_nested_repository_names() {
    let sandbox = Sandbox::new("nested-opened");
    sandbox.git_folder("restricted/repo/.git", "[core]\n\tbare = false\n");
    sandbox.linked_worktree("restricted/wt", "restricted/repo/.git");
    let pointer = sandbox.path("restricted/repo/.git");
    sandbox.write("open/nested/.git", &format!("gitdir: {pointer}\n"));
    sandbox.write("control", "");
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let accessed = |name: &str| {
        fs::metadata(sandbox.root.join(name))
            .unwrap()
            .accessed()
            .unwrap()
    };
    let files = [
        "control",
        "restricted/repo/.git/config",
        "restricted/repo/.git/HEAD",
        "restricted/repo/.git/worktrees/wt/gitdir",
        "restricted/repo/.git/worktrees/wt/commondir",
    ];
    for name in files {
        let file = fs::File::options()
            .write(true)
            .open(sandbox.root.join(name));
        let times = fs::FileTimes::new().set_accessed(old);
        file.unwrap().set_times(times).unwrap();
    }
    let output = sandbox.call("git status", "open");
    for name in &files[1..] {
        assert_eq!(accessed(name), old, "{name} was opened");
    }
    assert_unchanged(&output, "Refused(RestrictedFolder)");
    fs::read(sandbox.root.join("control")).unwrap();
    if accessed("control") == old {
        eprintln!("this disk does not record reads: only the answer was checked");
    }
}

#[test]
fn the_repository_a_chain_of_folders_reaches_is_checked() {
    let sandbox = Sandbox::new("chain");
    fs::create_dir_all(sandbox.root.join("plain/sub")).unwrap();
    fs::create_dir_all(sandbox.root.join("restricted/repo/objects")).unwrap();
    sandbox.git_folder("other/.git", "[core]\n\tbare = false\n");
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    let alternates = "other/.git/objects/info/alternates";
    let borrowed = sandbox.path("restricted/repo/objects");
    for (target, objects, restricted) in [
        ("other", "", false),
        ("other", borrowed.as_str(), true),
        ("restricted/repo", "", true),
    ] {
        sandbox.write(alternates, objects);
        link(&at(target), &at("plain/sub/link"));
        for command in ["git -C sub -C link log", "git -C sub -C link status"] {
            if restricted {
                sandbox.unchanged(command, "plain", "Refused(RestrictedFolder)");
            } else {
                sandbox.rewritten(command, "plain");
            }
        }
    }
}

#[test]
fn the_repository_around_a_file_that_does_not_exist_is_checked() {
    let sandbox = Sandbox::new("missing-file");
    sandbox.git_folder("other/.git", "[core]\n\tbare = false\n");
    for folder in ["other/sub", "other/secret"] {
        fs::create_dir_all(sandbox.root.join(folder)).unwrap();
    }
    let at = |name: &str| PathBuf::from(sandbox.path(name));
    link(&at("other/sub"), &at("open/link"));
    let command = "git log --format=link/new/file";
    sandbox.rewritten(command, "open");
    sandbox.restrict(&["other/secret"]);
    sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
}
