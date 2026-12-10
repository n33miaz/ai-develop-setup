//! Optional third-party integrations: a registry and a pure enable decision.
//! Every integration is off by default. Nothing is downloaded, installed or run here.

use serde::Deserialize;

pub const DEFAULT_REGISTRY: &str = include_str!("../../../defaults/integrations.toml");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub id: String,
    pub name: String,
    pub license: String,
    pub pinned_version: String,
    pub claude_only: bool,
    pub status_line_group: bool,
    pub remote_data: String,
    pub maintenance_notice: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    integration: Vec<Integration>,
}

impl Registry {
    pub fn parse(text: &str) -> Result<Self, String> {
        let registry: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut seen = std::collections::HashSet::new();
        for item in &registry.integration {
            if item.id.is_empty() || !seen.insert(item.id.as_str()) {
                return Err(format!("empty or duplicate integration id: {:?}", item.id));
            }
        }
        Ok(registry)
    }

    pub fn default_registry() -> Self {
        Self::parse(DEFAULT_REGISTRY).expect("embedded integrations registry is valid")
    }

    pub fn all(&self) -> &[Integration] {
        &self.integration
    }

    pub fn get(&self, id: &str) -> Option<&Integration> {
        self.integration.iter().find(|i| i.id == id)
    }
}

/// Result of the third-party scan, supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanOutcome {
    NotRun,
    Safe {
        version: String,
    },
    Findings {
        version: String,
        reported: u32,
        accepted: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableRequest<'a> {
    pub id: &'a str,
    pub wants_enabled: bool,
    pub tool_is_claude: bool,
    pub restricted_profile: bool,
    pub scan: ScanOutcome,
    /// A `statusLine` the user already has that is not owned by an integration.
    pub existing_status_line: bool,
    /// Ids of integrations already enabled.
    pub enabled: &'a [&'a str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    UnknownIntegration,
    NotPinned,
    ScanNotRun,
    ScanVersionMismatch,
    ScanFindingsUnaccepted,
    RestrictedProfile,
    ClaudeOnly,
    ExistingStatusLine,
    StatusLineGroupTaken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Not requested: nothing changes.
    Off,
    /// Allowed; `disclosures` must be shown to the user before enabling.
    Enable {
        disclosures: Vec<String>,
    },
    Blocked(Vec<Blocker>),
}

pub fn decide(registry: &Registry, req: &EnableRequest<'_>) -> Decision {
    if !req.wants_enabled {
        return Decision::Off;
    }
    let Some(item) = registry.get(req.id) else {
        return Decision::Blocked(vec![Blocker::UnknownIntegration]);
    };
    let mut blockers = Vec::new();
    if item.pinned_version.is_empty() {
        blockers.push(Blocker::NotPinned);
    }
    match &req.scan {
        ScanOutcome::NotRun => blockers.push(Blocker::ScanNotRun),
        ScanOutcome::Safe { version } => {
            if *version != item.pinned_version {
                blockers.push(Blocker::ScanVersionMismatch);
            }
        }
        ScanOutcome::Findings {
            version,
            reported,
            accepted,
        } => {
            if *version != item.pinned_version {
                blockers.push(Blocker::ScanVersionMismatch);
            }
            if accepted < reported {
                blockers.push(Blocker::ScanFindingsUnaccepted);
            }
        }
    }
    if req.restricted_profile {
        blockers.push(Blocker::RestrictedProfile);
    }
    if item.claude_only && !req.tool_is_claude {
        blockers.push(Blocker::ClaudeOnly);
    }
    if item.status_line_group {
        if req.existing_status_line {
            blockers.push(Blocker::ExistingStatusLine);
        }
        let taken = req.enabled.iter().any(|other| {
            *other != item.id && registry.get(other).is_some_and(|o| o.status_line_group)
        });
        if taken {
            blockers.push(Blocker::StatusLineGroupTaken);
        }
    }
    if !blockers.is_empty() {
        return Decision::Blocked(blockers);
    }
    let disclosures = [&item.remote_data, &item.maintenance_notice]
        .into_iter()
        .filter(|text| !text.is_empty())
        .cloned()
        .collect();
    Decision::Enable { disclosures }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINNED: &str = r#"
[[integration]]
id = "a"
name = "A"
license = "MIT"
pinned_version = "1.0.0"
claude_only = false
status_line_group = false
remote_data = "sends queries"
maintenance_notice = ""

[[integration]]
id = "s1"
name = "S1"
license = "MIT"
pinned_version = "2.0.0"
claude_only = true
status_line_group = true
remote_data = ""
maintenance_notice = ""

[[integration]]
id = "s2"
name = "S2"
license = "MIT"
pinned_version = "3.0.0"
claude_only = true
status_line_group = true
remote_data = ""
maintenance_notice = ""
"#;

    fn reg() -> Registry {
        Registry::parse(PINNED).unwrap()
    }

    fn req<'a>(id: &'a str, version: &str) -> EnableRequest<'a> {
        EnableRequest {
            id,
            wants_enabled: true,
            tool_is_claude: true,
            restricted_profile: false,
            scan: ScanOutcome::Safe {
                version: version.into(),
            },
            existing_status_line: false,
            enabled: &[],
        }
    }

    #[test]
    fn default_registry_is_all_blocked_until_pinned() {
        let registry = Registry::default_registry();
        assert!(registry.all().len() >= 5);
        for item in registry.all() {
            let request = req(&item.id, "");
            assert!(matches!(
                decide(&registry, &request),
                Decision::Blocked(b) if b.contains(&Blocker::NotPinned)
            ));
        }
    }

    #[test]
    fn not_requested_changes_nothing() {
        let mut r = req("a", "1.0.0");
        r.wants_enabled = false;
        assert_eq!(decide(&reg(), &r), Decision::Off);
    }

    #[test]
    fn safe_scan_enables_and_discloses_remote_data() {
        assert_eq!(
            decide(&reg(), &req("a", "1.0.0")),
            Decision::Enable {
                disclosures: vec!["sends queries".into()]
            }
        );
    }

    #[test]
    fn failed_or_missing_scan_blocks() {
        let mut r = req("a", "1.0.0");
        r.scan = ScanOutcome::NotRun;
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ScanNotRun])
        );
        r.scan = ScanOutcome::Findings {
            version: "1.0.0".into(),
            reported: 2,
            accepted: 1,
        };
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ScanFindingsUnaccepted])
        );
    }

    #[test]
    fn fully_accepted_findings_pass() {
        let mut r = req("a", "1.0.0");
        r.scan = ScanOutcome::Findings {
            version: "1.0.0".into(),
            reported: 2,
            accepted: 2,
        };
        assert!(matches!(decide(&reg(), &r), Decision::Enable { .. }));
    }

    #[test]
    fn scan_of_another_version_blocks() {
        assert_eq!(
            decide(&reg(), &req("a", "0.9.0")),
            Decision::Blocked(vec![Blocker::ScanVersionMismatch])
        );
    }

    #[test]
    fn restricted_profile_blocks() {
        let mut r = req("a", "1.0.0");
        r.restricted_profile = true;
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::RestrictedProfile])
        );
    }

    #[test]
    fn status_line_rules() {
        let mut r = req("s1", "2.0.0");
        r.tool_is_claude = false;
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ClaudeOnly])
        );
        let mut r = req("s1", "2.0.0");
        r.existing_status_line = true;
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ExistingStatusLine])
        );
        let mut r = req("s1", "2.0.0");
        r.enabled = &["s2"];
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::StatusLineGroupTaken])
        );
    }

    #[test]
    fn unknown_id_and_duplicate_ids_are_refused() {
        assert_eq!(
            decide(&reg(), &req("zzz", "1")),
            Decision::Blocked(vec![Blocker::UnknownIntegration])
        );
        let dup = PINNED.replace("id = \"s2\"", "id = \"s1\"");
        assert!(Registry::parse(&dup).is_err());
    }
}
