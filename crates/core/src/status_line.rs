//! The status line command written into a tool's settings, and the role whose limits it shows.

use serde::Deserialize;

use crate::handoff_budget::{DEFAULT_POLICY, HandoffBudget};

const DEFAULTS: &str = include_str!("../../../defaults/status-line.toml");

/// The role every tool writes unless its own settings name another one.
pub fn shared_role() -> String {
    #[derive(Deserialize)]
    struct Shared {
        role: String,
    }
    toml::from_str::<Shared>(DEFAULTS)
        .expect("embedded status line defaults")
        .role
}

pub fn command_line(program: &str, role: &str) -> String {
    format!("{program} --role {role}")
}

/// Both parts go into a shell command: the program must be a bare name, and the role one the
/// handoff budget has.
pub fn is_safe_command(program: &str, role: &str) -> bool {
    let mut bytes = program.bytes();
    matches!(bytes.next(), Some(byte) if byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && HandoffBudget::from_toml(DEFAULT_POLICY).is_ok_and(|policy| policy.role(role).is_some())
}
