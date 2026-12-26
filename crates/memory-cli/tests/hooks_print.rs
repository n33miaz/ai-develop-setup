//! `ads-memory hooks-print`: what it prints works when pasted, and no file of a tool is touched.
//! Every folder and file is synthetic.

mod support;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_memory_cli::commands::{BAD_ARGUMENT, DONE, FAILED, REFUSED, Report};
use ads_memory_cli::hook::Setup;
use ads_memory_cli::hooks_print::answer;
use serde_json::Value;
use support::Fixture;

const TOOLS: [&str; 2] = ["claude", "codex"];
const PROGRAM: &str = env!("CARGO_BIN_EXE_ads-memory");

fn ask(fixture: &Fixture, args: &[&str]) -> Result<Report, Report> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    answer(&setup, &args, 0)
}

/// The events of the printed settings; each has one group, for every call, with one handler.
fn handlers(text: &str) -> Vec<(String, Value)> {
    let settings: Value = serde_json::from_str(text).expect("json");
    assert_eq!(settings.as_object().unwrap().len(), 1);
    let events = settings["hooks"].as_object().unwrap().iter();
    let one = |(name, groups): (&String, &Value)| {
        let [group] = groups.as_array().unwrap().as_slice() else {
            panic!("{name} has more than one group");
        };
        assert!(group.get("matcher").is_none(), "{name}");
        let [handler] = group["hooks"].as_array().unwrap().as_slice() else {
            panic!("{name} has more than one handler");
        };
        assert_eq!(handler["type"], "command");
        (name.clone(), handler.clone())
    };
    events.map(one).collect()
}

fn names(text: &str) -> BTreeSet<String> {
    handlers(text).into_iter().map(|(name, _)| name).collect()
}

fn native(tool: &str, kinds: &[CaptureEvent]) -> BTreeSet<String> {
    let of = |kind: &CaptureEvent| -> Vec<&'static str> {
        match tool {
            "claude" => ads_adapter_claude::native_events(*kind).collect(),
            _ => ads_adapter_codex::native_events(*kind).collect(),
        }
    };
    kinds.iter().flat_map(of).map(str::to_owned).collect()
}

/// A data folder with a space in its name.
fn data_folder(fixture: &Fixture) -> PathBuf {
    let data = fixture.root.join("data folder");
    fs::create_dir(&data).unwrap();
    data
}

/// The program at `path`, without a copy: a file just written may still be open in a process that
/// another test starts.
fn install(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::hard_link(PROGRAM, path).unwrap();
}

fn stable(data: &Path) -> PathBuf {
    let name = format!("ads-memory{}", std::env::consts::EXE_SUFFIX);
    data.join("ai-develop-setup").join(name)
}

fn with_data(mut command: Command, data: &Path) -> Command {
    command.env("LOCALAPPDATA", data).env("XDG_DATA_HOME", data);
    command.stdin(Stdio::null());
    command
}

fn print(program: impl AsRef<Path>, tool: &str, data: &Path) -> Output {
    let mut command = with_data(Command::new(program.as_ref()), data);
    let output = command.args(["hooks-print", "--tool", tool]).output();
    output.unwrap()
}

fn printed(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// How the tools start a line: the exact text goes to the shell.
#[cfg(unix)]
fn shells(line: &str) -> Vec<Command> {
    let mut sh = Command::new("sh");
    sh.args(["-c", line]);
    vec![sh]
}

#[cfg(windows)]
fn shells(line: &str) -> Vec<Command> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/C").raw_arg(format!("\"{line}\""));
    let mut powershell = Command::new("powershell.exe");
    let script = format!("{line}\nif ($?) {{ exit 0 }}\nexit 1");
    powershell.args(["-NoProfile", "-Command", &script]);
    vec![cmd, powershell]
}

#[test]
fn prints_every_event_of_the_default_policy() {
    let fixture = Fixture::empty();
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    for tool in TOOLS {
        let report = ask(&fixture, &["--tool", tool]).unwrap();
        assert_eq!(report.code, DONE);
        assert_eq!(names(&report.text), native(tool, &policy.capture.events));
    }
}

#[test]
fn prints_only_the_events_that_the_owner_captures() {
    let fixture = Fixture::new("[capture]\nevents = [\"prompt\", \"stop\"]\n");
    for tool in TOOLS {
        let report = ask(&fixture, &["--tool", tool]).unwrap();
        let kinds = [CaptureEvent::Prompt, CaptureEvent::Stop];
        assert_eq!(names(&report.text), native(tool, &kinds));
    }
}

#[test]
fn a_tool_without_an_event_to_print_says_so() {
    let fixture = Fixture::new("[capture]\nevents = [\"failure\"]\n");
    let refused = ask(&fixture, &["--tool", "codex"]).unwrap_err();
    assert_eq!(refused.code, REFUSED);
    assert!(refused.text.contains("no hook event"), "{}", refused.text);
    assert!(ask(&fixture, &["--tool", "claude"]).is_ok());
}

#[test]
fn a_policy_that_is_not_valid_prints_nothing() {
    let fixture = Fixture::new("[capture]\nevents = [\"synthetic-secret\"]\n");
    let refused = ask(&fixture, &["--tool", "claude"]).unwrap_err();
    assert_eq!(refused.code, FAILED);
    assert!(!refused.text.contains("synthetic-secret"));
}

#[test]
fn a_wrong_argument_is_refused_without_repeating_it() {
    let fixture = Fixture::empty();
    for args in [
        &[][..],
        &["--tool"],
        &["--tool", ""],
        &["--tool", "synthetic-secret"],
        &["--tool", "CLAUDE"],
        &["--synthetic-secret", "claude"],
        &["claude"],
        &["--tool", "claude", "synthetic-secret"],
        &["--tool", "claude", "--json"],
        &["--tool", "claude", "--tool", "codex"],
    ] {
        let refused = ask(&fixture, args).unwrap_err();
        assert_eq!(refused.code, BAD_ARGUMENT, "{args:?}");
        assert!(!refused.text.contains("synthetic-secret"), "{args:?}");
        let usage = "usage: ads-memory hooks-print --tool <claude|codex>";
        assert!(refused.text.contains(usage), "{args:?}: {}", refused.text);
    }
}

#[test]
fn the_program_is_the_stable_one_even_when_a_version_prints_it() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    let stable = stable(&data);
    let name = stable.file_name().unwrap();
    let version = stable.with_file_name("versions").join("1.2.3").join(name);
    install(&version);
    for tool in TOOLS {
        let output = print(&version, tool, &data);
        let text = printed(&output);
        assert!(!text.contains("1.2.3") && !text.contains("versions"));
        let warning = String::from_utf8(output.stderr).unwrap();
        assert!(warning.contains("no program there yet"), "{warning}");
    }
    let claude = printed(&print(&version, "claude", &data));
    for (_, handler) in handlers(&claude) {
        assert_eq!(handler["command"], stable.to_str().unwrap());
    }
    install(&stable);
    assert!(print(&version, "claude", &data).stderr.is_empty());
}

#[test]
fn the_printed_commands_run_from_a_folder_with_a_space() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&stable(&data));
    let mut commands = Vec::new();
    for (_, handler) in handlers(&printed(&print(PROGRAM, "claude", &data))) {
        let args = handler["args"].as_array().unwrap();
        let args: Vec<&str> = args.iter().map(|arg| arg.as_str().unwrap()).collect();
        assert_eq!(args, ["hook", "--tool", "claude"]);
        let mut command = Command::new(handler["command"].as_str().unwrap());
        command.args(args);
        commands.push(command);
    }
    let codex = handlers(&printed(&print(PROGRAM, "codex", &data)));
    let line = codex[0].1["command"].as_str().unwrap();
    assert!(line.ends_with(" hook --tool codex"), "{line}");
    assert!(codex.iter().all(|(_, one)| one["command"] == line));
    commands.extend(shells(line));
    // `hook` is silent and exits with 0; a shell that does not find the program is not.
    for command in commands {
        let output = with_data(command, &data).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

/// Whether reading a file here changes its access time, which not every system keeps.
fn reads_are_seen(path: &Path, old: SystemTime) -> bool {
    fs::write(path, "control").unwrap();
    age(path, old);
    fs::read(path).unwrap();
    fs::metadata(path).unwrap().accessed().unwrap() != old
}

fn age(path: &Path, old: SystemTime) {
    let times = FileTimes::new().set_accessed(old).set_modified(old);
    let file = File::options().write(true).open(path).unwrap();
    file.set_times(times).unwrap();
}

/// On Windows the files are held so that nobody else can open them.
fn hold(path: &Path) -> Option<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = File::options().read(true).share_mode(0).open(path);
        Some(held.unwrap())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

#[test]
fn no_file_of_a_tool_is_opened_or_changed() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    let user = fixture.root.join("user");
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let seen = reads_are_seen(&fixture.root.join("control"), old);
    let folders = [".claude", ".codex"].map(|name| user.join(name));
    let mut files = vec![user.join(".claude.json")];
    for folder in &folders {
        fs::create_dir_all(folder).unwrap();
        files.extend(["settings.json", "hooks.json", "config.toml"].map(|name| folder.join(name)));
    }
    for file in &files {
        fs::write(file, "synthetic settings").unwrap();
        age(file, old);
    }
    let held: Vec<_> = files.iter().map(|file| hold(file)).collect();
    for tool in TOOLS {
        let mut command = with_data(Command::new(PROGRAM), &data);
        command.args(["hooks-print", "--tool", tool]);
        command.env("HOME", &user).env("USERPROFILE", &user);
        command.env("CLAUDE_CONFIG_DIR", &folders[0]);
        command.env("CODEX_HOME", &folders[1]);
        let beside = printed(&command.output().unwrap());
        assert_eq!(beside, printed(&print(PROGRAM, tool, &data)));
    }
    drop(held);
    for file in &files {
        let times = fs::metadata(file).unwrap();
        assert_eq!(times.modified().unwrap(), old, "{file:?} was written");
        if seen {
            assert_eq!(times.accessed().unwrap(), old, "{file:?} was read");
        }
        assert_eq!(fs::read(file).unwrap(), b"synthetic settings");
    }
    for folder in &folders {
        assert_eq!(fs::read_dir(folder).unwrap().count(), 3, "{folder:?}");
    }
    // Not even its own folder is created.
    assert_eq!(fs::read_dir(&data).unwrap().count(), 0);
}
