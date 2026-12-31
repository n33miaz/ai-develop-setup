//! Shared configuration and preparation of terminal sessions for command-line tools.

mod config;
mod launch;
mod profile;

pub use config::{ConfigError, HostRules, Mode, ToolConfig};
pub use launch::{DiskProbe, LaunchError, Probe, open_params, process_env};
pub use profile::{ProfileBinding, SwitchMode, SwitchPolicy};

/// A tool an adapter launches: its identifier and its static configuration keys for
/// diagnostics. Declare one with [`tool_harness!`](crate::tool_harness), which takes every key
/// from the identifier.
///
/// Not sealed, since sealing would list the tools in the core. An implementation from another
/// crate loads only when its identifier has a `[tools.<id>]` table in the shipped defaults, and
/// then reads the same table, under the same policy, as that tool's adapter. Without a shipped
/// table it is refused with [`ConfigError::MissingKey`], even when the user's file brings one.
/// [`open_params`] takes any implementation and refuses a request for another tool at run time;
/// each adapter exposes a version restricted to its own configuration.
pub trait Harness {
    const ID: &'static str;
    const TABLE_KEY: &'static str;
    const PROGRAM_KEY: &'static str;
    const ARGS_KEY: &'static str;
    const MODE_KEY: &'static str;
    const PROFILE_ENV: Option<&'static str> = None;
    /// Whether the adapter accepts a role in its configuration. Without it, a configured role is
    /// refused on load; with it, the adapter refuses to open a role it cannot enforce.
    const ROLE_CHECK: bool = false;
    /// The shipped parameters, which the core's test tool extends with its own table.
    #[cfg(test)]
    const DEFAULTS: &'static str = config::DEFAULTS_TOML;
}

/// Declares a tool marker type with every [`Harness`] key derived from the identifier.
///
/// ```
/// ads_core::tool_harness!(
///     /// Identifies the example tool.
///     Example = "example"
/// );
/// use ads_core::tool_launch::Harness;
/// assert_eq!(Example::PROGRAM_KEY, "tools.example.program");
/// ```
#[macro_export]
macro_rules! tool_harness {
    ($(#[$attr:meta])* $name:ident = $id:literal $(, profile_env = $profile_env:literal)?
        $(, role_check = $role_check:literal)?) => {
        $(#[$attr])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name;

        impl $crate::tool_launch::Harness for $name {
            const ID: &'static str = $id;
            const TABLE_KEY: &'static str = concat!("tools.", $id);
            const PROGRAM_KEY: &'static str = concat!("tools.", $id, ".program");
            const ARGS_KEY: &'static str = concat!("tools.", $id, ".args");
            $(const PROFILE_ENV: Option<&'static str> = Some($profile_env);)?
            $(const ROLE_CHECK: bool = $role_check;)?
            const MODE_KEY: &'static str = concat!("tools.", $id, ".mode");
        }
    };
}

#[cfg(test)]
mod tests;
