//! Installer parameters read from `defaults/installer.toml`.

use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;

pub(crate) const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");
pub(crate) const RELEASE_KEYS_DEFAULTS: &str = include_str!("../../../defaults/release-keys.toml");

/// Which keys confirm a manifest when no `--public-key` is given.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KeySource {
    /// The `trusted` list of `defaults/release-keys.toml`, built into the launcher.
    Embedded,
    /// The file named by `manifest_public_key_file`.
    File,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseKeysFile {
    source: KeySource,
    trusted: Vec<String>,
    revoked: Vec<String>,
}

/// Release public keys read from `defaults/release-keys.toml`.
#[derive(Debug, Clone)]
pub(crate) struct ReleaseKeys {
    pub(crate) source: KeySource,
    pub(crate) trusted: Vec<VerifyingKey>,
    pub(crate) revoked: Vec<[u8; 32]>,
}

fn decode_keys(list: &[String], name: &str) -> Result<Vec<VerifyingKey>, String> {
    let mut keys: Vec<VerifyingKey> = Vec::new();
    for (i, text) in list.iter().enumerate() {
        let key = crate::verify::decode_public_key(text.as_bytes())
            .ok_or_else(|| format!("{name} entry {i} is not a base64 Ed25519 public key"))?;
        if keys.contains(&key) {
            return Err(format!("{name} entry {i} repeats an earlier key"));
        }
        keys.push(key);
    }
    Ok(keys)
}

impl ReleaseKeys {
    pub(crate) fn parse(input: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let file: ReleaseKeysFile = toml::from_str(input)?;
        let trusted = decode_keys(&file.trusted, "trusted")?;
        let revoked: Vec<[u8; 32]> = decode_keys(&file.revoked, "revoked")?
            .iter()
            .map(VerifyingKey::to_bytes)
            .collect();
        if trusted.iter().any(|key| revoked.contains(key.as_bytes())) {
            return Err("a key cannot be both trusted and revoked".into());
        }
        Ok(Self {
            source: file.source,
            trusted,
            revoked,
        })
    }

    pub(crate) fn defaults() -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(RELEASE_KEYS_DEFAULTS)
    }
}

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
    pub(crate) post_update_health_timeout_ms: u64,
    pub(crate) post_update_health_poll_interval_ms: u64,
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
        if !(1..=600_000).contains(&config.post_update_health_timeout_ms) {
            return Err("post_update_health_timeout_ms must be between 1 and 600000".into());
        }
        if !(1..=config.post_update_health_timeout_ms)
            .contains(&config.post_update_health_poll_interval_ms)
        {
            return Err(
                "post_update_health_poll_interval_ms must be between 1 and the timeout".into(),
            );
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

    /// The signature trust for a package. `public_key` replaces every other key for one run;
    /// otherwise `keys.source` picks the embedded keys or the configured key file, whose
    /// relative path starts at `launcher_dir`. Revoked keys are refused in every case.
    pub(crate) fn trust(
        &self,
        launcher_dir: &Path,
        public_key: Option<PathBuf>,
        keys: ReleaseKeys,
    ) -> crate::verify::Trust {
        use crate::verify::TrustedKeys;
        let trusted = match (public_key, keys.source) {
            (Some(path), _) => TrustedKeys::File(path),
            (None, KeySource::File) => {
                TrustedKeys::File(launcher_dir.join(&self.manifest_public_key_file))
            }
            (None, KeySource::Embedded) => TrustedKeys::Embedded(keys.trusted),
        };
        crate::verify::Trust {
            keys: trusted,
            revoked: keys.revoked,
            signature_suffix: self.manifest_signature_suffix.clone(),
        }
    }

    pub(crate) fn defaults() -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(INSTALLER_DEFAULTS)
    }
}
