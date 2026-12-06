use crate::installer_config::{INSTALLER_DEFAULTS, InstallerConfig, PackageChannel, PackageSource};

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
    assert_eq!(config.apply_folders, ["private", "profiles"]);
    assert_eq!(config.apply_journal_file, "installer-apply.jsonl");
    assert_eq!(config.first_run_tools, ["claude", "codex"]);
    assert_eq!(config.tool_status_timeout_ms, 5000);
    assert_eq!(config.tool_status_max_output_bytes, 65536);
    assert_eq!(config.product_dir_name, "ai-develop-setup");
    assert_eq!(config.versions_dir_name, "versions");
    assert_eq!(config.current_file_name, "current");
    assert_eq!(config.uninstall_max_depth, 32);
    assert_eq!(config.manifest_public_key_file, "update-signing.pub");
    assert_eq!(config.manifest_signature_suffix, ".sig");
}

#[test]
fn resolves_the_public_key_beside_the_launcher_unless_one_is_given() {
    let config = InstallerConfig::parse(INSTALLER_DEFAULTS).unwrap();
    let launcher = std::path::Path::new("launcher-dir");
    let trust = config.trust(launcher, None);
    assert_eq!(trust.public_key, launcher.join("update-signing.pub"));
    assert_eq!(trust.signature_suffix, ".sig");
    let given = std::path::PathBuf::from("given.pub");
    assert_eq!(
        config.trust(launcher, Some(given.clone())).public_key,
        given
    );
}

#[test]
fn rejects_unsafe_public_key_paths_and_signature_suffixes() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("manifest_public_key_file", ""),
        ("manifest_public_key_file", "../outside.pub"),
        ("manifest_public_key_file", "keys/NUL.pub"),
        ("manifest_signature_suffix", ""),
        ("manifest_signature_suffix", "."),
        ("manifest_signature_suffix", "sig"),
        ("manifest_signature_suffix", ".sig/x"),
        ("manifest_signature_suffix", r".sig\x"),
        ("manifest_signature_suffix", ".sig."),
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(
            error.to_string().contains(key),
            "{key} = {value:?}: {error}"
        );
    }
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

        let mistyped = if key.starts_with("tool_status_")
            || key.starts_with("bootstrap_max_")
            || key == "uninstall_max_depth"
        {
            "32".into()
        } else {
            42.into()
        };
        config.insert(key.clone(), mistyped);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_bootstrap_values_out_of_range() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("bootstrap_mode", toml::Value::from("install")),
        ("bootstrap_max_asset_bytes", 0.into()),
        ("bootstrap_max_entries", 100_001.into()),
        ("bootstrap_max_extracted_bytes", 0.into()),
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{key}: {error}");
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
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_unsafe_apply_folders_and_journal_names() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("apply_folders", vec!["../outside"]),
        ("apply_folders", vec!["/abs"]),
        ("apply_folders", vec!["C:/abs"]),
        ("apply_folders", vec!["a", "a"]),
        ("apply_folders", vec![""]),
        ("apply_folders", vec!["a?"]),
        ("apply_journal_file", vec!["sub/file.jsonl"]),
        ("apply_journal_file", vec![""]),
        ("apply_journal_file", vec![".."]),
        ("apply_journal_file", vec![r"logs\journal"]),
        ("apply_journal_file", vec![r"..\journal"]),
        ("apply_journal_file", vec!["C:journal"]),
        ("apply_journal_file", vec!["nul.jsonl"]),
    ] {
        let mut config = defaults.clone();
        let value: toml::Value = if key == "apply_folders" {
            value.into()
        } else {
            value[0].into()
        };
        config.insert(key.into(), value);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn defaults_have_profile_slots_and_reject_unsafe_ones() {
    let config = InstallerConfig::defaults().unwrap();
    assert_eq!(config.profile_root, "profiles");
    assert_eq!(config.profile_accounts, ["claude-main", "codex-main"]);
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("profile_root", toml::Value::from("../x")),
        ("profile_root", toml::Value::from("C:/x")),
        ("profile_accounts", toml::Value::from(vec!["a@b.c"])),
        ("profile_accounts", toml::Value::from(vec!["../x"])),
        ("profile_accounts", toml::Value::from(vec!["a", "a"])),
        ("profile_accounts", toml::Value::from(vec!["A"])),
    ] {
        let mut table = defaults.clone();
        table.insert(key.into(), value);
        let error = InstallerConfig::parse(&table.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_invalid_first_run_tool_names() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for names in [
        vec![""],
        vec!["claude", "claude"],
        vec!["Claude"],
        vec!["a/b"],
        vec!["a b"],
    ] {
        let mut config = defaults.clone();
        config.insert("first_run_tools".into(), names.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains("first_run_tools"), "{error}");
    }
    let mut config = defaults;
    config.insert("first_run_tools".into(), Vec::<String>::new().into());
    assert!(
        InstallerConfig::parse(&config.to_string())
            .unwrap()
            .first_run_tools
            .is_empty()
    );
}

#[test]
fn rejects_layout_values_the_install_layout_refuses() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    let cases: [(&str, toml::Value); 9] = [
        ("product_dir_name", "..".into()),
        ("product_dir_name", "a/b".into()),
        ("versions_dir_name", "..".into()),
        ("versions_dir_name", "current".into()),
        ("current_file_name", ".hidden".into()),
        ("current_file_name", "versions".into()),
        ("uninstall_max_depth", 0.into()),
        ("uninstall_max_depth", 257.into()),
        ("uninstall_max_depth", (-1).into()),
    ];
    for (key, value) in cases {
        let mut config = defaults.clone();
        config.insert(key.into(), value);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{key}: {error}");
    }
    for (key, value) in [
        ("versions_dir_name", toml::Value::from(3)),
        ("uninstall_max_depth", "32".into()),
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value);
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{key}: {error}");
    }
}

#[test]
fn rejects_tool_status_limits_out_of_range() {
    for (key, value) in [
        ("tool_status_timeout_ms", 0),
        ("tool_status_timeout_ms", 60_001),
        ("tool_status_max_output_bytes", 0),
        ("tool_status_max_output_bytes", 1_048_577),
    ] {
        let mut config: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
        config.insert(key.into(), value.into());
        let error = InstallerConfig::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}
