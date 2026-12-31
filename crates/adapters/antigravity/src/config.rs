use ads_core::tool_launch::ToolConfig;
pub use ads_core::tool_launch::{ConfigError, Mode};

ads_core::tool_harness!(
    /// Identifies the Antigravity configuration table.
    Antigravity = "antigravity", role_check = true
);

pub type AntigravityConfig = ToolConfig<Antigravity>;
