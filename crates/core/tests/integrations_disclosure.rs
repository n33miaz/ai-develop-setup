use ads_core::integrations::{
    Blocker, DEFAULT_REGISTRY, Decision, EnableRequest, HandReview, Registry, ScanOutcome,
    StatusLineEnable, decide, enable_status_line,
};
use std::collections::BTreeSet;

fn registry() -> Registry {
    let pinned = DEFAULT_REGISTRY.replace("pinned_version = \"\"", "pinned_version = \"1.0.0\"");
    Registry::parse(&pinned).unwrap()
}

fn request<'a>(id: &'a str, acknowledged: &'a [String]) -> EnableRequest<'a> {
    EnableRequest {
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
        acknowledged,
    }
}

fn statement(registry: &Registry, id: &str) -> Vec<String> {
    match decide(registry, &request(id, &[])) {
        Decision::NeedsAcknowledgement { disclosures } => disclosures,
        other => panic!("{id} must wait for acknowledgement, got {other:?}"),
    }
}

#[test]
fn every_integration_states_its_telemetry_before_enabling() {
    let registry = registry();
    for item in registry.all() {
        let disclosures = statement(&registry, &item.id);
        assert!(disclosures.contains(&item.telemetry), "{}", item.id);
        assert_eq!(
            decide(&registry, &request(&item.id, &disclosures)),
            Decision::Enable {
                version: "1.0.0".into(),
                disclosures: disclosures.clone(),
                env: item.telemetry_off_env.clone()
            }
        );
    }
}

#[test]
fn default_catalog_names_how_telemetry_is_disabled() {
    let registry = registry();
    for (id, expected) in [
        ("context7", "CTX7_TELEMETRY_DISABLED"),
        ("beads", "bd metrics off"),
        ("ccstatusline", "Unknown"),
        ("claude-hud", "Nothing to turn off"),
        ("vibe-kanban", "Nothing to turn off"),
    ] {
        let telemetry = &registry.get(id).unwrap().telemetry;
        assert!(telemetry.contains(expected), "{id}: {telemetry}");
    }
}

#[test]
fn an_acknowledgement_of_another_or_partial_statement_does_not_enable() {
    let registry = registry();
    let shown = statement(&registry, "beads");
    let other = statement(&registry, "context7");
    for acknowledged in [&shown[..1], &other[..]] {
        assert!(matches!(
            decide(&registry, &request("beads", acknowledged)),
            Decision::NeedsAcknowledgement { .. }
        ));
    }
}

#[test]
fn the_status_line_is_not_written_before_acknowledgement() {
    let registry = registry();
    let disclosures = statement(&registry, "ccstatusline");
    assert_eq!(
        enable_status_line(&registry, &request("ccstatusline", &[]), "{}", "\"x\""),
        Ok(StatusLineEnable::NeedsAcknowledgement { disclosures })
    );
}

#[test]
fn a_catalog_entry_without_a_telemetry_statement_is_refused() {
    let blank = r#"
[[integration]]
id = "a"
name = "A"
license = "MIT"
pinned_version = ""
claude_only = false
status_line_group = false
remote_data = "none"
telemetry = " "
maintenance_notice = ""
"#;
    assert!(Registry::parse(blank).unwrap_err().contains("telemetry"));
}

#[test]
fn blank_scan_finding_id_is_blocked() {
    let registry = registry();
    for ids in [&[""][..], &["   "], &["\n"], &["real-id", ""]] {
        let ids: BTreeSet<String> = ids.iter().map(|id| (*id).to_owned()).collect();
        let mut req = request("beads", &[]);
        req.scan = ScanOutcome::Findings {
            integration: "beads".into(),
            version: "1.0.0".into(),
            reported: ids.clone(),
            accepted: ids,
        };

        assert_eq!(
            decide(&registry, &req),
            Decision::Blocked(vec![Blocker::ScanWithoutFindings]),
            "{:?}",
            req.scan
        );
    }
}

#[test]
fn empty_scan_findings_report_is_blocked() {
    let registry = registry();
    for accepted in [BTreeSet::new(), BTreeSet::from(["accepted-id".to_owned()])] {
        let mut req = request("beads", &[]);
        req.scan = ScanOutcome::Findings {
            integration: "beads".into(),
            version: "1.0.0".into(),
            reported: BTreeSet::new(),
            accepted,
        };

        assert_eq!(
            decide(&registry, &req),
            Decision::Blocked(vec![Blocker::ScanWithoutFindings])
        );
    }
}

#[test]
fn a_clean_scan_without_a_hand_review_does_not_enable() {
    let registry = registry();
    let shown = statement(&registry, "beads");
    let mut unreviewed = request("beads", &shown);
    unreviewed.hand_review = None;
    assert_eq!(
        decide(&registry, &unreviewed),
        Decision::Blocked(vec![Blocker::HandReviewMissing])
    );
}

#[test]
fn a_hand_review_of_another_version_or_integration_does_not_enable() {
    let registry = registry();
    let shown = statement(&registry, "beads");
    for (integration, version) in [("beads", "0.9.0"), ("context7", "1.0.0")] {
        let mut stale = request("beads", &shown);
        stale.hand_review = Some(HandReview {
            integration: integration.into(),
            version: version.into(),
        });
        assert_eq!(
            decide(&registry, &stale),
            Decision::Blocked(vec![Blocker::HandReviewMismatch]),
            "{integration} {version}"
        );
    }
}

#[test]
fn an_unreviewed_status_line_integration_returns_no_document() {
    let registry = registry();
    let shown = statement(&registry, "claude-hud");
    let mut unreviewed = request("claude-hud", &shown);
    unreviewed.hand_review = None;
    assert_eq!(
        enable_status_line(&registry, &unreviewed, "{}", "{}"),
        Ok(StatusLineEnable::Blocked(vec![Blocker::HandReviewMissing]))
    );
}
