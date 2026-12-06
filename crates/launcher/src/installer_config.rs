//! Installer parameters read from `defaults/installer.toml`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub(crate) const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PackageSource {
    Ci,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PackageChannel {
    Prerelease,
    Stable,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct InstallerConfig {
    pub(crate) package_source: PackageSource,
    pub(crate) package_channel: PackageChannel,
    pub(crate) install_dir_relative: String,
    pub(crate) create_start_menu_shortcut: bool,
    pub(crate) create_desktop_shortcut: bool,
    pub(crate) shortcut_name: String,
    pub(crate) file_organization_enabled: bool,
    pub(crate) dry_run: bool,
    pub(crate) consent_before_creating_folders: bool,
    pub(crate) apply_folders: Vec<String>,
    pub(crate) profile_root: String,
    pub(crate) profile_accounts: Vec<String>,
    pub(crate) apply_journal_file: String,
    pub(crate) first_run_tools: Vec<String>,
    pub(crate) tool_status_timeout_ms: u64,
    pub(crate) tool_status_max_output_bytes: usize,
    pub(crate) product_dir_name: String,
    pub(crate) versions_dir_name: String,
    pub(crate) current_file_name: String,
    pub(crate) uninstall_max_depth: usize,
    pub(crate) manifest_public_key_file: String,
    pub(crate) manifest_signature_suffix: String,
    pub(crate) bootstrap_source: String,
    pub(crate) bootstrap_mode: String,
    pub(crate) bootstrap_max_asset_bytes: u64,
    pub(crate) bootstrap_max_entries: u64,
    pub(crate) bootstrap_max_extracted_bytes: u64,
}

pub(crate) fn valid_tool_names(names: &[String]) -> bool {
    names.iter().enumerate().all(|(i, name)| {
        name.starts_with(|ch: char| ch.is_ascii_lowercase())
            && name
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
            && !names[..i].contains(name)
    })
}

fn unsafe_component(path: &str) -> bool {
    !crate::verify::safe_relative_path(path)
        || path.contains(|ch: char| ch.is_control() || "<>\"|?*".contains(ch))
}

impl InstallerConfig {
    pub(crate) fn parse(input: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let config: Self = toml::from_str(input)?;
        if unsafe_component(&config.install_dir_relative) {
            return Err("install_dir_relative must be a safe relative path".into());
        }
        for (i, folder) in config.apply_folders.iter().enumerate() {
            if unsafe_component(folder) || config.apply_folders[..i].contains(folder) {
                return Err(
                    "apply_folders must be unique, safe relative paths inside the install folder"
                        .into(),
                );
            }
        }
        if unsafe_component(&config.profile_root) {
            return Err(
                "profile_root must be a safe relative path inside the install folder".into(),
            );
        }
        if !valid_tool_names(&config.profile_accounts) {
            return Err("profile_accounts must be unique plain folder names".into());
        }
        let journal = &config.apply_journal_file;
        if journal.contains('/') || unsafe_component(journal) {
            return Err("apply_journal_file must be a plain file name".into());
        }
        crate::install::Layout::from_settings(
            &config.product_dir_name,
            &config.versions_dir_name,
            &config.current_file_name,
            config.uninstall_max_depth,
        )?;
        if !valid_tool_names(&config.first_run_tools) {
            return Err("first_run_tools must be unique plain tool names".into());
        }
        if !["check", "download"].contains(&config.bootstrap_mode.as_str()) {
            return Err("bootstrap_mode must be check or download".into());
        }
        if !(1..=4_294_967_296).contains(&config.bootstrap_max_asset_bytes) {
            return Err("bootstrap_max_asset_bytes must be between 1 and 4294967296".into());
        }
        if !(1..=100_000).contains(&config.bootstrap_max_entries) {
            return Err("bootstrap_max_entries must be between 1 and 100000".into());
        }
        if !(1..=8_589_934_592).contains(&config.bootstrap_max_extracted_bytes) {
            return Err("bootstrap_max_extracted_bytes must be between 1 and 8589934592".into());
        }
        if !(1..=60_000).contains(&config.tool_status_timeout_ms) {
            return Err("tool_status_timeout_ms must be between 1 and 60000".into());
        }
        if !(1..=1_048_576).contains(&config.tool_status_max_output_bytes) {
            return Err("tool_status_max_output_bytes must be between 1 and 1048576".into());
        }
        let key = &config.manifest_public_key_file;
        if !Path::new(key).is_absolute() && unsafe_component(key) {
            return Err(
                "manifest_public_key_file must be an absolute or safe relative path".into(),
            );
        }
        let suffix = &config.manifest_signature_suffix;
        if suffix.len() < 2
            || !suffix.starts_with('.')
            || suffix.contains('/')
            || unsafe_component(suffix)
        {
            return Err("manifest_signature_suffix must be a file extension such as .sig".into());
        }
        Ok(config)
    }

    /// The signature trust for a package; `public_key` replaces the configured key file,
    /// and a relative key file starts at `launcher_dir`.
    pub(crate) fn trust(
        &self,
        launcher_dir: &Path,
        public_key: Option<PathBuf>,
    ) -> crate::verify::Trust {
        crate::verify::Trust {
            public_key: public_key
                .unwrap_or_else(|| launcher_dir.join(&self.manifest_public_key_file)),
            signature_suffix: self.manifest_signature_suffix.clone(),
        }
    }

    pub(crate) fn defaults() -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(INSTALLER_DEFAULTS)
    }
}
