//! Builds, at startup, the organize service the daemon hands to its API.

use std::path::PathBuf;
use std::sync::Arc;

use ads_core::organize::OrganizePolicy;
use serde::Deserialize;

use crate::audit::ProductLog;
use crate::gate::workdir_spellings;
use crate::organize::{OrganizeService, enabled_by_default};
use crate::product::default_gate_policy;
use crate::tool_launcher::Workdir;

/// The `[organize]` table of the daemon configuration.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrganizeConfig {
    #[serde(default = "enabled_by_default")]
    file_organization_enabled: bool,
}

impl OrganizeConfig {
    /// A missing key keeps the shipped value. The error never quotes the text.
    pub fn from_toml_str(text: &str) -> Result<Self, &'static str> {
        toml::from_str(text).map_err(|_| "invalid organize configuration")
    }

    pub fn enabled(&self) -> bool {
        self.file_organization_enabled
    }

    /// Adds the configured profile folders of the AI CLIs, which are never organized.
    pub fn with_profiles(self, cli_profiles: Vec<PathBuf>) -> OrganizeSetup {
        OrganizeSetup {
            enabled: self.enabled(),
            cli_profiles,
        }
    }
}

/// What the service needs besides the audit product and the work folders.
pub struct OrganizeSetup {
    enabled: bool,
    cli_profiles: Vec<PathBuf>,
}

impl OrganizeSetup {
    /// The service for the available `workdirs`, or `None` when it is switched off. The
    /// product state of `log` and the CLI profiles are fenced in every spelling; one that
    /// cannot be resolved refuses the service, because the fence compares text only.
    pub(crate) fn service(
        &self,
        log: &ProductLog,
        workdirs: &[Workdir],
    ) -> Result<Option<Arc<OrganizeService>>, &'static str> {
        if !self.enabled {
            return Ok(None);
        }
        let mut roots = Vec::new();
        for dir in workdirs.iter().filter(|dir| !dir.unavailable) {
            roots.extend(
                workdir_spellings(&dir.path).map_err(|_| "a work folder cannot be resolved")?,
            );
        }
        let mut profiles = Vec::new();
        for dir in &self.cli_profiles {
            profiles.extend(
                workdir_spellings(dir)
                    .map_err(|_| "an account profile folder cannot be resolved")?,
            );
        }
        let gate = default_gate_policy()
            .map_err(|_| "invalid gate configuration")?
            .with_work_roots(roots)
            .with_product_paths(log.state().paths().iter().cloned());
        Ok(Some(Arc::new(OrganizeService::new(
            true,
            OrganizePolicy::recommended(),
            gate,
            profiles,
        ))))
    }
}
