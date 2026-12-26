//! Reads synthetic databases with the tables of the public schema.

use ads_adapter_memory_import::plan::ProjectPlan;
use ads_adapter_memory_import::rules::{LeftOut, Rules};
use ads_adapter_memory_import::source::{ImportError, Settings, Source};
use ads_core::memory_event::MARK;
use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY};
use ads_memory::store::Record;
use rusqlite::Connection;
use rusqlite::types::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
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
const JANUARY: i64 = 1_769_903_999_999_999;
const FEBRUARY: i64 = JANUARY + 1;

/// Sessions, by the last byte of their id.
const OPEN: u8 = 1;
const CORP: u8 = 2;
const ELSEWHERE: u8 = 3;
const NO_FOLDER: u8 = 4;
const CODEX: u8 = 5;

fn id(kind: u8, number: u32) -> Vec<u8> {
    let mut id = vec![kind; 16];
    id[12..].copy_from_slice(&number.to_be_bytes());
    id
}

struct Fixture {
    folder: PathBuf,
    path: PathBuf,
    events: u32,
}

impl Fixture {
    fn new() -> Self {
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

    fn connect(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    fn run(&self, sql: &str) {
        self.connect().execute_batch(sql).unwrap();
    }

    fn event(&mut self, session: u8, kind: &str, title: &str, body: &str) {
        self.event_at(1, session, kind, JANUARY, title, body);
    }

    fn event_at(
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

    fn project_folder(&self, project: u32, folder: impl Into<Value>) {
        let row = (id(b'p', project), folder.into());
        let sql = "UPDATE projects SET repo_path = ?2 WHERE id = ?1";
        assert_eq!(self.connect().execute(sql, row).unwrap(), 1);
    }

    fn open(&self, rules: Rules) -> Source {
        Source::open(&self.path, rules, &Settings::default()).unwrap()
    }

    fn refusal(&self) -> ImportError {
        error(Source::open(&self.path, rules(&[]), &Settings::default()))
    }

    fn digest(&self) -> Vec<u8> {
        Sha256::digest(fs::read(&self.path).unwrap()).to_vec()
    }

    fn files(&self) -> BTreeSet<PathBuf> {
        let entries = fs::read_dir(&self.folder).unwrap();
        entries.map(|entry| entry.unwrap().path()).collect()
    }
}

/// `unwrap_err` for a value without `Debug`.
fn error<T>(result: Result<T, ImportError>) -> ImportError {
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
fn policy(changes: &[(&str, &str)]) -> String {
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

fn rules(changes: &[(&str, &str)]) -> Rules {
    Rules::from_toml(&policy(changes)).unwrap()
}

const KEEP: (&str, &str) = ("without_folder = \"skip\"", "without_folder = \"keep\"");

fn records(source: &Source) -> Vec<Record> {
    let pages = source.records().map(Result::unwrap);
    pages.flatten().collect()
}

fn project<'a>(plan: &'a [ProjectPlan], name: &str) -> &'a ProjectPlan {
    let named = |project: &&ProjectPlan| project.project.as_deref() == Some(name);
    plan.iter().find(named).unwrap()
}

fn left_out(plan: &[ProjectPlan]) -> BTreeMap<LeftOut, u64> {
    let mut all = BTreeMap::new();
    for (reason, count) in plan.iter().flat_map(|project| &project.left_out) {
        *all.entry(*reason).or_default() += count;
    }
    all
}

#[test]
fn an_event_becomes_a_record_with_ids_derived_from_the_source() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "first line", "first line\nsecond");
    fixture.event_at(2, CODEX, "post-tool-use", FEBRUARY, "shell", "ls");
    let records = records(&fixture.open(rules(&[])));
    let expected = Record {
        id: format!("import-{}00000001", "6f".repeat(12)),
        session: format!("import-{}00000001", "73".repeat(12)),
        tool: "claude".into(),
        kind: CaptureEvent::Prompt,
        time_ms: 1_769_903_999_999,
        imported: true,
        folder: Some("/dev/alpha".into()),
        title: "first line".into(),
        body: "first line\nsecond".into(),
    };
    assert!(records[0] == expected);
    assert_eq!(records[1].tool, "codex");
    assert_eq!(records[1].time_ms, 1_769_904_000_000);
    assert_eq!(records.len(), 2);
}

#[test]
fn each_kind_of_the_source_has_one_destination() {
    let mut fixture = Fixture::new();
    let known = [
        ("session-start", CaptureEvent::Start),
        ("user-prompt", CaptureEvent::Prompt),
        ("post-tool-use", CaptureEvent::Tool),
        ("stop", CaptureEvent::Stop),
        ("session-end", CaptureEvent::End),
    ];
    for (name, _) in known {
        fixture.event(OPEN, name, "", "");
    }
    let unknown = [
        "pre-tool-use",
        "pre-compact",
        "post-compaction",
        "notification",
        "other",
        "new-kind",
    ];
    for name in unknown {
        fixture.event(OPEN, name, "", "");
    }
    let source = fixture.open(rules(&[]));
    let kinds: Vec<_> = records(&source).iter().map(|record| record.kind).collect();
    assert_eq!(kinds, known.map(|(_, kind)| kind));
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::KindUnknown, 6)]));
}

#[test]
fn the_plan_counts_by_project_tool_and_month() {
    let mut fixture = Fixture::new();
    fixture.event_at(1, OPEN, "user-prompt", JANUARY, "", "a");
    fixture.event_at(1, OPEN, "user-prompt", FEBRUARY, "", "b");
    fixture.event_at(1, OPEN, "stop", FEBRUARY, "", "c");
    fixture.event_at(1, CODEX, "stop", FEBRUARY, "", "d");
    fixture.event_at(1, OPEN, "other", FEBRUARY, "", "e");
    fixture.event_at(2, CODEX, "stop", JANUARY, "", "f");
    let plan = fixture.open(rules(&[])).plan().unwrap();
    let key = |tool: &str, month: &str| (tool.to_owned(), month.to_owned());
    let alpha = project(&plan, "alpha");
    assert_eq!(alpha.workspace.as_deref(), Some("default"));
    assert_eq!(alpha.read, 5);
    let incoming = [
        (key("claude", "2026-01"), 1),
        (key("claude", "2026-02"), 2),
        (key("codex", "2026-02"), 1),
    ];
    assert_eq!(alpha.incoming, BTreeMap::from(incoming));
    assert_eq!(alpha.left_out, BTreeMap::from([(LeftOut::KindUnknown, 1)]));
    let beta = project(&plan, "beta");
    assert_eq!((beta.read, beta.incoming_total()), (1, 1));
    assert_eq!(plan.len(), 2);
}

#[test]
fn each_reason_for_leaving_out_is_counted() {
    let mut fixture = Fixture::new();
    let mut expected = BTreeMap::new();
    let mut add = |reason, count: u64, event: &mut dyn FnMut()| {
        (0..count).for_each(|_| event());
        expected.insert(reason, count);
    };
    add(LeftOut::KindUnknown, 1, &mut || {
        fixture.event(OPEN, "notification", "", "")
    });
    add(LeftOut::KindOff, 2, &mut || {
        fixture.event(OPEN, "session-end", "", "")
    });
    add(LeftOut::FolderMissing, 3, &mut || {
        fixture.event(NO_FOLDER, "stop", "", "")
    });
    add(LeftOut::WorkFolder, 4, &mut || {
        fixture.event(CORP, "stop", "", "")
    });
    add(LeftOut::FolderNotAllowed, 5, &mut || {
        fixture.event(ELSEWHERE, "stop", "", "")
    });
    add(LeftOut::CitesWorkFolder, 6, &mut || {
        fixture.event(OPEN, "stop", "", "see /corp/app")
    });
    add(LeftOut::Unreadable, 7, &mut || {
        fixture.event_at(1, OPEN, "stop", i64::MAX, "", "")
    });
    fixture.event(OPEN, "stop", "", "kept");
    let events = (
        "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]",
        "events = [\"stop\"]",
    );
    let source = fixture.open(rules(&[events]));
    let plan = source.plan().unwrap();
    let alpha = project(&plan, "alpha");
    assert_eq!(alpha.left_out, expected);
    assert_eq!((alpha.read, alpha.incoming_total()), (29, 1));
    let records = records(&source);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].body, "kept");
}

#[test]
fn nothing_comes_in_with_the_recorder_off() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "stop", "", "");
    fixture.event(NO_FOLDER, "stop", "", "");
    let off = DEFAULT_POLICY.replace("\"skip\"", "\"keep\"");
    let source = fixture.open(Rules::from_toml(&off).unwrap());
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::RecorderOff, 2)]));
    assert!(records(&source).is_empty());
}

#[test]
fn an_event_that_cites_a_work_folder_does_not_take_its_session_along() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "before");
    fixture.event(OPEN, "user-prompt", "/corp/app", "in the title");
    fixture.event(OPEN, "post-tool-use", "shell", "cat \\\\corp\\\\app");
    fixture.event(OPEN, "user-prompt", "", "after /corporate");
    let records = records(&fixture.open(rules(&[])));
    let bodies: Vec<_> = records.iter().map(|record| record.body.as_str()).collect();
    assert_eq!(bodies, ["before", "after /corporate"]);
}

#[test]
fn a_session_without_folder_follows_the_policy_and_its_text_is_still_checked() {
    let mut fixture = Fixture::new();
    fixture.event(NO_FOLDER, "user-prompt", "", "kept");
    fixture.event(NO_FOLDER, "user-prompt", "", "see /corp/app");
    assert!(records(&fixture.open(rules(&[]))).is_empty());
    let source = fixture.open(rules(&[KEEP]));
    let kept = records(&source);
    assert_eq!(kept.len(), 1);
    let folder = kept[0].folder.as_deref();
    assert_eq!((kept[0].body.as_str(), folder), ("kept", Some("")));
    let left_out = left_out(&source.plan().unwrap());
    assert_eq!(left_out, BTreeMap::from([(LeftOut::CitesWorkFolder, 1)]));
}

#[test]
fn the_folder_of_the_project_is_judged_like_the_one_of_the_session() {
    let mut fixture = Fixture::new();
    for project in [1, 2] {
        fixture.event_at(project, OPEN, "user-prompt", JANUARY, "", "with");
        fixture.event_at(project, NO_FOLDER, "user-prompt", JANUARY, "", "without");
    }
    let folders = |changes: &[_]| {
        let source = fixture.open(rules(changes));
        let plan = source.plan().unwrap();
        let folders = records(&source).into_iter().map(|r| r.folder.unwrap());
        (project(&plan, "beta").left_out.clone(), folders.collect())
    };
    for (folder, reason) in [
        ("/corp/app", LeftOut::WorkFolder),
        ("/other/app", LeftOut::FolderNotAllowed),
        ("app", LeftOut::WorkFolder),
    ] {
        fixture.project_folder(2, folder.to_owned());
        let (left_out, kept): (_, Vec<_>) = folders(&[]);
        let expected = BTreeMap::from([(reason, 1), (LeftOut::FolderMissing, 1)]);
        assert_eq!((left_out, kept), (expected, vec!["/dev/alpha".into()]));
        // The project of the other two events has no folder.
        let (left_out, kept): (_, Vec<_>) = folders(&[KEEP]);
        assert_eq!(left_out, BTreeMap::from([(reason, 2)]));
        assert_eq!(kept, ["/dev/alpha", ""]);
    }
    // The record keeps the folder of the session.
    for folder in [
        Value::Null,
        String::new().into(),
        " ".to_owned().into(),
        "/dev/beta".to_owned().into(),
    ] {
        fixture.project_folder(2, folder);
        let (left_out, kept): (_, Vec<_>) = folders(&[KEEP]);
        assert!(left_out.is_empty());
        assert_eq!(kept, ["/dev/alpha", "", "/dev/alpha", ""]);
    }
    fixture.project_folder(2, vec![0xff]);
    let (left_out, _): (_, Vec<_>) = folders(&[]);
    assert_eq!(left_out, BTreeMap::from([(LeftOut::Unreadable, 2)]));
}

#[test]
fn a_failed_tool_call_comes_in_as_a_failure() {
    let mut fixture = Fixture::new();
    let bodies = [
        ("tool_family: shell\noutcome: error\n---\nout", true),
        ("tool_family: shell\ntool_call_id: a\noutcome: error", true),
        (
            "tool_family: shell\noutcome: ok\n---\nx\noutcome: error",
            false,
        ),
        (
            "tool_family: shell\noutcome: ok\n---\nx\noutcome: error\n---\n",
            false,
        ),
        ("x\noutcome: error\n---\nout", false),
        ("x\noutcome: error", false),
    ];
    for (body, _) in bodies {
        fixture.event(OPEN, "post-tool-use", "shell", body);
    }
    fixture.event(OPEN, "user-prompt", "", bodies[0].0);
    let kinds = |rules| {
        let records = records(&fixture.open(rules));
        records.iter().map(|record| record.kind).collect::<Vec<_>>()
    };
    let mut expected: Vec<_> = bodies
        .iter()
        .map(|(_, failed)| match failed {
            true => CaptureEvent::Failure,
            false => CaptureEvent::Tool,
        })
        .collect();
    expected.push(CaptureEvent::Prompt);
    assert_eq!(kinds(rules(&[])), expected);
    let all = "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]";
    expected.retain(|kind| *kind != CaptureEvent::Failure);
    let without = all.replace("\"failure\", ", "");
    assert_eq!(kinds(rules(&[(all, &without)])), expected);
    let only = kinds(rules(&[(all, "events = [\"failure\"]")]));
    assert_eq!(only, [CaptureEvent::Failure; 2]);
}

#[test]
fn a_cut_title_loses_its_last_word_whatever_the_body_says() {
    let mut fixture = Fixture::new();
    // Made of parts, so that no scanner takes it for a token.
    let token = ["gh", "p_", &"Ab1".repeat(12)].concat();
    let start = format!("the key {}", &token[..17]);
    let cut = format!("{start}…");
    let events = [
        (
            cut.clone(),
            format!("the key {token} signs in"),
            "the key …",
        ),
        // The line does not go on after the cut.
        (cut, format!("{start}\nmore"), "the key …"),
        ("the key".to_owned(), format!("the key {token}"), "the key"),
    ];
    for (title, body, _) in &events {
        fixture.event(OPEN, "user-prompt", title, body);
    }
    let records = records(&fixture.open(rules(&[])));
    let titles: Vec<_> = records.iter().map(|record| record.title.as_str()).collect();
    assert_eq!(titles, events.map(|(_, _, expected)| expected));
}

/// The mark that the source leaves between the two ends of a long text.
const MIDDLE: &str = "\n...[truncated 9000 bytes]...\n";

#[test]
fn a_cut_body_loses_the_word_at_each_cut() {
    let mut fixture = Fixture::new();
    let token = ["gh", "p_", &"Ab1".repeat(12)].concat();
    let (start, end) = token.split_at(17);
    let bodies = [
        (format!("the key {start}…"), "the key …".to_owned()),
        (
            format!("the key {start}{MIDDLE}{end} signs in"),
            format!("the key {MIDDLE} signs in"),
        ),
        (
            format!("a b{MIDDLE}c{MIDDLE}d e…"),
            format!("a {MIDDLE}{MIDDLE} …"),
        ),
        (
            format!("the key {token} signs in"),
            format!("the key {MARK} signs in"),
        ),
        ("wait… then go".to_owned(), "wait… then go".to_owned()),
        // One word between two cuts.
        (format!("a b{MIDDLE}{start}…"), format!("a {MIDDLE}…")),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    let records = records(&fixture.open(rules(&[])));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_private_key_does_not_pass_when_a_cut_hides_part_of_it() {
    // Made of parts, so that no scanner takes them for a key.
    let line =
        |side: &str, label: &str| ["-----", side, " ", label, "PRIVATE ", "KEY-----"].concat();
    let (begin, end) = (line("BEGIN", "RSA "), line("END", "RSA "));
    let lines = "keyline1\nkeyline2\nkeyline3";
    let mut bodies = vec![
        format!("hello x{MIDDLE}{lines}\n{end}\ngood bye"),
        format!("hello x{MIDDLE}{}\n{lines}\n{end}\ngood bye", &begin[9..]),
        format!("hello x{MIDDLE}{begin}\n{lines}\n{end}\ngood bye"),
        format!("hello\n{begin}\n{lines}{MIDDLE}x good bye"),
        format!("hello x{MIDDLE}{lines}\n{}\ngood bye", line("END", "")),
        format!(
            "hello x{MIDDLE}{}\\n{end}\ngood bye",
            lines.replace('\n', "\\n")
        ),
        format!("hello x{MIDDLE}good bye\n{begin}\n{lines}…"),
    ];
    // The end line, cut at every place from its first hyphen to its last: alone, indented, in a
    // diff, quoted and inside a JSON text.
    let whole = bodies.len();
    for before in [
        "\n", "\n    ", "\n\t", "\n+", "\n-  ", "\n> ", "\n> > ", "\\n  ", "\\n\\t",
    ] {
        let lines = lines.replace('\n', before);
        let cuts = (1..=end.len()).map(|at| &end[..at]);
        bodies.extend(cuts.map(|end| format!("hello x{MIDDLE}{lines}{before}{end}…")));
    }
    let mut fixture = Fixture::new();
    for body in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    // The end line of something else is only text.
    let other = format!("hello x{MIDDLE}a plain word\n-----END CERTIFICATE-----\ngood bye");
    fixture.event(OPEN, "user-prompt", "", &other);
    // With no work folder, whose form with hyphens could start at the ones of the key.
    let policy = policy(&[]).replace("['/corp']", "[]");
    let records = records(&fixture.open(Rules::from_toml(&policy).unwrap()));
    assert_eq!(records.len(), bodies.len() + 1);
    for record in &records {
        let body = &record.body;
        assert!(
            body.contains("hello") && !body.contains("keyline"),
            "{body}"
        );
    }
    let kept = records.iter().filter(|record| record.body.contains("bye"));
    // Neither has the body whose key is still open at the cut: its next line goes too.
    assert_eq!(kept.count(), whole);
    assert!(records.last().unwrap().body.contains("plain word"));
}

#[test]
fn text_with_dashes_goes_only_between_two_cuts_and_leaves_a_mark() {
    let mut fixture = Fixture::new();
    let text = "useful text\nname | age\n-----";
    let bodies = [
        // Before the text, after it and on both sides.
        (
            format!("hi x{MIDDLE}q {text}"),
            format!("hi {MIDDLE} {text}"),
        ),
        (
            format!("hi x{MIDDLE}q {text} 10 ROWS"),
            format!("hi {MIDDLE} {text} 10 ROWS"),
        ),
        (
            format!("{text}{MIDDLE}q end"),
            format!("useful text\nname | age\n{MIDDLE} end"),
        ),
        (
            format!("hi x{MIDDLE}q {text}…"),
            format!("hi {MIDDLE}{MARK}…"),
        ),
        // Fewer hyphens are the start of an end line only when they are the whole line.
        (
            format!("hi x{MIDDLE}q useful text\n--…"),
            format!("hi {MIDDLE}{MARK}…"),
        ),
        (
            format!("hi x{MIDDLE}q useful text\n- one --…"),
            format!("hi {MIDDLE} useful text\n- one …"),
        ),
        // A list and a table are not a prefix.
        (
            format!("hi x{MIDDLE}q useful text\n  - one\n  - two --…"),
            format!("hi {MIDDLE} useful text\n  - one\n  - two …"),
        ),
        (
            format!("hi x{MIDDLE}q name | age\n| --- | --…"),
            format!("hi {MIDDLE} name | age\n| --- | …"),
        ),
        (
            format!("hi x{MIDDLE}q name | age\n|--…"),
            format!("hi {MIDDLE} name | age\n…"),
        ),
        (
            format!("useful text\n--{MIDDLE}q end"),
            format!("useful text\n{MIDDLE} end"),
        ),
        // A secret that touches a cut leaves its mark too.
        (
            format!("password=hunter2{MIDDLE}password=hunter2 end"),
            format!("{MARK}{MIDDLE}{MARK} end"),
        ),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    // With no work folder, whose form with hyphens could start at the dashes.
    let policy = policy(&[]).replace("['/corp']", "[]");
    let records = records(&fixture.open(Rules::from_toml(&policy).unwrap()));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_secret_of_many_words_split_by_a_cut_takes_the_rest_of_its_line() {
    let mut fixture = Fixture::new();
    let bodies = [
        (
            format!("password=\"alpha1 bravo2{MIDDLE}harlie3 delta4 echo5\" bye"),
            format!("{MARK}{MIDDLE}"),
        ),
        (
            format!("Cookie: a=alpha1; b=bra{MIDDLE}vo2; sid=delta4; t=echo5"),
            format!("Cookie: {MARK}{MIDDLE}"),
        ),
        // Only the first line, and the line may have another cut.
        (
            format!("password=\"alpha1 bravo2{MIDDLE}harlie3 delta4\"\nnext line"),
            format!("{MARK}{MIDDLE}\nnext line"),
        ),
        (
            format!("password=\"alpha1 b{MIDDLE}c delta4 e{MIDDLE}f golf7\"\nnext line"),
            format!("{MARK}{MIDDLE}{MIDDLE}\nnext line"),
        ),
        // The value ended before the cut, or has one word.
        (
            format!("password=\"alpha1 bravo2\" and{MIDDLE}so on it goes"),
            format!("password=\"{MARK}\" {MIDDLE} on it goes"),
        ),
        (
            format!("password=alpha1{MIDDLE}bravo2 stays"),
            format!("{MARK}{MIDDLE} stays"),
        ),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    let records = records(&fixture.open(rules(&[])));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_cut_before_the_value_starts_takes_the_rest_of_its_line() {
    // `|` is the cut.
    let bodies = [
        // Right after the separator, and inside or right after the opening quote.
        ("password=|\"alpha1 bravo2 charlie3 delta4\"", "|"),
        ("password=|alpha1 bravo2\nnext line", "|\nnext line"),
        ("password:| alpha1 bravo2", "|"),
        ("password=\"\"|\"alpha1 bravo2\"\"\"", "|"),
        ("password=\\|\"alpha1 bravo2\\\"", "[redacted]|"),
        ("password=r#|\"alpha1 bravo2\"#", "[redacted]|"),
        ("password=\"|alpha1 bravo2\"", "|"),
        ("run --password| alpha1 bravo2", "run |"),
        // Inside the name and right after it.
        ("passw|ord=\"alpha1 bravo2 charlie3\"", "|"),
        ("\"passw|ord\": \"alpha1 bravo2 charlie3\"", "|"),
        ("password|=\"alpha1 bravo2 charlie3\"", "|"),
        // Inside the word of a scheme and right after it.
        (
            "Authorization: D|igest username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: Dig|est username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: Dig| username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: AWS4-HM|AC-SHA256 Credential=a1, Signature=b2",
            "Authorization: [redacted]|[redacted]",
        ),
        (
            "Authorization: Digest| username=\"u1\", response=\"feedbeef99\"",
            "Authorization: [redacted]|",
        ),
        (
            "Authorization: Bearer| abcdefgh12345678ijkl",
            "Authorization: |",
        ),
        (
            "Authorization: Bea|rer abcdefgh12345678ijkl",
            "Authorization: |",
        ),
        ("Authorization:| Bearer abcdefgh12345678ijkl", "|[redacted]"),
        ("sent Bearer| abcdefgh12345678ijkl", "sent |"),
        ("sent Bea|rer abcdefgh12345678ijkl", "sent |"),
        // A field that is whole after the cut takes only itself.
        (
            "Done. |password=\"demo blue\" build passed",
            "Done. |[redacted] build passed",
        ),
        (
            "Done. |password: \"demo blue\" build passed",
            "Done. | \"[redacted]\" build passed",
        ),
        (
            "Done. |run password=\"demo blue\" build passed",
            "Done. | password=\"[redacted]\" build passed",
        ),
        (
            "Done. |password=\"demo blue build passed",
            "Done. |[redacted]",
        ),
        // One that goes on from the text before the cut still takes the line.
        (
            "pass|word: \"password='demo blue' build\" passed",
            "|[redacted]",
        ),
        (
            "password=|password=\"demo blue\" build passed",
            "|[redacted]",
        ),
        // Text that is no secret stays.
        (
            "the steps are the following:| build the crate",
            "the steps are the | build the crate",
        ),
        ("the steps are:|build the crate", "the steps | the crate"),
        ("let total =| first + second", "let total | first + second"),
        ("let total=|first + second", "let | + second"),
        (
            "the title: \"|some long text\" here",
            "the title: | long text\" here",
        ),
        (
            "the ti|tle: \"some long text\" here",
            "the | \"some long text\" here",
        ),
        (
            "this is what is to be| carried on",
            "this is what is to | carried on",
        ),
        ("it was a basic| course on it", "it was a | course on it"),
        ("the digest| of the file", "the | of the file"),
        (
            "the password is ask|ed at the start",
            "the password is | at the start",
        ),
        // So does what follows the name of a secret alone, which may be the end of a sentence.
        (
            "I forgot my password| and asked for help",
            "I forgot my | and asked for help",
        ),
        (
            "the page sets no cookie| on the first visit",
            "the page sets no | on the first visit",
        ),
        (
            "each call spends one token| of the budget",
            "each call spends one | of the budget",
        ),
        (
            "it is an open secret| in the team",
            "it is an open | in the team",
        ),
        (
            "Password| rules are in the guide",
            "| rules are in the guide",
        ),
        // So does what follows a value that ended or that has one word.
        ("password=\"alpha1\"| and so on", "[redacted]| and so on"),
        ("password=d|elta4 stays", "[redacted]| stays"),
    ];
    let mut fixture = Fixture::new();
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", &body.replace('|', MIDDLE));
    }
    let records = records(&fixture.open(rules(&[])));
    assert_eq!(records.len(), bodies.len());
    let mut wrong = Vec::new();
    for ((body, expected), record) in bodies.iter().zip(&records) {
        let found = record.body.replace(MIDDLE, "|");
        if found != *expected {
            wrong.push((body, expected, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_work_folder_split_by_a_cut_is_still_cited() {
    let folders = (
        "work_folders = ['/corp']",
        "work_folders = ['/corp/big app', 'C:\\work\\app']",
    );
    let cited = [
        "see /corp/bi…".to_owned(),
        "see /corp/big a…".to_owned(),
        "see /corp…".to_owned(),
        "see C:\\wor…".to_owned(),
        "{\"path\":\"c:\\\\work\\\\a…".to_owned(),
        "line\\n/mnt/c/wo…".to_owned(),
        "see /mn…".to_owned(),
        "see C--work-a…".to_owned(),
        "see /mnt/ho…".to_owned(),
        "see /mnt/host/…".to_owned(),
        "see -mnt-hos…".to_owned(),
        "see /mnt/host/c/wo…".to_owned(),
        format!("see{MIDDLE}st/c/work/app/src and more"),
        format!("see /corp/b{MIDDLE}ig other"),
        format!("see{MIDDLE}rp/big app/src and more"),
        format!("see{MIDDLE}ork\\app\\src and more"),
        format!("see{MIDDLE}rk-app and more"),
        format!("see{MIDDLE}/corp/bi…"),
        "see \\u002fcorp\\u002f…".to_owned(),
        "see \\\\u002fcorp\\\\u002fbig\\\\u0020…".to_owned(),
        format!("see{MIDDLE}\\u002fbig app and more"),
        format!("see{MIDDLE}\\u0070/big app and more"),
    ];
    let kept = [
        "see /corporate…".to_owned(),
        "see src/co…".to_owned(),
        "see /mnt/hosting…".to_owned(),
        "see /dev/alpha…".to_owned(),
        "see /corp/bi… there".to_owned(),
        format!("see /dev{MIDDLE}rp/big apple"),
        format!("one{MIDDLE}two"),
    ];
    let mut fixture = Fixture::new();
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    fixture.event(OPEN, "user-prompt", &cited[0], "");
    let base = policy(&[]).replace(folders.0, folders.1);
    let source = fixture.open(Rules::from_toml(&base).unwrap());
    let records = records(&source);
    let found: Vec<_> = records.iter().map(|record| record.body.as_str()).collect();
    let expected = [
        "see …",
        "see …",
        "see …",
        "see …",
        kept[4].as_str(),
        &format!("see {MIDDLE} apple"),
        MIDDLE,
    ];
    assert_eq!(found, expected);
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64 + 1;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    // The choice of the policy about cited folders still applies.
    let off = base.replace("drop_mentions = true", "drop_mentions = false");
    let source = fixture.open(Rules::from_toml(&off).unwrap());
    assert!(left_out(&source.plan().unwrap()).is_empty());
}

#[test]
fn work_folders_that_share_a_start_leave_out_only_what_touches_them() {
    let marks = ["…".to_owned(), format!("{MIDDLE}and more")];
    for (folders, cited) in [
        (
            ["C:/work/acme", "C:/work/acme-api"],
            ["C:\\work\\ac", "/mnt/c/work/acme-a", "C--work-acme-a"],
        ),
        (["/corp", "/corp/app"], ["/cor", "/corp/a", "-corp-a"]),
    ] {
        let mut fixture = Fixture::new();
        for mark in &marks {
            for text in cited {
                fixture.event(OPEN, "user-prompt", "", &format!("see {text}{mark}"));
            }
            for text in ["a plain text", "see /dev/alpha", "acme and corp."] {
                fixture.event(OPEN, "user-prompt", "", &format!("{text}{mark}"));
            }
        }
        // The end of the longer folder, whose start is the other one.
        let (short, long) = (folders[0], folders[1]);
        let end = &long[short.len()..];
        fixture.event(OPEN, "user-prompt", "", &format!("see{MIDDLE}{end}/src"));
        let list = format!("['{short}', '{long}']");
        let policy = policy(&[]).replace("['/corp']", &list);
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        assert_eq!(records(&source).len(), 6, "{list}");
        let reasons = left_out(&source.plan().unwrap());
        assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 7)]));
    }
}

#[test]
fn an_escape_split_by_a_cut_does_not_hide_a_work_folder() {
    let mut fixture = Fixture::new();
    let cited = [
        "see \\u002fcorp\\u002fbig\\u00…".to_owned(),
        "see /corp/big\\…".to_owned(),
        "see /corp/big\\\\u…".to_owned(),
        format!("see{MIDDLE}u0020app and more"),
        format!("see{MIDDLE}20app and more"),
        format!("see{MIDDLE}fbig\\u0020app and more"),
    ];
    let kept = [
        "see /dev/big\\u00…".to_owned(),
        format!("see{MIDDLE}20 apps and more"),
    ];
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    let policy = policy(&[]).replace("['/corp']", "['/corp/big app']");
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    assert_eq!(records(&source).len(), kept.len());
}

#[test]
fn a_surrogate_pair_split_by_a_cut_does_not_hide_a_work_folder() {
    let mut fixture = Fixture::new();
    let cited = [
        "see /corp/a\\ud83d…".to_owned(),
        "see /corp/a\\\\uD83D…".to_owned(),
        "see /corp/a\\ud83d\\ude…".to_owned(),
        format!("see{MIDDLE}\\ude00b and more"),
        format!("see{MIDDLE}\\\\uDE00b and more"),
        format!("see{MIDDLE}3d\\ude00b and more"),
    ];
    let kept = [
        "see /dev/a\\ud83d…".to_owned(),
        format!("see{MIDDLE}\\ude00x and more"),
    ];
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    let policy = policy(&[]).replace("['/corp']", "['/corp/a\u{1f600}b']");
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    assert_eq!(records(&source).len(), kept.len());
}

#[test]
fn the_text_left_out_near_a_cut_does_not_make_a_citation() {
    let mut fixture = Fixture::new();
    // For some of these lengths, what is read starts or ends in the middle of a word. The letter
    // goes on in the name of the folder, so that the piece is read.
    let lengths = 200..300;
    for length in lengths.clone() {
        let before = format!("see /dev/corp/{}…", "r".repeat(length));
        let after = format!("one{MIDDLE}{} /corporate", "r".repeat(length));
        fixture.event(OPEN, "user-prompt", "", &before);
        fixture.event(OPEN, "user-prompt", "", &after);
    }
    let records = records(&fixture.open(rules(&[])));
    assert_eq!(records.len(), 2 * lengths.len());
}

#[test]
fn a_long_work_folder_split_by_a_cut_is_still_cited() {
    let long = format!("/corp/{}", "long name/".repeat(60));
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", &format!("see {}…", &long[..590]));
    let end = &long[10..];
    fixture.event(
        OPEN,
        "user-prompt",
        "",
        &format!("see{MIDDLE}{end} and more"),
    );
    let policy = policy(&[]).replace("'/corp'", &format!("'{long}'"));
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 2)]));

    // Letters outside ASCII take six bytes as an escape, and one more inside another text.
    let long = format!("/corp/{}", "\u{43f}".repeat(120));
    let policy = self::policy(&[]).replace("'/corp'", &format!("'{long}'"));
    for escape in ["\\u043f", "\\\\u043f"] {
        let mut fixture = Fixture::new();
        let half = escape.repeat(119);
        fixture.event(OPEN, "user-prompt", "", &format!("see /corp/{half}…"));
        let end = format!("see{MIDDLE}rp/{half}{escape} and more");
        fixture.event(OPEN, "user-prompt", "", &end);
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let reasons = left_out(&source.plan().unwrap());
        assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 2)]));
    }
}

#[test]
fn the_case_of_a_drive_follows_the_policy_on_every_system() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "text");
    fixture.run("UPDATE sessions SET cwd = 'C:\\Dev\\mono\\app'");
    fixture.project_folder(1, "c:/Dev/mono".to_owned());
    let policy = policy(&[]).replace("['/dev']", "['C:/Dev/mono/app']");
    let exact = policy.replace("case_sensitive = false", "case_sensitive = true");
    assert_ne!(exact, policy);
    for (policy, reason) in [(policy, None), (exact, Some(LeftOut::FolderNotAllowed))] {
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let expected: BTreeMap<_, _> = reason.map(|reason| (reason, 1)).into_iter().collect();
        assert_eq!(left_out(&source.plan().unwrap()), expected);
    }
}

#[test]
fn a_file_without_a_column_of_any_query_is_refused_when_it_opens() {
    for (table, column) in [
        ("workspaces", "id"),
        ("workspaces", "name"),
        ("projects", "id"),
        ("projects", "workspace_id"),
        ("projects", "name"),
        ("projects", "repo_path"),
        ("observations", "project_id"),
    ] {
        let fixture = Fixture::new();
        fixture.run(&format!(
            "ALTER TABLE {table} RENAME COLUMN {column} TO gone"
        ));
        assert_eq!(
            fixture.refusal(),
            ImportError::NotASource,
            "{table}.{column}"
        );
    }
}

#[test]
fn the_file_of_a_tool_is_judged_when_the_source_has_its_path() {
    let mut fixture = Fixture::new();
    for body in ["corp/a.rs", "app/a.rs", "", "none", "secret/a.rs"] {
        fixture.event(OPEN, "post-tool-use", "shell", body);
    }
    fixture.event_at(
        2,
        OPEN,
        "post-tool-use",
        JANUARY,
        "shell",
        "app/secret/a.rs",
    );
    fixture.project_folder(2, "/dev".to_owned());
    let policy = policy(&[]).replace(
        "['/corp']",
        "['/dev/alpha/corp', '/dev/app/secret', '/dev/secret']",
    );
    let count = || records(&fixture.open(Rules::from_toml(&policy).unwrap())).len();
    assert_eq!(count(), 6);
    fixture.run(
        "ALTER TABLE observations ADD COLUMN file_path TEXT;
         UPDATE observations SET file_path = body WHERE body <> 'none';",
    );
    assert_eq!(count(), 3);
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    assert_eq!(reasons, BTreeMap::from([(LeftOut::WorkFolder, 3)]));
}

#[test]
fn the_path_of_a_file_is_judged_whole() {
    const ANY: Option<&str> = None;
    let beta = Some("/dev/beta");
    let cases = [
        // An absolute path needs no folder.
        (NO_FOLDER, ANY, "/corp/a.rs", false),
        (NO_FOLDER, ANY, "D:\\work\\a.rs", false),
        (NO_FOLDER, ANY, "d:/work/a.rs", false),
        (NO_FOLDER, ANY, "/d/work/a.rs", false),
        (NO_FOLDER, ANY, "/mnt/d/work/a.rs", false),
        (NO_FOLDER, ANY, "/cygdrive/d/work/a.rs", false),
        (NO_FOLDER, beta, "/corp/a.rs", false),
        (NO_FOLDER, beta, "D:\\work\\a.rs", false),
        (NO_FOLDER, beta, "/d/work/a.rs", false),
        (NO_FOLDER, beta, "/mnt/d/work/a.rs", false),
        (NO_FOLDER, beta, "/cygdrive/d/work/a.rs", false),
        (OPEN, ANY, "D:\\work\\a.rs", false),
        // A relative one is never proven outside with `..`.
        (NO_FOLDER, ANY, "../a.rs", false),
        (NO_FOLDER, ANY, "src/../a.rs", false),
        (NO_FOLDER, beta, "src/../a.rs", false),
        // The folder of the project is compared without its last space.
        (NO_FOLDER, Some("/dev/mono "), "secret/a.rs", false),
        (NO_FOLDER, Some("/dev/mono "), "src/a.rs", true),
        (NO_FOLDER, ANY, "", true),
        (NO_FOLDER, ANY, "src/a.rs", true),
        (NO_FOLDER, ANY, "/dev/a.rs", true),
        (NO_FOLDER, ANY, "/corporate/a.rs", true),
        (NO_FOLDER, ANY, "D:\\dev\\a.rs", true),
        (NO_FOLDER, beta, "src/a.rs", true),
        (NO_FOLDER, beta, "/dev/beta/a.rs", true),
        (OPEN, ANY, "/dev/alpha/a.rs", true),
    ];
    let work = "['/corp', 'D:/work', '/dev/mono/secret']";
    let allowed = policy(&[KEEP]).replace("['/corp']", work);
    let mut wrong = Vec::new();
    for (session, project, file, comes_in) in cases {
        let mut fixture = Fixture::new();
        fixture.event(session, "post-tool-use", "shell", "text");
        fixture.run("ALTER TABLE observations ADD COLUMN file_path TEXT");
        let sql = "UPDATE observations SET file_path = ?1";
        fixture.connect().execute(sql, [file]).unwrap();
        fixture.project_folder(1, project.map(str::to_owned));
        let source = fixture.open(Rules::from_toml(&allowed).unwrap());
        let reason = (!comes_in).then_some((LeftOut::WorkFolder, 1));
        if left_out(&source.plan().unwrap()) != reason.into_iter().collect() {
            wrong.push((session, project, file, comes_in));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // Without a drive, the path starts at the one of a known folder, in any of its forms.
    let on_drive = [
        "D:/dev",
        "D:\\dev",
        "/d/dev",
        "/mnt/d/dev",
        "/cygdrive/d/dev",
    ];
    let mut cases = Vec::new();
    for dev in on_drive {
        let known = [
            (Some(dev), ANY),
            (ANY, Some(dev)),
            (Some("/dev"), Some(dev)),
        ];
        for (session, project) in known {
            cases.extend([
                ("D:/work", session, project, "/work/a.rs", false),
                ("D:/work", session, project, "\\work\\a.rs", false),
                ("D:/a", session, project, "/a/b.rs", false),
                ("D:/dev/secret", session, project, "/secret/a.rs", false),
                ("D:/work", session, project, "/dev/a.rs", true),
                ("D:/work", session, project, "/workshop/a.rs", true),
                ("D:/work", session, project, "D:/dev/a.rs", true),
                ("C:/work", session, project, "/work/a.rs", true),
            ]);
        }
    }
    cases.extend([
        // With no drive, only the path itself counts.
        ("D:/work", Some("/dev"), ANY, "/work/a.rs", true),
        ("/dev/secret", Some("/dev"), ANY, "/secret/a.rs", true),
        // Each known folder may be on another drive.
        (
            "C:/work",
            Some("D:/dev"),
            Some("C:/dev"),
            "/work/a.rs",
            false,
        ),
    ]);
    let any_folder = ("capture_mode = \"allow\"", "capture_mode = \"deny\"");
    let mut wrong = Vec::new();
    for (work, session, project, file, comes_in) in cases {
        let policy = policy(&[KEEP, any_folder]);
        let policy = policy.replace("['/corp']", &format!("['{work}']"));
        let policy = policy.replace("['/dev']", "[]");
        let mut fixture = Fixture::new();
        fixture.event(OPEN, "post-tool-use", "shell", "text");
        fixture.run("ALTER TABLE observations ADD COLUMN file_path TEXT");
        let connection = fixture.connect();
        let set = |sql, value: Option<&str>| connection.execute(sql, [value]).unwrap();
        set("UPDATE observations SET file_path = ?1", Some(file));
        set("UPDATE sessions SET cwd = ?1", session);
        fixture.project_folder(1, project.map(str::to_owned));
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let reason = (!comes_in).then_some((LeftOut::WorkFolder, 1));
        if left_out(&source.plan().unwrap()) != reason.into_iter().collect() {
            wrong.push((work, session, project, file, comes_in));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_session_in_an_allowed_part_of_its_project_comes_in() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", "text");
    let text = |work: &str| {
        let text = policy(&[]).replace("['/dev']", "['/dev/mono/app']");
        text.replace("work_folders = ['/corp']", work)
    };
    for (session, project, work, reason) in [
        ("/dev/mono/app", "/dev/mono", "/corp", None),
        ("/dev/mono/app/src", "/dev/mono/", "/corp", None),
        ("/dev/mono/app", "/dev/mono", "/dev/mono/other", None),
        (
            "/dev/mono/app",
            "/dev/mon",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
        (
            "/dev/mono/app",
            "/dev/other",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
        ("/dev/mono/app", "/corp", "/corp", Some(LeftOut::WorkFolder)),
        (
            "/dev/mono/app",
            "/corp/mono",
            "/corp",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono/app",
            "/dev/mono",
            "/dev/mono",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono/app",
            "/dev/mono",
            "/dev",
            Some(LeftOut::WorkFolder),
        ),
        (
            "/dev/mono",
            "/dev/mono",
            "/corp",
            Some(LeftOut::FolderNotAllowed),
        ),
    ] {
        fixture.project_folder(1, project.to_owned());
        let sql = "UPDATE sessions SET cwd = ?1";
        fixture.connect().execute(sql, [session]).unwrap();
        let policy = text(&format!("work_folders = ['{work}']"));
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let expected: BTreeMap<_, _> = reason.map(|reason| (reason, 1)).into_iter().collect();
        assert_eq!(
            left_out(&source.plan().unwrap()),
            expected,
            "{project} {work}"
        );
    }
}

#[test]
fn a_text_that_is_not_valid_is_the_first_reason() {
    let mut fixture = Fixture::new();
    for kind in ["pre-tool-use", "stop", "session-end"] {
        fixture.event(OPEN, kind, "", "");
        fixture.event(OPEN, kind, "", "not Unicode");
    }
    fixture.run("UPDATE observations SET body = CAST(x'ff' AS TEXT) WHERE body = 'not Unicode'");
    let events = (
        "events = [\"start\", \"prompt\", \"tool\", \"failure\", \"stop\", \"end\"]",
        "events = [\"stop\"]",
    );
    let left_out = left_out(&fixture.open(rules(&[events])).plan().unwrap());
    let expected = [
        (LeftOut::Unreadable, 3),
        (LeftOut::KindUnknown, 1),
        (LeftOut::KindOff, 1),
    ];
    assert_eq!(left_out, BTreeMap::from(expected));
}

#[test]
fn a_secret_never_comes_out() {
    let mut fixture = Fixture::new();
    let secret = "hunter2".repeat(3);
    let text = format!("password={secret}");
    fixture.event(OPEN, "user-prompt", &text, &format!("run {text} now"));
    fixture.event(NO_FOLDER, "stop", &text, &text);
    // The policy may switch redaction off for new events, not for imported ones.
    for changes in [vec![KEEP], vec![KEEP, ("redact = true", "redact = false")]] {
        let records = records(&fixture.open(rules(&changes)));
        assert_eq!(records.len(), 2);
        for record in &records {
            for text in [&record.title, &record.body] {
                assert!(!text.contains(&secret) && text.contains(MARK));
            }
        }
    }
}

#[test]
fn the_body_is_cut_and_the_text_of_the_assistant_is_optional() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", &"é".repeat(200));
    fixture.event(OPEN, "stop", "answer", "answer");
    let changes = [
        ("max_body_bytes = 16384", "max_body_bytes = 257"),
        ("assistant = true", "assistant = false"),
    ];
    let records = records(&fixture.open(rules(&changes)));
    assert_eq!(records[0].body.len(), 256);
    let answer = (records[1].title.as_str(), records[1].body.as_str());
    assert_eq!(answer, ("", ""));
}

#[test]
fn every_event_is_counted_even_without_its_session_or_project() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "stop", "", "");
    fixture.event(99, "stop", "", "");
    fixture.event_at(7, OPEN, "stop", JANUARY, "", "");
    fixture.event_at(1, OPEN, "stop", "yesterday".to_owned(), "", "");
    fixture.event(OPEN, "stop", "", "short id");
    fixture.event(OPEN, "stop", "", "not Unicode");
    fixture.run(
        "UPDATE observations SET id = x'01' WHERE body = 'short id';
         UPDATE observations SET body = CAST(x'ff' AS TEXT) WHERE body = 'not Unicode';",
    );
    let plan = fixture.open(rules(&[])).plan().unwrap();
    let alpha = project(&plan, "alpha");
    assert_eq!((alpha.read, alpha.incoming_total()), (5, 1));
    assert_eq!(alpha.left_out, BTreeMap::from([(LeftOut::Unreadable, 4)]));
    let unknown = plan.iter().find(|plan| plan.project.is_none());
    assert_eq!(unknown.unwrap().read, 1);
}

#[test]
fn the_events_at_both_ends_of_the_rowid_range_are_read() {
    let mut fixture = Fixture::new();
    for body in ["first", "middle", "last"] {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    fixture.run(
        "UPDATE observations SET rowid = -9223372036854775808 WHERE body = 'first';
         UPDATE observations SET rowid = 9223372036854775807 WHERE body = 'last';",
    );
    for rows in [1, 500] {
        let settings = Settings {
            page_rows: NonZeroU32::new(rows).unwrap(),
            ..Settings::default()
        };
        let source = Source::open(&fixture.path, rules(&[]), &settings).unwrap();
        let plan = source.plan().unwrap();
        assert_eq!(project(&plan, "alpha").read, 3);
        let bodies: Vec<_> = records(&source).into_iter().map(|r| r.body).collect();
        assert_eq!(bodies, ["first", "middle", "last"]);
    }
}

#[test]
fn two_reads_and_any_page_size_give_the_same_answer() {
    let mut fixture = Fixture::new();
    for number in 0..25 {
        let session = [OPEN, CORP, CODEX, NO_FOLDER][number % 4];
        fixture.event(session, "user-prompt", "", &format!("event {number}"));
    }
    let whole = fixture.open(rules(&[]));
    let (plan, all) = (whole.plan().unwrap(), records(&whole));
    assert_eq!(all.len(), 13);
    assert!(records(&whole) == all && whole.plan().unwrap() == plan);
    for rows in [1, 4, 25] {
        let settings = Settings {
            page_rows: NonZeroU32::new(rows).unwrap(),
            ..Settings::default()
        };
        let paged = Source::open(&fixture.path, rules(&[]), &settings).unwrap();
        assert!(paged.plan().unwrap() == plan);
        let pages: Vec<_> = paged.records().map(Result::unwrap).collect();
        let sizes = pages.iter().map(Vec::len);
        assert!(
            sizes
                .clone()
                .all(|size| (1..=rows as usize).contains(&size))
        );
        assert!(pages.concat() == all);
    }
}

#[test]
fn an_unknown_version_is_refused_and_the_accepted_ones_are_a_parameter() {
    let fixture = Fixture::new();
    fixture.run("INSERT INTO refinery_schema_history VALUES (130, 'next')");
    assert_eq!(fixture.refusal(), ImportError::UnknownVersion(130));
    let settings = Settings {
        versions: 130..=130,
        ..Settings::default()
    };
    assert!(Source::open(&fixture.path, rules(&[]), &settings).is_ok());
}

#[test]
fn a_file_with_a_log_beside_it_is_refused() {
    let fixture = Fixture::new();
    let live = fixture.connect();
    let mode: String = live
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    live.execute("INSERT INTO workspaces VALUES (x'02', 'other')", [])
        .unwrap();
    assert_eq!(fixture.refusal(), ImportError::LiveLog);
    // Closed, the log goes into the file, which still says it uses one.
    drop(live);
    fixture.open(rules(&[])).plan().unwrap();
    fs::write(fixture.folder.join("source.db-journal"), "").unwrap();
    assert_eq!(fixture.refusal(), ImportError::LiveLog);
}

#[cfg(unix)]
#[test]
fn a_link_does_not_hide_the_log() {
    let fixture = Fixture::new();
    let link = fixture.folder.join("link.db");
    std::os::unix::fs::symlink(&fixture.path, &link).unwrap();
    fs::write(fixture.folder.join("source.db-wal"), "").unwrap();
    let refused = Source::open(&link, rules(&[]), &Settings::default());
    assert_eq!(error(refused), ImportError::LiveLog);
}

#[test]
fn a_damaged_or_foreign_file_is_refused() {
    let mut fixture = Fixture::new();
    for _ in 0..50 {
        fixture.event(OPEN, "user-prompt", "", &"text ".repeat(400));
    }
    let whole = fs::read(&fixture.path).unwrap();
    let half = whole.len() / 2;
    fs::write(&fixture.path, &whole[..half]).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Damaged);

    let mut altered = whole.clone();
    altered[half..half + 8192].fill(0xff);
    fs::write(&fixture.path, altered).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Damaged);

    fs::write(&fixture.path, "text ".repeat(1000)).unwrap();
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::write(&fixture.path, "").unwrap();
    assert_eq!(fixture.refusal(), ImportError::NotASource);

    fs::write(&fixture.path, &whole).unwrap();
    fixture.run("ALTER TABLE sessions RENAME TO kept");
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::write(&fixture.path, &whole).unwrap();
    fixture.run("ALTER TABLE observations RENAME COLUMN body TO content");
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::remove_file(&fixture.path).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Unavailable);
}

#[test]
fn the_source_stays_as_it_was() {
    let mut fixture = Fixture::new();
    fixture.run("PRAGMA journal_mode = WAL");
    fixture.event(OPEN, "user-prompt", "", "text");
    let (digest, files) = (fixture.digest(), fixture.files());
    let source = fixture.open(rules(&[]));
    source.plan().unwrap();
    assert_eq!(records(&source).len(), 1);
    assert_eq!(fixture.files(), files);
    drop(source);
    assert!(fixture.digest() == digest);
    assert_eq!(fixture.files(), files);
}

#[test]
fn names_that_show_a_folder_and_debug_carry_no_content() {
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "marker-title", "marker-body");
    for name in ["/dev/marker", "C:\\marker", "-corp-marker"] {
        fixture
            .connect()
            .execute("UPDATE projects SET name = ?1", [name])
            .unwrap();
        for changes in [
            vec![],
            vec![("enabled = true", "enabled = false")],
            vec![("drop_mentions = true", "drop_mentions = false")],
        ] {
            let plan = fixture.open(rules(&changes)).plan().unwrap();
            assert_eq!(plan[0].project, None);
        }
    }
    fixture.run("UPDATE projects SET name = 'marker-name'");
    let source = fixture.open(rules(&[]));
    let plan = source.plan().unwrap();
    assert_eq!(plan[0].project.as_deref(), Some("marker-name"));
    let debug = format!("{plan:?} {:?}", records(&source));
    for content in ["marker", "alpha", "/dev", "default"] {
        assert!(!debug.contains(content), "{debug}");
    }
    let invalid = policy(&[]).replace("'/corp'", "'marker'");
    assert_eq!(
        error(Rules::from_toml(&invalid)),
        ImportError::InvalidPolicy
    );
}
