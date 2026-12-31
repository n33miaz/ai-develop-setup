//! Adapter for the Antigravity command-line tool: builds the terminal host's open parameters from the
//! user's configuration, never from the request.

pub mod config;
pub mod launch;
pub mod role_launch;
pub mod status_line;

pub use config::{Antigravity, AntigravityConfig, ConfigError, Mode};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};
pub use role_launch::open_with_role;

/// The tool identifier a session request uses to pick this adapter.
pub const HARNESS_ID: &str = <Antigravity as ads_core::tool_launch::Harness>::ID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_key_is_derived_from_the_tool_id() {
        use ads_core::tool_launch::Harness;
        assert_eq!(HARNESS_ID, "antigravity");
        assert_eq!(<Antigravity as Harness>::TABLE_KEY, "tools.antigravity");
    }
}
