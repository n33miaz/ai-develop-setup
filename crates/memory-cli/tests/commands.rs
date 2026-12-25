//! The commands of the owner over a synthetic store: exit code, text and `--json`.

mod support;

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ads_core::memory_layers::CaptureEvent;
use ads_memory::store::Record;
use ads_memory_cli::commands::{
    BAD_ARGUMENT, DONE, FAILED, JSON_VERSION, REFUSED, Report, delete, export, search,
};
use ads_memory_cli::hook::{Outcome, Setup};
use ads_private_dir::ControlDir;
use rusqlite::Connection;
use serde_json::Value;
use support::*;

type Command = fn(&Setup<'_>, &[OsString], i64) -> Result<Report, Report>;

const COMMANDS: [(&str, Command); 3] = [
    ("search", search::answer),
    ("export", export::answer),
    ("delete", delete::answer),
];
/// Absolute on every system; never written.
const TARGET: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/none.jsonl");
const DAY: i64 = 86_400_000;
const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as i64
}

/// Exit code and what is shown.
fn call(fixture: &Fixture, command: Command, args: &[&str]) -> (u8, String) {
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    match command(&setup, &args, now()) {
        Ok(answer) => (answer.code, answer.text),
        Err(failure) => (failure.code, failure.text),
    }
}

fn json(fixture: &Fixture, command: Command, args: &[&str]) -> (u8, Value) {
    let (code, output) = call(fixture, command, &[args, &["--json"]].concat());
    let value: Value = serde_json::from_str(&output).unwrap_or_else(|_| panic!("{output}"));
    let named = COMMANDS
        .iter()
        .find(|(_, known)| *known as usize == command as usize);
    assert_eq!(value["version"], JSON_VERSION);
    assert_eq!(value["command"], named.unwrap().0);
    (code, value)
}

/// A store with one prompt in `session-1`.
fn fixture(policy: &str) -> Fixture {
    let fixture = Fixture::new(&format!("{ISOLATION}{QUICK}{policy}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    fixture
}

fn old(id: &str, days: i64) -> Record {
    Record {
        id: id.into(),
        session: format!("session-{id}"),
        tool: "codex".into(),
        kind: CaptureEvent::Tool,
        time_ms: now() - days * DAY,
        imported: false,
        folder: Some("C:/dev/other".into()),
        title: "title".into(),
        body: format!("{SENTINEL} {id}"),
    }
}

/// Leaves an event of `session-1` waiting, as a hook does while the store is busy.
fn wait_with(fixture: &Fixture, text: &str) {
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, text)), Outcome::Spooled);
    other.execute_batch("ROLLBACK").unwrap();
}

fn exports(fixture: &Fixture) -> PathBuf {
    let folder = fixture.root.join("exports");
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
}

#[test]
fn a_bad_argument_exits_2_with_the_usage_and_without_echoing_it() {
    let fixture = fixture("");
    let target = exports(&fixture).join("out.jsonl");
    let target = target.to_str().unwrap();
    let period = "2026-01-01";
    let cases: [(Command, &[&str]); 19] = [
        (search::answer, &[]),
        (search::answer, &["word", "--unknown-heron", "x"]),
        (search::answer, &["word", "--limit", "heron"]),
        (search::answer, &["word", "--limit", "0"]),
        (search::answer, &["word", "--time-limit-ms", "60001"]),
        (search::answer, &["word", "--kind", "heron"]),
        (search::answer, &["word", "--from", "heron"]),
        (search::answer, &["word", "--folder", "heron"]),
        (search::answer, &["word", "--after", "heron"]),
        (search::answer, &["word", "--tool"]),
        (search::answer, &["word", "--tool", "a", "--tool", "b"]),
        (export::answer, &[]),
        (export::answer, &["--to", "heron.jsonl"]),
        (export::answer, &["--to", target, "heron"]),
        (delete::answer, &[]),
        (delete::answer, &["--session", "a", "--folder", FOLDER]),
        (delete::answer, &["--from", period]),
        (delete::answer, &["--from", period, "--until", period]),
        (delete::answer, &["--folder", "heron"]),
    ];
    for (command, args) in cases {
        let (code, message) = call(&fixture, command, args);
        assert_eq!(code, BAD_ARGUMENT, "{args:?} {message}");
        assert!(message.contains("usage: ads-memory "), "{args:?} {message}");
        assert!(!message.contains("heron"), "{args:?} {message}");
    }
    assert!(!PathBuf::from(target).exists());
    assert_eq!(fixture.stored().len(), 1);
}

#[test]
fn without_a_store_nothing_is_created() {
    let fixture = Fixture::new(ISOLATION);
    for (name, command) in COMMANDS {
        let args: &[&str] = match name {
            "search" => &["word"],
            "export" => &["--to", TARGET],
            _ => &["--session", "session-1"],
        };
        let (code, message) = call(&fixture, command, args);
        assert_eq!(code, FAILED, "{name}");
        assert!(message.contains("nothing is recorded yet"), "{message}");
    }
    assert!(!fixture.database().exists());
    assert!(fixture.vault.key.lock().unwrap().is_none());
}

#[test]
fn a_store_that_does_not_open_exits_3_without_changing_it() {
    let mut fixture = fixture("");
    let before = fs::read(fixture.database()).unwrap();
    let args = |name| -> &[&str] {
        match name {
            "search" => &["word"],
            "export" => &["--to", TARGET],
            _ => &["--session", "session-1"],
        }
    };
    *fixture.vault.key.lock().unwrap() = Some(vec![9; 32]);
    for (name, command) in COMMANDS {
        let (code, message) = call(&fixture, command, args(name));
        assert_eq!(code, FAILED, "{name}");
        assert!(message.contains("key does not open"), "{message}");
    }
    fixture.vault.broken = true;
    for (name, command) in COMMANDS {
        let (code, message) = call(&fixture, command, args(name));
        assert_eq!(code, FAILED, "{name}");
        assert!(message.contains("vault"), "{message}");
    }
    assert_eq!(fs::read(fixture.database()).unwrap(), before);
}

#[test]
fn commands_work_with_the_recorder_off() {
    let fixture = fixture("");
    let file = fixture.home.join(ads_memory_cli::hook::POLICY_FILE);
    let on = fs::read_to_string(&file).unwrap();
    fs::write(&file, on.replace("enabled = true", "enabled = false")).unwrap();
    let (code, found) = json(&fixture, search::answer, &["sentinel"]);
    assert_eq!(
        (code, found["sessions"].as_array().unwrap().len()),
        (DONE, 1)
    );
}

#[test]
fn search_shows_sessions_and_filters_them() {
    let fixture = fixture("");
    fixture.store().write(&[old("a", 10)]).unwrap();
    let (code, text) = call(&fixture, search::answer, &["HERON", "phrase"]);
    assert_eq!(code, DONE);
    for part in ["session-1", "session-a", "claude", FOLDER, SENTINEL] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("--after"), "{text}");

    let day = &now_text(-9);
    let filters: [(&[&str], &[&str]); 8] = [
        (&[], &["session-1", "session-a"]),
        (&["--folder", r"c:\DEV\app\"], &["session-1"]),
        (&["--tool", "codex"], &["session-a"]),
        (&["--kind", "prompt"], &["session-1"]),
        (&["--session", "session-a"], &["session-a"]),
        (&["--from", day], &["session-1"]),
        (&["--until", day], &["session-a"]),
        (&["--session", "none"], &[]),
    ];
    for (filter, expected) in filters {
        let (code, found) = json(&fixture, search::answer, &[&["heron"], filter].concat());
        let found = found["sessions"].as_array().unwrap().iter();
        let found: Vec<_> = found.map(|hit| hit["session"].as_str().unwrap()).collect();
        assert_eq!((code, &found[..]), (DONE, expected), "{filter:?}");
    }
    let (code, text) = call(&fixture, search::answer, &["absent"]);
    assert_eq!(code, DONE);
    assert!(text.contains("No session found"), "{text}");
}

/// The day `days` from now, as an option takes it.
fn now_text(days: i64) -> String {
    let day = time::OffsetDateTime::now_utc().date() + time::Duration::days(days);
    day.to_string()
}

#[test]
fn a_search_that_stopped_says_so_and_continues_in_another_call() {
    let fixture = fixture("[search]\nlimit = 2\n");
    let events: Vec<_> = (0..5).map(|n| old(&format!("n{n}"), n + 1)).collect();
    fixture.store().write(&events).unwrap();
    let (_, text) = call(&fixture, search::answer, &["heron"]);
    assert!(text.contains("--after "), "{text}");
    assert!(text.contains("not examined"), "{text}");

    let (mut seen, mut after) = (Vec::new(), None::<String>);
    loop {
        let mut args = vec!["heron"];
        if let Some(after) = &after {
            args.extend(["--after", after]);
        }
        let (code, found) = json(&fixture, search::answer, &args);
        assert_eq!(code, DONE);
        for hit in found["sessions"].as_array().unwrap() {
            seen.push(hit["session"].as_str().unwrap().to_owned());
        }
        assert_eq!(found["complete"], found["after"].is_null());
        match found["after"].as_str() {
            Some(next) => {
                let safe = |c: char| c.is_ascii_alphanumeric() || "+-_.:".contains(c);
                assert!(next.chars().all(safe), "{next}");
                after = Some(next.to_owned());
            }
            None => break,
        }
    }
    let mut once = seen.clone();
    once.sort();
    once.dedup();
    assert_eq!((once.len(), seen.len()), (6, 6));

    let (_, all) = json(&fixture, search::answer, &["heron", "--limit", "10"]);
    assert_eq!(all["sessions"].as_array().unwrap().len(), 6);
    assert_eq!(all["complete"], true);
}

#[test]
fn a_folder_is_shown_without_line_feeds_and_hidden_characters() {
    let fixture = fixture("");
    let mut record = old("a", 1);
    record.folder = Some("C:/dev/one\ntwo\u{202e}three\u{1b}[31m".into());
    fixture.store().write(&[record]).unwrap();
    let filter = ["heron", "--session", "session-a"];
    let (_, text) = call(&fixture, search::answer, &filter);
    assert!(text.contains("C:/dev/one two three [31m"), "{text}");
    assert!(!text.contains(['\u{202e}', '\u{1b}']));
    let (_, found) = json(&fixture, search::answer, &filter);
    assert_eq!(found["sessions"][0]["folder"], "C:/dev/one two three [31m");
}

#[test]
fn export_writes_the_filtered_events_and_never_replaces_a_file() {
    let fixture = fixture("");
    let mut hidden = old("b", 1);
    hidden.folder = Some("C:/corp/app".into());
    fixture.store().write(&[old("a", 10), hidden]).unwrap();
    let folder = exports(&fixture);
    let (first, second) = (folder.join("1.jsonl"), folder.join("2.jsonl"));
    let to = ["--to", first.to_str().unwrap()];
    let (code, text) = call(&fixture, export::answer, &to);
    assert_eq!(code, DONE);
    assert!(text.contains("not encrypted"), "{text}");
    assert!(text.contains("1 left out"), "{text}");
    assert!(!text.contains(SENTINEL));
    let written = fs::read_to_string(&first).unwrap();
    assert_eq!(written.lines().count(), 3);
    assert!(written.contains(SENTINEL));

    let (code, message) = call(&fixture, export::answer, &to);
    assert_eq!(code, REFUSED);
    assert!(message.contains("already exists"), "{message}");
    assert_eq!(fs::read_to_string(&first).unwrap(), written);

    let to = ["--to", second.to_str().unwrap(), "--folder", FOLDER];
    let (code, value) = json(&fixture, export::answer, &to);
    assert_eq!(
        (code, &value["events"], &value["left_out"]),
        (DONE, &1.into(), &0.into())
    );
    assert_eq!(value["encrypted"], false);
}

#[test]
fn delete_counts_first_and_applies_only_with_the_code() {
    for selection in [
        vec!["--session", "session-1"],
        vec!["--folder", r"c:\dev\APP"],
        vec!["--from", &now_text(-1), "--until", &now_text(2)],
    ] {
        let fixture = fixture("");
        fixture.store().write(&[old("a", 10)]).unwrap();
        let (code, text) = call(&fixture, delete::answer, &selection);
        assert_eq!(code, DONE);
        assert!(
            text.contains("1 events would") && text.contains("--confirm"),
            "{text}"
        );
        assert!(text.contains("backup copies"), "{text}");
        assert_eq!(fixture.stored().len(), 2);

        let (_, preview) = json(&fixture, delete::answer, &selection);
        assert_eq!(
            (&preview["deleted"], &preview["events"]),
            (&false.into(), &1.into())
        );
        let confirm = ["--confirm", preview["code"].as_str().unwrap()];
        let confirmed = [&selection[..], &confirm].concat();
        let (code, done) = json(&fixture, delete::answer, &confirmed);
        assert_eq!(
            (code, &done["deleted"], &done["events"]),
            (DONE, &true.into(), &1.into())
        );
        assert_eq!(done["log_emptied"], true);
        assert!(done["notice"].as_str().unwrap().contains("backup copies"));
        let left: Vec<_> = fixture.stored().into_iter().map(|r| r.id).collect();
        assert_eq!(left, ["a"]);
    }
}

#[test]
fn an_old_or_wrong_code_deletes_nothing() {
    let fixture = fixture("");
    let selection = ["--session", "session-1"];
    let (_, preview) = json(&fixture, delete::answer, &selection);
    let old_code = preview["code"].as_str().unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, "later")), Outcome::Stored);
    for code in [old_code, "0000000000000000", "heron"] {
        let args = [&selection[..], &["--confirm", code]].concat();
        let (exit, message) = call(&fixture, delete::answer, &args);
        assert_eq!(exit, REFUSED);
        assert!(!message.contains(code), "{message}");
        assert_eq!(fixture.stored().len(), 2);
    }
}

#[test]
fn a_waiting_event_is_counted_and_does_not_come_back() {
    let fixture = fixture("");
    // More than one hook stores by itself.
    for _ in 0..12 {
        wait_with(&fixture, "waiting");
    }
    let selection = ["--session", "session-1"];
    let (_, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!(preview["events"], 13);
    assert!(fixture.spooled().is_empty());

    // It arrives between the count and the confirmation, so the code is old.
    wait_with(&fixture, "late");
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    assert_eq!(call(&fixture, delete::answer, &confirmed).0, REFUSED);
    assert_eq!(fixture.stored().len(), 14);

    let (_, preview) = json(&fixture, delete::answer, &selection);
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    assert_eq!(call(&fixture, delete::answer, &confirmed).0, DONE);
    let next = prompt(FOLDER, "next").replace("session-1", "session-2");
    assert_eq!(fixture.hook(&next), Outcome::Stored);
    let left: Vec<_> = fixture.stored().into_iter().map(|r| r.session).collect();
    assert_eq!(left, ["session-2"]);
}

#[test]
fn waiting_events_that_the_policy_refuses_now_are_dropped_and_reported() {
    let fixture = fixture("");
    for _ in 0..10 {
        wait_with(&fixture, "waiting");
    }
    let file = fixture.home.join(ads_memory_cli::hook::POLICY_FILE);
    let on = fs::read_to_string(&file).unwrap();
    fs::write(&file, on.replace("enabled = true", "enabled = false")).unwrap();
    let selection = ["--session", "session-1"];
    let (code, text) = call(&fixture, delete::answer, &selection);
    assert_eq!(code, DONE);
    assert!(text.contains("1 events would"), "{text}");
    assert!(text.contains("10 waiting events were dropped"), "{text}");
    assert!(fixture.spooled().is_empty());
    let (_, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!(preview["waiting_dropped"], 0);
}

#[test]
fn delete_is_refused_while_an_event_cannot_be_stored() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (code, message) = call(&fixture, delete::answer, &["--session", "session-1"]);
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(code, REFUSED);
    assert!(message.contains("wait"), "{message}");
    assert_eq!(fixture.spooled().len(), 1);
}

#[test]
fn delete_and_refusals_show_no_recorded_text() {
    let fixture = fixture("");
    let selection = ["--folder", FOLDER];
    let code = json(&fixture, delete::answer, &selection).1["code"].clone();
    let confirm = ["--confirm", code.as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    let shown = [
        call(&fixture, delete::answer, &selection),
        call(
            &fixture,
            delete::answer,
            &[&selection[..], &["--json"]].concat(),
        ),
        call(&fixture, delete::answer, &confirmed),
        // The code is old now.
        call(&fixture, delete::answer, &confirmed),
        call(&fixture, search::answer, &["heron", "--folder", SENTINEL]),
        call(&fixture, export::answer, &["--to", SENTINEL]),
    ];
    assert_eq!(shown[3].0, REFUSED);
    for (_, text) in shown {
        for private in [SENTINEL, FOLDER, "session-1"] {
            assert!(!text.contains(private), "{text}");
        }
    }
}
