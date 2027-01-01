//! Optional third-party integrations: a registry and a pure enable decision.
//! Every integration is off by default. Nothing is downloaded, installed or run here.
//! The status-line change is text in, text out: no settings file is read or written.

use crate::restricted_folders::touches_restricted;
use crate::settings_key::{KeyError, add_key, remove_key};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub const DEFAULT_REGISTRY: &str = include_str!("../../../defaults/integrations.toml");

/// Explicit `remote_data` value for an integration reviewed as sending nothing.
pub const NO_REMOTE_DATA: &str = "none";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub id: String,
    pub name: String,
    pub license: String,
    /// One exact version, or empty while none is pinned.
    pub pinned_version: String,
    pub claude_only: bool,
    pub status_line_group: bool,
    pub remote_data: String,
    /// How the tool's telemetry is turned off, that it cannot be, or "Unknown: ...".
    pub telemetry: String,
    /// Variables that turn telemetry off; empty when there is no such switch.
    #[serde(default)]
    pub telemetry_off_env: BTreeMap<String, String>,
    pub maintenance_notice: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawRegistry")]
pub struct Registry {
    case_sensitive_paths: bool,
    integration: Vec<Integration>,
}

/// The catalog as written, before validation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    /// How folders are compared with the restricted ones. Off refuses more.
    #[serde(default)]
    case_sensitive_paths: bool,
    integration: Vec<Integration>,
}

impl Registry {
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawRegistry = toml::from_str(text).map_err(|e| e.to_string())?;
        Self::try_from(raw)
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

impl TryFrom<RawRegistry> for Registry {
    type Error = String;

    fn try_from(raw: RawRegistry) -> Result<Self, String> {
        let registry = Self {
            case_sensitive_paths: raw.case_sensitive_paths,
            integration: raw.integration,
        };
        let mut seen = std::collections::HashSet::new();
        for item in &registry.integration {
            if item.id.is_empty() || !seen.insert(item.id.as_str()) {
                return Err(format!("empty or duplicate integration id: {:?}", item.id));
            }
            if !item.pinned_version.is_empty() && !is_exact_version(&item.pinned_version) {
                return Err(format!(
                    "pinned_version of {:?} is not one exact version (MAJOR.MINOR.PATCH): {:?}",
                    item.id, item.pinned_version
                ));
            }
            if item.remote_data.trim().is_empty() {
                return Err(format!(
                    "remote_data of {:?} is empty: describe it or use {NO_REMOTE_DATA:?}",
                    item.id
                ));
            }
            if item.telemetry.trim().is_empty() {
                return Err(format!(
                    "telemetry of {:?} is empty: describe how to disable it or say it is unknown",
                    item.id
                ));
            }
            let is_name = |name: &str| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            };
            let valid = |(name, value): (&String, &String)| is_name(name) && !value.is_empty();
            if !item.telemetry_off_env.iter().all(valid) {
                return Err(format!("invalid telemetry_off_env of {:?}", item.id));
            }
        }
        Ok(registry)
    }
}

/// `MAJOR.MINOR.PATCH` with an optional `-prerelease`; ranges, tags and `latest` would let
/// the installed version drift away from the scanned one.
fn is_exact_version(text: &str) -> bool {
    let (numbers, prerelease) = match text.split_once('-') {
        Some((numbers, prerelease)) => (numbers, Some(prerelease)),
        None => (text, None),
    };
    let is_number = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    // SemVer: an all-digit prerelease identifier is a number, so no leading zero.
    let is_label = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (!part.bytes().all(|b| b.is_ascii_digit()) || is_number(part))
    };
    numbers.split('.').count() == 3
        && numbers.split('.').all(is_number)
        && prerelease.is_none_or(|labels| labels.split('.').all(is_label))
}

/// Result of the third-party scan, supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanOutcome {
    NotRun,
    Safe {
        integration: String,
        version: String,
    },
    /// `reported` and `accepted` hold finding ids; every reported id must be accepted.
    /// An empty `reported` or a blank id is a scan that did not complete: a clean one is `Safe`.
    Findings {
        integration: String,
        version: String,
        reported: BTreeSet<String>,
        accepted: BTreeSet<String>,
    },
}

/// The hooks and binaries the scanner does not read, reviewed by hand at one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandReview {
    pub integration: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableRequest<'a> {
    pub id: &'a str,
    pub wants_enabled: bool,
    pub tool_is_claude: bool,
    /// The folders the profile works in; none given blocks.
    pub work_folders: &'a [&'a str],
    /// The `restricted_paths` of the instructions configuration.
    pub restricted_folders: &'a [String],
    pub scan: ScanOutcome,
    /// Required whatever the scan says; `None` if nobody reviewed.
    pub hand_review: Option<HandReview>,
    /// A `statusLine` the user already has that is not owned by an integration.
    pub existing_status_line: bool,
    /// Ids of integrations already enabled.
    pub enabled: &'a [&'a str],
    /// The disclosures the user accepted, exactly as shown; empty if none yet.
    pub acknowledged: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    UnknownIntegration,
    NotPinned,
    ScanNotRun,
    ScanIntegrationMismatch,
    ScanVersionMismatch,
    ScanFindingsUnaccepted,
    ScanWithoutFindings,
    HandReviewMissing,
    HandReviewMismatch,
    UnknownWorkFolders,
    /// A work folder is inside a restricted folder or contains one.
    RestrictedProfile,
    ClaudeOnly,
    ExistingStatusLine,
    StatusLineGroupTaken,
    NotStatusLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Not requested: nothing changes.
    Off,
    /// Not enabled yet: show `disclosures`, then ask again with them in `acknowledged`.
    NeedsAcknowledgement {
        disclosures: Vec<String>,
    },
    /// Allowed; the user accepted these `disclosures`. The caller sets `env` on every
    /// process of the tool while it stays enabled, and writes it to no file. It keeps
    /// `version`, the only one approved, and `disclosures` for [`approval_is_current`].
    Enable {
        version: String,
        disclosures: Vec<String>,
        env: BTreeMap<String, String>,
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
        ScanOutcome::Safe {
            integration,
            version,
        }
        | ScanOutcome::Findings {
            integration,
            version,
            ..
        } => {
            if *integration != item.id {
                blockers.push(Blocker::ScanIntegrationMismatch);
            }
            if *version != item.pinned_version {
                blockers.push(Blocker::ScanVersionMismatch);
            }
        }
    }
    if let ScanOutcome::Findings {
        reported, accepted, ..
    } = &req.scan
    {
        if reported.is_empty() || reported.iter().any(|id| id.trim().is_empty()) {
            blockers.push(Blocker::ScanWithoutFindings);
        } else if !reported.is_subset(accepted) {
            blockers.push(Blocker::ScanFindingsUnaccepted);
        }
    }
    match &req.hand_review {
        None => blockers.push(Blocker::HandReviewMissing),
        Some(review) if review.integration != item.id || review.version != item.pinned_version => {
            blockers.push(Blocker::HandReviewMismatch);
        }
        Some(_) => {}
    }
    if req.work_folders.is_empty() {
        blockers.push(Blocker::UnknownWorkFolders);
    }
    if req.work_folders.iter().any(|folder| {
        touches_restricted(
            folder,
            req.restricted_folders,
            registry.case_sensitive_paths,
        )
    }) {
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
    let disclosures = disclosures_of(item);
    if req.acknowledged != disclosures {
        return Decision::NeedsAcknowledgement { disclosures };
    }
    Decision::Enable {
        version: item.pinned_version.clone(),
        disclosures,
        env: item.telemetry_off_env.clone(),
    }
}

/// What the user must accept before `item` is enabled.
fn disclosures_of(item: &Integration) -> Vec<String> {
    let mut disclosures = Vec::new();
    if item.remote_data != NO_REMOTE_DATA {
        disclosures.push(item.remote_data.clone());
    }
    disclosures.push(item.telemetry.clone());
    if !item.maintenance_notice.is_empty() {
        disclosures.push(item.maintenance_notice.clone());
    }
    disclosures
}

/// Whether an integration enabled at `approved_version`, with `acknowledged` accepted, may
/// keep running.
///
/// `false` once the catalog pins another version or none, changes a disclosure, or drops the
/// entry: the caller stops using the tool until [`decide`] allows it again.
pub fn approval_is_current(
    registry: &Registry,
    id: &str,
    approved_version: &str,
    acknowledged: &[String],
) -> bool {
    !approved_version.is_empty()
        && registry.get(id).is_some_and(|item| {
            item.pinned_version == approved_version && disclosures_of(item) == acknowledged
        })
}

const STATUS_LINE_KEY: &[&str] = &["statusLine"];

/// Outcome of enabling a status-line integration in a settings document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusLineEnable {
    Off,
    /// Same meaning as [`Decision::NeedsAcknowledgement`]; no document is returned.
    NeedsAcknowledgement {
        disclosures: Vec<String>,
    },
    /// `document` is `None` when it already held the value: the caller did not write it
    /// and must not remove it later.
    Enable {
        /// Same meaning as in [`Decision::Enable`], like `env`.
        version: String,
        disclosures: Vec<String>,
        env: BTreeMap<String, String>,
        document: Option<String>,
    },
    Blocked(Vec<Blocker>),
}

/// Runs [`decide`] and, only if allowed, adds `value` as `statusLine` to `document`.
///
/// A different `statusLine` in the document counts as existing, whatever the request says.
pub fn enable_status_line(
    registry: &Registry,
    req: &EnableRequest<'_>,
    document: &str,
    value: &str,
) -> Result<StatusLineEnable, KeyError> {
    if !req.wants_enabled {
        return Ok(StatusLineEnable::Off);
    }
    if registry.get(req.id).is_some_and(|i| !i.status_line_group) {
        return Ok(StatusLineEnable::Blocked(vec![Blocker::NotStatusLine]));
    }
    let mut req = req.clone();
    let changed = match add_key(document, STATUS_LINE_KEY, value) {
        Ok(changed) => changed,
        Err(KeyError::ForeignValue) => {
            req.existing_status_line = true;
            None
        }
        Err(error) => return Err(error),
    };
    Ok(match decide(registry, &req) {
        Decision::Off => StatusLineEnable::Off,
        Decision::Blocked(blockers) => StatusLineEnable::Blocked(blockers),
        Decision::NeedsAcknowledgement { disclosures } => {
            StatusLineEnable::NeedsAcknowledgement { disclosures }
        }
        Decision::Enable {
            version,
            disclosures,
            env,
        } => StatusLineEnable::Enable {
            version,
            disclosures,
            env,
            document: changed,
        },
    })
}

/// Takes back the `statusLine` written by [`enable_status_line`]; `None` if it is already gone.
pub fn disable_status_line(document: &str, written: &str) -> Result<Option<String>, KeyError> {
    remove_key(document, STATUS_LINE_KEY, written)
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
telemetry = "set A_OFF=1"
maintenance_notice = ""

[[integration]]
id = "s1"
name = "S1"
license = "MIT"
pinned_version = "2.0.0"
claude_only = true
status_line_group = true
remote_data = "none"
telemetry = "none to disable"
maintenance_notice = ""

[[integration]]
id = "s2"
name = "S2"
license = "MIT"
pinned_version = "3.0.0"
claude_only = true
status_line_group = true
remote_data = "none"
telemetry = "none to disable"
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
            acknowledged: &[],
        }
    }

    /// `decide` after the user accepted whatever it asked to show.
    fn accept(registry: &Registry, req: &EnableRequest<'_>) -> Decision {
        match decide(registry, req) {
            Decision::NeedsAcknowledgement { disclosures } => decide(
                registry,
                &EnableRequest {
                    acknowledged: &disclosures,
                    ..req.clone()
                },
            ),
            other => other,
        }
    }

    fn findings(reported: &[&str], accepted: &[&str]) -> ScanOutcome {
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect();
        ScanOutcome::Findings {
            integration: "a".into(),
            version: "1.0.0".into(),
            reported: ids(reported),
            accepted: ids(accepted),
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
            accept(&reg(), &req("a", "1.0.0")),
            Decision::Enable {
                version: "1.0.0".into(),
                disclosures: vec!["sends queries".into(), "set A_OFF=1".into()],
                env: BTreeMap::new()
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
        r.scan = findings(&["f1", "f2"], &["f1"]);
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ScanFindingsUnaccepted])
        );
    }

    #[test]
    fn scan_without_reported_items_blocks() {
        for accepted in [&[][..], &["f1"][..]] {
            let mut r = req("a", "1.0.0");
            r.scan = findings(&[], accepted);
            assert_eq!(
                accept(&reg(), &r),
                Decision::Blocked(vec![Blocker::ScanWithoutFindings])
            );
        }
    }

    #[test]
    fn fully_accepted_findings_pass() {
        let mut r = req("a", "1.0.0");
        r.scan = findings(&["f1", "f2"], &["f1", "f2"]);
        assert!(matches!(accept(&reg(), &r), Decision::Enable { .. }));
    }

    #[test]
    fn accepting_other_findings_does_not_count() {
        let mut r = req("a", "1.0.0");
        r.scan = findings(&["f3", "f4"], &["f1", "f2", "f5"]);
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ScanFindingsUnaccepted])
        );
    }

    #[test]
    fn scan_of_another_integration_blocks() {
        let registry = Registry::parse(&PINNED.replace("2.0.0", "1.0.0")).unwrap();
        let mut r = req("s1", "1.0.0");
        for scan in [req("a", "1.0.0").scan, findings(&["f1"], &["f1"])] {
            r.scan = scan;
            assert_eq!(
                decide(&registry, &r),
                Decision::Blocked(vec![Blocker::ScanIntegrationMismatch])
            );
        }
    }

    #[test]
    fn remote_data_must_be_stated() {
        for blank in ["", "  "] {
            let text = PINNED.replace("sends queries", blank);
            assert!(Registry::parse(&text).unwrap_err().contains("remote_data"));
        }
        assert_eq!(
            accept(&reg(), &req("s1", "2.0.0")),
            Decision::Enable {
                version: "2.0.0".into(),
                disclosures: vec!["none to disable".into()],
                env: BTreeMap::new()
            }
        );
    }

    #[test]
    fn default_registry_discloses_known_remote_data() {
        let pinned =
            DEFAULT_REGISTRY.replace("pinned_version = \"\"", "pinned_version = \"1.0.0\"");
        let registry = Registry::parse(&pinned).unwrap();
        for (id, expected) in [
            ("context7", "Library names"),
            ("beads", "usage metrics"),
            ("ccstatusline", "login token"),
            ("vibe-kanban", "npm and GitHub"),
        ] {
            let Decision::Enable { disclosures, .. } = accept(&registry, &req(id, "1.0.0")) else {
                panic!("{id} should be enabled once pinned and scanned");
            };
            assert!(disclosures.iter().any(|d| d.contains(expected)), "{id}");
        }
    }

    #[test]
    fn scan_of_another_version_blocks() {
        let mut r = req("a", "0.9.0");
        r.hand_review = req("a", "1.0.0").hand_review;
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::ScanVersionMismatch])
        );
    }

    #[test]
    fn work_folders_touching_a_restricted_one_block() {
        let mut r = req("a", "1.0.0");
        let restricted = ["C:/work/private".to_owned()];
        r.restricted_folders = &restricted;
        for work in [
            "C:/work/private",
            r"c:\Work\PRIVATE\repo",
            "C:/work",
            "/c/work/private",
            "relative/folder",
        ] {
            assert_eq!(
                decide(
                    &reg(),
                    &EnableRequest {
                        work_folders: &[work],
                        ..r.clone()
                    }
                ),
                Decision::Blocked(vec![Blocker::RestrictedProfile]),
                "{work}"
            );
        }
        r.work_folders = &["C:/work/private-notes"];
        assert!(matches!(accept(&reg(), &r), Decision::Enable { .. }));
    }

    #[test]
    fn one_restricted_folder_among_several_blocks() {
        let restricted = ["C:/work/private".to_owned()];
        let mut r = req("a", "1.0.0");
        r.restricted_folders = &restricted;
        r.work_folders = &["C:/open", "C:/work/private/x"];
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::RestrictedProfile])
        );
    }

    #[test]
    fn missing_work_folders_block() {
        let mut r = req("a", "1.0.0");
        r.work_folders = &[];
        assert_eq!(
            decide(&reg(), &r),
            Decision::Blocked(vec![Blocker::UnknownWorkFolders])
        );
    }

    #[test]
    fn case_sensitive_paths_can_be_turned_on() {
        let registry = Registry::parse(&format!("case_sensitive_paths = true\n{PINNED}")).unwrap();
        let mut r = req("a", "1.0.0");
        let restricted = ["/srv/Private".to_owned()];
        r.restricted_folders = &restricted;
        r.work_folders = &["/srv/private"];
        assert!(matches!(accept(&registry, &r), Decision::Enable { .. }));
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
