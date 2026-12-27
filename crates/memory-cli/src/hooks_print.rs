//! Prints the hook settings for the owner to paste; never installs them.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ads_core::memory_layers::{DEFAULT_POLICY, MemoryLayersPolicy};
use ads_private_dir::{
    ControlDir, Program, check_parents, plain_path, product_root, protected_folders,
};
use serde_json::{Map, Value, json};

use crate::commands::{self, BAD_ARGUMENT, DONE, FAILED, REFUSED, Report, failure};
use crate::hook::{FOLDER_REFUSED, Setup, Tool, policy};

const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");
/// Inside double quotes, cmd or PowerShell still reads these as something else.
const NEVER_LITERAL: &[char] = &['%', '!', '$', '`', '"', '\u{201c}', '\u{201d}', '\u{201e}'];

const PROGRAM: &str = "ads-memory";
const NOT_PRIVATE: &str = "only your account may have access to the program and its folder, and \
                           neither may be a link";
const OPEN_PARENTS: &str = "the folders above the program must belong to you or to the system, \
                            and only their owner may write to them";
const NOT_RUNNABLE: &str = "the program cannot be run: your account has no permission to run it";

pub fn run(args: &[OsString]) -> ExitCode {
    commands::run(answer, args)
}

/// The settings of one tool, as JSON. Reads only the policy in the private folder of the user, and
/// checks the program with the rules of the installer.
pub fn answer(setup: &Setup<'_>, args: &[OsString], _now_ms: i64) -> Result<Report, Report> {
    let tool = match args {
        [name, tool] if name == "--tool" => tool.to_str().and_then(Tool::from_id),
        _ => return Err(bad("--tool and its value are the only arguments")),
    };
    let tool = tool.ok_or_else(|| bad("unknown tool"))?;
    let product = stable_folder(setup.home)?;
    let events = events(setup.home, tool)?;
    let name = format!("{PROGRAM}{EXE_SUFFIX}");
    let program = product.join(&name);
    let handler = handler(tool, &program).ok_or_else(|| {
        let reason = "the path of the program has a text that the tool or a shell would change";
        failure(FAILED, reason)
    })?;
    if !is_installed(&product, &name)? {
        let note = "ads-memory: there is no program there yet; the hooks work once it is installed";
        let _ = writeln!(io::stderr(), "{note}");
    }
    let groups = events.into_iter().map(|event| {
        let group = json!([{ "hooks": [handler] }]);
        (event.to_owned(), group)
    });
    let settings = json!({ "hooks": groups.collect::<Map<String, Value>>() });
    let text = format!("{settings:#}");
    Ok(Report { code: DONE, text })
}

fn bad(reason: &str) -> Report {
    let tools = Tool::ALL.map(Tool::id).join("|");
    let usage = format!("usage: ads-memory hooks-print --tool <{tools}>");
    failure(BAD_ARGUMENT, format!("{reason}\n{usage}"))
}

/// The events of the tool that the policy captures, each one once.
fn events(home: &Path, tool: Tool) -> Result<Vec<&'static str>, Report> {
    let policy = match ControlDir::open_user_owned(home, false) {
        Ok(home) => policy(&home, toml::Table::new()).ok(),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            MemoryLayersPolicy::from_toml(DEFAULT_POLICY).ok()
        }
        Err(_) => return Err(failure(FAILED, FOLDER_REFUSED)),
    };
    let policy = policy.ok_or_else(|| failure(FAILED, "memory-layers.toml is not valid"))?;
    let mut events = Vec::new();
    for kind in policy.capture.events {
        for event in tool.native_events(kind) {
            if !events.contains(&event) {
                events.push(event);
            }
        }
    }
    if events.is_empty() {
        let reason = "this tool has no hook event for the events in capture.events";
        return Err(failure(REFUSED, reason));
    }
    Ok(events)
}

/// The root of the product, beside the folder of the versions: an update changes what is there,
/// not the path. The installer applies the same rule to it.
fn stable_folder(home: &Path) -> Result<PathBuf, Report> {
    let defaults: Option<toml::Table> = toml::from_str(INSTALLER_DEFAULTS).ok();
    let product = defaults
        .as_ref()
        .and_then(|all| all.get("product_dir_name"));
    let folder = home.parent().zip(product.and_then(toml::Value::as_str));
    let (data, product) = folder.ok_or_else(|| failure(FAILED, "invalid installer defaults"))?;
    let protected = protected_folders(Some(data.to_owned()));
    product_root(&data.join(product), product, &protected).map_err(|error| failure(FAILED, error))
}

/// Whether the program is there. It is an error if the folder or the program is not only the
/// user's, or is a link, if others may write above the folder, which counts also while it is
/// missing, or if the program cannot be run.
fn is_installed(product: &Path, name: &str) -> Result<bool, Report> {
    check_parents(product).map_err(|_| failure(FAILED, OPEN_PARENTS))?;
    match ControlDir::open_user_owned(product, false) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(failure(FAILED, NOT_PRIVATE)),
        Ok(held) => has_program(&held, name),
    }
}

fn has_program(product: &ControlDir, name: &str) -> Result<bool, Report> {
    match product.private_program(name) {
        Err(_) => Err(failure(FAILED, NOT_PRIVATE)),
        Ok(Program::NotRunnable) => Err(failure(FAILED, NOT_RUNNABLE)),
        Ok(found) => Ok(found == Program::Runnable),
    }
}

/// What the tool runs for each event; `None` if no text names the program in every shell.
fn handler(tool: Tool, program: &Path) -> Option<Value> {
    let plain = plain_path(program);
    let program = match tool {
        Tool::Claude => plain.as_deref().unwrap_or(program),
        Tool::Codex => plain.as_deref()?,
    };
    let program = program.to_str()?;
    // A tool replaces its own placeholders, such as `${CLAUDE_PROJECT_DIR}`, even without a shell.
    if program.contains("${") {
        return None;
    }
    let args = ["hook", "--tool", tool.id()];
    Some(match tool {
        // With `args`, this tool starts the program without a shell.
        Tool::Claude => json!({ "type": "command", "command": program, "args": args }),
        // This one has only a line, which goes to a shell.
        Tool::Codex => {
            let program = if cfg!(windows) {
                windows_word(program)?
            } else {
                unix_word(program)
            };
            json!({ "type": "command", "command": format!("{program} {}", args.join(" ")) })
        }
    })
}

/// Quotes only the parts of the path that need it: PowerShell takes a line that starts with a
/// quote as a text, not as a program, and cmd does not know the `&` that would solve it.
/// `/` separates folders too.
fn windows_word(path: &str) -> Option<String> {
    if path.contains(NEVER_LITERAL) {
        return None;
    }
    let part = |part: &str| {
        if part.chars().all(is_plain) {
            part.to_owned()
        } else {
            format!("\"{part}\"")
        }
    };
    let parts: Vec<String> = path.split(['\\', '/']).map(part).collect();
    Some(parts.join("\\"))
}

fn unix_word(path: &str) -> String {
    if path.chars().all(|c| is_plain(c) || c == '/') {
        return path.to_owned();
    }
    format!("'{}'", path.replace('\'', r"'\''"))
}

fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_path_never_starts_with_a_quote_and_keeps_its_spaces() {
        for (path, word) in [
            (r"C:\Data\ads.exe", r"C:\Data\ads.exe"),
            (
                r"C:\My Data\it's (1)\ads.exe",
                r#"C:\"My Data"\"it's (1)"\ads.exe"#,
            ),
            (r"C:\A & B\ads.exe", r#"C:\"A & B"\ads.exe"#),
            ("C:/My Data/ads.exe", r#"C:\"My Data"\ads.exe"#),
            (r"C:/Data\My Data/ads.exe", r#"C:\Data\"My Data"\ads.exe"#),
        ] {
            assert_eq!(windows_word(path).as_deref(), Some(word));
        }
        for path in [
            r"C:\100%\a.exe",
            r"C:\$x\a.exe",
            r"C:\a`b\a.exe",
            r"C:\a!b\a.exe",
        ] {
            assert_eq!(windows_word(path), None, "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_verbatim_drive_is_printed_in_its_plain_form() {
        let command = |tool, path| {
            let handler = handler(tool, Path::new(path))?;
            Some(handler["command"].as_str().unwrap().to_owned())
        };
        let volume = r"\\?\Volume{synthetic}\ads.exe";
        for (path, claude, codex) in [
            (
                r"\\?\C:\My Data\ads.exe",
                r"C:\My Data\ads.exe",
                Some(r#"C:\"My Data"\ads.exe hook --tool codex"#),
            ),
            (
                r"\\?\UNC\server\share\ads.exe",
                r"\\server\share\ads.exe",
                Some(r"\\server\share\ads.exe hook --tool codex"),
            ),
            (volume, volume, None),
        ] {
            assert_eq!(command(Tool::Claude, path).as_deref(), Some(claude));
            assert_eq!(command(Tool::Codex, path).as_deref(), codex);
        }
    }

    #[test]
    fn a_program_of_another_account_is_refused() {
        let name = format!("ads-memory-owner-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let open = || ControlDir::open_user_owned(&path, true).unwrap();
        open().publish(PROGRAM, b"synthetic").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let run = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(path.join(PROGRAM), run).unwrap();
        }
        let other = "another account".to_owned();
        let other = ads_private_dir::Identity {
            user: other.clone(),
            default_owner: other,
        };
        let own = has_program(&open(), PROGRAM);
        let refused = has_program(&open().judged_as(other), PROGRAM);
        std::fs::remove_file(path.join(PROGRAM)).unwrap();
        std::fs::remove_dir(&path).unwrap();
        assert!(own.unwrap());
        let refused = refused.unwrap_err();
        assert_eq!((refused.code, &*refused.text), (FAILED, NOT_PRIVATE));
    }

    #[test]
    fn a_unix_path_is_quoted_when_it_needs_it() {
        assert_eq!(unix_word("/data/ads"), "/data/ads");
        assert_eq!(unix_word("/my data/it's/$x"), r"'/my data/it'\''s/$x'");
    }
}
