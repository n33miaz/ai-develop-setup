//! Plan how to sort the files of one chosen folder into subfolders. Pure: it reads a listing the
//! caller supplies and returns a plan; nothing here touches the disk, and nothing in the plan runs
//! without a per-item consent given after the dry run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::fmt;

use ads_contracts::{
    CommonAbspathV2, CommonTimestampV1, CommonUlidV1, ContractError, RecordOrganizePlanV1,
    RecordOrganizePlanV1EntryName as Name, RecordOrganizePlanV1EntryPath as RelPath,
    RecordOrganizePlanV1Fields as Fields, RecordOrganizePlanV1Moves as Moves,
    RecordOrganizePlanV1MovesItem as Move, RecordOrganizePlanV1Skipped as Skipped,
    RecordOrganizePlanV1SkippedItem as Skip, RecordOrganizePlanV1SkippedItemReason as Reason,
    RecordOrganizePlanV1Version as Version,
};
use serde::Deserialize;

use crate::gate::{AbsPath, GatePolicy, PathStyle, Protection, same_name_loosely};

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/organize.toml");

/// Most entries each list of the record holds.
const MAX_LIST: usize = 10_000;

// Not a parameter: these hold the login of AI CLIs, which the product never copies or moves.
const CLI_CONFIG_DIRS: [&str; 5] = [".claude", ".codex", ".copilot", ".gemini", ".qwen"];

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    dry_run: bool,
    backup_dir: String,
    other_folder: String,
    skip_hidden: bool,
    max_entries: usize,
    categories: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrganizePolicy {
    dry_run: bool,
    backup_dir: String,
    other_folder: String,
    skip_hidden: bool,
    max_entries: usize,
    categories: Vec<String>,
    by_extension: HashMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PolicyError {
    Syntax(String),
    /// A folder name that is empty, has a separator, or is not safe on Windows and POSIX alike.
    FolderName(String),
    /// Two folders (case-insensitively) share a name, the backup folder included.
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
        let mut folders = HashSet::new();
        let names = [raw.backup_dir.as_str(), raw.other_folder.as_str()]
            .into_iter()
            .chain(raw.categories.keys().map(String::as_str));
        for name in names {
            if !portable_name(name) {
                return Err(PolicyError::FolderName(name.to_owned()));
            }
            if !folders.insert(name.to_lowercase()) {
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

    fn category_of(&self, name: &str) -> &str {
        let extension = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
            _ => return &self.other_folder,
        };
        self.by_extension
            .get(&extension)
            .map_or(self.other_folder.as_str(), String::as_str)
    }

    fn reserved(&self) -> HashSet<String> {
        self.categories
            .iter()
            .chain([&self.backup_dir, &self.other_folder])
            .map(|n| n.to_lowercase())
            .collect()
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
    /// The chosen folder is inside a configuration folder of an AI CLI, or overlaps a profile.
    RootIsCliConfig,
    /// The chosen folder is the root of a repository or is inside its metadata.
    RootIsRepository,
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

fn check_root(root: &AbsPath, fence: &Fence<'_>, entries: &[Entry]) -> Result<(), PlanError> {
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
    if in_profile || CLI_CONFIG_DIRS.iter().any(|name| inside(name)) {
        return Err(PlanError::RootIsCliConfig);
    }
    // A worktree has a `.git` file, so any kind of entry counts.
    if inside(".git") || entries.iter().any(|e| same_name_loosely(&e.name, ".git")) {
        return Err(PlanError::RootIsRepository);
    }
    Ok(())
}

/// Plans the move of each regular file of `entries` into `<category>/<name>` inside `root`, with a
/// backup location under `<backup_dir>/<plan_id>/<name>`. Every item starts without consent.
/// Folders, links, special files, hidden files and names that clash with a target folder or
/// with each other are listed as skipped and never moved. So is a file whose target or backup
/// folder is listed as something other than a directory. A chosen folder the `fence` denies, or
/// one that is a repository, gets no plan at all.
pub fn plan(
    policy: &OrganizePolicy,
    fence: &Fence<'_>,
    root: &str,
    plan_id: CommonUlidV1,
    created_at: CommonTimestampV1,
    entries: &[Entry],
) -> Result<RecordOrganizePlanV1, PlanError> {
    let root_path = AbsPath::parse(root).map_err(PlanError::Root)?;
    check_root(&root_path, fence, entries)?;
    if entries.len() > policy.max_entries {
        return Err(PlanError::TooManyEntries {
            found: entries.len(),
            limit: policy.max_entries,
        });
    }
    let root_text = root_path.to_string();
    let separator = match root_path.style() {
        PathStyle::Windows => '\\',
        PathStyle::Posix => '/',
    };
    let reserved = policy.reserved();
    let mut name_counts = HashMap::new();
    for entry in entries {
        if plain_name(&entry.name) {
            *name_counts
                .entry(entry.name.to_lowercase())
                .or_insert(0usize) += 1;
        }
    }
    let blocked: HashSet<String> = entries
        .iter()
        .filter(|e| e.kind != EntryKind::Directory)
        .map(|e| e.name.to_lowercase())
        .filter(|name| reserved.contains(name))
        .collect();
    let is_blocked = |folder: &str| blocked.contains(&folder.to_lowercase());
    let mut moves = Vec::new();
    let mut skipped = Vec::new();

    for (index, entry) in entries.iter().enumerate() {
        if !plain_name(&entry.name) {
            return Err(PlanError::InvalidName { index });
        }
        let lower = entry.name.to_lowercase();
        let reason = if name_counts.get(&lower).copied().unwrap_or(0) > 1 {
            Some(Reason::NameConflict)
        } else {
            match entry.kind {
                EntryKind::Directory => Some(Reason::Directory),
                EntryKind::Symlink => Some(Reason::Symlink),
                EntryKind::Other => Some(Reason::Special),
                EntryKind::File if policy.skip_hidden && entry.name.starts_with('.') => {
                    Some(Reason::Hidden)
                }
                EntryKind::File if reserved.contains(&lower) => Some(Reason::NameConflict),
                EntryKind::File
                    if AbsPath::parse(&format!("{root_text}{separator}{}", entry.name))
                        .is_err() =>
                {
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
                name: Name::new(entry.name.as_str())?,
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

/// The moves that may run now: none during the dry run, and otherwise only the consented ones.
pub fn executable(plan: &RecordOrganizePlanV1) -> Vec<&Move> {
    if plan.dry_run {
        return Vec::new();
    }
    plan.moves.as_slice().iter().filter(|m| m.consent).collect()
}
