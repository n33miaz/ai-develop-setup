use ads_core::integrations::{
    DEFAULT_REGISTRY, Decision, EnableRequest, HandReview, Registry, ScanOutcome, decide,
};
use std::collections::BTreeMap;

fn registry() -> Registry {
    let pinned = DEFAULT_REGISTRY.replace("pinned_version = \"\"", "pinned_version = \"1.0.0\"");
    Registry::parse(&pinned).unwrap()
}

/// The `env` of the enable decision, after accepting whatever it asked to show.
fn env_of(id: &str) -> BTreeMap<String, String> {
    let registry = registry();
    let mut request = EnableRequest {
        id,
        wants_enabled: true,
        tool_is_claude: true,
        work_folders: &["C:/work/repo"],
        restricted_folders: &[],
        scan: ScanOutcome::Safe {
            integration: id.into(),
            version: "1.0.0".into(),
        },
        hand_review: Some(HandReview {
            integration: id.into(),
            version: "1.0.0".into(),
        }),
        existing_status_line: false,
        enabled: &[],
        acknowledged: &[],
    };
    let Decision::NeedsAcknowledgement { disclosures } = decide(&registry, &request) else {
        panic!("{id} should ask for acknowledgement");
    };
    request.acknowledged = &disclosures;
    let Decision::Enable { env, .. } = decide(&registry, &request) else {
        panic!("{id} should be enabled");
    };
    env
}

#[test]
fn enabling_turns_telemetry_off_where_the_tool_has_a_switch() {
    for (id, variable) in [
        ("context7", Some("CTX7_TELEMETRY_DISABLED")),
        ("beads", Some("BD_DISABLE_METRICS")),
        ("ccstatusline", None),
        ("claude-hud", None),
        ("vibe-kanban", None),
    ] {
        let expected: BTreeMap<String, String> = variable
            .map(|name| (name.to_owned(), "1".to_owned()))
            .into_iter()
            .collect();
        assert_eq!(env_of(id), expected, "{id}");
    }
}

#[test]
fn a_malformed_variable_is_refused() {
    for broken in [
        "{ \"\" = \"1\" }",
        "{ \"A=B\" = \"1\" }",
        "{ A_OFF = \"\" }",
    ] {
        let text = DEFAULT_REGISTRY.replace("{ BD_DISABLE_METRICS = \"1\" }", broken);
        assert!(
            Registry::parse(&text)
                .unwrap_err()
                .contains("telemetry_off_env"),
            "{broken}"
        );
    }
}
