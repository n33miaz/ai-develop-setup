//! Removes records past the retention limits.

use std::ffi::OsString;
use std::process::ExitCode;

pub fn run(_args: &[OsString]) -> ExitCode {
    crate::unfinished("prune")
}
