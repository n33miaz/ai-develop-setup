//! Runs the real program against folders of its own. Nothing here reads the settings of a tool.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use ads_adapter_claude::compaction_hook::{HARMLESS_SETTINGS, HARMLESS_VARIABLES};
use serde_json::{Value, json};

const POLICY: &str = include_str!("../../../../defaults/output-compaction.toml");
const INSTRUCTIONS: &str = include_str!("../../../../defaults/instructions.toml");

struct Sandbox {
    root: PathBuf,
    /// The value of each option, in the order given to the program.
    options: Vec<(&'static str, String)>,
}

impl Sandbox {
    /// `open` is a repository the sessions work in, `restricted` is beside it, and the executor
    /// has the setting on.
    fn new(name: &str) -> Self {
        // Outside of the build folder, which is inside the repository of this product.
        let base = text(&fs::canonicalize(std::env::temp_dir()).unwrap());
        let base = base.strip_prefix(r"\\?\").unwrap_or(&base);
        let root = Path::new(base).join("ads-compaction-hook").join(name);
        for folder in ["open/.git", "open/sub", "restricted/repo"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let sandbox = Self {
            options: vec![
                ("--role", "executor".to_owned()),
                ("--policy", text(&root.join("policy.toml"))),
                ("--instructions", text(&root.join("instructions.toml"))),
                (
                    "--compactor",
                    env!("CARGO_BIN_EXE_ads-compaction-hook").to_owned(),
                ),
                ("--work-folder", text(&root.join("open"))),
            ],
            root,
        };
        sandbox.policy("enabled_roles = []", "enabled_roles = [\"executor\"]");
        sandbox.restrict(&["restricted"]);
        sandbox
    }

    fn path(&self, name: &str) -> String {
        // The contract of the restricted folders refuses mixed separators.
        text(&self.root.join(name).components().collect::<PathBuf>())
    }

    /// Writes the shipped policy with one change.
    fn policy(&self, from: &str, to: &str) {
        fs::write(self.root.join("policy.toml"), replaced(POLICY, from, to)).unwrap();
    }

    /// Writes the shipped instructions with these folders of the sandbox restricted.
    fn restrict(&self, folders: &[&str]) {
        let folders: Vec<String> = folders
            .iter()
            .map(|folder| format!("'{}'", self.path(folder)))
            .collect();
        let list = format!("\nrestricted_paths = [{}]\n", folders.join(", "));
        let text = replaced(INSTRUCTIONS, "\nrestricted_paths = []\n", &list);
        fs::write(self.root.join("instructions.toml"), text).unwrap();
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    /// What git needs to take the folder for the one of a repository.
    fn git_folder(&self, name: &str, config: &str) {
        for folder in ["objects", "refs"] {
            fs::create_dir_all(self.root.join(name).join(folder)).unwrap();
        }
        self.write(&format!("{name}/HEAD"), "ref: refs/heads/main\n");
        self.write(&format!("{name}/config"), config);
    }

    /// A worktree at `name` linked to the repository whose git folder is `common`.
    fn linked_worktree(&self, name: &str, common: &str) {
        let admin = format!("{common}/worktrees/wt");
        self.write(&format!("{admin}/HEAD"), "ref: refs/heads/wt\n");
        self.write(&format!("{admin}/commondir"), "../..\n");
        let pointer = self.path(&format!("{name}/.git"));
        self.write(&format!("{admin}/gitdir"), &format!("{pointer}\n"));
        let pointer = self.path(&admin);
        self.write(&format!("{name}/.git"), &format!("gitdir: {pointer}\n"));
    }

    fn set(&mut self, option: &str, value: &str) {
        let found = self.options.iter_mut().find(|(name, _)| *name == option);
        found.unwrap().1 = value.to_owned();
    }

    fn args(&self) -> Vec<&str> {
        let options = self.options.iter();
        options
            .flat_map(|(name, value)| [*name, value.as_str()])
            .collect()
    }

    fn send(&self, payload: &[u8]) -> Output {
        run(&self.args(), payload)
    }

    fn call(&self, command: &str, cwd: &str) -> Output {
        self.send(payload(command, &self.path(cwd)).to_string().as_bytes())
    }

    #[track_caller]
    fn rewritten(&self, command: &str, cwd: &str) {
        let answer = answer(&self.call(command, cwd));
        let compactor = env!("CARGO_BIN_EXE_ads-compaction-hook");
        assert_eq!(
            answer["hookSpecificOutput"]["updatedInput"]["command"],
            format!("'{compactor}' {command}")
        );
    }

    #[track_caller]
    fn unchanged(&self, command: &str, cwd: &str, reason: &str) {
        assert_unchanged(&self.call(command, cwd), reason);
    }
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    let text = text.replace("\r\n", "\n");
    assert!(text.contains(from), "{from} not in defaults");
    text.replace(from, to)
}

fn payload(command: &str, cwd: &str) -> Value {
    json!({
        "session_id": "s",
        "transcript_path": "t",
        "cwd": cwd,
        "permission_mode": "default",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": command, "description": "d", "timeout": 5000 },
        "tool_use_id": "u",
    })
}

fn run(args: &[&str], input: &[u8]) -> Output {
    run_with(args, input, &[])
}

fn run_with(args: &[&str], input: &[u8], variables: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ads-compaction-hook"));
    without_git_variables(&mut command);
    command.args(args).envs(variables.iter().copied());
    finish(&mut command, input)
}

/// A git hook or a tool that runs the tests sets some of them.
fn without_git_variables(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy().to_ascii_uppercase();
        if text.starts_with("GIT_") || text == "XDG_CONFIG_HOME" {
            command.env_remove(name);
        }
    }
}

fn finish(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[track_caller]
fn answer(output: &Output) -> Value {
    let reason = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{reason}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("no answer: {reason}"))
}

/// Exit code 0 and an empty standard output: the tool runs the command as it was written.
#[track_caller]
fn assert_unchanged(output: &Output, reason: &str) {
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim_end(),
        format!("ads-compaction-hook: unchanged: {reason}")
    );
}

#[test]
fn a_listed_command_goes_through_the_compactor_and_keeps_its_other_fields() {
    let sandbox = Sandbox::new("listed");
    let compactor = env!("CARGO_BIN_EXE_ads-compaction-hook");
    assert_eq!(
        answer(&sandbox.call("git log -20", "open")),
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "command": format!("'{compactor}' git log -20"),
                "description": "d",
                "timeout": 5000,
            },
        }})
    );
    for command in ["git status", "ls -la sub", "git -C sub log --format=%h"] {
        sandbox.rewritten(command, "open");
    }
}

#[test]
fn the_shipped_policy_changes_nothing() {
    let sandbox = Sandbox::new("shipped");
    fs::write(sandbox.root.join("policy.toml"), POLICY).unwrap();
    sandbox.unchanged("git status", "open", "Refused(RoleDisabled)");
}

#[test]
fn another_role_changes_nothing() {
    let mut sandbox = Sandbox::new("role");
    sandbox.set("--role", "reviewer");
    sandbox.unchanged("git status", "open", "Refused(RoleDisabled)");
}

#[test]
fn diffs_are_never_rewritten_even_when_the_policy_includes_them() {
    let sandbox = Sandbox::new("diffs");
    for include in ["include_diffs = false", "include_diffs = true"] {
        let text = replaced(
            POLICY,
            "enabled_roles = []",
            "enabled_roles = [\"executor\"]",
        );
        let text = replaced(&text, "include_diffs = false", include);
        fs::write(sandbox.root.join("policy.toml"), text).unwrap();
        for command in [
            "git diff",
            "git -C sub diff HEAD~1",
            "git log -p",
            "git status -v",
        ] {
            sandbox.unchanged(command, "open", "Refused(Diff)");
        }
        sandbox.unchanged("git status && git diff", "open", "Refused(Unrecognized)");
        sandbox.unchanged("git show", "open", "Refused(Unrecognized)");
        sandbox.rewritten("git log -3", "open");
    }
}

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

/// A junction on Windows, which needs no privilege, and a symbolic link elsewhere.
fn link(target: &Path, link: &Path) {
    // What a previous run left: removing a link does not touch its target.
    let _ = fs::remove_dir(link).or_else(|_| fs::remove_file(link));
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J", &text(link), &text(target)])
            .stdout(Stdio::null())
            .status();
        assert!(made.unwrap().success());
    }
}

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

#[test]
fn an_argument_named_status_does_not_make_the_command_git_status() {
    let sandbox = Sandbox::new("subcommand");
    let text = replaced(
        POLICY,
        "enabled_roles = []",
        "enabled_roles = [\"executor\"]",
    );
    let listed = "commands = [\"git status\", \"git log\", \"ls\"]";
    let text = replaced(&text, listed, "commands = [\"git log\"]");
    fs::write(sandbox.root.join("policy.toml"), text).unwrap();
    fs::create_dir_all(sandbox.root.join("open/status")).unwrap();
    let place = PathBuf::from(sandbox.path("open/link"));
    link(&PathBuf::from(sandbox.path("open/sub")), &place);
    for command in ["git log status", "git -C status log"] {
        sandbox.rewritten(command, "open");
    }
}

#[cfg(unix)]
fn make_pipe(path: &Path) {
    let _ = fs::remove_file(path);
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
}

/// Opened for both, a pipe does not wait, and whoever waits for its other end goes on.
#[cfg(unix)]
fn release_pipe(path: &Path) {
    drop(fs::File::options().read(true).write(true).open(path));
}

/// Reading a pipe waits for its other end.
#[cfg(unix)]
#[test]
fn a_pipe_in_the_place_of_a_file_of_git_is_not_read() {
    let sandbox = Sandbox::new("pipe");
    let pipe = sandbox.root.join("open/.git/config");
    make_pipe(&pipe);
    // It lets a program that opens the pipe go on, so that the test fails instead of waiting.
    let writer = {
        let pipe = pipe.clone();
        std::thread::spawn(move || drop(fs::OpenOptions::new().write(true).open(pipe)))
    };
    sandbox.unchanged("git log", "open", "Folder");
    release_pipe(&pipe);
    writer.join().unwrap();
}

/// The entry changes all the time, so in some of the runs it does between any two steps of the hook.
#[cfg(unix)]
#[test]
fn a_file_that_becomes_a_pipe_while_it_is_checked_does_not_hold_the_hook() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let sandbox = Sandbox::new("swapped");
    let at = |name: &str| sandbox.root.join(name);
    fs::write(at("file"), "").unwrap();
    make_pipe(&at("pipe"));
    let stop = AtomicBool::new(false);
    let (sender, ended) = std::sync::mpsc::channel();
    let in_time = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                for name in ["file", "pipe"] {
                    let _ = fs::remove_file(at("next"));
                    fs::hard_link(at(name), at("next")).unwrap();
                    fs::rename(at("next"), at("open/.git/config")).unwrap();
                }
            }
        });
        scope.spawn(|| {
            for _ in 0..500 {
                if !stop.load(SeqCst) {
                    sandbox.call("git log", "open");
                }
            }
            sender.send(()).unwrap();
        });
        let in_time = ended
            .recv_timeout(std::time::Duration::from_secs(60))
            .is_ok();
        stop.store(true, SeqCst);
        release_pipe(&at("pipe"));
        in_time
    });
    assert!(in_time, "the hook waited for the pipe");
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
fn a_network_path_in_a_file_of_git_is_not_contacted() {
    let sandbox = Sandbox::new("network-pointer");
    for path in [
        r"/\localhost\ads-missing\objects",
        r"\/localhost/ads-missing/objects",
        r"\\localhost\ads-missing\objects",
        "//localhost/ads-missing/objects",
    ] {
        sandbox.write("open/.git/objects/info/alternates", path);
        sandbox.unchanged("git log", "open", "Folder");
    }
    sandbox.write("open/.git/objects/info/alternates", "");
    sandbox.rewritten("git log", "open");
}

/// The link is broken, so following it would find nothing and let the command be rewritten.
#[test]
fn a_link_to_a_network_path_is_not_followed() {
    let sandbox = Sandbox::new("network-link");
    let share = Path::new("//localhost/ads-missing");
    let place = sandbox.root.join("open/share");
    let _ = fs::remove_dir(&place).or_else(|_| fs::remove_file(&place));
    #[cfg(unix)]
    std::os::unix::fs::symlink(share, &place).unwrap();
    #[cfg(windows)]
    {
        const PRIVILEGE_NOT_HELD: i32 = 1314;
        let share = share.to_str().unwrap().replace('/', r"\");
        if let Err(error) = std::os::windows::fs::symlink_dir(share, &place) {
            assert_eq!(error.raw_os_error(), Some(PRIVILEGE_NOT_HELD));
            eprintln!("skipped: this account cannot create symbolic links");
            return;
        }
    }
    sandbox.unchanged("git status", "open", "Folder");
    sandbox.unchanged("ls share", "open", "Folder");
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

#[test]
fn a_file_the_system_cannot_run_is_not_a_compactor() {
    let mut sandbox = Sandbox::new("compactor");
    sandbox.set("--compactor", &sandbox.path("policy.toml"));
    sandbox.unchanged("git status", "open", "Compactor");

    let script = sandbox.root.join("compactor-script");
    fs::write(&script, "#!/bin/sh\nexec \"$@\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    sandbox.set("--compactor", &text(&script));
    answer(&sandbox.call("git status", "open"));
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

#[test]
fn a_network_path_in_the_value_of_an_option_is_not_contacted() {
    let sandbox = Sandbox::new("option-network");
    for command in [
        "git log -O//server/share/order",
        "git log --output=//server/share/out",
        "git log topic://server/share/file",
        "git -C sub log -O//server/share/order",
    ] {
        sandbox.unchanged(command, "open", "Folder");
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
    let command = "git log --output=link/new/file";
    sandbox.rewritten(command, "open");
    sandbox.restrict(&["other/secret"]);
    sandbox.unchanged(command, "open", "Refused(RestrictedFolder)");
}

/// The hook runs in `open/sub`, where each of these paths leads to the repository in `open/kept`.
/// Git starts from the folder that has the file, and reads another one.
#[cfg(windows)]
#[test]
fn a_path_that_depends_on_the_current_folder_of_the_hook_stops_the_rewrite() {
    let sandbox = Sandbox::new("partial-path");
    sandbox.git_folder("open/kept/.git", "[core]\n\tbare = false\n");
    let whole = sandbox.path("open/kept/.git");
    let (drive, rooted) = whole.split_at(2);
    let without_root = format!("{drive}../kept/.git");
    for (name, start) in [
        ("open/case/.git/objects/info/alternates", ""),
        ("open/case/.git/commondir", ""),
        ("open/case/.git/worktrees/wt/gitdir", ""),
        ("open/file/.git", "gitdir: "),
    ] {
        let cwd = name.split("/.git").next().unwrap();
        let call = |path: &str| {
            let _ = fs::remove_dir_all(sandbox.root.join("open/case"));
            sandbox.git_folder("open/case/.git", "[core]\n\tbare = false\n");
            sandbox.write(name, &format!("{start}{path}\n"));
            let mut hook = Command::new(env!("CARGO_BIN_EXE_ads-compaction-hook"));
            without_git_variables(&mut hook);
            hook.args(sandbox.args());
            hook.current_dir(sandbox.root.join("open/sub"));
            let input = payload("git log", &sandbox.path(cwd)).to_string();
            finish(&mut hook, input.as_bytes())
        };
        answer(&call(&whole));
        for path in [&without_root, rooted, &rooted.replace('\\', "/")] {
            eprintln!("{name}: {path}");
            assert_unchanged(&call(path), "Folder");
        }
    }
}

#[test]
fn a_folder_that_cannot_be_resolved_changes_nothing() {
    let sandbox = Sandbox::new("unresolved");
    sandbox.unchanged("ls", "open/missing", "Folder");
    sandbox.unchanged("ls //server/share", "open", "Folder");
}

#[test]
fn malformed_input_changes_nothing() {
    let sandbox = Sandbox::new("malformed");
    let cwd = sandbox.path("open");
    let without = |pointer: &str, key: &str| {
        let mut payload = payload("git status", &cwd);
        let object = payload.pointer_mut(pointer).unwrap();
        object.as_object_mut().unwrap().remove(key);
        payload.to_string().into_bytes()
    };
    let mut number = payload("git status", &cwd);
    number["tool_input"]["command"] = json!(1);
    let mut list = payload("git status", &cwd);
    list["tool_input"] = json!(["git status"]);
    let whole = payload("git status", &cwd).to_string().into_bytes();
    for input in [
        Vec::new(),
        b"git status".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        b"\xff\xfe".to_vec(),
        whole[..whole.len() - 1].to_vec(),
        [whole.as_slice(), b"{}"].concat(),
        number.to_string().into_bytes(),
        list.to_string().into_bytes(),
        without("", "cwd"),
        without("", "tool_name"),
        without("", "tool_input"),
        without("/tool_input", "command"),
    ] {
        assert_unchanged(&sandbox.send(&input), "Input");
    }
    // Valid JSON over the limit, read to its end so that the writer does not fail.
    let large = [whole, vec![b' '; 2 << 20]].concat();
    assert_unchanged(&sandbox.send(&large), "Input");
}

#[test]
fn other_events_and_tools_change_nothing() {
    let sandbox = Sandbox::new("other-tools");
    for (key, value) in [
        ("hook_event_name", "PostToolUse"),
        ("tool_name", "PowerShell"),
    ] {
        let mut payload = payload("git status", &sandbox.path("open"));
        payload[key] = json!(value);
        assert_unchanged(&sandbox.send(payload.to_string().as_bytes()), "NotShell");
    }
}

#[test]
fn a_bad_configuration_changes_nothing() {
    let missing = |sandbox: &Sandbox| sandbox.path("missing");
    for (option, reason) in [
        ("--policy", "Policy"),
        ("--instructions", "Instructions"),
        ("--compactor", "Compactor"),
    ] {
        let mut sandbox = Sandbox::new("configuration");
        for value in [
            missing(&sandbox),
            "Cargo.toml".to_owned(),
            sandbox.path("open"),
        ] {
            sandbox.set(option, &value);
            sandbox.unchanged("git status", "open", reason);
        }
    }
    let sandbox = Sandbox::new("configuration-text");
    fs::write(
        sandbox.root.join("instructions.toml"),
        "restricted_paths = []",
    )
    .unwrap();
    sandbox.unchanged("git status", "open", "Instructions");
    fs::write(sandbox.root.join("policy.toml"), "enabled_roles = 1").unwrap();
    sandbox.unchanged("git status", "open", "Policy");
}

#[test]
fn bad_options_change_nothing() {
    let mut sandbox = Sandbox::new("options");
    let input = payload("git status", &sandbox.path("open")).to_string();
    let args: Vec<&str> = sandbox
        .options
        .iter()
        .flat_map(|(name, value)| [*name, value.as_str()])
        .collect();
    let (without_work, _) = args.split_at(args.len() - 2);
    let unknown = [&args[..], &["--other", "x"]].concat();
    let repeated = [&args[..], &["--role", "executor"]].concat();
    for args in [
        &[][..],
        &args[2..],
        &args[..args.len() - 1],
        &unknown,
        &repeated,
    ] {
        assert_unchanged(&run(args, input.as_bytes()), "Arguments");
    }
    let reason = "Refused(UnknownWorkFolders)";
    assert_unchanged(&run(without_work, input.as_bytes()), reason);
    sandbox.set("--role", "unknown");
    sandbox.unchanged("git status", "open", "Arguments");
}
