//! Defaults and pure checks for the optional session recorder and its store.

use crate::gate::same_name_loosely;
use serde::{Deserialize, Deserializer, de};

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/memory-layers.toml");

/// What `from_toml` says of a `backup.directory` that it refuses. It has nothing of the file.
pub const BACKUP_DIRECTORY_ERRORS: [&str; 3] = [
    "backup.directory is required when recorder.enabled is true",
    "backup.directory must be an absolute path",
    "backup.directory must not be a device path",
];

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum InjectAtStart {
    Never,
    Interactive,
    All,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recorder {
    enabled: bool,
    inject_at_start: InjectAtStart,
    profile_without_model: bool,
    allow_paid_provider: bool,
}

/// How `capture_folders` is read: only those folders, or all but those.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum CaptureMode {
    Allow,
    Deny,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Isolation {
    #[serde(deserialize_with = "deserialize_folders")]
    work_folders: Vec<String>,
    case_sensitive: bool,
    capture_mode: CaptureMode,
    #[serde(deserialize_with = "deserialize_folders")]
    capture_folders: Vec<String>,
    drop_mentions: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureEvent {
    Start,
    Prompt,
    Tool,
    Failure,
    Stop,
    End,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    #[serde(deserialize_with = "deserialize_events")]
    pub events: Vec<CaptureEvent>,
    pub assistant: bool,
    pub redact: bool,
    #[serde(deserialize_with = "ranged::<_, 256, 1_048_576>")]
    pub max_body_bytes: u32,
    #[serde(deserialize_with = "ranged::<_, 0, 5000>")]
    pub busy_timeout_ms: u32,
    #[serde(deserialize_with = "ranged::<_, 0, 1024>")]
    pub spool_max_mib: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    path: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SearchEngine {
    Scan,
    Memory,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub engine: SearchEngine,
    #[serde(deserialize_with = "ranged::<_, 100, 60_000>")]
    pub time_limit_ms: u32,
    #[serde(deserialize_with = "ranged::<_, 1, 500>")]
    pub limit: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    #[serde(deserialize_with = "deserialize_days")]
    pub observation_days: u32,
    #[serde(deserialize_with = "deserialize_days")]
    pub log_days: u32,
    #[serde(deserialize_with = "deserialize_backups")]
    pub backups_kept: u32,
    #[serde(deserialize_with = "deserialize_store_gib")]
    pub max_store_gib: u64,
    #[serde(deserialize_with = "deserialize_check_days")]
    pub health_check_days: u32,
    #[serde(deserialize_with = "deserialize_days")]
    pub imported_days: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryCode {
    Required,
    Off,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    directory: String,
    recovery_code: RecoveryCode,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delete {
    #[serde(deserialize_with = "ranged::<_, 7, 3650>")]
    pub keep_tombstones_days: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ImportWithoutFolder {
    Skip,
    Keep,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPages {
    Archive,
    Skip,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub without_folder: ImportWithoutFolder,
    pub pages: ImportPages,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryLayersPolicy {
    recorder: Recorder,
    isolation: Isolation,
    pub capture: Capture,
    store: Store,
    pub search: Search,
    pub retention: Retention,
    backup: Backup,
    pub delete: Delete,
    pub import: Import,
}

/// Why an event is not recorded, in the order the checks run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    RecorderOff,
    FolderMissing,
    WorkFolder,
    FolderNotAllowed,
    CitesWorkFolder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureDecision {
    Keep,
    Drop(DropReason),
}

/// A recorded session, reduced to what the isolation check needs.
#[derive(Clone, Debug)]
pub struct SessionRecord<'a> {
    pub id: &'a str,
    pub cwd: &'a str,
}

/// Counts measured on the store; nothing else enters the health check.
#[derive(Clone, Copy, Debug, Default)]
pub struct StoreCounts {
    pub store_bytes: u64,
    pub observations_older_than_limit: u64,
    pub log_files_older_than_limit: u64,
    pub backups: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Breach {
    StoreTooLarge,
    StaleObservations,
    StaleLogs,
    TooManyBackups,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    NotAbsolute,
    /// The profile folder cannot be compared, so nothing is proven outside of it.
    ProfileUnknown,
    InsideProfile,
    InsideStoreVolume,
}

impl MemoryLayersPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        let policy: Self = toml::from_str(input)?;
        let directory = policy.backup.directory.trim();
        if policy.recorder.enabled && directory.is_empty() {
            return Err(de::Error::custom(BACKUP_DIRECTORY_ERRORS[0]));
        }
        if !directory.is_empty() {
            let plain = comparable(directory)
                .ok_or_else(|| de::Error::custom(BACKUP_DIRECTORY_ERRORS[2]))?;
            if split_path(&plain, false).is_none() {
                return Err(de::Error::custom(BACKUP_DIRECTORY_ERRORS[1]));
            }
        }
        let store = policy.store.path.trim();
        let remote = store.replace('\\', "/").starts_with("//");
        if !store.is_empty() && (remote || split_path(store, false).is_none()) {
            return Err(de::Error::custom(
                "store.path must be an absolute local path",
            ));
        }
        Ok(policy)
    }

    pub fn recorder_enabled(&self) -> bool {
        self.recorder.enabled
    }

    pub fn backup_directory(&self) -> Option<&str> {
        Some(self.backup.directory.trim()).filter(|dir| !dir.is_empty())
    }

    pub fn recovery_code(&self) -> RecoveryCode {
        self.backup.recovery_code
    }

    /// The configured store file; `None` means the private folder of the user.
    pub fn store_path(&self) -> Option<&str> {
        Some(self.store.path.trim()).filter(|path| !path.is_empty())
    }

    /// Whether the recorder may inject context when a session opens.
    pub fn injects_at_start(&self, headless: bool) -> bool {
        self.recorder.enabled
            && match self.recorder.inject_at_start {
                InjectAtStart::Never => false,
                InjectAtStart::Interactive => !headless,
                InjectAtStart::All => true,
            }
    }

    pub fn may_generate_profile(&self, model_configured: bool) -> bool {
        self.recorder.enabled && (model_configured || self.recorder.profile_without_model)
    }

    pub fn paid_provider_allowed(&self) -> bool {
        self.recorder.enabled && self.recorder.allow_paid_provider
    }

    /// Whether `folder` is inside a work folder in any known spelling, or cannot be
    /// proven outside: empty, relative or with `..`, because a link may precede it.
    /// So is a network or device path, which may lead to a local folder, except a drive
    /// after the long path prefix of Windows (`\\?\`), judged as that drive.
    /// `false` when the list is empty. The recorder may be on or off.
    pub fn in_work_folder(&self, folder: &str) -> bool {
        let work_folders = &self.isolation.work_folders;
        if work_folders.is_empty() {
            return false;
        }
        comparable(folder).is_none_or(|plain| {
            plain.starts_with("//") || self.listed_or_unproven(work_folders, &plain)
        })
    }

    /// Whether `isolation.drop_mentions` drops an event with this text, because it
    /// cites a work folder. The recorder may be on or off.
    pub fn drops_mention(&self, text: &str) -> bool {
        let isolation = &self.isolation;
        isolation.drop_mentions
            && cites_escaped(&isolation.work_folders, text, isolation.case_sensitive)
    }

    /// The components of an absolute folder without `..` that is not a device path.
    fn proven_parts(&self, folder: &str) -> Option<Vec<String>> {
        let plain = comparable(folder)?;
        split_path(&plain, self.isolation.case_sensitive)
            .filter(|_| !plain.split('/').any(|part| part.trim() == ".."))
    }

    fn listed_or_unproven(&self, list: &[String], folder: &str) -> bool {
        self.proven_parts(folder)
            .is_none_or(|parts| holds(list, &parts, self.isolation.case_sensitive))
    }

    /// Whether an event of a session in `folder`, carrying `text`, may be recorded.
    /// Work folders win over the capture list.
    pub fn capture_decision(&self, folder: &str, text: &str) -> CaptureDecision {
        if !self.recorder.enabled {
            return CaptureDecision::Drop(DropReason::RecorderOff);
        }
        if folder.trim().is_empty() {
            return CaptureDecision::Drop(DropReason::FolderMissing);
        }
        if self.in_work_folder(folder) {
            return CaptureDecision::Drop(DropReason::WorkFolder);
        }
        let capture_folders = &self.isolation.capture_folders;
        let allowed = match self.isolation.capture_mode {
            CaptureMode::Allow => self.proven_parts(folder).is_some_and(|parts| {
                capture_folders
                    .iter()
                    .filter_map(|allowed| split_path(allowed, self.isolation.case_sensitive))
                    .any(|allowed| parts.starts_with(&allowed))
            }),
            CaptureMode::Deny => !self.listed_or_unproven(capture_folders, folder),
        };
        if !allowed {
            return CaptureDecision::Drop(DropReason::FolderNotAllowed);
        }
        if self.drops_mention(text) {
            return CaptureDecision::Drop(DropReason::CitesWorkFolder);
        }
        CaptureDecision::Keep
    }

    /// The one text for all spellings of a folder, for callers that group or look
    /// up by folder. It is the normalization behind the decisions of this policy,
    /// with `isolation.case_sensitive`: `/` as separator, no trailing separator
    /// except at a root, `.` and `..` resolved, and the long path prefix of Windows
    /// (`\\?\`) removed before a drive. Links and mount forms are not resolved.
    /// `None` when the folder is empty or not absolute. A name is not a permission
    /// to record: that is `capture_decision`. A device path that no check accepts has a
    /// name too, so that it is never taken for another folder.
    pub fn folder_name(&self, folder: &str) -> Option<String> {
        let text = folder.trim().replace('\\', "/");
        split_path(without_long_prefix(&text)?, self.isolation.case_sensitive)
            .map(|parts| folder_text(&parts))
    }

    /// Ids of stored sessions inside a work folder, by `in_work_folder`. Any id here
    /// fails the check.
    pub fn isolation_violations<'a>(&self, stored: &[SessionRecord<'a>]) -> Vec<&'a str> {
        stored
            .iter()
            .filter(|session| self.in_work_folder(session.cwd))
            .map(|session| session.id)
            .collect()
    }

    /// The limits that the counts cross. Empty means healthy.
    pub fn health(&self, counts: &StoreCounts) -> Vec<Breach> {
        let mut breaches = Vec::new();
        if counts.store_bytes > self.retention.max_store_gib.saturating_mul(GIB) {
            breaches.push(Breach::StoreTooLarge);
        }
        if counts.observations_older_than_limit > 0 {
            breaches.push(Breach::StaleObservations);
        }
        if counts.log_files_older_than_limit > 0 {
            breaches.push(Breach::StaleLogs);
        }
        if counts.backups > self.retention.backups_kept {
            breaches.push(Breach::TooManyBackups);
        }
        breaches
    }

    /// The backup folder must be outside the user profile and outside the
    /// volume that holds the store, whatever form each path has (see `comparable`).
    /// A profile that cannot be compared is an error. No disk access.
    pub fn check_backup_location(
        &self,
        profile: &str,
        store_volume: &str,
    ) -> Result<(), BackupError> {
        let cs = self.isolation.case_sensitive;
        let parts = |path: &str| split_path(&comparable(path)?, cs);
        let backup = parts(&self.backup.directory).ok_or(BackupError::NotAbsolute)?;
        let inside = |root: Vec<String>| {
            backup.len() >= root.len()
                && backup.iter().zip(&root).all(|(mine, theirs)| {
                    if cs {
                        mine == theirs
                    } else {
                        same_name_loosely(mine, theirs)
                    }
                })
        };
        if inside(parts(profile).ok_or(BackupError::ProfileUnknown)?) {
            return Err(BackupError::InsideProfile);
        }
        if parts(store_volume).is_some_and(inside) {
            return Err(BackupError::InsideStoreVolume);
        }
        Ok(())
    }
}

/// Process exit code of the weekly health check: 0 when healthy, 1 otherwise.
pub fn exit_code(breaches: &[Breach]) -> i32 {
    i32::from(!breaches.is_empty())
}

fn starts_with_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

/// Removes the long path prefix of Windows before a drive. The separators are `/`.
/// `None` when a `:` is where the one of a drive would be, but no letter precedes it.
fn without_long_prefix(text: &str) -> Option<&str> {
    match text.strip_prefix("//?/") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => {
            Some(rest).filter(|rest| starts_with_drive(rest))
        }
        _ => Some(text),
    }
}

/// Whether a path names a device of Windows. The separators are `/`.
fn is_device_path(text: &str) -> bool {
    ["//./", "//?/", "/??/"]
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

/// The one form in which every check compares a path: trimmed, with `/` as separator and without
/// the long path prefix of Windows before a drive. `None` for a device path.
fn comparable(path: &str) -> Option<String> {
    let text = path.trim().replace('\\', "/");
    let plain = without_long_prefix(&text).filter(|plain| !is_device_path(plain))?;
    Some(plain.to_owned())
}

/// Splits an absolute path (drive or leading slash) into its components,
/// resolving `.` and `..`. `None` when relative or when `..` leaves the root.
pub(crate) fn split_path(text: &str, case_sensitive: bool) -> Option<Vec<String>> {
    let text = text.trim().replace('\\', "/");
    let mut parts = Vec::new();
    let rest = if starts_with_drive(&text) {
        parts.push(text[..2].to_owned());
        &text[2..]
    } else {
        &text[..]
    };
    if !rest.starts_with('/') {
        return None;
    }
    let root = parts.len();
    for part in rest
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        if part == ".." {
            if parts.len() <= root {
                return None;
            }
            parts.pop();
        } else {
            parts.push(part.to_owned());
        }
    }
    if root == 0 {
        parts.insert(0, "/".to_owned());
    }
    if !case_sensitive {
        parts
            .iter_mut()
            .for_each(|part| *part = part.to_lowercase());
    }
    Some(parts)
}

/// The components of `split_path` as one absolute path.
fn folder_text(parts: &[String]) -> String {
    let (root, names) = parts.split_first().expect("a split path has a root");
    format!("{}/{}", root.trim_end_matches('/'), names.join("/"))
}

/// Text still escaped after this many passes cannot be proven clean and is dropped.
const MAX_ESCAPE_DEPTH: usize = 8;

/// Whether the text cites a folder as written or after decoding its escapes.
/// The raw text is scanned, so invalid, repeated or deeply nested JSON hides nothing.
fn cites_escaped(folders: &[String], text: &str, case_sensitive: bool) -> bool {
    if folders.is_empty() {
        return false;
    }
    let mut text = text.to_owned();
    for _ in 0..MAX_ESCAPE_DEPTH {
        if cites(folders, &text, case_sensitive) {
            return true;
        }
        let decoded = unescape(&text);
        if decoded == text {
            return false;
        }
        text = decoded;
    }
    true
}

/// Decodes one level of JSON string escapes; anything else stays as it is.
fn unescape(text: &str) -> String {
    // UTF-16 units, so that an escaped surrogate pair joins into one character.
    let mut units = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        units.extend(rest[..at].encode_utf16());
        let tail = &rest[at + 1..];
        let hex = tail
            .strip_prefix('u')
            .and_then(|hex| hex.get(..4))
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u16::from_str_radix(hex, 16).ok());
        let (unit, used) = match (hex, tail.as_bytes().first()) {
            (Some(unit), _) => (unit, 5),
            (_, Some(c @ (b'"' | b'\\' | b'/'))) => (u16::from(*c), 1),
            (_, Some(b'b' | b'f' | b'n' | b'r' | b't')) => (u16::from(b' '), 1),
            _ => (u16::from(b'\\'), 0),
        };
        units.push(unit);
        rest = &tail[used..];
    }
    units.extend(rest.encode_utf16());
    String::from_utf16_lossy(&units)
}

/// Whether `found` holds as written or, without case, after either Unicode mapping, as in
/// `same_name_loosely`: some letters meet in only one of them. Only for refusals.
fn in_any_case(case_sensitive: bool, found: impl Fn(fn(&str) -> String) -> bool) -> bool {
    if case_sensitive {
        found(str::to_owned)
    } else {
        found(str::to_lowercase) || found(str::to_uppercase)
    }
}

/// Whether the text names one of the folders in any known spelling.
fn cites(folders: &[String], text: &str, case_sensitive: bool) -> bool {
    if folders.is_empty() {
        return false;
    }
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '/' | '\\' if plain.ends_with('/') => {}
            '/' | '\\' if plain.ends_with("/.") => {
                plain.pop();
            }
            '/' | '\\' => plain.push('/'),
            _ => plain.push(c),
        }
    }
    in_any_case(case_sensitive, |fold| {
        let plain = fold(&plain);
        folders.iter().any(|folder| {
            spellings(folder, case_sensitive).iter().any(|path| {
                path.is_empty() || contains_name(&plain, &fold(path), is_mount(path), "_-")
            }) || dashed_names(folder, case_sensitive)
                .iter()
                // "-" after the dashed form may start a sub-folder, so it still matches.
                .any(|(dashed, inner)| contains_name(&plain, &fold(dashed), *inner, "_"))
        })
    })
}

/// Whether the folder with these components is one of the folders, or inside one, in any known
/// spelling. Unlike a text, a folder says where each name ends.
fn holds(folders: &[String], parts: &[String], case_sensitive: bool) -> bool {
    let names = parts.strip_prefix(&["/".to_owned()]).unwrap_or(parts);
    folders.iter().any(|folder| {
        let own = spellings(folder, case_sensitive);
        // Only a folder on a drive has more than one spelling.
        let on_any_drive = own.len() == 1;
        own.iter().any(|path| {
            let listed: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
            // Any other path that starts at the root is only itself there, or on a drive.
            let anywhere = !path.starts_with('/') || is_mount(path);
            listed.is_empty()
                || (0..names.len()).any(|at| {
                    let (before, rest) = names.split_at(at);
                    (anywhere || at == 0 || on_any_drive && ends_in_drive(before))
                        && rest.len() >= listed.len()
                        && rest
                            .iter()
                            .zip(&listed)
                            .all(|(name, own)| same_name(name, own, case_sensitive))
                })
        }) || dashed_names(folder, case_sensitive)
            .iter()
            .any(|(dashed, inner)| {
                in_any_case(case_sensitive, |fold| {
                    let dashed = fold(dashed);
                    names
                        .iter()
                        .any(|name| contains_name(&fold(name), &dashed, *inner, "_"))
                })
            })
    })
}

fn is_letter(name: &str) -> bool {
    name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic()
}

/// Whether the last of these components is a drive, in any form of `spellings`.
fn ends_in_drive(names: &[String]) -> bool {
    let names: Vec<&str> = names.iter().map(|name| without_final_dots(name)).collect();
    match names.as_slice() {
        [drive] | [.., "mnt" | "cygdrive", drive] | [.., "mnt", "host", drive]
            if is_letter(drive) =>
        {
            true
        }
        [.., drive] => drive.strip_suffix([':', '$']).is_some_and(is_letter),
        [] => false,
    }
}

/// A mount folder may be inside another root, such as the one of a distribution.
fn is_mount(path: &str) -> bool {
    path.starts_with("/mnt/") || path.starts_with("/cygdrive/")
}

/// The spellings of the folder as tools write them in the name of a folder, and whether each is a
/// mount folder. A tool may keep the final dots and spaces of a name, each as one more "-".
fn dashed_names(folder: &str, case_sensitive: bool) -> Vec<(String, bool)> {
    let parts = split_path(folder, case_sensitive).unwrap_or_default();
    let written: Vec<&str> = parts.iter().map(String::as_str).collect();
    let mut paths = spellings(folder, case_sensitive);
    if written.iter().any(|name| without_final_dots(name) != *name) {
        paths.extend(spellings_of(&written, case_sensitive));
    }
    let dash = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    paths
        .iter()
        .map(|path| (path.chars().map(dash).collect(), is_mount(path)))
        .collect()
}

/// The name without the final dots and spaces, which Windows ignores.
fn without_final_dots(name: &str) -> &str {
    match name.trim_end_matches(['.', ' ']) {
        "" => name,
        plain => plain,
    }
}

/// Whether Windows may open `listed` by this name; after a `:` comes a stream of the same folder.
fn same_name(name: &str, listed: &str, case_sensitive: bool) -> bool {
    let name = without_final_dots(name);
    let equal = |part: &str| {
        if case_sensitive {
            part == listed
        } else {
            same_name_loosely(part, listed)
        }
    };
    equal(name) || name.match_indices(':').any(|(at, _)| equal(&name[..at]))
}

/// The spellings of the folder without the final dots and spaces of its names.
fn spellings(folder: &str, case_sensitive: bool) -> Vec<String> {
    let parts = split_path(folder, case_sensitive).unwrap_or_default();
    let names: Vec<&str> = parts.iter().map(|part| without_final_dots(part)).collect();
    spellings_of(&names, case_sensitive)
}

/// The folder as a drive path, as the mount forms of that drive and as its administrative share
/// (`\\host\c$`), of any host. Empty for the root.
fn spellings_of(names: &[&str], case_sensitive: bool) -> Vec<String> {
    let (drive, rest) = match names {
        ["/", "mnt" | "cygdrive", drive, rest @ ..] | ["/", "mnt", "host", drive, rest @ ..]
            if is_letter(drive) =>
        {
            (Some(*drive), rest)
        }
        ["/", drive, rest @ ..] if is_letter(drive) => (Some(*drive), rest),
        ["/", rest @ ..] => (None, rest),
        [drive, rest @ ..] => (Some(&drive[..1]), rest),
        [] => (None, &[][..]),
    };
    let tail: String = rest.iter().map(|part| format!("/{part}")).collect();
    let Some(drive) = drive else {
        return vec![tail];
    };
    [drive.to_ascii_lowercase(), drive.to_ascii_uppercase()]
        .iter()
        // Without case, the text is in lower case and the second letter would never match.
        .take(if case_sensitive { 2 } else { 1 })
        .flat_map(|d| {
            [
                format!("{d}:{tail}"),
                format!("/{d}{tail}"),
                format!("/mnt/{d}{tail}"),
                format!("/cygdrive/{d}{tail}"),
                format!("/mnt/host/{d}{tail}"),
                format!("{d}${tail}"),
            ]
        })
        .collect()
}

/// Finds `name` when no letter or digit precedes it, unless `inner`, and no letter, digit or
/// `joiners` continues it. Dots alone end a sentence, not a longer name.
fn contains_name(text: &str, name: &str, inner: bool, joiners: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    // Every position is tried: an overlapping match may be the one that stands alone.
    text.char_indices().any(|(at, _)| {
        let Some(after) = after_name(&text[at..], &parts) else {
            return false;
        };
        let before = text[..at].chars().next_back();
        let after = after.trim_start_matches('.');
        (inner || !before.is_some_and(|c| c.is_ascii_alphanumeric()))
            && !after.starts_with(|c: char| c.is_ascii_alphanumeric() || joiners.contains(c))
    })
}

/// What follows the name with these `parts` at the start of the text, where each folder may
/// end in dots and spaces.
fn after_name<'a>(text: &'a str, parts: &[&str]) -> Option<&'a str> {
    let (mut last, parts) = parts.split_first()?;
    let mut rest = text.strip_prefix(*last)?;
    for part in parts {
        if !last.is_empty() {
            rest = rest.trim_start_matches(['.', ' ']);
        }
        rest = rest.strip_prefix('/')?.strip_prefix(*part)?;
        last = part;
    }
    Some(rest)
}

fn in_range<'de, D, T>(
    deserializer: D,
    range: std::ops::RangeInclusive<T>,
    name: &str,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + PartialOrd + std::fmt::Display,
{
    let value = T::deserialize(deserializer)?;
    if range.contains(&value) {
        Ok(value)
    } else {
        Err(de::Error::custom(format!(
            "{name} must be between {} and {}",
            range.start(),
            range.end()
        )))
    }
}

fn deserialize_days<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, 1..=3650, "retention days")
}

fn deserialize_backups<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, 1..=52, "backups_kept")
}

fn deserialize_store_gib<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    in_range(deserializer, 1..=1024, "max_store_gib")
}

fn deserialize_check_days<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    in_range(deserializer, 1..=90, "health_check_days")
}

fn ranged<'de, D: Deserializer<'de>, const MIN: u32, const MAX: u32>(
    deserializer: D,
) -> Result<u32, D::Error> {
    in_range(deserializer, MIN..=MAX, "the value")
}

fn deserialize_events<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<CaptureEvent>, D::Error> {
    let events = Vec::<CaptureEvent>::deserialize(deserializer)?;
    if (1..events.len()).any(|i| events[..i].contains(&events[i])) {
        return Err(de::Error::custom("capture.events must not repeat an event"));
    }
    Ok(events)
}

/// The entries keep one spelling of the prefix and of the separators, as the judged folder.
fn deserialize_folders<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let plain = |folder: String| {
        let plain = comparable(&folder).ok_or_else(|| {
            de::Error::custom(
                "folders must not be device paths; write C:\\folder or \\\\?\\C:\\folder",
            )
        })?;
        if split_path(&plain, false).is_none() {
            return Err(de::Error::custom("folders must be absolute paths"));
        }
        Ok(plain)
    };
    let folders = Vec::<String>::deserialize(deserializer)?;
    folders.into_iter().map(plain).collect()
}
