//! The commands of the owner over a synthetic store: exit code, text and `--json`.

mod support;

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ads_core::memory_layers::CaptureEvent;
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory::store::Record;
use ads_memory_cli::commands::{
    BAD_ARGUMENT, DONE, FAILED, JSON_VERSION, REFUSED, Report, delete, export, search,
};
use ads_memory_cli::hook::{Outcome, POLICY_FILE, Reason, Setup};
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

/// Runs `body` while another connection holds the store for writing.
fn while_busy(fixture: &Fixture, body: impl FnOnce()) {
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    body();
    other.execute_batch("ROLLBACK").unwrap();
}

/// Leaves an event of `session-1` waiting, as a hook does while the store is busy.
fn wait_with(fixture: &Fixture, text: &str) {
    while_busy(fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, text)), Outcome::Spooled);
    });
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
    let cases: [(Command, &[&str]); 20] = [
        (search::answer, &[]),
        (search::answer, &["word", "--unknown-heron", "x"]),
        (search::answer, &["word", "--limit", "heron"]),
        (search::answer, &["word", "--limit", "0"]),
        (search::answer, &["word", "--time-limit-ms", "60001"]),
        (search::answer, &["word", "--kind", "heron"]),
        (search::answer, &["word", "--from", "heron"]),
        // More digits than a nanosecond has would be cut.
        (
            search::answer,
            &["word", "--from", "2026-01-15T00:00:00.1000000001Z"],
        ),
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
fn a_key_that_a_restore_may_take_back_is_not_used() {
    let fixture = fixture("");
    let restoring = lock::hold(&fixture.folder(), KEY_LOCK).unwrap();
    let (code, message) = call(&fixture, search::answer, &["word"]);
    assert_eq!(code, FAILED, "{message}");
    assert!(message.contains("in use, try again"), "{message}");
    drop(restoring);
    let (code, message) = call(&fixture, search::answer, &["word"]);
    assert_eq!(code, DONE, "{message}");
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
    let file = fixture.home.join(POLICY_FILE);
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

/// Events have whole milliseconds, so a bound between two of them starts at the next one.
#[test]
fn a_period_with_a_fraction_of_a_millisecond_selects_only_the_events_inside_it() {
    const MIDNIGHT: i64 = 1_768_435_200_000;
    let fixture = fixture("");
    let at = |id: &str, ms: i64| Record {
        time_ms: MIDNIGHT + ms,
        ..old(id, 0)
    };
    let events = [at("before", 100), at("inside", 101), at("after", 102)];
    fixture.store().write(&events).unwrap();
    let period = [
        "--from",
        "2026-01-15T00:00:00.1005Z",
        "--until",
        "2026-01-15T00:00:00.1015Z",
    ];

    let (_, found) = json(
        &fixture,
        search::answer,
        &[&[SENTINEL], &period[..]].concat(),
    );
    let sessions = found["sessions"].as_array().unwrap().iter();
    let sessions: Vec<_> = sessions.map(|hit| hit["session"].clone()).collect();
    assert_eq!(sessions, ["session-inside"]);

    let target = exports(&fixture).join("out.jsonl");
    let to = ["--to", target.to_str().unwrap()];
    let args = [&to, &period[..]].concat();
    assert_eq!(call(&fixture, export::answer, &args).0, DONE);
    let written = fs::read_to_string(&target).unwrap();
    let ids = written.lines().skip(1).map(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        event["id"].clone()
    });
    assert_eq!(ids.collect::<Vec<_>>(), ["inside"]);

    let (_, preview) = json(&fixture, delete::answer, &period);
    assert_eq!(preview["events"], 1);
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&period[..], &confirm].concat();
    assert_eq!(call(&fixture, delete::answer, &confirmed).0, DONE);
    let left: Vec<_> = fixture.stored().into_iter().map(|r| r.id).collect();
    assert!(!left.contains(&"inside".to_owned()), "{left:?}");
    assert_eq!(left.len(), 3);
}

#[test]
fn export_refuses_the_private_folder_of_the_memory() {
    let fixture = fixture("");
    let spool = fixture.home.join(ads_memory_cli::spool::FOLDER);
    ControlDir::open_user_owned(&spool, true).unwrap();
    for folder in [&fixture.home, &spool] {
        let target = folder.join("copy.jsonl");
        let to = ["--to", target.to_str().unwrap()];
        let (code, message) = call(&fixture, export::answer, &to);
        assert_eq!(code, REFUSED, "{message}");
        assert!(message.contains("private folder"), "{message}");
        assert!(!target.exists());
    }
}

/// A file that no hook wrote may be the only copy of something.
#[test]
fn delete_leaves_a_file_that_is_not_an_event_in_the_waiting_folder() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    let spool = fixture.home.join(ads_memory_cli::spool::FOLDER);
    let folder = ControlDir::open_user_owned(&spool, false).unwrap();
    folder.publish("copy.jsonl", b"exported").unwrap();
    let (code, preview) = json(&fixture, delete::answer, &["--session", "none"]);
    assert_eq!(fs::read(spool.join("copy.jsonl")).unwrap(), b"exported");
    assert_eq!((code, &preview["events"]), (DONE, &0.into()));
    assert_eq!(
        (&preview["waiting"], &preview["waiting_dropped"]),
        (&0.into(), &0.into())
    );
    assert_eq!(fixture.spooled(), ["copy.jsonl"]);
    assert_eq!(fixture.stored().len(), 2);
}

/// Windows gives the file its name without a hard link.
#[cfg(unix)]
#[test]
fn a_target_disk_without_hard_links_is_refused() {
    const NOT_PERMITTED: i32 = 1;
    let fixture = fixture("");
    let folder = exports(&fixture);
    let target = folder.join("out.jsonl");
    let failure = std::io::Error::from_raw_os_error(NOT_PERMITTED);
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let to = ["--to", target.to_str().unwrap()];
    let (code, message) = call(&fixture, export::answer, &to);
    assert_eq!(code, REFUSED, "{message}");
    assert!(message.contains("hard links"), "{message}");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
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
        assert!(text.contains("no backup copy"), "{text}");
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
        assert!(done["notice"].as_str().unwrap().contains("no backup copy"));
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

fn turn_recorder(fixture: &Fixture, from: &str, to: &str) {
    let file = fixture.home.join(POLICY_FILE);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(from));
    fs::write(&file, text.replace(from, to)).unwrap();
}

const ON: &str = "enabled = true";
const OFF: &str = "enabled = false";

#[test]
fn delete_with_the_recorder_off_keeps_every_waiting_event() {
    let fixture = fixture("");
    let other = prompt(FOLDER, "other").replace("session-1", "session-2");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&other), Outcome::Spooled);
    });
    turn_recorder(&fixture, ON, OFF);
    let selection = ["--session", "session-1"];
    let (code, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!((code, &preview["events"]), (DONE, &1.into()));
    assert_eq!(
        (&preview["waiting"], &preview["waiting_dropped"]),
        (&1.into(), &0.into())
    );
    let (_, text) = call(&fixture, delete::answer, &selection);
    assert!(text.contains("1 events were waiting"), "{text}");
    assert_eq!(fixture.spooled().len(), 1);

    // The waiting event may be of the selection, so the deletion is refused.
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    let (code, message) = call(&fixture, delete::answer, &confirmed);
    assert_eq!(code, REFUSED);
    assert!(message.contains("recorder is off"), "{message}");
    let (code, refused) = json(&fixture, delete::answer, &confirmed);
    assert_eq!((code, &refused["waiting"]), (REFUSED, &1.into()));
    assert_eq!((fixture.spooled().len(), fixture.stored().len()), (1, 1));
    assert_eq!(lost(&fixture.folder(), Reason::FolderNotAllowed), 0);

    turn_recorder(&fixture, OFF, ON);
    assert_eq!(call(&fixture, delete::answer, &confirmed).0, DONE);
    let left: Vec<_> = fixture.stored().into_iter().map(|r| r.session).collect();
    assert_eq!(left, ["session-2"]);
}

#[test]
fn delete_keeps_every_waiting_event_while_the_recovery_code_is_missing() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    fixture.set_policy_with_code("required", &format!("{ISOLATION}{QUICK}"));
    let selection = ["--session", "session-1"];
    let (code, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!((code, &preview["events"]), (DONE, &1.into()));
    assert_eq!(preview["waiting"], 1);
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    let (code, message) = call(&fixture, delete::answer, &confirmed);
    assert_eq!(code, REFUSED);
    assert!(message.contains("ads-memory recovery-code"), "{message}");
    assert_eq!((fixture.spooled().len(), fixture.stored().len()), (1, 1));

    fixture.confirm_code();
    let (_, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!(
        (&preview["events"], &preview["waiting"]),
        (&2.into(), &0.into())
    );
}

#[test]
fn delete_with_the_recorder_off_and_no_store_creates_none() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    for name in ["memory.db", "memory.db-wal", "memory.db-shm"] {
        let _ = fs::remove_file(fixture.home.join(name));
    }
    turn_recorder(&fixture, ON, OFF);
    let (code, message) = call(&fixture, delete::answer, &["--session", "session-1"]);
    assert_eq!(code, FAILED);
    assert!(message.contains("1 events were waiting"), "{message}");
    assert!(!fixture.database().exists());
    assert_eq!(fixture.spooled().len(), 1);
}

/// One event waits that the policy refuses now, and one that it keeps.
fn with_a_refused_event() -> Fixture {
    let fixture = fixture("");
    let tool = serde_json::json!({
        "session_id": "session-1", "cwd": FOLDER, "hook_event_name": "PostToolUse",
        "tool_name": "Read",
    });
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, "refused")), Outcome::Spooled);
        assert_eq!(fixture.hook(&tool.to_string()), Outcome::Spooled);
    });
    fixture.set_policy(&format!("{ISOLATION}{QUICK}events = [\"tool\"]\n"));
    fixture
}

#[test]
fn every_answer_of_delete_has_the_waiting_events_it_dropped() {
    let selection = ["--session", "session-1"];
    let old = {
        let fixture = fixture("");
        let (_, preview) = json(&fixture, delete::answer, &selection);
        preview["code"].as_str().unwrap().to_owned()
    };
    let wrong = [&selection[..], &["--confirm", "0000000000000000"]].concat();
    let old = [&selection[..], &["--confirm", &old]].concat();
    for (args, busy, expected) in [
        (&selection[..], false, DONE),
        (&selection, true, REFUSED),
        (&wrong, false, REFUSED),
        (&old, false, REFUSED),
    ] {
        for as_json in [false, true] {
            let fixture = with_a_refused_event();
            let mut code = 0;
            let mut run = || {
                if as_json {
                    let (exit, value) = json(&fixture, delete::answer, args);
                    code = exit;
                    assert_eq!(value["waiting_dropped"], 1, "{value}");
                    assert_eq!(value["waiting"], u8::from(busy), "{value}");
                    assert_eq!(value["error"].is_string(), expected == REFUSED, "{value}");
                } else {
                    let (exit, text) = call(&fixture, delete::answer, args);
                    code = exit;
                    assert!(text.contains("1 waiting events were dropped"), "{text}");
                }
            };
            if busy {
                while_busy(&fixture, &mut run);
            } else {
                run();
            }
            assert_eq!(code, expected);
            assert_eq!(lost(&fixture.folder(), Reason::KindNotCaptured), 1);
        }
    }
}

#[test]
fn search_and_export_tell_that_events_wait() {
    let fixture = fixture("");
    wait_with(&fixture, "unseen");
    let (_, found) = json(&fixture, search::answer, &["unseen"]);
    assert_eq!(
        (&found["complete"], &found["waiting"]),
        (&true.into(), &1.into())
    );
    let (_, text) = call(&fixture, search::answer, &["unseen"]);
    assert!(text.contains("1 events were waiting"), "{text}");
    let folder = exports(&fixture);
    let (first, second) = (folder.join("1.jsonl"), folder.join("2.jsonl"));
    let (_, value) = json(&fixture, export::answer, &["--to", first.to_str().unwrap()]);
    assert_eq!(value["waiting"], 1);
    let (_, text) = call(
        &fixture,
        export::answer,
        &["--to", second.to_str().unwrap()],
    );
    assert!(text.contains("1 events were waiting"), "{text}");
    assert_eq!(fixture.spooled().len(), 1);

    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    let (_, found) = json(&fixture, search::answer, &["unseen"]);
    assert_eq!(found["waiting"], 0);
    let (_, text) = call(&fixture, search::answer, &["unseen"]);
    assert!(!text.contains("events were waiting"), "{text}");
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
    assert!(message.contains("try again"), "{message}");
    assert_eq!(fixture.spooled().len(), 1);
}

/// No later try can store such an entry, so the answer says where it is.
#[test]
fn delete_names_the_waiting_folder_when_an_entry_never_opens() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    let folder = fixture.home.join(ads_memory_cli::spool::FOLDER);
    let subfolder = folder.join("a".repeat(32));
    fs::create_dir(&subfolder).unwrap();
    let selection = ["--session", "session-1"];
    let shown = folder.display().to_string();
    let (code, message) = call(&fixture, delete::answer, &selection);
    assert_eq!(code, REFUSED);
    assert!(message.contains(&shown), "{message}");
    assert!(!message.contains("try again"), "{message}");
    let (code, refused) = json(&fixture, delete::answer, &selection);
    // The entry is no event, so it is told and not counted.
    assert_eq!((code, &refused["waiting"]), (REFUSED, &0.into()));
    assert!(refused["error"].as_str().unwrap().contains(&shown));
    assert_eq!((fixture.spooled().len(), fixture.stored().len()), (1, 2));

    // With the recorder off the events can be counted, but not deleted.
    let on = fs::read_to_string(fixture.home.join(POLICY_FILE)).unwrap();
    let off = on.replace("enabled = true", "enabled = false");
    fixture.write(POLICY_FILE, off.as_bytes());
    let (code, preview) = json(&fixture, delete::answer, &selection);
    assert_eq!((code, &preview["events"]), (DONE, &2.into()));
    let confirm = ["--confirm", preview["code"].as_str().unwrap()];
    let confirmed = [&selection[..], &confirm].concat();
    let (code, message) = call(&fixture, delete::answer, &confirmed);
    assert_eq!(code, REFUSED);
    // To turn the recorder on would not help: only the entry is in the way.
    assert!(message.contains(&shown), "{message}");
    assert!(!message.contains("turn the recorder on"), "{message}");
    assert_eq!(fixture.stored().len(), 2);

    // With an event beside the entry, both have to be done.
    fixture.write(POLICY_FILE, on.as_bytes());
    wait_with(&fixture, "beside");
    fixture.write(POLICY_FILE, off.as_bytes());
    let (code, message) = call(&fixture, delete::answer, &confirmed);
    assert_eq!(code, REFUSED);
    assert!(message.contains(&shown), "{message}");
    assert!(message.contains("turn the recorder on"), "{message}");
    fixture.write(POLICY_FILE, on.as_bytes());

    fs::remove_dir(&subfolder).unwrap();
    assert_eq!(call(&fixture, delete::answer, &selection).0, DONE);
}

#[cfg(unix)]
#[test]
fn delete_names_the_waiting_folder_when_a_file_is_not_private() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    let folder = fixture.home.join(ads_memory_cli::spool::FOLDER);
    let file = folder.join(fixture.spooled().remove(0));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let selection = ["--session", "session-1"];
    let (code, message) = call(&fixture, delete::answer, &selection);
    assert_eq!(code, REFUSED);
    assert!(message.contains(&folder.display().to_string()), "{message}");
    assert_eq!(fixture.spooled().len(), 1);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(call(&fixture, delete::answer, &selection).0, DONE);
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

/// Without a count of the waiting events, none is known to need a store.
#[test]
fn a_waiting_folder_that_cannot_be_read_creates_no_store() {
    let fixture = Fixture::new(ISOLATION);
    *fixture.vault.key.lock().unwrap() = Some(vec![9; 32]);
    // A file in the place of the folder cannot be listed.
    fixture.write(ads_memory_cli::spool::FOLDER, b"");
    for (name, command) in COMMANDS {
        let args: &[&str] = match name {
            "search" => &["word"],
            "export" => &["--to", TARGET],
            _ => &["--session", "session-1"],
        };
        let (code, message) = call(&fixture, command, args);
        assert_eq!(code, FAILED, "{name} {message}");
        assert!(message.contains("nothing is recorded yet"), "{message}");
        assert!(message.contains("Events may wait"), "{message}");
        assert!(!fixture.database().exists(), "{name}");
    }
}

/// A vault that, when asked for the key, lets a hook store what waits: after the command counted
/// the waiting events and before it reads the store.
struct StoresWhileOpening<'a>(&'a Fixture);

impl Vault for StoresWhileOpening<'_> {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        unreachable!("no command creates a key")
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        assert_eq!(self.0.hook(&prompt(FOLDER, "next")), Outcome::Stored);
        self.0.vault.read(name)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("no command removes a key")
    }
}

#[test]
fn an_event_stored_during_a_command_is_not_said_to_be_left_out() {
    for name in ["search", "export"] {
        let fixture = fixture("");
        wait_with(&fixture, SENTINEL);
        let target = exports(&fixture).join("out.jsonl");
        let (command, args): (Command, _) = match name {
            "search" => (search::answer, vec![SENTINEL]),
            _ => (export::answer, vec!["--to", target.to_str().unwrap()]),
        };
        let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
        let vault = StoresWhileOpening(&fixture);
        let setup = Setup {
            home: &fixture.home,
            vault: &vault,
        };
        let text = command(&setup, &args, now()).unwrap().text;
        assert!(fixture.spooled().is_empty());
        let note = "1 events were waiting to be stored before the records were read and may not \
            be included.";
        assert!(text.contains(note), "{name} {text}");
    }
}

/// Otherwise a restore could change the key while the events are read with the earlier one.
#[test]
fn the_key_is_locked_while_a_deletion_stores_the_waiting_events() {
    let fixture = std::rc::Rc::new(fixture(""));
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, "waits")), Outcome::Spooled);
    other.execute_batch("ROLLBACK").unwrap();
    let locked = std::rc::Rc::new(std::cell::Cell::new(None));
    let look = {
        let (fixture, locked) = (fixture.clone(), locked.clone());
        move || locked.set(Some(lock::hold(&fixture.folder(), KEY_LOCK).is_err()))
    };
    // The event leaves the queue once it is in the store.
    ads_private_dir::BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(look)));
    let (code, text) = call(&fixture, delete::answer, &["--session", "session-1"]);
    assert_eq!(code, DONE, "{text}");
    assert_eq!(locked.get(), Some(true));
}
