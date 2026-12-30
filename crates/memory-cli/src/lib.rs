//! Command line of the session memory.

use std::process::ExitCode;

pub mod commands;
pub mod hook;
pub mod hooks_print;
pub mod spool;

/// Exit code of a command that is unknown or not implemented yet.
const UNAVAILABLE: u8 = 2;

const USAGE: &str = "usage: ads-memory <hook|spool|hooks print|hooks-print|search|export|delete|prune|backup|restore|health|recovery-code|import> [options]";

/// Shows the commands. What was typed is not repeated: it may be sensitive.
pub fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(UNAVAILABLE)
}

fn unfinished(name: &str) -> ExitCode {
    eprintln!("ads-memory: `{name}` is not implemented yet");
    ExitCode::from(UNAVAILABLE)
}
