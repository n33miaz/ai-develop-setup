//! Adapter for the Claude command-line tool: builds the terminal host's open parameters from the
//! user's configuration, never from the request, turns its hook payloads into memory events and
//! answers the hooks that ask whether the output of a command may be compacted and whether the role
//! of the session allows a call. It also collects the size of each tool output.

pub mod capture;
pub mod compaction_hook;
pub mod config;
pub mod launch;
pub mod output_size;
pub mod role_hook;
mod role_launch;
pub mod role_log;
pub mod status_line;

pub use capture::{CaptureError, NATIVE_EVENTS, native_events, parse};
pub use config::{Claude, ClaudeConfig, ConfigError, Mode};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};
pub use role_launch::{ROLE_HOOK_PROGRAM, open_with_role};

/// The tool identifier a session request uses to pick this adapter.
pub const HARNESS_ID: &str = <Claude as ads_core::tool_launch::Harness>::ID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_key_is_derived_from_the_tool_id() {
        use ads_core::tool_launch::Harness;
        assert_eq!(HARNESS_ID, "claude");
        assert_eq!(<Claude as Harness>::TABLE_KEY, "tools.claude");
    }
}
