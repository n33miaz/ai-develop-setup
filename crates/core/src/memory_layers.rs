//! Defaults and pure checks for the optional session recorder and its store.

use serde::{Deserialize, Deserializer, de};

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/memory-layers.toml");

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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Isolation {
    #[serde(deserialize_with = "deserialize_work_folders")]
    work_folders: Vec<String>,
    case_sensitive: bool,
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
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    directory: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryLayersPolicy {
    recorder: Recorder,
    isolation: Isolation,
    pub retention: Retention,
    backup: Backup,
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
    InsideProfile,
    InsideStoreVolume,
}

impl MemoryLayersPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        let policy: Self = toml::from_str(input)?;
        let directory = policy.backup.directory.trim();
        if policy.recorder.enabled && directory.is_empty() {
            return Err(de::Error::custom(
                "backup.directory is required when recorder.enabled is true",
            ));
        }
        if !directory.is_empty() && split_path(directory, false).is_none() {
            return Err(de::Error::custom(
                "backup.directory must be an absolute path",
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

    /// Whether a working directory is inside a work folder. A path that cannot
    /// be resolved to an absolute one counts as inside when folders exist.
    pub fn is_isolated(&self, cwd: &str) -> bool {
        if self.isolation.work_folders.is_empty() {
            return false;
        }
        let cs = self.isolation.case_sensitive;
        let Some(path) = split_path(cwd, cs) else {
            return true;
        };
        self.isolation
            .work_folders
            .iter()
            .filter_map(|folder| split_path(folder, cs))
            .any(|folder| path.starts_with(&folder))
    }

    /// Ids of stored sessions that ran inside a work folder. Any id here fails the check.
    pub fn isolation_violations<'a>(&self, stored: &[SessionRecord<'a>]) -> Vec<&'a str> {
        stored
            .iter()
            .filter(|session| self.is_isolated(session.cwd))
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
    /// volume that holds the store. Comparison is lexical: no disk access.
    pub fn check_backup_location(
        &self,
        profile: &str,
        store_volume: &str,
    ) -> Result<(), BackupError> {
        let cs = self.isolation.case_sensitive;
        let backup =
            split_path(self.backup.directory.trim(), cs).ok_or(BackupError::NotAbsolute)?;
        for (root, error) in [
            (profile, BackupError::InsideProfile),
            (store_volume, BackupError::InsideStoreVolume),
        ] {
            if split_path(root, cs).is_some_and(|root| backup.starts_with(&root)) {
                return Err(error);
            }
        }
        Ok(())
    }
}

/// Process exit code of the weekly health check: 0 when healthy, 1 otherwise.
pub fn exit_code(breaches: &[Breach]) -> i32 {
    i32::from(!breaches.is_empty())
}

/// Splits an absolute path (drive or leading slash) into its components,
/// resolving `.` and `..`. `None` when relative or when `..` leaves the root.
pub(crate) fn split_path(text: &str, case_sensitive: bool) -> Option<Vec<String>> {
    let text = text.trim().replace('\\', "/");
    let mut parts = Vec::new();
    let bytes = text.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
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

fn deserialize_work_folders<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let folders = Vec::<String>::deserialize(deserializer)?;
    if folders
        .iter()
        .any(|folder| split_path(folder, false).is_none())
    {
        return Err(de::Error::custom("work_folders must be absolute paths"));
    }
    Ok(folders)
}
