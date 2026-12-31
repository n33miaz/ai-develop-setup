//! Shared by the compaction hook tests: folders of their own and the calls to the real program.
#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const POLICY: &str = include_str!("../../../../../defaults/output-compaction.toml");
pub const INSTRUCTIONS: &str = include_str!("../../../../../defaults/instructions.toml");

pub struct Sandbox {
    pub root: PathBuf,
    /// The value of each option, in the order given to the program.
    pub options: Vec<(&'static str, String)>,
}

impl Sandbox {
    /// `open` is a repository the sessions work in, `restricted` is beside it, and the executor
    /// has the setting on.
    pub fn new(name: &str) -> Self {
        // Outside of the build folder, which is inside the repository of this product.
        let base = text(&fs::canonicalize(std::env::temp_dir()).unwrap());
        let base = base.strip_prefix(r"\\?\").unwrap_or(&base);
        let root = Path::new(base).join("ads-compaction-hook").join(name);
        for folder in ["open/.git", "open/sub", "restricted/repo"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        // Small, because every call reads all of it: the test programs have tens of megabytes.
        let compactor = root.join("compactor");
        let _ = fs::remove_file(&compactor);
        fs::write(&compactor, "#!/bin/sh\nexec \"$@\"\n").unwrap();
        make_executable(&compactor);
        let sandbox = Self {
            options: vec![
                ("--role", "executor".to_owned()),
                ("--policy", text(&root.join("policy.toml"))),
                ("--instructions", text(&root.join("instructions.toml"))),
                ("--compactor", text(&compactor)),
                ("--compactor-sha256", sha256(&text(&compactor))),
                ("--work-folder", text(&root.join("open"))),
            ],
            root,
        };
        sandbox.policy("enabled_roles = []", "enabled_roles = [\"executor\"]");
        sandbox.restrict(&["restricted"]);
        sandbox
    }

    pub fn path(&self, name: &str) -> String {
        // The contract of the restricted folders refuses mixed separators.
        text(&self.root.join(name).components().collect::<PathBuf>())
    }

    /// Writes the shipped policy with one change.
    pub fn policy(&self, from: &str, to: &str) {
        fs::write(self.root.join("policy.toml"), replaced(POLICY, from, to)).unwrap();
    }

    /// Writes the shipped instructions with these folders of the sandbox restricted.
    pub fn restrict(&self, folders: &[&str]) {
        let folders: Vec<String> = folders
            .iter()
            .map(|folder| format!("'{}'", self.path(folder)))
            .collect();
        let list = format!("\nrestricted_paths = [{}]\n", folders.join(", "));
        let text = replaced(INSTRUCTIONS, "\nrestricted_paths = []\n", &list);
        fs::write(self.root.join("instructions.toml"), text).unwrap();
    }

    pub fn write(&self, name: &str, text: &str) {
        let file = self.root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    /// What git needs to take the folder for the one of a repository.
    pub fn git_folder(&self, name: &str, config: &str) {
        for folder in ["objects", "refs"] {
            fs::create_dir_all(self.root.join(name).join(folder)).unwrap();
        }
        self.write(&format!("{name}/HEAD"), "ref: refs/heads/main\n");
        self.write(&format!("{name}/config"), config);
    }

    /// A worktree at `name` linked to the repository whose git folder is `common`.
    pub fn linked_worktree(&self, name: &str, common: &str) {
        let admin = format!("{common}/worktrees/wt");
        self.write(&format!("{admin}/HEAD"), "ref: refs/heads/wt\n");
        self.write(&format!("{admin}/commondir"), "../..\n");
        let pointer = self.path(&format!("{name}/.git"));
        self.write(&format!("{admin}/gitdir"), &format!("{pointer}\n"));
        let pointer = self.path(&admin);
        self.write(&format!("{name}/.git"), &format!("gitdir: {pointer}\n"));
    }

    pub fn set(&mut self, option: &str, value: &str) {
        let found = self.options.iter_mut().find(|(name, _)| *name == option);
        found.unwrap().1 = value.to_owned();
    }

    pub fn args(&self) -> Vec<&str> {
        let options = self.options.iter();
        options
            .flat_map(|(name, value)| [*name, value.as_str()])
            .collect()
    }

    pub fn send(&self, payload: &[u8]) -> Output {
        run(&self.args(), payload)
    }

    pub fn call(&self, command: &str, cwd: &str) -> Output {
        self.send(payload(command, &self.path(cwd)).to_string().as_bytes())
    }

    #[track_caller]
    pub fn rewritten(&self, command: &str, cwd: &str) {
        let answer = answer(&self.call(command, cwd));
        let compactor = text(&self.root.join("compactor"));
        assert_eq!(
            answer["hookSpecificOutput"]["updatedInput"]["command"],
            format!("'{compactor}' {command} || {command}")
        );
    }

    #[track_caller]
    pub fn unchanged(&self, command: &str, cwd: &str, reason: &str) {
        assert_unchanged(&self.call(command, cwd), reason);
    }
}

pub fn make_executable(_file: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_file, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

pub fn sha256(file: &str) -> String {
    let digest = Sha256::digest(fs::read(file).unwrap());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

pub fn replaced(text: &str, from: &str, to: &str) -> String {
    let text = text.replace("\r\n", "\n");
    assert!(text.contains(from), "{from} not in defaults");
    text.replace(from, to)
}

pub fn payload(command: &str, cwd: &str) -> Value {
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

pub fn run(args: &[&str], input: &[u8]) -> Output {
    run_with(args, input, &[])
}

pub fn run_with(args: &[&str], input: &[u8], variables: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ads-compaction-hook"));
    without_git_variables(&mut command);
    command.args(args).envs(variables.iter().copied());
    finish(&mut command, input)
}

/// A git hook or a tool that runs the tests sets some of them.
pub fn without_git_variables(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy().to_ascii_uppercase();
        if text.starts_with("GIT_") || text == "XDG_CONFIG_HOME" {
            command.env_remove(name);
        }
    }
}

pub fn finish(command: &mut Command, input: &[u8]) -> Output {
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
pub fn answer(output: &Output) -> Value {
    let reason = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{reason}");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("no answer: {reason}"))
}

/// Exit code 0 and an empty standard output: the tool runs the command as it was written.
#[track_caller]
pub fn assert_unchanged(output: &Output, reason: &str) {
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim_end(),
        format!("ads-compaction-hook: unchanged: {reason}")
    );
}

/// A junction on Windows, which needs no privilege, and a symbolic link elsewhere.
pub fn link(target: &Path, link: &Path) {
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
