//! Prints the hook settings for the owner to paste; never installs them.

use std::env::consts::EXE_SUFFIX;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ads_core::memory_layers::{DEFAULT_POLICY, MemoryLayersPolicy};
use ads_private_dir::ControlDir;
use serde_json::{Map, Value, json};

use crate::commands::{self, BAD_ARGUMENT, DONE, FAILED, REFUSED, Report, failure};
use crate::hook::{FOLDER_REFUSED, Setup, Tool, policy};

const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");
/// Inside double quotes, cmd or PowerShell still reads these as something else.
const NEVER_LITERAL: &[char] = &['%', '$', '`', '"', '\u{201c}', '\u{201d}', '\u{201e}'];

pub fn run(args: &[OsString]) -> ExitCode {
    commands::run(answer, args)
}

/// The settings of one tool, as JSON. Reads only the policy in the private folder of the user.
pub fn answer(setup: &Setup<'_>, args: &[OsString], _now_ms: i64) -> Result<Report, Report> {
    let tool = match args {
        [name, tool] if name == "--tool" => tool.to_str().and_then(Tool::from_id),
        _ => return Err(bad("--tool and its value are the only arguments")),
    };
    let tool = tool.ok_or_else(|| bad("unknown tool"))?;
    let events = events(setup.home, tool)?;
    let program = stable_program(setup.home)?;
    let path = program.to_str().and_then(|path| handler(tool, path));
    let handler = path.ok_or_else(|| {
        let reason = "the path of the program has a character that a shell would change";
        failure(FAILED, reason)
    })?;
    if !program.is_file() {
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

/// The program in the root of the product, beside the folder of the versions: an update changes
/// what is there, not the path.
fn stable_program(home: &Path) -> Result<PathBuf, Report> {
    let defaults: Option<toml::Table> = toml::from_str(INSTALLER_DEFAULTS).ok();
    let product = defaults
        .as_ref()
        .and_then(|all| all.get("product_dir_name"));
    let folder = home.parent().zip(product.and_then(toml::Value::as_str));
    let (data, product) = folder.ok_or_else(|| failure(FAILED, "invalid installer defaults"))?;
    Ok(data.join(product).join(format!("ads-memory{EXE_SUFFIX}")))
}

/// What the tool runs for each event; `None` if no text names the program in every shell.
fn handler(tool: Tool, program: &str) -> Option<Value> {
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
    let parts: Vec<String> = path.split('\\').map(part).collect();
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
        ] {
            assert_eq!(windows_word(path).as_deref(), Some(word));
        }
        for path in [r"C:\100%\a.exe", r"C:\$x\a.exe", r"C:\a`b\a.exe"] {
            assert_eq!(windows_word(path), None, "{path}");
        }
    }

    #[test]
    fn a_unix_path_is_quoted_when_it_needs_it() {
        assert_eq!(unix_word("/data/ads"), "/data/ads");
        assert_eq!(unix_word("/my data/it's/$x"), r"'/my data/it'\''s/$x'");
    }
}
