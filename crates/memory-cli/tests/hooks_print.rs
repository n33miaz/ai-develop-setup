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
use ads_private_dir::{ControlDir, data_folder_cases};
use serde_json::Value;
use support::{FakeVault, Fixture};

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

/// A copy of the program at `to`. On Unix another process writes it: a file written here may still
/// be open in a process that another test starts.
fn copy_program(to: &Path) {
    #[cfg(unix)]
    {
        let copied = Command::new("cp").arg(PROGRAM).arg(to).status();
        assert!(copied.unwrap().success());
    }
    #[cfg(windows)]
    fs::copy(PROGRAM, to).unwrap();
}

/// The program where the installer puts it, which only the user can reach.
fn install(data: &Path) {
    let program = stable(data);
    let root = private_root(data);
    #[cfg(unix)]
    {
        drop(root);
        copy_program(&program);
        set_mode(&program, 0o700);
    }
    #[cfg(windows)]
    {
        let name = program.file_name().unwrap().to_str().unwrap();
        root.publish(name, &fs::read(PROGRAM).unwrap()).unwrap();
    }
}

fn private_root(data: &Path) -> ControlDir {
    ControlDir::open_user_owned(stable(data).parent().unwrap(), true).unwrap()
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
    let mut delayed = Command::new("cmd.exe");
    delayed.args(["/V:ON", "/C"]).raw_arg(format!("\"{line}\""));
    vec![cmd, powershell, delayed]
}

#[test]
fn hooks_print_and_its_alias_give_the_same_output() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    let run = |args: &[&str]| {
        let mut command = with_data(Command::new(PROGRAM), &data);
        command.args(args).output().unwrap()
    };
    for tool in TOOLS {
        let spaced = run(&["hooks", "print", "--tool", tool]);
        let alias = run(&["hooks-print", "--tool", tool]);
        assert_eq!(printed(&spaced), printed(&alias));
        assert_eq!(spaced.stderr, alias.stderr);
    }
    for args in [&["hooks"][..], &["hooks", "--tool", "claude"]] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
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
        let usage = "usage: ads-memory hooks print --tool <claude|codex>";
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
    private_root(&data);
    fs::create_dir_all(version.parent().unwrap()).unwrap();
    copy_program(&version);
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
    install(&data);
    assert!(print(&version, "claude", &data).stderr.is_empty());
}

#[test]
fn the_printed_commands_run_from_a_folder_with_a_space() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&data);
    run_printed(&data);
}

#[cfg(windows)]
#[test]
fn the_printed_commands_run_when_the_data_folder_has_slashes() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&data);
    let root = fixture.root.to_str().unwrap();
    run_printed(Path::new(&data.to_str().unwrap().replace('\\', "/")));
    run_printed(Path::new(&format!("{root}/data folder")));
}

#[cfg(windows)]
#[test]
fn the_printed_commands_run_when_the_data_folder_is_verbatim() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&data);
    let plain = data.to_str().unwrap().replace('/', "\\");
    let long = PathBuf::from(format!(r"\\?\{plain}"));
    for tool in TOOLS {
        let text = printed(&print(PROGRAM, tool, &long));
        assert_eq!(text, printed(&print(PROGRAM, tool, Path::new(&plain))));
    }
    run_printed(&long);
}

/// Starts what each tool would start for the data folder as `data` spells it.
fn run_printed(data: &Path) {
    let mut commands = Vec::new();
    for (_, handler) in handlers(&printed(&print(PROGRAM, "claude", data))) {
        let args = handler["args"].as_array().unwrap();
        let args: Vec<&str> = args.iter().map(|arg| arg.as_str().unwrap()).collect();
        assert_eq!(args, ["hook", "--tool", "claude"]);
        let mut command = Command::new(handler["command"].as_str().unwrap());
        command.args(args);
        commands.push(command);
    }
    let codex = handlers(&printed(&print(PROGRAM, "codex", data)));
    let line = codex[0].1["command"].as_str().unwrap();
    assert!(line.ends_with(" hook --tool codex"), "{line}");
    assert!(codex.iter().all(|(_, one)| one["command"] == line));
    commands.extend(shells(line));
    // `hook` is silent and exits with 0; a shell that does not find the program is not.
    for command in commands {
        let output = with_data(command, data).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
    }
}

/// Asks for `tool` when the data folder of the user is `data`.
fn ask_in(data: &Path, tool: &str) -> Result<Report, Report> {
    let setup = Setup {
        home: &data.join("ads"),
        vault: &FakeVault::default(),
    };
    answer(&setup, &["--tool".into(), tool.into()], 0)
}

fn refused(data: &Path, reason: &str) {
    for tool in TOOLS {
        let output = print(PROGRAM, tool, data);
        assert_eq!(output.status.code(), Some(FAILED.into()), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains(reason), "{text}");
    }
}

const NOT_PRIVATE: &str = "only your account may have access to the program and its folder";

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Lets other accounts read `path`.
fn share(path: &Path) {
    #[cfg(unix)]
    set_mode(path, 0o755);
    #[cfg(windows)]
    {
        let mut icacls = Command::new("icacls");
        icacls.arg(path).args(["/grant", "*S-1-1-0:RX"]);
        assert!(icacls.output().unwrap().status.success());
    }
}

fn link_folder(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        // `mklink` reads `/` as an option.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let mut mklink = Command::new("cmd.exe");
        mklink.args(["/C", "mklink", "/J"]);
        mklink.arg(native(link)).arg(native(target));
        assert!(mklink.output().unwrap().status.success());
    }
}

#[test]
fn a_product_folder_that_the_installer_refuses_is_refused() {
    let fixture = Fixture::empty();
    let shared = data_folder(&fixture);
    install(&shared);
    for tool in TOOLS {
        printed(&print(PROGRAM, tool, &shared));
    }
    share(stable(&shared).parent().unwrap());
    refused(&shared, NOT_PRIVATE);

    let target = fixture.root.join("target");
    fs::create_dir(&target).unwrap();
    install(&target);
    let linked = fixture.root.join("linked");
    fs::create_dir(&linked).unwrap();
    let real = stable(&target);
    let link = stable(&linked);
    link_folder(link.parent().unwrap(), real.parent().unwrap());
    refused(&linked, NOT_PRIVATE);
}

#[test]
fn a_program_that_is_shared_or_a_link_is_refused() {
    let fixture = Fixture::empty();
    let shared = data_folder(&fixture);
    install(&shared);
    share(&stable(&shared));
    refused(&shared, NOT_PRIVATE);

    let linked = fixture.root.join("linked");
    fs::create_dir(&linked).unwrap();
    drop(private_root(&linked));
    link_folder(&stable(&linked), &fixture.home);
    refused(&linked, NOT_PRIVATE);

    #[cfg(unix)]
    {
        let target = fixture.root.join("target");
        fs::create_dir(&target).unwrap();
        install(&target);
        fs::remove_file(stable(&linked)).unwrap();
        link_folder(&stable(&linked), &stable(&target));
        refused(&linked, NOT_PRIVATE);
    }
}

#[cfg(unix)]
#[test]
fn a_folder_above_that_others_may_write_to_is_refused() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&data);
    for mode in [0o700, 0o755, 0o1777] {
        set_mode(&data, mode);
        for tool in TOOLS {
            printed(&print(PROGRAM, tool, &data));
        }
    }
    set_mode(&data, 0o777);
    refused(&data, "the folders above the program");
    let link = fixture.root.join("link");
    link_folder(&link, &data);
    refused(&link, "the folders above the program");
    // The folder is checked even while the program is not there.
    fs::remove_file(stable(&data)).unwrap();
    refused(&data, "the folders above the program");
}

#[cfg(unix)]
#[test]
fn the_folders_above_are_checked_before_the_program_is_installed() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    let missing = data.join("missing");
    let noted = |data: &Path| {
        for tool in TOOLS {
            let output = print(PROGRAM, tool, data);
            printed(&output);
            let note = String::from_utf8(output.stderr).unwrap();
            assert!(note.contains("no program there yet"), "{note}");
        }
    };
    set_mode(&data, 0o700);
    noted(&data);
    noted(&missing);
    for mode in [0o777, 0o1777] {
        set_mode(&data, mode);
        refused(&data, "the folders above the program");
        refused(&missing, "the folders above the program");
    }
    // The sticky bit protects the folder of the product once it is there.
    drop(private_root(&data));
    noted(&data);
}

#[cfg(unix)]
#[test]
fn a_program_without_permission_to_run_is_refused() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    install(&data);
    set_mode(&stable(&data), 0o600);
    refused(&data, "the program cannot be run");
}

/// The installer runs the same list.
#[test]
fn the_shared_data_folders_are_accepted_or_refused() {
    let fixture = Fixture::empty();
    for (data, accepted) in data_folder_cases(&fixture.root) {
        for tool in TOOLS {
            match ask_in(&data, tool) {
                Ok(_) => assert!(accepted, "{data:?}"),
                Err(refused) => {
                    assert!(!accepted, "{data:?}: {}", refused.text);
                    assert_eq!(refused.code, FAILED);
                    assert!(refused.text.contains("refused product root"), "{data:?}");
                }
            }
        }
    }
}

#[test]
fn a_product_folder_that_holds_the_user_folder_is_refused() {
    let fixture = Fixture::empty();
    let data = data_folder(&fixture);
    for tool in TOOLS {
        let mut command = with_data(Command::new(PROGRAM), &data);
        command.env("HOME", stable(&data).with_file_name("user"));
        let output = command.args(["hooks-print", "--tool", tool]).output();
        let output = output.unwrap();
        assert_eq!(output.status.code(), Some(FAILED.into()), "{output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert!(text.contains("refused product root"), "{text}");
    }
}

#[cfg(windows)]
#[test]
fn a_user_folder_in_the_other_spelling_of_the_volume_is_refused() {
    let fixture = Fixture::empty();
    let plain = PathBuf::from(data_folder(&fixture).to_str().unwrap().replace('/', "\\"));
    let long = PathBuf::from(format!(r"\\?\{}", plain.display()));
    for (data, user) in [(&plain, &long), (&long, &plain)] {
        for tool in TOOLS {
            let mut command = with_data(Command::new(PROGRAM), data);
            command.env("HOME", stable(user).with_file_name("user"));
            let output = command.args(["hooks-print", "--tool", tool]).output();
            let output = output.unwrap();
            assert_eq!(output.status.code(), Some(FAILED.into()), "{output:?}");
            let text = String::from_utf8(output.stderr).unwrap();
            assert!(text.contains("refused product root"), "{text}");
        }
    }
}

#[test]
fn a_path_with_a_placeholder_of_the_tool_is_refused() {
    let fixture = Fixture::empty();
    for name in ["${CLAUDE_PROJECT_DIR}", "a ${user_config.x} b", "a${"] {
        for tool in TOOLS {
            let refused = ask_in(&fixture.root.join(name), tool).unwrap_err();
            assert_eq!(refused.code, FAILED, "{name}");
            assert!(refused.text.contains("would change"), "{}", refused.text);
        }
    }
}

/// With delayed expansion, cmd takes `!` as the sign of a variable even inside quotes.
#[cfg(windows)]
#[test]
fn a_path_that_delayed_expansion_changes_is_refused_for_a_shell() {
    use std::os::windows::process::CommandExt;
    let fixture = Fixture::empty();
    let data = fixture.root.join("a!x! b");
    fs::create_dir(&data).unwrap();
    install(&data);
    // The line the command prints for a folder with another name, so that its quoting is the same.
    let other = ask_in(&fixture.root.join("a_x_ b"), "codex").unwrap();
    let line = handlers(&other.text)[0].1["command"].clone();
    let line = line.as_str().unwrap().replace("a_x_ b", "a!x! b");
    for (mode, runs) in [("/V:OFF", true), ("/V:ON", false)] {
        let mut cmd = with_data(Command::new("cmd.exe"), &data);
        // Outside a batch file, cmd leaves the name of an unknown variable as it is.
        cmd.env("x", "changed");
        let output = cmd.args([mode, "/C"]).raw_arg(format!("\"{line}\""));
        let output = output.output().unwrap();
        assert_eq!(output.status.success(), runs, "{mode}: {output:?}");
    }
    let refused = ask_in(&data, "codex").unwrap_err();
    assert_eq!(refused.code, FAILED);
    assert!(refused.text.contains("would change"), "{}", refused.text);
    assert!(ask_in(&data, "claude").is_ok());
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
