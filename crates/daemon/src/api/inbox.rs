//! What `inbox.get` serves: the counts file the owner inbox publishes, read-only. The item list
//! itself is never opened here.

use super::ApiConfig;
use crate::startup::read_config_file;
use ads_contracts::RecordInboxCountsV1;
use ads_core::gate::AbsPath;
use std::path::Path;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

/// Where `inbox.get` reads from; `None` is the unavailable state.
pub trait InboxSource: Send + Sync + 'static {
    fn counts(&self) -> Option<RecordInboxCountsV1>;
}

/// No counts file configured.
pub struct DisabledInbox;
impl InboxSource for DisabledInbox {
    fn counts(&self) -> Option<RecordInboxCountsV1> {
        None
    }
}

/// How far ahead of this clock a count may be dated and still be taken as current.
const CLOCK_TOLERANCE: Duration = Duration::minutes(5);

/// The counts file of `inbox_counts_file`, read again at every request.
pub struct InboxFile {
    path: String,
    max_age: Duration,
}

impl InboxFile {
    /// `None` when the file is not configured or its place in `home` is unknown.
    pub fn from_config(config: &ApiConfig, home: Option<&Path>) -> Option<Self> {
        let path = match config.inbox_counts_file.strip_prefix("~/") {
            Some(rest) => home?.join(rest).to_str()?.to_owned(),
            None if config.inbox_counts_file.is_empty() => return None,
            None => config.inbox_counts_file.clone(),
        };
        Some(Self {
            path,
            max_age: Duration::minutes(config.inbox_counts_max_age_minutes.into()),
        })
    }

    fn counts_at(&self, now: OffsetDateTime) -> Option<RecordInboxCountsV1> {
        let text = read_config_file("inbox counts", &self.path).ok()?;
        let counts: RecordInboxCountsV1 = serde_json::from_str(&text).ok()?;
        let counted = OffsetDateTime::parse(&counts.counted_at.to_string(), &Rfc3339).ok()?;
        (-CLOCK_TOLERANCE..=self.max_age)
            .contains(&(now - counted))
            .then_some(counts)
    }
}

impl InboxSource for InboxFile {
    fn counts(&self) -> Option<RecordInboxCountsV1> {
        self.counts_at(OffsetDateTime::now_utc())
    }
}

pub(super) fn valid_path(path: &str) -> bool {
    path.is_empty()
        || path.strip_prefix("~/").is_some_and(|rest| !rest.is_empty())
        || AbsPath::parse(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_current_only_within_the_configured_age() {
        let folder = new_folder();
        let path = folder.join("inbox.json.counts");
        std::fs::write(
            &path,
            include_str!("../../../../contracts/golden/record.inbox-counts.v1/valid/01-base.json"),
        )
        .unwrap();
        let config = ApiConfig {
            inbox_counts_file: "~/inbox.json.counts".into(),
            inbox_counts_max_age_minutes: 60,
            ..ApiConfig::from_toml_str("").unwrap()
        };
        let file = InboxFile::from_config(&config, Some(&folder)).unwrap();
        let counted = OffsetDateTime::parse("2030-01-02T03:04:05Z", &Rfc3339).unwrap();
        for (minutes, current) in [(-6, false), (-5, true), (0, true), (60, true), (61, false)] {
            let counts = file.counts_at(counted + Duration::minutes(minutes));
            assert_eq!(counts.is_some(), current, "{minutes}");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(file.counts_at(counted).is_none());
        std::fs::remove_dir(&folder).unwrap();
    }

    fn new_folder() -> std::path::PathBuf {
        let folder = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("ads-inbox-{}", crate::events::new_id().unwrap()));
        std::fs::create_dir(&folder).unwrap();
        // The verbatim prefix of Windows is not a configured path form.
        folder.to_str().unwrap().trim_start_matches(r"\\?\").into()
    }

    #[test]
    fn only_home_or_literal_absolute_paths_are_configurable() {
        for path in ["", "~/inbox/inbox.json.counts"] {
            assert!(valid_path(path), "{path}");
        }
        for path in [
            "inbox.json.counts",
            "~",
            "~/",
            "../inbox",
            r"\\server\share\counts",
        ] {
            assert!(!valid_path(path), "{path}");
        }
        let empty = ApiConfig {
            inbox_counts_file: String::new(),
            ..ApiConfig::from_toml_str("").unwrap()
        };
        assert!(InboxFile::from_config(&empty, Some(Path::new("/"))).is_none());
        let home = ApiConfig::from_toml_str("").unwrap();
        assert!(InboxFile::from_config(&home, None).is_none());
    }
}
