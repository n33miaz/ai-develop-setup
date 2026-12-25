//! Receives one event from a tool. Never fails nor prints, so the tool's session goes on.

use std::ffi::OsString;
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

/// Runs the hook body; even a panic ends in silence with exit code 0.
pub fn shielded(body: impl FnOnce()) -> ExitCode {
    panic::set_hook(Box::new(|_| {}));
    let _ = panic::catch_unwind(AssertUnwindSafe(body));
    ExitCode::SUCCESS
}

/// Records nothing yet.
pub fn run(_args: &[OsString]) {}
