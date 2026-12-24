use ads_adapter_antigravity::{
    AntigravityConfig as ToolConfig, ConfigError, DiskProbe, HARNESS_ID, LaunchError, Probe,
    open_params,
};
use ads_core::child_env::{EnvList, EnvPolicyError};
use ads_core::gate::PathError;
use ads_core::tool_launch::HostRules;

const OTHER_HARNESS: &str = "claude";
const PROGRAM: &str = r"C:\Tools\agy\agy.exe";
const POISON_EXTRA: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "anthropic_api_key",
    "GEMINI_API_KEY",
    "Gemini_Api_Key",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
];
const DENIED_EXTRA: &[&str] = &["Gemini_Api_Key", "GOOGLE_GENAI_USE_VERTEXAI"];
const WRONG_HARNESSES: &[&str] = &["claude", "Antigravity", "ANTIGRAVITY", "harness-a"];

#[path = "../../../core/src/tool_launch/tests/suite.rs"]
mod tool_launch_tests;
