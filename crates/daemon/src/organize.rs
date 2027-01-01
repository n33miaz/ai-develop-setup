//! Organizes the files of one folder the owner chose: a dry run that plans without touching
//! the disk, and an apply that moves only the items the owner consented to, one by one.
//!
//! The planning is `ads_core::organize`; the moving is `ads_adapter_fs::organize`, which backs
//! each item up before it moves, checks it after and refuses a folder that changed since the
//! dry run. This module adds the switch (`file_organization_enabled`), the order of the
//! checks of the dry run and the stamping of the plan.

use std::error::Error;
use std::fmt;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use ads_adapter_fs::organize::{ApplyFailure, Organizer, Outcome};
use ads_adapter_fs::{FenceError, Stop};
use ads_contracts::{
    CommonTimestampV1, CommonUlidV1, ContractError, RecordOrganizePlanV1,
    RecordOrganizePlanV1Moves as Moves, RecordOrganizePortableV1,
};
use ads_core::gate::{AbsPath, GatePolicy};
use ads_core::organization_drift::{self, AcceptError, Change as RuleChange, DriftError};
use ads_core::organize::portable::{self, Matched, PortableError};
use ads_core::organize::rules::{self, RulesError};
use ads_core::organize::{
    self, ConsentError, Fence, OrganizePolicy, PlanError, grant_consent, leave_dry_run,
};
use ads_private_dir::ControlDir;

use crate::api::ApiError;
use crate::events::{new_id, now_ts};

/// The installer defaults, where `file_organization_enabled` has its recommended value.
const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

const ENABLED_KEY: &str = "file_organization_enabled";

/// The exported rules and their backup copy.
pub const RULES_FILE: &str = "organize-rules.toml";
pub const RULES_BACKUP_FILE: &str = "organize-rules.backup.toml";

/// The accepted rules of this machine with the last sync, and the state they replaced.
pub const SYNC_FILE: &str = "organize-sync.json";
pub const SYNC_BACKUP_FILE: &str = "organize-sync.backup.json";

const SYNC_VERSION: u32 = 1;

/// Room for the two rules texts once escaped.
const SYNC_MAX_BYTES: u64 = 4 * rules::MAX_BYTES as u64;

/// Both texts in one file, so one is never saved without the other.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSync {
    version: u32,
    rules: String,
    last_sync: Option<String>,
}

/// The text of the saved state, or `None` when nothing was saved.
fn read_sync(state: &ControlDir) -> Result<Option<Vec<u8>>, OrganizeError> {
    let file = match state.open_private_file(SYNC_FILE) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(OrganizeError::State(error)),
    };
    let mut bytes = Vec::new();
    file.take(SYNC_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(OrganizeError::State)?;
    if bytes.len() as u64 > SYNC_MAX_BYTES {
        return Err(OrganizeError::SavedState);
    }
    Ok(Some(bytes))
}

/// Reads `file_organization_enabled` from installer parameters. A missing key, a value that
/// is not a boolean or text that is not TOML read as disabled.
pub fn enabled_in(installer_toml: &str) -> bool {
    toml::from_str::<toml::Table>(installer_toml)
        .ok()
        .and_then(|table| table.get(ENABLED_KEY).and_then(toml::Value::as_bool))
        .unwrap_or(false)
}

/// The value shipped in `defaults/installer.toml`.
pub fn enabled_by_default() -> bool {
    enabled_in(INSTALLER_DEFAULTS)
}

#[derive(Debug)]
pub enum OrganizeError {
    /// `file_organization_enabled` is off: nothing is listed, planned or moved.
    Disabled,
    /// The apply was given no item to move.
    NoConsent,
    /// The plan names another folder than the one chosen.
    RootMismatch,
    /// The chosen folder resolves to another path than its text: a link or a junction on the
    /// way, or another spelling of it. Nothing in it is listed.
    RootNotPhysical,
    /// The folder is not valid text.
    NotText,
    /// The folder could not be listed, or holds an entry the fence does not admit.
    Listing(Stop),
    Plan(PlanError),
    Consent(ConsentError),
    Portable(PortableError),
    Rules(RulesError),
    Drift(DriftError),
    Accept(AcceptError),
    /// The rules file was not read.
    Read(Stop),
    /// The rules file or its copy was not written; the stop says which state is left.
    Write(Stop),
    /// The saved sync state was not read or written.
    State(io::Error),
    /// The saved sync state is not one this version wrote.
    SavedState,
    Contract(ContractError),
    /// The clock or the identifier source failed.
    Clock(ApiError),
    Open(FenceError),
    /// The apply was refused or stopped; the failure says what moved.
    Apply(Box<ApplyFailure>),
}

impl fmt::Display for OrganizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => write!(f, "file organization is disabled ({ENABLED_KEY})"),
            Self::NoConsent => f.write_str("no item was consented"),
            Self::RootMismatch => f.write_str("the plan names another folder than the chosen one"),
            Self::RootNotPhysical => {
                f.write_str("the chosen folder resolves to another path than the one given")
            }
            Self::NotText => f.write_str("the folder is not valid text"),
            Self::Listing(e) => write!(f, "the folder could not be listed: {e}"),
            Self::Plan(e) => e.fmt(f),
            Self::Consent(e) => e.fmt(f),
            Self::Portable(e) => e.fmt(f),
            Self::Rules(e) => e.fmt(f),
            Self::Drift(e) => e.fmt(f),
            Self::Accept(e) => e.fmt(f),
            Self::Read(e) => write!(f, "the rules were not imported: {e}"),
            Self::Write(e) => write!(f, "the rules were not exported: {e}"),
            Self::State(e) => write!(f, "the saved sync state is not accessible: {e}"),
            Self::SavedState => f.write_str("the saved sync state is not valid"),
            Self::Contract(e) => e.fmt(f),
            Self::Clock(e) => write!(f, "the clock or the identifier source is unavailable: {e}"),
            Self::Open(e) => write!(f, "the folder could not be opened: {e}"),
            Self::Apply(e) => e.fmt(f),
        }
    }
}

impl Error for OrganizeError {}

impl From<PlanError> for OrganizeError {
    fn from(e: PlanError) -> Self {
        Self::Plan(e)
    }
}

impl From<ConsentError> for OrganizeError {
    fn from(e: ConsentError) -> Self {
        Self::Consent(e)
    }
}

impl From<PortableError> for OrganizeError {
    fn from(e: PortableError) -> Self {
        Self::Portable(e)
    }
}

impl From<RulesError> for OrganizeError {
    fn from(e: RulesError) -> Self {
        Self::Rules(e)
    }
}

impl From<DriftError> for OrganizeError {
    fn from(e: DriftError) -> Self {
        Self::Drift(e)
    }
}

impl From<AcceptError> for OrganizeError {
    fn from(e: AcceptError) -> Self {
        Self::Accept(e)
    }
}

impl From<ContractError> for OrganizeError {
    fn from(e: ContractError) -> Self {
        Self::Contract(e)
    }
}

impl From<ApiError> for OrganizeError {
    fn from(e: ApiError) -> Self {
        Self::Clock(e)
    }
}

/// A portable record brought to one folder of this machine: nothing in it is consented.
#[derive(Debug)]
pub struct Imported {
    /// The dry run of the chosen folder, as [`OrganizeService::dry_run`] makes it.
    pub plan: RecordOrganizePlanV1,
    /// What the owner may consent to, and what of the record this folder lacks.
    pub matched: Matched,
}

/// The organize operations, bound to the switch, the policy and the gate they run under.
pub struct OrganizeService {
    enabled: bool,
    policy: OrganizePolicy,
    gate: GatePolicy,
    cli_profiles: Vec<AbsPath>,
}

impl OrganizeService {
    /// `gate` carries the work roots and the product paths; `cli_profiles` are the configured
    /// profile folders of the AI CLIs, which are never organized.
    pub fn new(
        enabled: bool,
        policy: OrganizePolicy,
        gate: GatePolicy,
        cli_profiles: Vec<AbsPath>,
    ) -> Self {
        Self {
            enabled,
            policy,
            gate,
            cli_profiles,
        }
    }

    fn fence(&self) -> Fence<'_> {
        Fence {
            gate: &self.gate,
            cli_profiles: &self.cli_profiles,
        }
    }

    fn text(root: &Path) -> Result<&str, OrganizeError> {
        root.to_str().ok_or(OrganizeError::NotText)
    }

    /// Opens `root` only if the planner admits it by its text and the folder that opens is
    /// exactly that one.
    fn open_admitted(&self, root: &Path) -> Result<Organizer, OrganizeError> {
        let admitted = organize::admit_root(&self.policy, &self.fence(), Self::text(root)?)?;
        let organizer = Organizer::new(root).map_err(OrganizeError::Open)?;
        if organizer.fence_text() != admitted.to_string() {
            return Err(OrganizeError::RootNotPhysical);
        }
        Ok(organizer)
    }

    /// Writes the rules and layout of the policy, not the files, to [`RULES_FILE`] and
    /// [`RULES_BACKUP_FILE`] in `folder`, which is admitted as a folder to organize is.
    pub fn export_rules(&self, folder: &Path) -> Result<(), OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        let text = rules::render(&self.policy)?;
        self.open_admitted(folder)?
            .publish(RULES_FILE, RULES_BACKUP_FILE, text.as_bytes())
            .map_err(OrganizeError::Write)
    }

    /// This service with the rules of the [`RULES_FILE`] in `folder`, which is admitted as a
    /// folder to organize is. The gate, the CLI profiles and the machine settings stay this
    /// machine's, and the folder to sort is still the one given to [`Self::dry_run`]. Nothing
    /// is written or saved.
    pub fn import_rules(&self, folder: &Path) -> Result<Self, OrganizeError> {
        let bytes = self.read_rules(folder)?;
        Ok(self.with_policy(rules::parse(&bytes, &self.policy)?))
    }

    fn read_rules(&self, folder: &Path) -> Result<Vec<u8>, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        self.open_admitted(folder)?
            .read(RULES_FILE, rules::MAX_BYTES)
            .map_err(OrganizeError::Read)
    }

    fn with_policy(&self, policy: OrganizePolicy) -> Self {
        Self::new(
            self.enabled,
            policy,
            self.gate.clone(),
            self.cli_profiles.clone(),
        )
    }

    /// Compares this machine's rules with an exported rules file in an admitted folder.
    /// `last_sync` is the rules text both sides last agreed on, when available. This only
    /// reads the file; it does not change rules or grant consent.
    pub fn detect_rule_drift(
        &self,
        folder: &Path,
        last_sync: Option<&[u8]>,
    ) -> Result<Vec<RuleChange>, OrganizeError> {
        let bytes = self.read_rules(folder)?;
        Ok(organization_drift::detect(&self.policy, &bytes, last_sync)?)
    }

    /// A new dry run of `root` under this machine's rules plus the `accepted` changes, each
    /// one as [`Self::detect_rule_drift`] offered it for the same `folder` and `last_sync`.
    /// Returns the service with those rules, which is the one to [`Self::apply`] the plan:
    /// no item is consented, and no rule is saved.
    pub fn plan_rule_changes(
        &self,
        folder: &Path,
        last_sync: Option<&[u8]>,
        accepted: &[RuleChange],
        root: &Path,
    ) -> Result<(Self, RecordOrganizePlanV1), OrganizeError> {
        let bytes = self.read_rules(folder)?;
        if accepted.is_empty() {
            return Err(OrganizeError::NoConsent);
        }
        let policy = organization_drift::accept(&self.policy, &bytes, last_sync, accepted)?;
        let service = self.with_policy(policy);
        let plan = service.dry_run(root)?;
        Ok((service, plan))
    }

    /// The text to give as `last_sync` from now on, called on the service
    /// [`Self::plan_rule_changes`] returned, with the same `folder` and previous `last_sync`.
    /// It is `organization_drift::last_sync`; the caller keeps it, nothing is written.
    pub fn next_last_sync(
        &self,
        folder: &Path,
        previous: Option<&[u8]>,
    ) -> Result<Option<String>, OrganizeError> {
        let bytes = self.read_rules(folder)?;
        Ok(organization_drift::last_sync(
            &self.policy,
            &bytes,
            previous,
        )?)
    }

    /// Saves this service's rules and the [`Self::next_last_sync`] of them in the private
    /// `state` folder, called once the owner keeps what [`Self::plan_rule_changes`] returned.
    /// The state it replaces is kept as [`SYNC_BACKUP_FILE`]. No file is moved.
    pub fn save_rule_sync(
        &self,
        state: &ControlDir,
        folder: &Path,
        previous: Option<&[u8]>,
    ) -> Result<(), OrganizeError> {
        let saved = SavedSync {
            version: SYNC_VERSION,
            last_sync: self.next_last_sync(folder, previous)?,
            rules: rules::render(&self.policy)?,
        };
        let bytes = serde_json::to_vec(&saved).map_err(|_| OrganizeError::SavedState)?;
        if let Some(old) = read_sync(state)? {
            state
                .publish(SYNC_BACKUP_FILE, &old)
                .map_err(OrganizeError::State)?;
        }
        state
            .publish(SYNC_FILE, &bytes)
            .map_err(OrganizeError::State)
    }

    /// The service with the rules saved in `state` and the last sync to give to
    /// [`Self::detect_rule_drift`], or `None` when nothing was saved. The saved rules are
    /// judged as an imported file is, and the machine settings stay this service's.
    pub fn saved_rule_sync(
        &self,
        state: &ControlDir,
    ) -> Result<Option<(Self, Option<String>)>, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        let Some(bytes) = read_sync(state)? else {
            return Ok(None);
        };
        let saved: SavedSync =
            serde_json::from_slice(&bytes).map_err(|_| OrganizeError::SavedState)?;
        if saved.version != SYNC_VERSION {
            return Err(OrganizeError::SavedState);
        }
        let policy = rules::parse(saved.rules.as_bytes(), &self.policy)?;
        Ok(Some((self.with_policy(policy), saved.last_sync)))
    }

    /// Plans the sorting of `root` and touches nothing: the folder is only listed. Every item
    /// of the plan is without consent, and the plan is a dry run whatever the policy default.
    ///
    /// The folder is judged by its text before anything on disk is looked at, so a profile
    /// folder, a product path or a folder outside the roots is never opened. Then it is opened
    /// as the apply opens it, name by name and following no link, and refused unless it is
    /// exactly the folder its text names; only then is it listed, by open handles.
    pub fn dry_run(&self, root: &Path) -> Result<RecordOrganizePlanV1, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        let text = Self::text(root)?;
        let organizer = self.open_admitted(root)?;
        let entries = organizer
            .list(self.policy.max_entries())
            .map_err(OrganizeError::Listing)?;
        let plan = organize::plan(
            &self.policy,
            &self.fence(),
            text,
            CommonUlidV1::new(new_id()?)?,
            CommonTimestampV1::new(now_ts()?)?,
            &entries,
        )?;
        let mut fields = plan.into_fields();
        fields.dry_run = true;
        Ok(RecordOrganizePlanV1::new(fields)?)
    }

    /// The `approved` moves of `plan` without its folder, identifiers or consent.
    pub fn export(
        &self,
        plan: &RecordOrganizePlanV1,
        approved: &[&str],
    ) -> Result<RecordOrganizePortableV1, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        Ok(portable::export(
            plan,
            &self.policy,
            &self.fence(),
            approved,
        )?)
    }

    /// A dry run of `root`, the folder the owner chose on this machine, matched against
    /// `record`. Applying still takes [`Self::apply`] with the names the owner consents to.
    pub fn import(
        &self,
        root: &Path,
        record: &RecordOrganizePortableV1,
    ) -> Result<Imported, OrganizeError> {
        let plan = self.dry_run(root)?;
        let matched = portable::matching(record, &plan, &self.policy);
        Ok(Imported { plan, matched })
    }

    /// Moves the items of `consented` out of `root`, each backed up before it moves and
    /// checked after. `plan` is the record of [`Self::dry_run`] the owner saw; any consent it
    /// already carries is dropped, so only the names in `consented` can run. A folder that
    /// changed since the dry run is refused with the disk intact.
    pub fn apply(
        &self,
        root: &Path,
        plan: &RecordOrganizePlanV1,
        consented: &[&str],
    ) -> Result<Outcome, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        if consented.is_empty() {
            return Err(OrganizeError::NoConsent);
        }
        let text = Self::text(root)?;
        let parsed = AbsPath::parse(text).map_err(|e| OrganizeError::Plan(PlanError::Root(e)))?;
        if plan.root.as_str() != parsed.to_string() {
            return Err(OrganizeError::RootMismatch);
        }
        let consented_plan = grant_consent(&without_consent(plan)?, consented)?;
        let mut organizer = Organizer::new(root).map_err(OrganizeError::Open)?;
        organizer
            .apply(&consented_plan, &self.policy, &self.fence())
            .map_err(OrganizeError::Apply)
    }
}

/// The plan, still out of the dry run, with every consent cleared.
fn without_consent(plan: &RecordOrganizePlanV1) -> Result<RecordOrganizePlanV1, OrganizeError> {
    let mut fields = leave_dry_run(plan.clone())?.into_fields();
    let mut moves = fields.moves.into_vec();
    for item in &mut moves {
        item.consent = false;
    }
    fields.moves = Moves::new(moves)?;
    Ok(RecordOrganizePlanV1::new(fields)?)
}

/// An RPC refusal: the API error and, when it helps the caller, a closed `error.data`.
#[derive(Debug)]
pub struct Refusal(ApiError, Option<Value>);

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self(error, None)
    }
}

impl Refusal {
    pub(crate) fn response(&self, id: &Value) -> Value {
        let mut error = json!({"code": self.0.code(), "message": self.0.message()});
        if let Some(data) = &self.1 {
            error["data"] = data.clone();
        }
        json!({"jsonrpc": "2.0", "id": id, "error": error})
    }
}

fn reason(error: &OrganizeError) -> &'static str {
    match error {
        OrganizeError::Disabled => "disabled",
        OrganizeError::NoConsent => "no_consent",
        OrganizeError::RootMismatch => "root_mismatch",
        OrganizeError::RootNotPhysical => "root_not_physical",
        OrganizeError::NotText => "not_text",
        OrganizeError::Listing(_) => "listing_refused",
        OrganizeError::Plan(_) => "root_not_admitted",
        OrganizeError::Consent(_) => "consent_refused",
        OrganizeError::Portable(_) => "portable_refused",
        OrganizeError::Rules(_) => "rules_refused",
        OrganizeError::Drift(_) | OrganizeError::Accept(_) => "rules_refused",
        OrganizeError::Write(_) => "write_refused",
        OrganizeError::State(_) | OrganizeError::SavedState => "sync_state_refused",
        OrganizeError::Read(_) => "read_refused",
        OrganizeError::Open(_) => "root_not_opened",
        OrganizeError::Apply(_) => "apply_refused",
        OrganizeError::Contract(_) | OrganizeError::Clock(_) => "unavailable",
    }
}

fn outcome_json(outcome: &Outcome) -> Value {
    json!({
        "moved": outcome.moved.iter().map(|m| json!({
            "source": m.source, "destination": m.destination, "backup": m.backup,
        })).collect::<Vec<_>>(),
        "failed": outcome.failed,
        "not_attempted": outcome.not_attempted,
    })
}

impl OrganizeService {
    /// Serves one `organize.plan` or `organize.apply` call; `params` already passed the
    /// command contract. Nothing is moved unless the call is an apply with a consented item.
    pub(crate) fn rpc(&self, apply: bool, params: &Value) -> Result<Value, Refusal> {
        let invalid = || Refusal::from(ApiError::Invalid);
        let root = PathBuf::from(params["root"].as_str().ok_or_else(invalid)?);
        let refuse = |e: OrganizeError| match e {
            OrganizeError::Disabled => Refusal::from(ApiError::Method),
            OrganizeError::Contract(_) | OrganizeError::Clock(_) => {
                Refusal::from(ApiError::Unavailable)
            }
            OrganizeError::Apply(ref failure)
                if failure.outcome.failed.is_some() || !failure.outcome.moved.is_empty() =>
            {
                Refusal(
                    ApiError::Unavailable,
                    Some(json!({"reason": reason(&e), "outcome": outcome_json(&failure.outcome)})),
                )
            }
            e => Refusal(ApiError::Invalid, Some(json!({"reason": reason(&e)}))),
        };
        if !apply {
            let plan = self.dry_run(&root).map_err(refuse)?;
            return serde_json::to_value(plan).map_err(|_| Refusal::from(ApiError::Unavailable));
        }
        let plan: RecordOrganizePlanV1 =
            serde_json::from_value(params["plan"].clone()).map_err(|_| invalid())?;
        let names: Vec<&str> = params["consented"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|n| n.as_str().ok_or_else(invalid))
            .collect::<Result<_, _>>()?;
        let outcome = self.apply(&root, &plan, &names).map_err(refuse)?;
        Ok(outcome_json(&outcome))
    }
}
