//! Prints the hook settings for the owner to paste; never installs them.

use std::ffi::OsString;
use std::process::ExitCode;

pub fn run(_args: &[OsString]) -> ExitCode {
    crate::unfinished("hooks-print")
}
