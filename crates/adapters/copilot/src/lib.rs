//! Adapter for the Copilot command-line tool: builds the terminal host's open parameters from the
//! user's configuration, never from the request, and edits its status line setting.

pub mod config;
pub mod launch;
pub mod role_launch;
pub mod status_line;

pub use config::{ConfigError, Copilot, CopilotConfig, Mode};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};
pub use role_launch::open_with_role;

/// The tool identifier a session request uses to pick this adapter.
pub const HARNESS_ID: &str = <Copilot as ads_core::tool_launch::Harness>::ID;
