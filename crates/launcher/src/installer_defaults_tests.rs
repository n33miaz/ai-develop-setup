use crate::{
    installer_config::{
        INSTALLER_DEFAULTS, InstallerConfig, KeySource, PackageChannel, PackageSource,
        RELEASE_KEYS_DEFAULTS, ReleaseKeys,
    },
    verify::TrustedKeys,
};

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
    assert_eq!(config.bootstrap_source, "");
    assert_eq!(config.bootstrap_mode, "check");
    assert_eq!(config.bootstrap_max_asset_bytes, 536_870_912);
    assert_eq!(config.bootstrap_max_entries, 5000);
    assert_eq!(config.bootstrap_max_extracted_bytes, 2_147_483_648);
}

#[test]
fn reads_the_shipped_release_keys() {
    let keys = ReleaseKeys::parse(RELEASE_KEYS_DEFAULTS).unwrap();
    assert_eq!(keys.source, KeySource::Embedded);
    let release_key: [u8; 32] = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "+7VdRCSsy4EX6NlEb5+0jdFKKnyRy9O2MBvXtKSyVv4=",
    )
    .unwrap()
    .try_into()
    .unwrap();
    let trusted: Vec<[u8; 32]> = keys.trusted.iter().map(|key| key.to_bytes()).collect();
    assert_eq!(trusted, [release_key]);
    assert!(keys.revoked.is_empty());
}

fn key_text(seed: u8) -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key();
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key.to_bytes())
}

#[test]
fn selects_the_embedded_keys_the_key_file_or_the_option() {
    let config = InstallerConfig::parse(INSTALLER_DEFAULTS).unwrap();
    let launcher = std::path::Path::new("launcher-dir");
    let keys = |source: &str| {
        ReleaseKeys::parse(&format!(
            "source = \"{source}\"\ntrusted = [\"{}\"]\nrevoked = [\"{}\"]\n",
            key_text(1),
            key_text(2)
        ))
        .unwrap()
    };

    let trust = config.trust(launcher, None, keys("embedded"));
    let TrustedKeys::Embedded(embedded) = &trust.keys else {
        panic!("{trust:?}");
    };
    assert_eq!(embedded.len(), 1);
    assert_eq!(trust.revoked.len(), 1);
    assert_eq!(trust.signature_suffix, ".sig");

    let trust = config.trust(launcher, None, keys("file"));
    assert!(
        matches!(&trust.keys, TrustedKeys::File(path) if *path == launcher.join("update-signing.pub"))
    );

    let given = std::path::PathBuf::from("given.pub");
    for source in ["embedded", "file"] {
        let trust = config.trust(launcher, Some(given.clone()), keys(source));
        assert!(matches!(&trust.keys, TrustedKeys::File(path) if *path == given));
        assert_eq!(trust.revoked.len(), 1);
    }
}

#[test]
fn rejects_malformed_repeated_or_contradictory_release_keys() {
    let one = key_text(1);
    for (input, expected) in [
        (
            "source = \"url\"\ntrusted = []\nrevoked = []".to_string(),
            "source",
        ),
        ("trusted = []\nrevoked = []".into(), "source"),
        ("source = \"embedded\"\nrevoked = []".into(), "trusted"),
        ("source = \"embedded\"\ntrusted = []".into(), "revoked"),
        (
            "source = \"embedded\"\ntrusted = []\nrevoked = []\nkey = \"x\"".into(),
            "unknown field",
        ),
        (
            "source = \"embedded\"\ntrusted = [\"not a key\"]\nrevoked = []".into(),
            "trusted entry 0 is not a base64 Ed25519 public key",
        ),
        (
            format!(
                "source = \"embedded\"\ntrusted = []\nrevoked = [\"{}\"]",
                &one[..20]
            ),
            "revoked entry 0 is not a base64 Ed25519 public key",
        ),
        (
            format!("source = \"embedded\"\ntrusted = [\"{one}\", \"{one}\"]\nrevoked = []"),
            "trusted entry 1 repeats an earlier key",
        ),
        (
            format!("source = \"embedded\"\ntrusted = [\"{one}\"]\nrevoked = [\"{one}\"]"),
            "a key cannot be both trusted and revoked",
        ),
    ] {
        let error = ReleaseKeys::parse(&input).unwrap_err().to_string();
        assert!(error.contains(expected), "{input}: {error}");
        assert!(!error.contains(&one), "{error}");
    }
}

/// Suffix cases shared with the release planner's tests (`tools/test_release_draft.py`).
fn suffix_cases(group: &str) -> Vec<String> {
    let cases: toml::Table =
        toml::from_str(include_str!("../tests/fixtures/signature-suffixes.toml")).unwrap();
    cases[group]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn accepts_the_signature_suffixes_shared_with_the_release_planner() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for value in suffix_cases("release")
        .into_iter()
        .chain(suffix_cases("launcher_only"))
    {
        let mut config = defaults.clone();
        config.insert("manifest_signature_suffix".into(), value.clone().into());
        let config = InstallerConfig::parse(&config.to_string())
            .unwrap_or_else(|error| panic!("{value:?}: {error}"));
        assert_eq!(config.manifest_signature_suffix, value);
    }
}

#[test]
fn rejects_unsafe_public_key_paths_and_signature_suffixes() {
    let defaults: toml::Table = toml::from_str(INSTALLER_DEFAULTS).unwrap();
    for (key, value) in [
        ("manifest_public_key_file", ""),
        ("manifest_public_key_file", "../outside.pub"),
        ("manifest_public_key_file", "keys/NUL.pub"),
    ]
    .map(|(key, value)| (key, value.to_owned()))
    .into_iter()
    .chain(
        suffix_cases("invalid")
            .into_iter()
            .map(|value| ("manifest_signature_suffix", value)),
    ) {
        let mut config = defaults.clone();
        config.insert(key.into(), value.clone().into());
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
            || key.starts_with("post_update_health_")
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
