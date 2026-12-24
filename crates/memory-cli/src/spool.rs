//! Moves the events the hook left waiting into the memory database.

use std::ffi::OsString;
use std::process::ExitCode;

pub fn run(_args: &[OsString]) -> ExitCode {
    crate::unfinished("spool")
}
