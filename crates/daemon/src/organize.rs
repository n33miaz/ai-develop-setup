//! Organizes the files of one folder the owner chose: a dry run that plans without touching
//! the disk, and an apply that moves only the items the owner consented to, one by one.
//!
//! The planning is `ads_core::organize`; the moving is `ads_adapter_fs::organize`, which backs
//! each item up before it moves, checks it after and refuses a folder that changed since the
//! dry run. This module adds the switch (`file_organization_enabled`), the listing of the
//! folder and the stamping of the plan.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use ads_adapter_fs::FenceError;
use ads_adapter_fs::organize::{ApplyFailure, Organizer, Outcome};
use ads_contracts::{
    CommonTimestampV1, CommonUlidV1, ContractError, RecordOrganizePlanV1,
    RecordOrganizePlanV1Moves as Moves,
};
use ads_core::gate::{AbsPath, GatePolicy};
use ads_core::organize::{
    self, ConsentError, Entry, EntryKind, Fence, OrganizePolicy, PlanError, grant_consent,
    leave_dry_run,
};

use crate::api::ApiError;
use crate::events::{new_id, now_ts};

/// The installer defaults, where `file_organization_enabled` has its recommended value.
const INSTALLER_DEFAULTS: &str = include_str!("../../../defaults/installer.toml");

const ENABLED_KEY: &str = "file_organization_enabled";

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
    /// The folder is not valid text, or a name in it is not.
    NotText,
    /// The folder could not be listed.
    Listing(io::Error),
    Plan(PlanError),
    Consent(ConsentError),
    Contract(ContractError),
    Clock,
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
            Self::NotText => f.write_str("the folder or a name in it is not valid text"),
            Self::Listing(e) => write!(f, "the folder could not be listed: {e}"),
            Self::Plan(e) => e.fmt(f),
            Self::Consent(e) => e.fmt(f),
            Self::Contract(e) => e.fmt(f),
            Self::Clock => f.write_str("the clock or the identifier source is unavailable"),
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

impl From<ContractError> for OrganizeError {
    fn from(e: ContractError) -> Self {
        Self::Contract(e)
    }
}

impl From<ApiError> for OrganizeError {
    fn from(_: ApiError) -> Self {
        Self::Clock
    }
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

    /// Plans the sorting of `root` and touches nothing: the folder is only listed. Every item
    /// of the plan is without consent, and the plan is a dry run.
    pub fn dry_run(&self, root: &Path) -> Result<RecordOrganizePlanV1, OrganizeError> {
        if !self.enabled {
            return Err(OrganizeError::Disabled);
        }
        let text = Self::text(root)?;
        let entries = self.list(root)?;
        let plan = organize::plan(
            &self.policy,
            &self.fence(),
            text,
            CommonUlidV1::new(new_id()?)?,
            CommonTimestampV1::new(now_ts()?)?,
            &entries,
        )?;
        Ok(plan)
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

    /// The top-level entries of `root`, links not followed, at most the policy ceiling.
    fn list(&self, root: &Path) -> Result<Vec<Entry>, OrganizeError> {
        let limit = self.policy.max_entries();
        let mut entries = Vec::new();
        for item in fs::read_dir(root).map_err(OrganizeError::Listing)? {
            if entries.len() > limit {
                break;
            }
            let item = item.map_err(OrganizeError::Listing)?;
            let kind = kind_of(&fs::symlink_metadata(item.path()).map_err(OrganizeError::Listing)?);
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| OrganizeError::NotText)?;
            entries.push(Entry { name, kind });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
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

fn kind_of(metadata: &fs::Metadata) -> EntryKind {
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if linked {
        EntryKind::Symlink
    } else if metadata.is_dir() {
        EntryKind::Directory
    } else if metadata.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}
