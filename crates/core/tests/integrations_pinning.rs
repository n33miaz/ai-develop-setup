use ads_core::integrations::{
    Blocker, DEFAULT_REGISTRY, Decision, EnableRequest, HandReview, Registry, ScanOutcome,
    StatusLineEnable, approval_is_current, decide, enable_status_line,
};

fn parse_pinned(version: &str) -> Result<Registry, String> {
    Registry::parse(&DEFAULT_REGISTRY.replace(
        "pinned_version = \"\"",
        &format!("pinned_version = \"{version}\""),
    ))
}

fn pinned(version: &str) -> Registry {
    parse_pinned(version).unwrap()
}

/// A request whose scan and hand review cover `version`.
fn request<'a>(id: &'a str, version: &str, acknowledged: &'a [String]) -> EnableRequest<'a> {
    EnableRequest {
        id,
        wants_enabled: true,
        tool_is_claude: true,
        work_folders: &["C:/work/repo"],
        restricted_folders: &[],
        scan: ScanOutcome::Safe {
            integration: id.into(),
            version: version.into(),
        },
        hand_review: Some(HandReview {
            integration: id.into(),
            version: version.into(),
        }),
        existing_status_line: false,
        enabled: &[],
        acknowledged,
    }
}

fn disclosures(registry: &Registry, id: &str, version: &str) -> Vec<String> {
    match decide(registry, &request(id, version, &[])) {
        Decision::NeedsAcknowledgement { disclosures } => disclosures,
        other => panic!("{id} must wait for acknowledgement, got {other:?}"),
    }
}

#[test]
fn only_one_exact_version_can_be_pinned() {
    for version in ["0.0.1", "1.2.3", "10.20.30", "1.2.3-beta.1", "1.2.3-rc-1"] {
        assert!(parse_pinned(version).is_ok(), "{version}");
    }
    for version in [
        "latest",
        "1",
        "1.2",
        "1.2.3.4",
        "1.2.x",
        "1.2.*",
        "^1.2.3",
        "~1.2.3",
        ">=1.2.3",
        "1.2.3 - 1.3.0",
        "1.2.3 || 1.2.4",
        "v1.2.3",
        "01.2.3",
        "1..3",
        "1.2.3-",
        "1.2.3-beta..1",
        "-beta",
        " ",
        " 1.2.3",
        "1.2.3 ",
    ] {
        assert!(
            parse_pinned(version).is_err_and(|error| error.contains("pinned_version")),
            "{version:?}"
        );
    }
}

#[test]
fn enabling_returns_the_version_it_approved() {
    let registry = pinned("1.0.0");
    for item in registry.all() {
        let accepted = disclosures(&registry, &item.id, "1.0.0");
        let Decision::Enable { version, .. } =
            decide(&registry, &request(&item.id, "1.0.0", &accepted))
        else {
            panic!("{} should be enabled", item.id);
        };
        assert_eq!(version, "1.0.0");
        assert!(approval_is_current(
            &registry, &item.id, &version, &accepted
        ));
    }

    let accepted = disclosures(&registry, "claude-hud", "1.0.0");
    let enabled = enable_status_line(
        &registry,
        &request("claude-hud", "1.0.0", &accepted),
        "{}",
        r#"{"type": "command", "command": "example-status-line"}"#,
    );
    assert!(matches!(
        enabled,
        Ok(StatusLineEnable::Enable { version, .. }) if version == "1.0.0"
    ));
}

#[test]
fn an_update_ends_the_approval_until_the_new_version_passes_the_gate() {
    let accepted = disclosures(&pinned("1.0.0"), "context7", "1.0.0");
    let updated = pinned("1.0.1");
    assert!(!approval_is_current(
        &updated, "context7", "1.0.0", &accepted
    ));
    assert_eq!(
        decide(&updated, &request("context7", "1.0.0", &accepted)),
        Decision::Blocked(vec![
            Blocker::ScanVersionMismatch,
            Blocker::HandReviewMismatch
        ])
    );

    let Decision::Enable { version, .. } =
        decide(&updated, &request("context7", "1.0.1", &accepted))
    else {
        panic!("the new version passed the gate");
    };
    assert!(approval_is_current(
        &updated, "context7", &version, &accepted
    ));
}

#[test]
fn an_unpinned_or_removed_integration_has_no_current_approval() {
    let unpinned = Registry::default_registry();
    let registry = pinned("1.0.0");
    let accepted = disclosures(&registry, "context7", "1.0.0");
    assert!(!approval_is_current(
        &unpinned, "context7", "1.0.0", &accepted
    ));
    assert!(!approval_is_current(&unpinned, "context7", "", &accepted));
    assert!(!approval_is_current(
        &registry, "removed", "1.0.0", &accepted
    ));
}

#[test]
fn a_changed_disclosure_ends_the_approval() {
    let registry = pinned("1.0.0");
    let accepted = disclosures(&registry, "context7", "1.0.0");
    let item = registry.get("context7").unwrap();
    for text in [&item.remote_data, &item.telemetry] {
        let changed = DEFAULT_REGISTRY
            .replace("pinned_version = \"\"", "pinned_version = \"1.0.0\"")
            .replace(text.as_str(), "something else");
        let changed = Registry::parse(&changed).unwrap();
        assert!(!approval_is_current(
            &changed, "context7", "1.0.0", &accepted
        ));
        assert!(matches!(
            decide(&changed, &request("context7", "1.0.0", &accepted)),
            Decision::NeedsAcknowledgement { .. }
        ));
    }
}

#[test]
fn every_way_of_reading_the_catalog_validates_it() {
    let text = DEFAULT_REGISTRY.replace("pinned_version = \"\"", "pinned_version = \"latest\"");
    assert!(Registry::parse(&text).is_err_and(|error| error.contains("pinned_version")));
    assert!(
        toml::from_str::<Registry>(&text)
            .is_err_and(|error| error.to_string().contains("pinned_version"))
    );
}

#[test]
fn a_numeric_prerelease_identifier_has_no_leading_zero() {
    for version in ["1.2.3-beta.0", "1.2.3-beta.01a", "1.2.3-0", "1.2.3-0-1"] {
        assert!(parse_pinned(version).is_ok(), "{version}");
    }
    for version in ["1.2.3-beta.01", "1.2.3-00", "1.2.3-01.rc"] {
        assert!(parse_pinned(version).is_err(), "{version}");
    }
}
