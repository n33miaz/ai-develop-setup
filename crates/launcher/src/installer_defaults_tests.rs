use serde::Deserialize;

const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PackageSource {
    Ci,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PackageChannel {
    Prerelease,
    Stable,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallerConfig {
    package_source: PackageSource,
    package_channel: PackageChannel,
    install_dir_relative: String,
    create_start_menu_shortcut: bool,
    create_desktop_shortcut: bool,
    shortcut_name: String,
    file_organization_enabled: bool,
    dry_run: bool,
    consent_before_creating_folders: bool,
    journal_file: String,
}

impl InstallerConfig {
    fn parse(input: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let config: Self = toml::from_str(input)?;
        let path = &config.install_dir_relative;
        if !crate::verify::safe_relative_path(path)
            || path.contains(|ch: char| ch.is_control() || "<>\"|?*".contains(ch))
        {
            return Err("install_dir_relative must be a safe relative path".into());
        }
        let file = &config.journal_file;
        if !crate::verify::safe_relative_path(file)
            || file.contains(|ch: char| ch.is_control() || "/\\<>\"|?*".contains(ch))
        {
            return Err("journal_file must be a plain file name".into());
        }
        Ok(config)
    }
}

#[test]
fn reads_the_shipped_defaults() {
    let config = InstallerConfig::parse(INSTALLER_DEFAULTS).unwrap();
    assert_eq!(config.package_source, PackageSource::Ci);
    assert_eq!(config.package_channel, PackageChannel::Prerelease);
    assert_eq!(config.install_dir_relative, "ai-develop-setup");
    assert!(config.create_start_menu_shortcut);
    assert!(!config.create_desktop_shortcut);
    assert_eq!(config.shortcut_name, "ai-develop-setup");
    assert!(!config.file_organization_enabled);
    assert!(config.dry_run);
    assert!(!config.consent_before_creating_folders);
    assert_eq!(config.journal_file, "install-journal.jsonl");
}

#[test]
fn allows_selecting_the_stable_channel() {
    let mut config: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    config.insert("package_channel".into(), "stable".into());
    let config = InstallerConfig::parse(&config.to_string()).unwrap();
    assert_eq!(config.package_channel, PackageChannel::Stable);
}

#[test]
fn rejects_missing_or_mistyped_settings() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for key in defaults.keys() {
        let mut config = defaults.clone();
        config.remove(key);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");

        config.insert(key.clone(), 42.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_legacy_origin_and_signature_settings() {
    for (key, value) in [
        ("verify_manifest_signature", false.into()),
        ("verify_manifest_signature", true.into()),
        ("package_repository", "ai-develop-setup".into()),
        (
            "manifest_base_url",
            "https://github.com/ai-develop-setup/ai-develop-setup/releases/download".into(),
        ),
    ] {
        let mut config: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
        config.insert(key.into(), value);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains("unknown field"), "{error}");
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_invalid_sources_channels_and_install_paths() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("package_source", ""),
        ("package_source", "https://example.invalid"),
        ("package_channel", "nightly"),
        ("install_dir_relative", ""),
        ("install_dir_relative", "/apps"),
        ("install_dir_relative", "C:/apps"),
        ("install_dir_relative", "C:apps"),
        ("install_dir_relative", r"\apps"),
        ("install_dir_relative", "apps/../other"),
        ("install_dir_relative", "apps/NUL.txt"),
        ("install_dir_relative", "apps/invalid?"),
        ("journal_file", ""),
        ("journal_file", ".."),
        ("journal_file", "logs/journal"),
        ("journal_file", r"..\journal"),
        ("journal_file", "C:journal"),
        ("journal_file", "nul.jsonl"),
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}
