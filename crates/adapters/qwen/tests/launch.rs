use ads_adapter_qwen::{
    ConfigError, DiskProbe, HARNESS_ID, LaunchError, Probe, QwenConfig as ToolConfig, open_params,
};
use ads_core::child_env::{EnvList, EnvPolicyError};
use ads_core::gate::PathError;
use ads_core::tool_launch::HostRules;

const OTHER_HARNESS: &str = "claude";
const PROGRAM: &str = r"C:\Tools\qwen\qwen.exe";
const POISON_EXTRA: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "anthropic_api_key",
    "GEMINI_API_KEY",
    "Gemini_Api_Key",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "OPENAI_API_KEY",
    "DASHSCOPE_API_KEY",
    "GH_TOKEN",
];
const DENIED_EXTRA: &[&str] = &[
    "Dashscope_Api_Key",
    "OPENAI_BASE_URL",
    "QWEN_HOME",
    "qwen_tls_insecure",
    "DASHSCOPE_BASE_URL",
];
const WRONG_HARNESSES: &[&str] = &["claude", "Qwen", "QWEN", "harness-a"];

#[path = "../../../core/src/tool_launch/tests/suite.rs"]
mod tool_launch_tests;
