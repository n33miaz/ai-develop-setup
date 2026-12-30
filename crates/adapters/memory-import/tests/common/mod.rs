//! The synthetic source and the policy that the tests of this crate read.
// Each test file uses its own part of these helpers.
#![allow(dead_code)]

use ads_adapter_memory_import::plan::ProjectPlan;
use ads_adapter_memory_import::rules::{LeftOut, Rules};
use ads_adapter_memory_import::source::{ImportError, Settings, Source};
use ads_core::memory_layers::DEFAULT_POLICY;
use ads_memory::store::Record;
use rusqlite::Connection;
use rusqlite::types::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, process};

/// The four tables of the source, with the columns read here and the rules on them.
const TABLES: &str = "
CREATE TABLE refinery_schema_history (version INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE workspaces (id BLOB PRIMARY KEY NOT NULL, name TEXT NOT NULL UNIQUE);
CREATE TABLE projects (
    id BLOB PRIMARY KEY NOT NULL, workspace_id BLOB NOT NULL, name TEXT NOT NULL,
    repo_path TEXT);
CREATE TABLE sessions (
    id BLOB PRIMARY KEY NOT NULL, project_id BLOB NOT NULL, agent_kind TEXT NOT NULL,
    cwd TEXT, started_at INTEGER NOT NULL);
CREATE TABLE observations (
    id BLOB PRIMARY KEY NOT NULL, session_id BLOB NOT NULL, project_id BLOB NOT NULL,
    kind TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, created_at INTEGER NOT NULL);
INSERT INTO refinery_schema_history VALUES (1, 'init'), (129, 'last');
";

/// 2026-01-31T23:59:59.999999Z and the next microsecond.
pub const JANUARY: i64 = 1_769_903_999_999_999;
pub const FEBRUARY: i64 = JANUARY + 1;

/// Sessions, by the last byte of their id.
pub const OPEN: u8 = 1;
pub const CORP: u8 = 2;
pub const ELSEWHERE: u8 = 3;
pub const NO_FOLDER: u8 = 4;
pub const CODEX: u8 = 5;

pub fn id(kind: u8, number: u32) -> Vec<u8> {
    let mut id = vec![kind; 16];
    id[12..].copy_from_slice(&number.to_be_bytes());
    id
}

pub struct Fixture {
    pub folder: PathBuf,
    pub path: PathBuf,
    events: u32,
}

impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        // The name has the characters that a URI escapes.
        let name = format!("source %41#{}-{next}", process::id());
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("source.db");
        let fixture = Self {
            folder,
            path,
            events: 0,
        };
        fixture.run(TABLES);
        let c = fixture.connect();
        c.execute(
            "INSERT INTO workspaces VALUES (?1, 'default')",
            [id(b'w', 1)],
        )
        .unwrap();
        for (number, name) in [(1, "alpha"), (2, "beta")] {
            let row = (id(b'p', number), id(b'w', 1), name);
            c.execute("INSERT INTO projects VALUES (?1, ?2, ?3, NULL)", row)
                .unwrap();
        }
        for (session, tool, folder) in [
            (OPEN, "claude-code", Some("/dev/alpha")),
            (CORP, "claude-code", Some("/corp/app")),
            (ELSEWHERE, "claude-code", Some("/other")),
            (NO_FOLDER, "claude-code", None),
            (CODEX, "codex", Some("/dev/beta")),
        ] {
            let row = (id(b's', session.into()), id(b'p', 1), tool, folder);
            c.execute("INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, 0)", row)
                .unwrap();
        }
        fixture
    }

    pub fn connect(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    pub fn run(&self, sql: &str) {
        self.connect().execute_batch(sql).unwrap();
    }

    pub fn event(&mut self, session: u8, kind: &str, title: &str, body: &str) {
        self.event_at(1, session, kind, JANUARY, title, body);
    }

    pub fn event_at(
        &mut self,
        project: u32,
        session: u8,
        kind: &str,
        time: impl Into<Value>,
        title: &str,
        body: &str,
    ) {
        self.events += 1;
        let ids = (id(b'o', self.events), id(b's', session.into()));
        let row = (
            ids.0,
            ids.1,
            id(b'p', project),
            kind,
            title,
            body,
            time.into(),
        );
        let sql = "INSERT INTO observations VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        self.connect().execute(sql, row).unwrap();
    }

    pub fn project_folder(&self, project: u32, folder: impl Into<Value>) {
        let row = (id(b'p', project), folder.into());
        let sql = "UPDATE projects SET repo_path = ?2 WHERE id = ?1";
        assert_eq!(self.connect().execute(sql, row).unwrap(), 1);
    }

    pub fn open(&self, rules: Rules) -> Source {
        Source::open(&self.path, rules, &Settings::default()).unwrap()
    }

    pub fn refusal(&self) -> ImportError {
        error(Source::open(&self.path, rules(&[]), &Settings::default()))
    }

    pub fn digest(&self) -> Vec<u8> {
        Sha256::digest(fs::read(&self.path).unwrap()).to_vec()
    }

    pub fn files(&self) -> BTreeSet<PathBuf> {
        let entries = fs::read_dir(&self.folder).unwrap();
        entries.map(|entry| entry.unwrap().path()).collect()
    }
}

/// `unwrap_err` for a value without `Debug`.
pub fn error<T>(result: Result<T, ImportError>) -> ImportError {
    result.err().expect("an error")
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for file in self.files() {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(&self.folder);
    }
}

/// The default policy, switched on for `/dev` with `/corp` as a work folder, after `changes`.
pub fn policy(changes: &[(&str, &str)]) -> String {
    let mut text = DEFAULT_POLICY.to_owned();
    let base = [
        ("enabled = false", "enabled = true"),
        ("work_folders = []", "work_folders = ['/corp']"),
        ("capture_folders = []", "capture_folders = ['/dev']"),
        ("directory = \"\"", "directory = '/backup'"),
    ];
    for (from, to) in base.iter().chain(changes) {
        let line = format!("\n{from}");
        assert_eq!(text.matches(&line).count(), 1, "{from}");
        text = text.replace(&line, &format!("\n{to}"));
    }
    text
}

pub fn rules(changes: &[(&str, &str)]) -> Rules {
    Rules::from_toml(&policy(changes)).unwrap()
}

pub const KEEP: (&str, &str) = ("without_folder = \"skip\"", "without_folder = \"keep\"");

pub fn records(source: &Source) -> Vec<Record> {
    let pages = source.records().map(Result::unwrap);
    pages.flatten().collect()
}

pub fn project<'a>(plan: &'a [ProjectPlan], name: &str) -> &'a ProjectPlan {
    let named = |project: &&ProjectPlan| project.project.as_deref() == Some(name);
    plan.iter().find(named).unwrap()
}

pub fn left_out(plan: &[ProjectPlan]) -> BTreeMap<LeftOut, u64> {
    let mut all = BTreeMap::new();
    for (reason, count) in plan.iter().flat_map(|project| &project.left_out) {
        *all.entry(*reason).or_default() += count;
    }
    all
}

/// The mark that the source leaves between the two ends of a long text.
pub const MIDDLE: &str = "\n...[truncated 9000 bytes]...\n";
