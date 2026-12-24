//! Plan how to sort the files of one chosen folder into subfolders. Pure: it reads a listing the
//! caller supplies and returns a plan; nothing here touches the disk, and nothing in the plan runs
//! without a per-item consent given after the dry run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::fmt;

use ads_contracts::{
    CommonAbspathV2, CommonTimestampV1, CommonUlidV1, ContractError, RecordOrganizePlanV1,
    RecordOrganizePlanV1EntryName as Name, RecordOrganizePlanV1EntryPath as RelPath,
    RecordOrganizePlanV1Fields as Fields, RecordOrganizePlanV1ListedName as ListedName,
    RecordOrganizePlanV1Moves as Moves, RecordOrganizePlanV1MovesItem as Move,
    RecordOrganizePlanV1Skipped as Skipped, RecordOrganizePlanV1SkippedItem as Skip,
    RecordOrganizePlanV1SkippedItemReason as Reason, RecordOrganizePlanV1Version as Version,
};
use serde::Deserialize;

use crate::gate::{AbsPath, GatePolicy, PathStyle, Protection, same_name_loosely};

pub mod portable;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/organize.toml");

/// Most entries each list of the record holds.
const MAX_LIST: usize = 10_000;

// Not a parameter: these hold the login of AI CLIs, which the product never copies or moves.
const CLI_CONFIG_DIRS: [&str; 5] = [".claude", ".codex", ".copilot", ".gemini", ".qwen"];
// A profile folder may have any name: these files give it away.
const CLI_CREDENTIAL_FILES: [&str; 3] = [".credentials.json", "auth.json", "oauth_creds.json"];

/// What a chosen folder is checked against, besides its own text and listing.
#[derive(Clone, Copy, Debug)]
pub struct Fence<'a> {
    /// The destructive action gate, bound to this user home and the product paths.
    pub gate: &'a GatePolicy,
    /// The configured profile folders of the AI CLIs, wherever they are.
    pub cli_profiles: &'a [AbsPath],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

/// One top-level entry of the chosen folder, as the caller listed it without following links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
}

/// Names seen so far, matched by the rule of [`same_name_loosely`]: equal in lower or upper case.
#[derive(Default)]
struct LooseNames {
    lower: HashSet<String>,
    upper: HashSet<String>,
}

impl LooseNames {
    fn contains(&self, name: &str) -> bool {
        self.lower.contains(&name.to_lowercase()) || self.upper.contains(&name.to_uppercase())
    }

    /// Adds `name` and tells whether no name already there matched it.
    fn insert(&mut self, name: &str) -> bool {
        let new_lower = self.lower.insert(name.to_lowercase());
        let new_upper = self.upper.insert(name.to_uppercase());
        new_lower && new_upper
    }
}

impl<'a> FromIterator<&'a str> for LooseNames {
    fn from_iter<I: IntoIterator<Item = &'a str>>(names: I) -> Self {
        let mut set = Self::default();
        for name in names {
            set.insert(name);
        }
        set
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    dry_run: bool,
    backup_dir: String,
    other_folder: String,
    skip_hidden: bool,
    portable_match_case: bool,
    max_entries: usize,
    categories: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrganizePolicy {
    dry_run: bool,
    backup_dir: String,
    other_folder: String,
    skip_hidden: bool,
    portable_match_case: bool,
    max_entries: usize,
    categories: Vec<String>,
    by_extension: HashMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    Syntax(String),
    /// A folder name that is empty, has a separator, is not safe on Windows and POSIX alike, or
    /// names a repository marker, or the configuration folder or credential file of an AI CLI.
    FolderName(String),
    /// Two folders (in lower or upper case) share a name, the backup folder included.
    FolderClash(String),
    DuplicateExtension(String),
    EmptyExtension(String),
    MaxEntries(usize),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(e) => write!(f, "organize policy is not valid TOML: {e}"),
            Self::FolderName(n) => write!(f, "folder name {n:?} is not a safe single name"),
            Self::FolderClash(n) => write!(f, "folder name {n:?} is used twice"),
            Self::DuplicateExtension(e) => write!(f, "extension {e:?} is in two categories"),
            Self::EmptyExtension(c) => write!(f, "category {c:?} has an empty extension"),
            Self::MaxEntries(n) => write!(f, "max_entries {n} is outside 1..={MAX_LIST}"),
        }
    }
}

impl Error for PolicyError {}

impl OrganizePolicy {
    pub fn parse(text: &str) -> Result<Self, PolicyError> {
        let raw: RawPolicy =
            toml::from_str(text).map_err(|e| PolicyError::Syntax(e.message().to_owned()))?;
        if raw.max_entries == 0 || raw.max_entries > MAX_LIST {
            return Err(PolicyError::MaxEntries(raw.max_entries));
        }
        let mut folders = LooseNames::default();
        let names = [raw.backup_dir.as_str(), raw.other_folder.as_str()]
            .into_iter()
            .chain(raw.categories.keys().map(String::as_str));
        for name in names {
            // A folder the planner would refuse as a root, or whose presence would refuse its
            // parent, is never one it fills.
            if !portable_name(name)
                || same_name_loosely(name, ".git")
                || is_cli_config_dir(name)
                || is_credential_file(name)
            {
                return Err(PolicyError::FolderName(name.to_owned()));
            }
            if !folders.insert(name) {
                return Err(PolicyError::FolderClash(name.to_owned()));
            }
        }
        let mut by_extension = HashMap::new();
        for (category, extensions) in &raw.categories {
            for extension in extensions {
                let key = extension.to_lowercase();
                if key.is_empty() {
                    return Err(PolicyError::EmptyExtension(category.clone()));
                }
                if by_extension.insert(key.clone(), category.clone()).is_some() {
                    return Err(PolicyError::DuplicateExtension(key));
                }
            }
        }
        Ok(Self {
            dry_run: raw.dry_run,
            backup_dir: raw.backup_dir,
            other_folder: raw.other_folder,
            skip_hidden: raw.skip_hidden,
            portable_match_case: raw.portable_match_case,
            max_entries: raw.max_entries,
            categories: raw.categories.into_keys().collect(),
            by_extension,
        })
    }

    pub fn recommended() -> Self {
        Self::parse(DEFAULT_POLICY).expect("the embedded organize policy is valid")
    }

    pub fn dry_run(&self) -> bool {
        self.dry_run
    }

    /// Most entries a listing may have; a longer one gets no plan.
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    fn category_of(&self, name: &str) -> &str {
        let extension = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
            _ => return &self.other_folder,
        };
        self.by_extension
            .get(&extension)
            .map_or(self.other_folder.as_str(), String::as_str)
    }

    /// Every folder the planner may fill inside the chosen one.
    fn folders(&self) -> impl Iterator<Item = &str> {
        self.categories
            .iter()
            .chain([&self.backup_dir, &self.other_folder])
            .map(String::as_str)
    }

    fn reserved(&self) -> LooseNames {
        self.folders().collect()
    }
}

#[derive(Debug)]
pub enum PlanError {
    /// The chosen folder is not a literal absolute path (`..`, relative, variable, network).
    Root(crate::gate::PathError),
    /// The chosen folder is the root of a drive or of the file system.
    RootIsFilesystemRoot,
    /// The destructive action gate denies the chosen folder.
    RootProtected(Protection),
    /// The chosen folder is inside a configuration folder of an AI CLI, overlaps a profile or
    /// lists a credential file of one.
    RootIsCliConfig,
    /// The chosen folder is the root of a repository or is inside its metadata.
    RootIsRepository,
    /// The chosen folder is a backup folder or is inside one.
    RootIsBackup,
    /// The chosen folder, or a folder of the policy in it, overlaps a quarantine folder of the
    /// gate.
    RootIsQuarantine,
    /// The chosen folder is in no work root nor allowed root of the gate.
    RootOutsideAllowedRoots,
    TooManyEntries {
        found: usize,
        limit: usize,
    },
    /// A listed name is empty, `.`, `..`, has a separator, a colon or a control character: no
    /// plan is made from such a listing.
    InvalidName {
        index: usize,
    },
    Contract(ContractError),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(e) => write!(f, "chosen folder refused: {e}"),
            Self::RootIsFilesystemRoot => f.write_str("chosen folder is a file system root"),
            Self::RootProtected(p) => write!(f, "chosen folder is protected: {}", p.code()),
            Self::RootIsCliConfig => f.write_str("chosen folder holds AI CLI configuration"),
            Self::RootIsRepository => f.write_str("chosen folder is a repository"),
            Self::RootIsBackup => f.write_str("chosen folder holds backups"),
            Self::RootIsQuarantine => {
                f.write_str("chosen folder or a target in it overlaps a quarantine")
            }
            Self::RootOutsideAllowedRoots => f.write_str("chosen folder is outside allowed roots"),
            Self::TooManyEntries { found, limit } => {
                write!(f, "listing has {found} entries, the limit is {limit}")
            }
            Self::InvalidName { index } => write!(f, "listed name {index} is not a plain name"),
            Self::Contract(e) => e.fmt(f),
        }
    }
}

impl Error for PlanError {}

impl From<ContractError> for PlanError {
    fn from(e: ContractError) -> Self {
        Self::Contract(e)
    }
}

#[derive(Debug)]
pub enum ConsentError {
    /// Consent is only taken once the dry run is over.
    DryRun,
    UnknownItem(String),
    Contract(ContractError),
}

impl fmt::Display for ConsentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DryRun => f.write_str("the plan is still a dry run"),
            Self::UnknownItem(n) => write!(f, "no planned move for {n:?}"),
            Self::Contract(e) => e.fmt(f),
        }
    }
}

impl Error for ConsentError {}

impl From<ContractError> for ConsentError {
    fn from(e: ContractError) -> Self {
        Self::Contract(e)
    }
}

/// Why a record may not run.
#[derive(Debug)]
pub enum VerifyError {
    /// The folder of the plan would get no plan now.
    Root(PlanError),
    /// This move is not the one the planner makes for its source.
    Move { index: usize },
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root(e) => e.fmt(f),
            Self::Move { index } => write!(f, "move {index} does not match the policy"),
        }
    }
}

impl Error for VerifyError {}

/// Whether a folder of this name holds the login of an AI CLI. By prefix: a second profile is
/// often named after the first, as in `.codex-work`.
fn is_cli_config_dir(name: &str) -> bool {
    let (lower, upper) = (name.to_lowercase(), name.to_uppercase());
    CLI_CONFIG_DIRS
        .iter()
        .any(|dir| lower.starts_with(dir) || upper.starts_with(&dir.to_uppercase()))
}

fn is_credential_file(name: &str) -> bool {
    CLI_CREDENTIAL_FILES
        .iter()
        .any(|file| same_name_loosely(name, file))
}

/// Whether `name` is the same text for the contract and for the file system under `root`.
fn movable_name(root: &AbsPath, name: &str) -> bool {
    let separator = match root.style() {
        PathStyle::Windows => '\\',
        PathStyle::Posix => '/',
    };
    Name::new(name).is_ok() && AbsPath::parse(&format!("{root}{separator}{name}")).is_ok()
}

fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(|c| c.is_control())
}

fn portable_name(name: &str) -> bool {
    plain_name(name)
        && Name::new(name).is_ok()
        && RelPath::new(format!("{name}/placeholder")).is_ok()
        && AbsPath::parse(&format!("C:\\{name}")).is_ok_and(|path| path.depth() == 1)
}

fn check_root(
    policy: &OrganizePolicy,
    root: &AbsPath,
    fence: &Fence<'_>,
    entries: &[Entry],
) -> Result<(), PlanError> {
    if root.is_root() {
        return Err(PlanError::RootIsFilesystemRoot);
    }
    if let Some(protection) = fence.gate.protection(root) {
        return Err(PlanError::RootProtected(protection));
    }
    let inside = |name: &str| {
        root.components()
            .iter()
            .any(|component| same_name_loosely(component, name))
    };
    let in_profile = fence
        .cli_profiles
        .iter()
        .any(|profile| root.is_loosely_within(profile) || profile.is_loosely_within(root));
    let config_dir = root.components().iter().any(|c| is_cli_config_dir(c));
    if in_profile || config_dir || entries.iter().any(|e| is_credential_file(&e.name)) {
        return Err(PlanError::RootIsCliConfig);
    }
    // A worktree has a `.git` file, so any kind of entry counts.
    if inside(".git") || entries.iter().any(|e| same_name_loosely(&e.name, ".git")) {
        return Err(PlanError::RootIsRepository);
    }
    // Sorting a backup or a quarantine would break the way back from an earlier action.
    if inside(&policy.backup_dir) {
        return Err(PlanError::RootIsBackup);
    }
    let targets: Vec<AbsPath> = policy
        .folders()
        .map(|folder| root.join(&[folder.to_owned()]))
        .collect();
    let quarantined = root.ancestors().chain([root.clone()]).any(|above| {
        let quarantine = fence.gate.quarantine_root(&above);
        root.is_loosely_within(&quarantine)
            || targets.iter().any(|target| {
                target.is_loosely_within(&quarantine) || quarantine.is_loosely_within(target)
            })
    });
    if quarantined {
        return Err(PlanError::RootIsQuarantine);
    }
    let allowed = fence
        .gate
        .work_roots()
        .unwrap_or_default()
        .iter()
        .chain(fence.gate.allowed_roots())
        .any(|base| root.is_within(base));
    if !allowed {
        return Err(PlanError::RootOutsideAllowedRoots);
    }
    Ok(())
}

/// Judges a chosen folder by its text alone, before anything in it is read: every refusal of
/// [`plan`] that needs no listing. A listing that passes still goes through [`plan`], which also
/// refuses a folder that lists a credential file or a `.git` entry.
pub fn admit_root(
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
    root: &str,
) -> Result<AbsPath, PlanError> {
    let root_path = AbsPath::parse(root).map_err(PlanError::Root)?;
    check_root(policy, &root_path, fence, &[])?;
    Ok(root_path)
}

/// Plans the move of each regular file of `entries` into `<category>/<name>` inside `root`, with a
/// backup location under `<backup_dir>/<plan_id>/<name>`. Every item starts without consent.
/// Folders, links, special files, hidden files and names that clash with a target folder or
/// with each other are listed as skipped and never moved. So is a file whose target or backup
/// folder is listed as something other than a directory, or under names that differ only in
/// case. A chosen folder outside the roots of the
/// gate, one the `fence` denies, or a repository, backup or quarantine folder gets no plan at all.
pub fn plan(
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
    root: &str,
    plan_id: CommonUlidV1,
    created_at: CommonTimestampV1,
    entries: &[Entry],
) -> Result<RecordOrganizePlanV1, PlanError> {
    let root_path = AbsPath::parse(root).map_err(PlanError::Root)?;
    check_root(policy, &root_path, fence, entries)?;
    if entries.len() > policy.max_entries {
        return Err(PlanError::TooManyEntries {
            found: entries.len(),
            limit: policy.max_entries,
        });
    }
    let root_text = root_path.to_string();
    let reserved = policy.reserved();
    let mut listed = LooseNames::default();
    let mut repeated = LooseNames::default();
    for entry in entries {
        if plain_name(&entry.name) && !listed.insert(&entry.name) {
            repeated.insert(&entry.name);
        }
    }
    // A target folder listed as anything but one plain directory: a file, a link, or names
    // that differ only in case. The same rule as [`verify`] reads from the skipped items.
    let blocked: LooseNames = entries
        .iter()
        .filter(|e| e.kind != EntryKind::Directory || repeated.contains(&e.name))
        .map(|e| e.name.as_str())
        .filter(|name| reserved.contains(name))
        .collect();
    let is_blocked = |folder: &str| blocked.contains(folder);
    let mut moves = Vec::new();
    let mut skipped = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        if !plain_name(&entry.name) {
            return Err(PlanError::InvalidName { index });
        }
        let reason = if repeated.contains(&entry.name) {
            Some(Reason::NameConflict)
        } else {
            match entry.kind {
                EntryKind::Directory => Some(Reason::Directory),
                EntryKind::Symlink => Some(Reason::Symlink),
                EntryKind::Other => Some(Reason::Special),
                EntryKind::File if policy.skip_hidden && entry.name.starts_with('.') => {
                    Some(Reason::Hidden)
                }
                EntryKind::File if reserved.contains(&entry.name) => Some(Reason::NameConflict),
                EntryKind::File if !movable_name(&root_path, &entry.name) => {
                    Some(Reason::UnsafeName)
                }
                EntryKind::File
                    if is_blocked(&policy.backup_dir)
                        || is_blocked(policy.category_of(&entry.name)) =>
                {
                    Some(Reason::NameConflict)
                }
                EntryKind::File => None,
            }
        };
        match reason {
            Some(reason) => skipped.push(Skip {
                name: ListedName::new(entry.name.as_str())?,
                reason,
            }),
            None => {
                let category = policy.category_of(&entry.name);
                moves.push(Move {
                    source: Name::new(entry.name.as_str())?,
                    destination: RelPath::new(format!("{category}/{}", entry.name))?,
                    backup: RelPath::new(format!(
                        "{}/{}/{}",
                        policy.backup_dir,
                        plan_id.as_str(),
                        entry.name
                    ))?,
                    category: Name::new(category)?,
                    consent: false,
                });
            }
        }
    }
    moves.sort_by(|a, b| a.source.as_str().cmp(b.source.as_str()));
    skipped.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));

    Ok(RecordOrganizePlanV1::new(Fields {
        version: Version,
        plan_id,
        created_at,
        root: CommonAbspathV2::new(root_text)?,
        dry_run: policy.dry_run,
        moves: Moves::new(moves)?,
        skipped: Skipped::new(skipped)?,
    })?)
}

/// Ends the dry run after the owner has seen the list. No item is consented by this step.
pub fn leave_dry_run(plan: RecordOrganizePlanV1) -> Result<RecordOrganizePlanV1, ContractError> {
    let mut fields = plan.into_fields();
    fields.dry_run = false;
    RecordOrganizePlanV1::new(fields)
}

/// Marks exactly the named items as consented. Refused during the dry run, and for any name that
/// is not a planned move. The given plan is never changed: a new one is returned.
pub fn grant_consent(
    plan: &RecordOrganizePlanV1,
    sources: &[&str],
) -> Result<RecordOrganizePlanV1, ConsentError> {
    if plan.dry_run {
        return Err(ConsentError::DryRun);
    }
    let mut fields = plan.clone().into_fields();
    let mut items = fields.moves.into_vec();
    for source in sources {
        match items.iter_mut().find(|m| m.source.as_str() == *source) {
            Some(item) => item.consent = true,
            None => return Err(ConsentError::UnknownItem((*source).to_owned())),
        }
    }
    fields.moves = Moves::new(items)?;
    Ok(RecordOrganizePlanV1::new(fields)?)
}

/// Checks a record that may have been changed since it was planned: its folder still passes the
/// fence, its entries are within the policy limit and name no repository marker or credential
/// file, and every move is the one the policy gives its source: no source is also a skipped name,
/// and no move goes into a target or backup folder that a skipped item other than a directory
/// names. It reads no disk, so it cannot see
/// what the folder lists now.
pub fn verify(
    plan: &RecordOrganizePlanV1,
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
) -> Result<(), VerifyError> {
    let root =
        AbsPath::parse(plan.root.as_str()).map_err(|e| VerifyError::Root(PlanError::Root(e)))?;
    check_root(policy, &root, fence, &[]).map_err(VerifyError::Root)?;
    let total = plan
        .moves
        .as_slice()
        .len()
        .saturating_add(plan.skipped.as_slice().len());
    if total > policy.max_entries {
        return Err(VerifyError::Root(PlanError::TooManyEntries {
            found: total,
            limit: policy.max_entries,
        }));
    }
    let reserved = policy.reserved();
    let skipped = plan.skipped.as_slice();
    let listed: LooseNames = skipped.iter().map(|item| item.name.as_str()).collect();
    let mut first_seen = LooseNames::default();
    let mut repeated = LooseNames::default();
    for item in skipped {
        if !first_seen.insert(item.name.as_str()) {
            repeated.insert(item.name.as_str());
        }
    }
    let blocked: LooseNames = skipped
        .iter()
        .filter(|item| item.reason != Reason::Directory || repeated.contains(item.name.as_str()))
        .map(|item| item.name.as_str())
        .collect();
    let mut seen = LooseNames::default();
    for (index, item) in plan.moves.as_slice().iter().enumerate() {
        let source = item.source.as_str();
        if same_name_loosely(source, ".git") {
            return Err(VerifyError::Root(PlanError::RootIsRepository));
        }
        let category = policy.category_of(source);
        let backup = format!("{}/{}/{source}", policy.backup_dir, plan.plan_id.as_str());
        let refused = !movable_name(&root, source)
            || (policy.skip_hidden && source.starts_with('.'))
            || is_credential_file(source)
            || reserved.contains(source)
            || listed.contains(source)
            || blocked.contains(&policy.backup_dir)
            || blocked.contains(category);
        let planned = item.category.as_str() == category
            && item.destination.as_str() == format!("{category}/{source}")
            && item.backup.as_str() == backup;
        if refused || !planned || !seen.insert(source) {
            return Err(VerifyError::Move { index });
        }
    }
    for item in skipped {
        let name = item.name.as_str();
        if same_name_loosely(name, ".git") {
            return Err(VerifyError::Root(PlanError::RootIsRepository));
        }
        if is_credential_file(name) {
            return Err(VerifyError::Root(PlanError::RootIsCliConfig));
        }
    }
    Ok(())
}

/// The moves that may run now: none during the dry run, and otherwise only the consented ones.
/// A record that fails [`verify`] gives an error and no move.
pub fn executable<'a>(
    plan: &'a RecordOrganizePlanV1,
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
) -> Result<Vec<&'a Move>, VerifyError> {
    verify(plan, policy, fence)?;
    if plan.dry_run {
        return Ok(Vec::new());
    }
    Ok(plan.moves.as_slice().iter().filter(|m| m.consent).collect())
}
