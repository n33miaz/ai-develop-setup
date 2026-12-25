//! Adapter for the Claude command-line tool: builds the terminal host's open parameters from the
//! user's configuration, never from the request, and turns its hook payloads into memory events.

pub mod capture;
pub mod config;
mod hook_json;
pub mod launch;

pub use capture::{CaptureError, NATIVE_EVENTS, native_events, parse};
pub use config::{Claude, ClaudeConfig, ConfigError, Mode};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};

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
