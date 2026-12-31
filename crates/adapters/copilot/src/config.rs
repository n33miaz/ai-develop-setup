use ads_core::tool_launch::ToolConfig;
pub use ads_core::tool_launch::{ConfigError, Mode};

ads_core::tool_harness!(
    /// Identifies the Copilot configuration table.
    Copilot = "copilot", role_check = true
);

pub type CopilotConfig = ToolConfig<Copilot>;
