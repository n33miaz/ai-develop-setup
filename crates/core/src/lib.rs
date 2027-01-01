//! Policy: tasks, approvals, scope, routing and budget.

pub mod budget;
pub use ads_child_env as child_env;
pub mod cli_login;
mod device;
pub mod digest;
pub mod drift;
pub mod gate;
pub mod graph;
pub mod handoff;
pub mod handoff_budget;
pub mod handoff_chain;
pub mod handoff_check;
pub mod handoff_document;
pub mod handoff_proposal;
pub mod instructions;
pub mod instructions_manifest;
pub mod integrations;
pub mod limit_resume;
pub mod machine_facts;
pub mod memory_event;
pub mod memory_layers;
pub mod organization_drift;
pub mod organize;
pub mod output_compaction;
pub mod output_measurement;
pub mod pairing_key;
pub mod queue;
pub mod refusal;
mod repeatable_command;
mod restricted_folders;
pub mod role_check;
pub mod routing;
pub mod session_name;
pub mod settings_key;
pub mod settings_key_toml;
pub mod spend;
pub mod status_line;
mod timestamp;
pub mod tool_launch;
pub mod vault;
pub mod worker;
pub mod worker_enrollment;

#[cfg(test)]
mod test_timestamp;
#[cfg(test)]
mod timestamp_tests;

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(crate_name(), "ads-core");
    }
}
