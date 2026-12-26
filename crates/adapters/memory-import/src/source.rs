//! Reading the records of another recorder, without writing to its file.

use crate::plan::{ProjectId, ProjectPlan, settle};
use crate::rules::{LeftOut, Rules};
use ads_memory::store::Record;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension};
use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::Path;
use std::{fmt, fs, io};

/// Categories only: never a path, a name or any other data of the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    InvalidPolicy,
    /// The file is missing, is not a file, cannot be read or has a name that is not Unicode.
    Unavailable,
    /// A write-ahead log or a journal beside the file may hold events the file does not.
    LiveLog,
    NotASource,
    UnknownVersion(i64),
    Damaged,
    CountMismatch,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidPolicy => "the memory policy is not valid",
            Self::Unavailable => "the file cannot be read",
            Self::LiveLog => "a log is beside the file: stop the recorder and copy the file again",
            Self::NotASource => "the file is not a database of the other recorder",
            Self::UnknownVersion(found) => return write!(f, "import: unknown version {found}"),
            Self::Damaged => "the file is damaged",
            Self::CountMismatch => "the counts of the events do not add up",
        };
        write!(f, "import: {text}")
    }
}

impl std::error::Error for ImportError {}

impl From<rusqlite::Error> for ImportError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt) => Self::Damaged,
            // Unknown: a table or a column that the query names is not there.
            Some(ErrorCode::NotADatabase | ErrorCode::Unknown) | None => Self::NotASource,
            Some(_) => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// Schema versions accepted. In the default ones the columns read here are the same.
    pub versions: RangeInclusive<i64>,
    /// Rows read at a time, so also the most records in one page.
    pub page_rows: NonZeroU32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            versions: 1..=129,
            page_rows: NonZeroU32::new(500).expect("not zero"),
        }
    }
}

/// One page of events in a fixed order. An event without its session still comes, to be counted.
/// `file_path` exists since version 99: before it, the name in the subquery is the one of `none`.
const PAGE: &str = "
SELECT o.rowid AS position, CAST(o.project_id AS BLOB) AS project, o.id AS id, s.id AS session,
       s.agent_kind AS agent_kind, s.cwd AS cwd, p.repo_path AS repo_path, o.kind AS kind,
       o.created_at AS created_at, o.title AS title, o.body AS body,
       (SELECT file_path FROM observations WHERE rowid = o.rowid) AS file
FROM observations o LEFT JOIN sessions s ON s.id = o.session_id
     LEFT JOIN projects p ON p.id = o.project_id, (SELECT NULL AS file_path) none
WHERE o.rowid >= ?1 ORDER BY o.rowid LIMIT ?2";
const PROJECTS: &str = "SELECT CAST(project_id AS BLOB) FROM observations";
const NAMES: &str = "
SELECT w.name, p.name FROM projects p LEFT JOIN workspaces w ON w.id = p.workspace_id
WHERE p.id = ?1";

/// A database of the other recorder, open only for reading.
pub struct Source {
    connection: Connection,
    rules: Rules,
    page_rows: NonZeroU32,
}

impl Source {
    /// Opens a copy of the database that no program is using, and checks the tables it reads.
    pub fn open(path: &Path, rules: Rules, settings: &Settings) -> Result<Self, ImportError> {
        // The logs are beside the real file, not beside a link to it.
        let path = path.canonicalize().or(Err(ImportError::Unavailable))?;
        for suffix in ["-wal", "-journal"] {
            let mut log = path.clone().into_os_string();
            log.push(suffix);
            let found = fs::symlink_metadata(log);
            if !found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
                return Err(ImportError::LiveLog);
            }
        }
        let uri = immutable_uri(&path).ok_or(ImportError::Unavailable)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let c = Connection::open_with_flags(uri, flags)?;
        c.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        c.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA cell_size_check = ON")?;
        check(&c, &settings.versions)?;
        Ok(Self {
            connection: c,
            rules,
            page_rows: settings.page_rows,
        })
    }

    /// Counts what an import would do, by project, in the order of the ids of the projects.
    pub fn plan(&self) -> Result<Vec<ProjectPlan>, ImportError> {
        let mut projects = BTreeMap::<ProjectId, ProjectPlan>::new();
        let mut next = Some(i64::MIN);
        while let Some(position) = next {
            next = self.page(position, |project, outcome| {
                projects.entry(project).or_default().add(&outcome);
            })?;
        }
        settle(&mut projects, &self.events_by_project()?)?;
        for (id, plan) in &mut projects {
            (plan.workspace, plan.project) = self.names(id)?;
        }
        Ok(projects.into_values().collect())
    }

    /// The records that would come in, in pages for `Store::write`: always the same and in the
    /// same order. No page is empty, and the first error is the last item.
    pub fn records(&self) -> impl Iterator<Item = Result<Vec<Record>, ImportError>> + '_ {
        let mut next = Some(i64::MIN);
        std::iter::from_fn(move || {
            while let Some(position) = next.take() {
                let mut records = Vec::new();
                match self.page(position, |_, record| records.extend(record)) {
                    Ok(following) => next = following,
                    Err(error) => return Some(Err(error)),
                }
                if !records.is_empty() {
                    return Some(Ok(records));
                }
            }
            None
        })
    }

    /// Gives each event of the page that starts at `position` to `each`. Returns where the next
    /// page starts, or `None` after the last one.
    fn page(
        &self,
        position: i64,
        mut each: impl FnMut(ProjectId, Result<Record, LeftOut>),
    ) -> Result<Option<i64>, ImportError> {
        let mut query = self.connection.prepare(PAGE)?;
        let mut rows = query.query((position, self.page_rows.get()))?;
        let mut last = None;
        while let Some(row) = rows.next()? {
            last = Some(row.get("position")?);
            each(row.get("project")?, self.rules.record(row));
        }
        Ok(last.and_then(|last: i64| last.checked_add(1)))
    }

    /// How many events each project has, one row in memory at a time and with no join.
    fn events_by_project(&self) -> Result<BTreeMap<ProjectId, u64>, ImportError> {
        let mut query = self.connection.prepare(PROJECTS)?;
        let mut rows = query.query([])?;
        let mut read = BTreeMap::new();
        while let Some(row) = rows.next()? {
            *read.entry(row.get(0)?).or_default() += 1;
        }
        Ok(read)
    }

    fn names(&self, id: &ProjectId) -> Result<(Option<String>, Option<String>), ImportError> {
        let mut query = self.connection.prepare(NAMES)?;
        let names = query.query_row([id], |row| {
            let (workspace, project) = (row.get_ref(0)?, row.get_ref(1)?);
            Ok((self.rules.shown(workspace), self.rules.shown(project)))
        });
        Ok(names.optional()?.unwrap_or_default())
    }
}

/// `immutable` keeps SQLite from locking the file and from creating files beside it. On Windows,
/// only a path with a drive letter opens.
fn immutable_uri(path: &Path) -> Option<String> {
    let mut text = path.to_str()?.to_owned();
    if cfg!(windows) {
        text = text.replace('\\', "/");
        text = format!("/{}", text.strip_prefix("//?/").unwrap_or(&text));
    }
    let text = text.replace('%', "%25");
    let text = text.replace('?', "%3f").replace('#', "%23");
    Some(format!("file://{text}?immutable=1"))
}

fn check(c: &Connection, versions: &RangeInclusive<i64>) -> Result<(), ImportError> {
    let sql = "SELECT max(version) FROM refinery_schema_history";
    let found = c.query_row(sql, [], |row| row.get(0))?;
    if !versions.contains(&found) {
        return Err(ImportError::UnknownVersion(found));
    }
    for table in ["workspaces", "projects", "sessions", "observations"] {
        let sql = format!("PRAGMA quick_check({table})");
        let result: String = c.query_row(&sql, [], |row| row.get(0))?;
        if result != "ok" {
            return Err(ImportError::Damaged);
        }
    }
    for query in [PAGE, PROJECTS, NAMES] {
        c.prepare(query)?;
    }
    Ok(())
}
