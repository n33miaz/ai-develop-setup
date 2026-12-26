//! Contract test for `defaults/instructions.toml`: the file reads into the type generated from
//! `urn:ads:manifest:instructions:1`, matches the golden file, and the common text renders within
//! the size limit without personal names or paths.

use std::collections::BTreeSet;

use ads_contracts::{
    CommonAbspathV2, ManifestInstructionsV1, ManifestInstructionsV1TargetsItemId as TargetId,
};
use ads_core::instructions_manifest::{self as instructions, InstructionsError, RenderInput};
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

fn manifest() -> ManifestInstructionsV1 {
    serde_json::from_value(manifest_json()).expect("TOML fits the generated type")
}

fn path(text: &str) -> CommonAbspathV2 {
    CommonAbspathV2::new(text).expect("absolute path")
}

fn render_with(
    manifest: &ManifestInstructionsV1,
    id: TargetId,
    mode: &str,
    projects_root: &str,
    quarantine_dir: &str,
) -> Result<String, InstructionsError> {
    let projects_root = path(projects_root);
    let quarantine_dir = path(quarantine_dir);
    let input = RenderInput {
        projects_root: &projects_root,
        quarantine_dir: &quarantine_dir,
        authorship_mode: mode,
    };
    instructions::render(manifest, COMMON, id, &input)
}

fn render(manifest: &ManifestInstructionsV1, id: TargetId, mode: &str) -> String {
    render_with(
        manifest,
        id,
        mode,
        "/work/projects",
        "/work/quarantine/2030-01-01",
    )
    .unwrap_or_else(|error| panic!("{mode}: {error}"))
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
    let typed = manifest();
    assert_eq!(instructions::check_manifest(&typed), Ok(()));
    let ids: BTreeSet<_> = typed
        .targets
        .as_slice()
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    for tool in ["claude", "codex", "gemini"] {
        assert!(ids.contains(tool), "missing target {tool}");
    }
}

#[test]
fn a_repeated_target_id_or_file_name_is_refused() {
    let mut value = manifest_json();
    value["targets"][2]["id"] = Value::from("codex");
    let typed: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    let expected = InstructionsError::RepeatedTarget { id: "codex".into() };
    assert_eq!(instructions::check_manifest(&typed), Err(expected.clone()));
    let target = &typed.targets.as_slice()[0];
    assert_eq!(
        render_with(&typed, target.id, "none", "/w", "/q"),
        Err(expected)
    );

    for name in ["AGENTS.md", "agents.md"] {
        let mut value = manifest_json();
        value["targets"][2]["file_name"] = Value::from(name);
        let typed: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
        assert_eq!(
            instructions::check_manifest(&typed),
            Err(InstructionsError::RepeatedFileName {
                file_name: name.into()
            })
        );
    }
}

#[test]
fn the_authorship_text_covers_every_mode_and_the_devflow_mode_is_one_of_them() {
    let typed = manifest();
    let target = &typed.targets.as_slice()[0];
    assert!(MODES.contains(&devflow_mode().as_str()));
    for mode in MODES {
        let rendered = render(&typed, target.id, mode);
        let rule = serde_json::to_value(&typed.authorship.rules).unwrap()[mode.replace('-', "_")]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(rendered.contains(&format!("- {rule}\n")), "mode {mode}");
    }
    assert_eq!(
        render_with(&typed, target.id, "other", "/w", "/q"),
        Err(InstructionsError::UnknownAuthorshipMode {
            mode: "other".into()
        })
    );
}

#[test]
fn a_placeholder_value_cannot_add_a_line_a_marker_or_a_new_placeholder() {
    let typed = manifest();
    let target = &typed.targets.as_slice()[0];
    for root in [
        "/work/a\u{2028}b",
        "/work/-->x",
        "/work/<!-- ads:end -->",
        "/work/{{quarantine_dir}}",
        "/work/\u{202e}x",
    ] {
        let result = render_with(&typed, target.id, "none", root, "/work/quarantine");
        assert!(
            matches!(
                result,
                Err(InstructionsError::CommentMarker { .. }
                    | InstructionsError::StrayBraces { .. }
                    | InstructionsError::UnsafeChar { .. })
            ),
            "{root:?}: {result:?}"
        );
    }
}

#[test]
fn the_restricted_notice_comes_from_the_manifest_when_the_list_is_filled() {
    let typed = manifest();
    let notice = typed.restricted_notice.text.as_str();
    let target = typed
        .targets
        .as_slice()
        .iter()
        .find(|t| t.restricted_notice)
        .expect("a target with the notice");
    assert!(!render(&typed, target.id, "none").contains(notice));

    let mut value = manifest_json();
    value["restricted_paths"] = serde_json::json!(["/srv/restricted"]);
    let filled: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    assert!(render(&filled, target.id, "none").contains(notice));
}

#[test]
fn the_rendered_common_text_carries_nothing_personal() {
    let typed = manifest();
    for mode in MODES {
        let text = render(&typed, typed.targets.as_slice()[0].id, mode);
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

fn with_sentinel_paths(mut value: Value) -> ManifestInstructionsV1 {
    value["restricted_paths"] =
        serde_json::json!(["/srv/sentinel-a", r"C:\sentinel\b", "/srv/sentinel-c"]);
    serde_json::from_value(value).unwrap()
}

#[test]
fn restricted_paths_stay_out_of_every_tool_file_by_default() {
    let filled = with_sentinel_paths(manifest_json());
    let notice = filled.restricted_notice.text.as_str();
    for target in filled.targets.as_slice() {
        assert!(target.restricted_notice, "{:?}", target.id);
        assert!(!target.restricted_paths_in_text, "{:?}", target.id);
        for mode in MODES {
            let text = render(&filled, target.id, mode);
            assert!(text.contains(notice), "{:?} {mode}", target.id);
            assert!(
                !text.to_lowercase().contains("sentinel"),
                "{:?} {mode}",
                target.id
            );
        }
    }
}

#[test]
fn a_target_that_lists_the_paths_gets_them_after_the_notice() {
    let mut value = manifest_json();
    value["targets"][1]["restricted_paths_in_text"] = Value::from(true);
    let filled = with_sentinel_paths(value);
    let targets = filled.targets.as_slice();
    let notice = filled.restricted_notice.text.as_str();
    assert!(render(&filled, targets[1].id, "none").contains(&format!(
        r"{notice} `/srv/sentinel-a`; `C:\sentinel\b`; `/srv/sentinel-c`"
    )));
    assert!(!render(&filled, targets[0].id, "none").contains("sentinel"));
}

fn with_full_restricted_list(mut value: Value) -> Value {
    let paths: Vec<String> = (0..64)
        .map(|i| format!("/srv/{}{i:02}", "p".repeat(200)))
        .collect();
    value["restricted_paths"] = serde_json::json!(paths);
    value
}

#[test]
fn the_defaults_fit_the_limit_with_a_full_restricted_list() {
    let filled: ManifestInstructionsV1 =
        serde_json::from_value(with_full_restricted_list(manifest_json())).unwrap();
    let limit = filled.limits.rendered_max_bytes.get() as usize;
    for target in filled.targets.as_slice() {
        for mode in MODES {
            let text = render(&filled, target.id, mode);
            assert!(text.len() <= limit, "{:?} {mode}", target.id);
        }
    }
}

#[test]
fn a_rendered_text_over_the_limit_is_refused_not_cut() {
    let mut value = with_full_restricted_list(manifest_json());
    value["targets"][0]["restricted_paths_in_text"] = Value::from(true);
    let over: ManifestInstructionsV1 = serde_json::from_value(value.clone()).unwrap();
    let result = render_with(
        &over,
        over.targets.as_slice()[0].id,
        "none",
        "/work/projects",
        "/work/quarantine",
    );
    assert!(
        matches!(result, Err(InstructionsError::TooLarge { limit: 6144, bytes }) if bytes > 6144),
        "{result:?}"
    );

    value["limits"]["rendered_max_bytes"] = Value::from(65536);
    let raised: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    let text = render(&raised, raised.targets.as_slice()[0].id, "none");
    assert!(
        text.len() > 6144 && text.ends_with("p63`\n"),
        "{}",
        text.len()
    );
}

#[test]
fn an_end_marker_equal_to_the_rendered_begin_is_refused() {
    let mut value = manifest_json();
    value["markers"]["end"] = Value::from("<!-- ads:begin instructions v1 -->");
    let typed: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    assert_eq!(
        instructions::check_manifest(&typed),
        Err(InstructionsError::MarkerMismatch { marker: "end" })
    );

    let mut value = manifest_json();
    value["markers"]["end"] = Value::from("<!--  -->");
    assert!(serde_json::from_value::<ManifestInstructionsV1>(value).is_err());
}

#[test]
fn a_marker_with_a_line_break_or_an_extra_comment_is_refused() {
    let cases = [
        (
            "end",
            "<!-- ads:end -->
<!-- extra -->",
        ),
        ("end", "<!-- ads:end --> <!-- extra -->"),
        (
            "end",
            "<!-- ads:end
 -->",
        ),
        ("begin", "<!-- {{version}} --> <!-- extra -->"),
        ("begin", "<!-- {{version}} {{unknown}} -->"),
        (
            "begin",
            "<!-- ads:begin v{{version}} -->
<!-- extra -->",
        ),
        ("begin", "<!-- <!-- ads:begin v{{version}} -->"),
    ];
    for (key, text) in cases {
        let mut value = manifest_json();
        value["markers"][key] = Value::from(text);
        assert!(
            serde_json::from_value::<ManifestInstructionsV1>(value).is_err(),
            "{key}: {text:?}"
        );
    }
    let typed = manifest();
    assert_eq!(instructions::check_manifest(&typed), Ok(()));
}

#[test]
fn a_file_name_outside_the_closed_table_is_refused() {
    for changes in [
        &[(1, "AGENTS.override.md")][..],
        &[(0, "AGENTS.md"), (1, "CLAUDE.md")][..],
        &[(2, "NOTES.md")][..],
    ] {
        let mut value = manifest_json();
        for (index, name) in changes {
            value["targets"][*index]["file_name"] = Value::from(*name);
        }
        let typed: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
        assert!(instructions::check_manifest(&typed).is_err(), "{changes:?}");
    }
}

#[test]
fn a_tool_outside_the_closed_table_does_not_fit() {
    let mut value = manifest_json();
    value["targets"][2]["id"] = Value::from("qwen");
    value["targets"][2]["file_name"] = Value::from("QWEN.md");
    assert!(serde_json::from_value::<ManifestInstructionsV1>(value).is_err());
}

#[test]
fn a_marker_the_renderer_and_the_drift_check_do_not_use_is_refused() {
    for (key, text) in [
        ("end", "<!-- ads:fim -->"),
        ("end", "<!-- ads:end\u{2028}x -->"),
        ("begin", "<!-- ads:begin rules v{{version}} -->"),
    ] {
        let mut value = manifest_json();
        value["markers"][key] = Value::from(text);
        if let Ok(typed) = serde_json::from_value::<ManifestInstructionsV1>(value) {
            assert!(
                instructions::check_manifest(&typed).is_err(),
                "{key}: {text:?}"
            );
        }
    }
}

#[test]
fn hidden_chars_are_refused_by_the_code_and_the_schema() {
    for c in [
        '\u{ad}',
        '\u{34f}',
        '\u{61c}',
        '\u{115f}',
        '\u{17b4}',
        '\u{180e}',
        '\u{206a}',
        '\u{206f}',
        '\u{3164}',
        '\u{fe00}',
        '\u{fe0f}',
        '\u{ffa0}',
        '\u{fff9}',
        '\u{fffb}',
        '\u{1bca0}',
        '\u{1d173}',
        '\u{e0000}',
        '\u{e0049}',
        '\u{e007f}',
        '\u{e0100}',
    ] {
        let code = u32::from(c);
        let text = format!("Commit.{c}");
        assert!(
            instructions::check_text(&text, false).is_err(),
            "code accepts U+{code:04X}"
        );
        let mut value = manifest_json();
        value["authorship"]["rules"]["none"] = Value::from(text);
        assert!(
            serde_json::from_value::<ManifestInstructionsV1>(value).is_err(),
            "schema accepts U+{code:04X}"
        );
    }
}

#[test]
fn a_listed_restricted_path_with_a_backtick_is_refused() {
    let mut value = manifest_json();
    value["restricted_paths"] = serde_json::json!(["/srv/a`b"]);
    let unlisted: ManifestInstructionsV1 = serde_json::from_value(value.clone()).unwrap();
    render(&unlisted, unlisted.targets.as_slice()[0].id, "none");

    value["targets"][0]["restricted_paths_in_text"] = Value::from(true);
    let listed: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    let result = render_with(&listed, listed.targets.as_slice()[0].id, "none", "/w", "/q");
    assert!(result.is_err(), "{result:?}");
}

#[test]
fn the_direct_git_rule_does_not_reach_the_agent_author_mode() {
    let typed = manifest();
    let target = &typed.targets.as_slice()[0];
    let clause = "não use script que troque o autor";
    assert!(!render(&typed, target.id, "agent-author").contains(clause));
    for mode in ["executor", "none"] {
        assert!(render(&typed, target.id, mode).contains(clause), "{mode}");
    }
}

#[test]
fn the_target_and_its_flags_come_from_the_manifest_by_id() {
    let filled = with_sentinel_paths(manifest_json());
    for target in filled.targets.as_slice() {
        assert!(!render(&filled, target.id, "none").contains("sentinel"));
    }

    let mut value = manifest_json();
    value["targets"].as_array_mut().unwrap().remove(2);
    let without: ManifestInstructionsV1 = serde_json::from_value(value).unwrap();
    assert_eq!(
        render_with(&without, TargetId::Gemini, "none", "/w", "/q"),
        Err(InstructionsError::UnknownTarget { id: "gemini" })
    );
    assert!(render_with(&without, TargetId::Codex, "none", "/w", "/q").is_ok());
}

#[test]
fn a_path_value_that_overlaps_a_restricted_path_is_refused() {
    let filled = with_sentinel_paths(manifest_json());
    let target = &filled.targets.as_slice()[0];
    let refused = [
        "/srv/sentinel-a",
        "/srv/sentinel-a/projects",
        r"C:\sentinel\b",
        r"C:\Sentinel\B\x",
        "/mnt/srv/sentinel-c/q",
        "/mnt/C:/SENTINEL/b",
    ];
    for value in refused {
        for (name, root, quarantine) in [
            ("projects_root", value, "/work/q"),
            ("quarantine_dir", "/work/p", value),
        ] {
            assert_eq!(
                render_with(&filled, target.id, "none", root, quarantine),
                Err(InstructionsError::RestrictedPathInValue { name }),
                "{name} = {value:?}"
            );
        }
    }
    for value in [
        "/srv/sentinel-ab",
        "/srv/Sentinel-a",
        r"C:\sentinel\bc",
        "/srv",
    ] {
        assert!(
            render_with(&filled, target.id, "none", value, value).is_ok(),
            "{value:?}"
        );
    }
}

#[test]
fn a_restricted_drive_folder_is_refused_in_every_spelling() {
    let render_value = |restricted: &str, value: &str| {
        let mut json = manifest_json();
        json["restricted_paths"] = serde_json::json!([restricted]);
        let filled: ManifestInstructionsV1 = serde_json::from_value(json).unwrap();
        let id = filled.targets.as_slice()[0].id;
        [
            ("projects_root", value, "/work/q"),
            ("quarantine_dir", "/work/p", value),
        ]
        .map(|(name, root, quarantine)| (name, render_with(&filled, id, "none", root, quarantine)))
    };
    let restricted_spellings = [
        r"C:\sentinel\b",
        "/c/sentinel/b",
        "/mnt/c/sentinel/b",
        "/mnt/C/Sentinel/B",
    ];
    for restricted in restricted_spellings {
        for value in [
            r"C:\sentinel\b",
            r"C:\Sentinel\B\x",
            "/c/sentinel/b",
            "/C/SENTINEL/b/x",
            "/mnt/c/sentinel/b",
            "/mnt/C/Sentinel/B/x",
            "/host/mnt/c/sentinel/b",
        ] {
            for (name, result) in render_value(restricted, value) {
                assert_eq!(
                    result,
                    Err(InstructionsError::RestrictedPathInValue { name }),
                    "{name} = {value:?}, restricted {restricted:?}"
                );
            }
        }
        for value in [
            r"C:\sentinel",
            r"D:\sentinel\b",
            "/c/sentinel",
            "/c/sentinel/bc",
            "/d/sentinel/b",
            "/mnt/c/sentinel",
            "/mnt/c/sentinel/bc",
            "/mnt/d/sentinel/b",
            "/mnt/sentinel/b",
            "/sentinel/b",
        ] {
            for (name, result) in render_value(restricted, value) {
                assert!(
                    result.is_ok(),
                    "{name} = {value:?}, restricted {restricted:?}: {result:?}"
                );
            }
        }
    }
}

#[test]
fn other_case_spellings_of_a_restricted_path_are_refused_in_values() {
    let mut json = manifest_json();
    json["restricted_paths"] = serde_json::json!([r"C:\sentinel\κοσ"]);
    let filled: ManifestInstructionsV1 = serde_json::from_value(json).unwrap();
    let id = filled.targets.as_slice()[0].id;
    // Long s and final sigma only meet "s" and "σ" in uppercase.
    for value in [r"C:\ſentinel\κος", "/mnt/c/ſentinel/κοσ/x"] {
        assert_eq!(
            render_with(&filled, id, "none", value, "/work/q"),
            Err(InstructionsError::RestrictedPathInValue {
                name: "projects_root"
            }),
            "{value}"
        );
    }
}

#[test]
fn a_path_value_inside_a_restricted_path_passes_only_where_the_paths_are_listed() {
    let mut value = manifest_json();
    value["targets"][1]["restricted_paths_in_text"] = Value::from(true);
    value["targets"][2]["restricted_paths_in_text"] = Value::from(true);
    value["targets"][2]["restricted_notice"] = Value::from(false);
    let filled = with_sentinel_paths(value);
    let targets = filled.targets.as_slice();
    let root = "/srv/sentinel-a/projects";
    assert!(render_with(&filled, targets[1].id, "none", root, "/work/q").is_ok());
    for target in [&targets[0], &targets[2]] {
        assert_eq!(
            render_with(&filled, target.id, "none", root, "/work/q"),
            Err(InstructionsError::RestrictedPathInValue {
                name: "projects_root"
            }),
            "{:?}",
            target.id
        );
    }
}

#[test]
fn a_path_value_with_a_backtick_is_refused() {
    let typed = manifest();
    let target = &typed.targets.as_slice()[0];
    assert_eq!(
        render_with(&typed, target.id, "none", "/work/a`b", "/work/q"),
        Err(InstructionsError::BacktickInValue {
            name: "projects_root"
        })
    );
    assert_eq!(
        render_with(&typed, target.id, "none", "/work/p", "/work/q`"),
        Err(InstructionsError::BacktickInValue {
            name: "quarantine_dir"
        })
    );
}
