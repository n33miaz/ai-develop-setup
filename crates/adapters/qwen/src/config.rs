use ads_core::tool_launch::ToolConfig;
pub use ads_core::tool_launch::{ConfigError, Mode};

ads_core::tool_harness!(
    /// Identifies the Qwen Code configuration table.
    Qwen = "qwen", role_check = true
);

pub type QwenConfig = ToolConfig<Qwen>;
