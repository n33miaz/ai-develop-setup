//! Installer parameters read from `defaults/installer.toml`.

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
    pub(crate) apply_journal_file: String,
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
        let journal = &config.apply_journal_file;
        if journal.contains('/') || unsafe_component(journal) {
            return Err("apply_journal_file must be a plain file name".into());
        }
        Ok(config)
    }

    pub(crate) fn defaults() -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(INSTALLER_DEFAULTS)
    }
}
