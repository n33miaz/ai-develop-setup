//! Adapter for the Qwen Code command-line tool: builds the terminal host's open parameters from the
//! user's configuration, never from the request, and edits its status line settings text.

mod arguments;
pub mod config;
pub mod launch;
pub mod role_launch;
pub mod status_line;

pub use config::{ConfigError, Mode, Qwen, QwenConfig};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};
pub use role_launch::open_with_role;

/// The tool identifier a session request uses to pick this adapter.
pub const HARNESS_ID: &str = <Qwen as ads_core::tool_launch::Harness>::ID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_key_is_derived_from_the_tool_id() {
        use ads_core::tool_launch::Harness;
        assert_eq!(HARNESS_ID, "qwen");
        assert_eq!(<Qwen as Harness>::TABLE_KEY, "tools.qwen");
    }
}
