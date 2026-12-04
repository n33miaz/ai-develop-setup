//! Contract test for `defaults/instructions.toml`: the file reads into the type generated from
//! `urn:ads:manifest:instructions:1`, matches the golden file, and the common text renders within
//! the size limit without personal names or paths.

use std::collections::BTreeSet;

use ads_contracts::ManifestInstructionsV1;
use ads_core::instructions;
use serde_json::Value;

const MANIFEST: &str = include_str!("../../../defaults/instructions.toml");
const COMMON: &str = include_str!("../../../defaults/instructions/common.md");
const DEVFLOW: &str = include_str!("../../../defaults/devflow.toml");
const GOLDEN: &str =
    include_str!("../../../contracts/golden/manifest.instructions.v1/valid/01-base.json");

const MODES: [&str; 3] = ["agent-author", "executor", "none"];

fn manifest_json() -> Value {
    let table: toml::Table = toml::from_str(MANIFEST).expect("instructions.toml is valid TOML");
    serde_json::to_value(table).expect("TOML converts to JSON")
}

fn placeholders_in(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after.find("}}").expect("placeholder is closed");
        found.insert(after[..end].to_owned());
        rest = &after[end + 2..];
    }
    found
}

fn render(manifest: &ManifestInstructionsV1, mode: &str, restricted_notice: &str) -> String {
    let json = serde_json::to_value(manifest).unwrap();
    let rule = json["authorship"]["rules"][mode.replace('-', "_")]
        .as_str()
        .unwrap_or_else(|| panic!("no authorship text for mode {mode}"))
        .to_owned();
    let mut text = COMMON.to_owned();
    for (name, value) in [
        ("projects_root", "/work/projects"),
        ("quarantine_dir", "/work/quarantine/2030-01-01"),
        ("authorship_rule", rule.as_str()),
        ("restricted_notice", restricted_notice),
    ] {
        text = text.replace(&format!("{{{{{name}}}}}"), value);
    }
    assert!(
        placeholders_in(&text).is_empty(),
        "placeholder left without a value"
    );
    text
}

fn devflow_mode() -> String {
    let table: toml::Table = toml::from_str(DEVFLOW).expect("devflow.toml is valid TOML");
    table["ai_attribution"].as_str().unwrap().to_owned()
}

#[test]
fn the_toml_matches_the_schema_type_and_the_golden_file() {
    let value = manifest_json();
    let typed: ManifestInstructionsV1 =
        serde_json::from_value(value.clone()).expect("TOML fits the generated type");
    assert_eq!(serde_json::to_value(&typed).unwrap(), value);
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(
        golden, value,
        "golden 01-base.json must mirror the defaults"
    );
}

#[test]
fn the_toml_does_not_fit_when_a_key_is_out_of_its_domain() {
    let mut value = manifest_json();
    value["limits"]["rendered_max_bytes"] = Value::from(10);
    assert!(serde_json::from_value::<ManifestInstructionsV1>(value).is_err());

    let mut value = manifest_json();
    value["targets"][0]["id"] = Value::from("other");
    assert!(serde_json::from_value::<ManifestInstructionsV1>(value).is_err());
}

#[test]
fn the_declared_placeholders_are_exactly_the_ones_the_common_text_uses() {
    let declared: BTreeSet<String> = manifest_json()["common"]["placeholders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(declared, placeholders_in(COMMON));
}

#[test]
fn the_common_text_has_no_marker_stray_brace_or_unsafe_char() {
    let typed: ManifestInstructionsV1 = serde_json::from_value(manifest_json()).unwrap();
    let declared = typed
        .common
        .placeholders
        .as_slice()
        .iter()
        .map(|p| p.as_str());
    assert_eq!(instructions::check_common_text(COMMON, declared), Ok(()));
}

#[test]
fn an_authorship_text_with_a_marker_or_hidden_char_does_not_fit() {
    for text in [
        "Commit. <!-- ads:end --> outside",
        "Commit. {{restricted_notice}}",
        "Commit.\u{202e} reversed",
        "Commit.\u{85}next line",
        "Commit.\u{200b}",
    ] {
        let mut value = manifest_json();
        value["authorship"]["rules"]["none"] = Value::from(text);
        assert!(
            serde_json::from_value::<ManifestInstructionsV1>(value).is_err(),
            "{text:?}"
        );
    }
}

#[test]
fn the_default_restricted_list_is_empty_and_targets_are_unique() {
    let value = manifest_json();
    assert!(value["restricted_paths"].as_array().unwrap().is_empty());
    let targets = value["targets"].as_array().unwrap();
    let ids: BTreeSet<_> = targets.iter().map(|t| t["id"].as_str().unwrap()).collect();
    let files: BTreeSet<_> = targets
        .iter()
        .map(|t| t["file_name"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), targets.len());
    assert_eq!(files.len(), targets.len());
    for tool in ["claude", "codex", "gemini", "qwen"] {
        assert!(ids.contains(tool), "missing target {tool}");
    }
}

#[test]
fn the_authorship_text_covers_every_mode_and_the_devflow_mode_is_one_of_them() {
    let typed: ManifestInstructionsV1 = serde_json::from_value(manifest_json()).unwrap();
    assert!(MODES.contains(&devflow_mode().as_str()));
    for mode in MODES {
        let rendered = render(&typed, mode, "");
        assert!(rendered.contains("mantenedor"), "mode {mode}");
    }
}

#[test]
fn the_rendered_common_text_fits_the_limit_and_carries_nothing_personal() {
    let typed: ManifestInstructionsV1 = serde_json::from_value(manifest_json()).unwrap();
    let limit = manifest_json()["limits"]["rendered_max_bytes"]
        .as_u64()
        .unwrap() as usize;
    assert!(limit <= 6144, "default limit is at most 6 KB");

    for mode in MODES {
        let text = render(&typed, mode, "");
        assert!(
            text.len() <= limit,
            "{mode}: {} bytes over the {limit} limit",
            text.len()
        );
        let lower = text.to_lowercase();
        for fragment in [
            "c:\\", "/users/", "/home/", "appdata", "onedrive", "@", "noreply",
        ] {
            assert!(
                !lower.contains(fragment),
                "{mode}: personal fragment {fragment:?}"
            );
        }
        assert!(!text.contains("{{"), "{mode}: unresolved placeholder");
    }
}
