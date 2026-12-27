//! `health` and `prune` over a synthetic store: exit code, text, `--json` and what stays on disk.

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_memory::delete::Selection;
use ads_memory::store::{MemoryError, Record};
use ads_memory_cli::commands::{
    BAD_ARGUMENT, DONE, FAILED, JSON_VERSION, REFUSED, Report, delete, export, health, prune,
    search,
};
use ads_memory_cli::hook::{Outcome, POLICY_FILE, Setup};
use ads_memory_cli::spool::FOLDER as SPOOL;
use ads_private_dir::ControlDir;
use rusqlite::Connection;
use serde_json::{Value, json};
use support::*;

type Command = fn(&Setup<'_>, &[OsString], i64) -> Result<Report, Report>;

const DAY: i64 = 86_400_000;
const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";
const SESSION: &str = "session-1";
/// Stands for the user profile; no test folder is inside it.
const PROFILE: &str = if cfg!(windows) {
    r"C:\no-such-profile"
} else {
    "/no-such-profile"
};

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as i64
}

/// Exit code, whether it goes to the standard output, and what is shown.
fn call_at(fixture: &Fixture, command: Command, args: &[&str], now: i64) -> (u8, bool, String) {
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    match command(&setup, &args, now) {
        Ok(answer) => (answer.code, true, answer.text),
        Err(failure) => (failure.code, false, failure.text),
    }
}

fn call(fixture: &Fixture, command: Command, args: &[&str]) -> (u8, bool, String) {
    call_at(fixture, command, args, now())
}

/// Exit code and object of an answer on the standard output.
fn json_of(fixture: &Fixture, command: Command, args: &[&str]) -> (u8, Value) {
    let (code, printed, text) = call(fixture, command, &[args, &["--json"]].concat());
    assert!(printed, "{text}");
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(value["version"], JSON_VERSION);
    (code, value)
}

fn keys(value: &Value) -> Vec<&str> {
    let fields = value.as_object().unwrap();
    fields.keys().map(String::as_str).collect()
}

/// A store with one recent prompt in `session-1`.
fn fixture(policy: &str) -> Fixture {
    let fixture = Fixture::new(&format!("{ISOLATION}{QUICK}{policy}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    fixture
}

fn event(id: &str, days: i64, imported: bool) -> Record {
    Record {
        id: id.into(),
        session: "session-old".into(),
        tool: "codex".into(),
        kind: CaptureEvent::Tool,
        time_ms: now() - days * DAY,
        imported,
        folder: Some("C:/dev/other".into()),
        title: "title".into(),
        body: format!("{SENTINEL} {id}").repeat(20),
    }
}

/// Two events recorded here and one imported event past their limits, and three within them.
fn with_old_events() -> Fixture {
    let fixture = fixture("");
    let events = [
        event("own-1", 91, false),
        event("own-2", 400, false),
        event("own-within", 89, false),
        event("imported", 3651, true),
        event("imported-within", 400, true),
    ];
    assert_eq!(fixture.store().write(&events).unwrap().added, 5);
    fixture
}

fn ids(fixture: &Fixture) -> Vec<String> {
    let ids = fixture.stored().into_iter().map(|record| record.id);
    let mut ids: Vec<_> = ids.filter(|id| id.len() < 32).collect();
    ids.sort();
    ids
}

/// The code that `prune` shows now.
fn code(fixture: &Fixture) -> String {
    let (code, count) = json_of(fixture, prune::answer, &[]);
    assert_eq!(code, DONE);
    count["code"].as_str().unwrap().to_owned()
}

/// Every file below `folder` with its content.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let bytes = fs::read(&path).unwrap();
            found.insert(path, bytes);
        }
    }
    found
}

fn assert_private(text: &str) {
    for private in [SENTINEL, SESSION, "session-old", FOLDER, "C:/dev"] {
        assert!(!text.contains(private), "{text}");
    }
}

/// Leaves an event waiting, as a hook does while the store is busy.
fn wait_with(fixture: &Fixture, text: &str) {
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, text)), Outcome::Spooled);
    other.execute_batch("ROLLBACK").unwrap();
}

/// An entry with the name of an event that can never be read as one.
fn add_subfolder(fixture: &Fixture) {
    let spool = fixture.home.join(SPOOL);
    ControlDir::open_user_owned(&spool, true).unwrap();
    fs::create_dir(spool.join("a".repeat(32))).unwrap();
}

fn remove_store(fixture: &Fixture) {
    for name in ["memory.db", "memory.db-wal", "memory.db-shm"] {
        let _ = fs::remove_file(fixture.home.join(name));
    }
}

/// Writes a policy with the recorder off and only these lines.
fn recorder_off(fixture: &Fixture, policy: &str) {
    fixture.write(
        POLICY_FILE,
        format!("{ISOLATION}{QUICK}{policy}").as_bytes(),
    );
}

/// A backup folder that is absolute only for another system: a root without a drive on Windows,
/// and a drive on the other systems.
fn with_incomplete_folder(fixture: &Fixture) {
    let folder = if cfg!(windows) {
        r"\no-such-folder\copies"
    } else {
        "D:/copies"
    };
    let folder = backup_folder(Path::new(folder));
    recorder_off(fixture, &format!("[backup]\n{folder}\n"));
}

/// `count` copies of the store in a new folder, and the policy that names it and keeps one.
fn with_copies(fixture: &Fixture, count: usize) -> PathBuf {
    let copies = fixture.root.join("copies");
    ControlDir::open_user_owned(&copies, true).unwrap();
    let section = format!("[backup]\n{}\n", backup_folder(&copies));
    recorder_off(
        fixture,
        &format!("{section}[retention]\nbackups_kept = 1\n"),
    );
    let text = DEFAULT_POLICY
        .replace("directory = \"\"", &backup_folder(&copies))
        .replace("recovery_code = \"required\"", "recovery_code = \"off\"");
    let policy = MemoryLayersPolicy::from_toml(&text).unwrap();
    let store = fixture.store();
    let first = store.backup(&policy, PROFILE, None, now()).unwrap().path;
    for day in 1..count {
        // A copy that the rotation has not seen.
        let name = format!("memory-backup-202501{day:02}T000000000Z.db");
        fs::copy(&first, copies.join(name)).unwrap();
    }
    copies
}

#[test]
fn a_bad_argument_exits_2_with_the_usage_and_without_echoing_it() {
    let fixture = with_old_events();
    let right = code(&fixture);
    let cases: [(Command, &[&str]); 9] = [
        (health::answer, &["heron"]),
        (health::answer, &["--heron", "x"]),
        (prune::answer, &["heron"]),
        (prune::answer, &["--heron", "x"]),
        (prune::answer, &["--confirm"]),
        (prune::answer, &["--reclaim"]),
        (prune::answer, &["--reclaim", "--json"]),
        (prune::answer, &["--confirm", "--reclaim"]),
        (prune::answer, &["--confirm", "--reclaim", &right]),
    ];
    for (command, args) in cases {
        let (code, printed, text) = call(&fixture, command, args);
        assert_eq!((code, printed), (BAD_ARGUMENT, false), "{args:?} {text}");
        assert!(text.contains("usage: ads-memory "), "{text}");
        assert!(!text.contains("heron"), "{text}");
    }
    assert_eq!(ids(&fixture).len(), 5);
}

#[test]
fn without_a_store_nothing_is_created() {
    let fixture = Fixture::new(ISOLATION);
    for command in [health::answer as Command, prune::answer] {
        let (code, printed, text) = call(&fixture, command, &["--json"]);
        assert_eq!((code, printed), (FAILED, false));
        assert!(text.contains("nothing is recorded yet"), "{text}");
    }
    assert!(!fixture.database().exists());
    assert!(fixture.vault.key.lock().unwrap().is_none());
}

/// Opening the store for the waiting events would create it.
#[test]
fn health_creates_no_store_for_the_events_that_wait() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    remove_store(&fixture);
    let (code, printed, text) = call(&fixture, health::answer, &[]);
    assert_eq!((code, printed), (FAILED, false));
    assert!(text.contains("nothing is recorded yet"), "{text}");
    assert!(text.contains("1 events were waiting"), "{text}");
    assert!(!fixture.database().exists());
    assert_eq!(fixture.spooled().len(), 1);
}

#[test]
fn a_store_vault_or_policy_that_cannot_be_used_exits_3() {
    let mut fixture = with_old_events();
    let fails = |fixture: &Fixture, part: &str| {
        for command in [health::answer as Command, prune::answer] {
            let (code, printed, text) = call(fixture, command, &[]);
            assert_eq!((code, printed), (FAILED, false), "{text}");
            assert!(text.contains(part), "{text}");
        }
    };
    let key = fixture.vault.key.lock().unwrap().replace(vec![9; 32]);
    fails(&fixture, "key does not open");
    *fixture.vault.key.lock().unwrap() = key;
    fixture.vault.broken = true;
    fails(&fixture, "vault");
    fixture.vault.broken = false;
    fixture.write(POLICY_FILE, b"[retention]\nobservation_days = 0\n");
    fails(&fixture, "memory-layers.toml is not valid");
}

/// The check must neither make a store of an empty file nor take a cut one for a healthy one.
#[test]
fn health_refuses_an_empty_or_cut_store_and_leaves_it_as_it_is() {
    for part in [0, 2] {
        let fixture = fixture("");
        let whole = fixture.database().metadata().unwrap().len();
        let size = whole.checked_div(part).unwrap_or(0);
        let file = File::options().write(true).open(fixture.database());
        file.unwrap().set_len(size).unwrap();
        let (code, printed, text) = call(&fixture, health::answer, &[]);
        assert_eq!((code, printed), (FAILED, false), "{size}: {text}");
        assert_eq!(fixture.database().metadata().unwrap().len(), size);
    }
}

/// `prune`, `delete`, `search` or `export`, and the file that an export would write.
fn call_named(fixture: &Fixture, name: &str) -> (PathBuf, (u8, bool, String)) {
    let folder = fixture.root.join("exports");
    ControlDir::open_user_owned(&folder, true).unwrap();
    let target = folder.join("out.jsonl");
    let (command, args): (Command, &[&str]) = match name {
        "prune" => (prune::answer, &[]),
        "delete" => (delete::answer, &["--session", SESSION]),
        "search" => (search::answer, &["word"]),
        _ => (export::answer, &["--to", target.to_str().unwrap()]),
    };
    let answer = call(fixture, command, args);
    (target, answer)
}

/// An empty file is not a store: the rule of a missing one decides whether it becomes one.
#[test]
fn an_empty_file_becomes_a_store_only_for_events_that_the_recorder_may_store() {
    for (recorder, waits) in [(false, true), (true, false), (true, true)] {
        for name in ["prune", "delete", "search", "export"] {
            let case = format!("{name}, recorder {recorder}, waits {waits}");
            let fixture = fixture("");
            if waits {
                wait_with(&fixture, "waiting");
            }
            if !recorder {
                recorder_off(&fixture, "");
            }
            let file = File::options().write(true).open(fixture.database());
            file.unwrap().set_len(0).unwrap();
            let (target, (code, printed, text)) = call_named(&fixture, name);
            let size = fixture.database().metadata().unwrap().len();
            if recorder && waits {
                assert_eq!((code, printed), (DONE, true), "{case}: {text}");
                assert!(size > 0, "{case}");
            } else {
                assert_eq!((code, printed), (FAILED, false), "{case}: {text}");
                assert_eq!(text, MemoryError::NoStore.to_string(), "{case}");
                assert_eq!(size, 0, "{case}");
                assert!(!target.exists(), "{case}");
            }
        }
    }
}

#[test]
fn a_subfolder_with_the_name_of_an_event_creates_no_store() {
    for name in ["prune", "delete", "search", "export"] {
        let fixture = fixture("");
        remove_store(&fixture);
        add_subfolder(&fixture);
        let before = files(&fixture.root);
        let (_, (code, printed, text)) = call_named(&fixture, name);
        assert_eq!((code, printed), (FAILED, false), "{name}: {text}");
        assert_eq!(text, "nothing is recorded yet", "{name}");
        assert_eq!(files(&fixture.root), before, "{name}");
    }
}

/// Only Windows refuses a file because another process holds it.
#[test]
fn only_the_event_is_counted_beside_a_subfolder_also_while_it_is_held() {
    let fixture = fixture("");
    wait_with(&fixture, "waiting");
    let event = fixture.home.join(SPOOL).join(fixture.spooled().remove(0));
    add_subfolder(&fixture);
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    let held = options.open(event).unwrap();
    for held in [Some(held), None] {
        let (code, count) = json_of(&fixture, prune::answer, &[]);
        let case = held.is_some();
        assert_eq!((code, &count["waiting"]), (DONE, &1.into()), "held {case}");
    }
}

/// Such an entry is not counted, so the check says where it is.
#[test]
fn health_names_the_waiting_folder_when_an_entry_never_opens() {
    let fixture = fixture("");
    let shown = fixture.home.join(SPOOL).display().to_string();
    for blocked in [false, true] {
        if blocked {
            add_subfolder(&fixture);
        }
        let (code, _, text) = call(&fixture, health::answer, &[]);
        assert_eq!((code, text.contains(&shown)), (DONE, blocked), "{text}");
        let (_, value) = json_of(&fixture, health::answer, &[]);
        assert_eq!(value["waiting"], 0);
        assert_eq!(value["waiting_blocked"], blocked);
    }
}

#[test]
fn a_fixture_works_in_a_folder_with_an_apostrophe() {
    let root = Fixture::empty().root.join("owner's");
    let home = root.join("ads");
    fs::create_dir(&root).unwrap();
    ControlDir::open_user_owned(&home, true).unwrap();
    let vault = FakeVault::default();
    let fixture = Fixture { root, home, vault };
    fixture.set_policy(&format!("{ISOLATION}{QUICK}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    with_copies(&fixture, 1);
    let (code, value) = json_of(&fixture, health::answer, &[]);
    assert_eq!((code, &value["backups"]), (DONE, &1.into()));
}

/// The policy that every test shares may only name folders of the test.
#[test]
fn the_shared_policy_keeps_the_backup_folder_inside_the_test() {
    let fixture = Fixture::new("");
    let text = fs::read_to_string(fixture.home.join(POLICY_FILE)).unwrap();
    let policy: toml::Table = text.parse().unwrap();
    let folder = policy["backup"]["directory"].as_str().unwrap();
    assert!(Path::new(folder).starts_with(&fixture.root), "{folder}");
}

/// What the check says of the recovery code, in the text and in the object.
fn asks_for_a_code(fixture: &Fixture) -> bool {
    let (code, _, text) = call(fixture, health::answer, &[]);
    assert_eq!(code, DONE, "{text}");
    let told = text.contains("recovery code");
    assert_eq!(text.contains("ads-memory recovery-code"), told, "{text}");
    let (_, value) = json_of(fixture, health::answer, &[]);
    assert_eq!(value["needs_recovery_code"], told);
    told
}

#[test]
fn health_says_that_the_recorder_waits_for_a_recovery_code() {
    let policy = format!("{ISOLATION}{QUICK}");
    let fixture = fixture("");
    assert!(!asks_for_a_code(&fixture));
    fixture.set_policy_with_code("required", &policy);
    assert!(asks_for_a_code(&fixture));
    fixture.confirm_code();
    assert!(!asks_for_a_code(&fixture));
    fixture.take_the_confirmation_back();
    assert!(asks_for_a_code(&fixture));
    // With the recorder off the code is not what it waits for.
    recorder_off(&fixture, "");
    assert!(!asks_for_a_code(&fixture));
}

/// The first use: no hook makes the store, so the check has to say it without one.
#[test]
fn health_says_it_without_a_store_too() {
    let fixture = Fixture::empty();
    fixture.set_policy_with_code("required", ISOLATION);
    for empty_file in [false, true] {
        if empty_file {
            fixture.write("memory.db", b"");
            *fixture.vault.key.lock().unwrap() = Some(vec![7; 32]);
        }
        let (code, printed, text) = call(&fixture, health::answer, &[]);
        assert_eq!((code, printed), (FAILED, false), "{text}");
        assert!(text.contains("ads-memory recovery-code"), "{text}");
    }
    assert_eq!(fixture.database().metadata().unwrap().len(), 0);
}

/// The recorder may not write them, so no command does it in its place.
#[test]
fn events_that_wait_make_no_store_while_a_code_is_missing() {
    for name in ["prune", "delete", "search", "export"] {
        let fixture = fixture("");
        wait_with(&fixture, "waiting");
        remove_store(&fixture);
        fixture.set_policy_with_code("required", &format!("{ISOLATION}{QUICK}"));
        let (_, (code, printed, text)) = call_named(&fixture, name);
        assert_eq!((code, printed), (FAILED, false), "{name}: {text}");
        assert!(!fixture.database().exists(), "{name}");
        assert_eq!(fixture.spooled().len(), 1, "{name}");
    }
}

/// Lets other accounts reach a folder.
fn share(folder: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    {
        let mut icacls = std::process::Command::new("icacls");
        icacls.arg(folder).args(["/grant", "*S-1-1-0:RX"]);
        assert!(icacls.output().unwrap().status.success());
    }
}

/// `backup` refuses both folders too.
#[test]
fn a_backup_folder_that_is_not_private_does_not_stop_the_other_checks() {
    for shared in [true, false] {
        for old in [true, false] {
            let fixture = if old { with_old_events() } else { fixture("") };
            let folder = fixture.root.join("copies");
            if shared {
                share(&with_copies(&fixture, 2));
            } else {
                fs::write(&folder, "").unwrap();
                recorder_off(&fixture, &format!("[backup]\n{}\n", backup_folder(&folder)));
            }
            let expected = if old { REFUSED } else { DONE };
            let (code, printed, text) = call(&fixture, health::answer, &[]);
            assert_eq!((code, printed), (expected, true), "{text}");
            let told = "Backup copies: not counted: memory: only your account";
            assert!(text.contains(told), "{text}");
            let events = text.contains("StaleObservations: 3 events");
            assert_eq!(events, old, "{text}");
            assert!(!text.contains("TooManyBackups"), "{text}");
            let (_, found) = json_of(&fixture, health::answer, &[]);
            assert_eq!(found["backups"], Value::Null);
            assert_eq!(found["backup_directory_refused"], true);
        }
    }
}

#[test]
fn a_store_within_its_limits_is_healthy() {
    let fixture = fixture("");
    let events = [event("own", 89, false), event("imported", 400, true)];
    fixture.store().write(&events).unwrap();
    let (code, printed, text) = call(&fixture, health::answer, &[]);
    assert_eq!((code, printed), (DONE, true), "{text}");
    for part in ["past their limit: 0", "copies: 0", "No limit is crossed"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_private(&text);

    let (code, found) = json_of(&fixture, health::answer, &[]);
    assert_eq!(code, DONE);
    let fields = [
        "backup_directory_refused",
        "backups",
        "breaches",
        "command",
        "log_files_older_than_limit",
        "needs_recovery_code",
        "observations_older_than_limit",
        "store_bytes",
        "version",
        "waiting",
        "waiting_blocked",
    ];
    assert_eq!(keys(&found), fields);
    assert_eq!(found["command"], "health");
    assert_eq!(found["breaches"], json!([]));
    assert_eq!(found["backups"], 0);
    assert_eq!(found["observations_older_than_limit"], 0);
    // The program has no log files, so none was counted.
    assert_eq!(found["log_files_older_than_limit"], Value::Null);
    assert_eq!(found["waiting"], 0);
    let size = fixture.database().metadata().unwrap().len();
    assert!(found["store_bytes"].as_u64().unwrap() >= size);
}

#[test]
fn old_events_cross_their_limit() {
    let fixture = with_old_events();
    let (code, printed, text) = call(&fixture, health::answer, &[]);
    assert_eq!((code, printed), (REFUSED, true), "{text}");
    let crossed =
        "StaleObservations: 3 events, with observation_days = 90 and imported_days = 3650";
    assert!(text.contains(crossed), "{text}");
    assert!(!text.contains("No limit is crossed"), "{text}");
    assert_private(&text);

    let (code, found) = json_of(&fixture, health::answer, &[]);
    assert_eq!(code, REFUSED);
    assert_eq!(found["observations_older_than_limit"], 3);
    let limit = json!({ "observation_days": 90, "imported_days": 3650 });
    let breach = json!({ "name": "StaleObservations", "count": 3, "limit": limit });
    assert_eq!(found["breaches"], json!([breach]));
}

#[test]
fn copies_cross_their_limit_only_above_it() {
    for (count, expected) in [(1, DONE), (2, REFUSED)] {
        let fixture = fixture("");
        with_copies(&fixture, count);
        let (code, found) = json_of(&fixture, health::answer, &[]);
        assert_eq!((code, &found["backups"]), (expected, &count.into()));
        let limit = json!({ "backups_kept": 1 });
        let breach = json!({ "name": "TooManyBackups", "count": count, "limit": limit });
        let breaches = if count > 1 {
            json!([breach])
        } else {
            json!([])
        };
        assert_eq!(found["breaches"], breaches);
    }
}

/// Makes one of the copies a copy of a newer program: it is whole, but cannot be read here.
fn make_unreadable(copies: &Path) {
    let mut files = fs::read_dir(copies)
        .unwrap()
        .map(|file| file.unwrap().path());
    let copy = files.find(|file| file.extension().is_some_and(|end| end == "db"));
    let copy = Connection::open(copy.unwrap()).unwrap();
    copy.pragma_update(None, "user_version", 99).unwrap();
}

#[test]
fn a_copy_that_cannot_be_read_stops_the_check() {
    let fixture = fixture("");
    make_unreadable(&with_copies(&fixture, 2));
    let (code, printed, text) = call(&fixture, health::answer, &["--json"]);
    assert_eq!((code, printed), (FAILED, false), "{text}");
}

/// The preview and the result of both commands say what is known of the copies at that moment.
#[test]
fn a_removal_tells_the_truth_about_the_copies() {
    let none = "no backup copy of this store";
    let some = "2 backup copies of this store exist and may still have these records";
    let unknown = "backup copies of this store could not be counted";
    type Case = (fn(&Fixture), Value, &'static str, &'static str);
    let cases: [Case; 5] = [
        (|_| (), 0.into(), none, "cannot be undone"),
        (
            |fixture| drop(with_copies(fixture, 2)),
            2.into(),
            some,
            "until they rotate out",
        ),
        (
            |fixture| make_unreadable(&with_copies(fixture, 2)),
            Value::Null,
            unknown,
            "may be impossible to undo",
        ),
        // No folder is configured.
        (
            |fixture| recorder_off(fixture, ""),
            Value::Null,
            unknown,
            "may be impossible to undo",
        ),
        (
            with_incomplete_folder,
            Value::Null,
            unknown,
            "may be impossible to undo",
        ),
    ];
    let commands: [(Command, &[&str]); 2] = [
        (prune::answer, &[]),
        (delete::answer, &["--session", "session-old"]),
    ];
    for (prepare, count, known, effect) in cases {
        for (command, selection) in commands {
            let fixture = with_old_events();
            prepare(&fixture);
            let (_, _, text) = call(&fixture, command, selection);
            assert!(text.contains(known) && text.contains(effect), "{text}");
            let (code, preview) = json_of(&fixture, command, selection);
            assert_eq!((code, &preview["backups"]), (DONE, &count));
            assert!(text.contains(preview["notice"].as_str().unwrap()), "{text}");

            let confirm = ["--confirm", preview["code"].as_str().unwrap()];
            let (code, done) = json_of(&fixture, command, &[selection, &confirm].concat());
            assert_eq!((code, &done["backups"]), (DONE, &count));
            assert_eq!(done["notice"], preview["notice"]);
        }
    }
}

#[test]
fn a_store_larger_than_its_limit_is_told() {
    const GIB: u64 = 1 << 30;
    let fixture = fixture("[retention]\nmax_store_gib = 1\n");
    // Space after the last page that the header counts; most systems do not write it to the disk.
    let file = File::options().write(true).open(fixture.database());
    let file = file.unwrap();
    file.set_len(GIB + 4096).unwrap();
    drop(file);
    let (code, found) = json_of(&fixture, health::answer, &[]);
    assert_eq!(code, REFUSED);
    let breach = &found["breaches"][0];
    assert_eq!(breach["name"], "StoreTooLarge");
    assert_eq!(breach["count"], found["store_bytes"]);
    assert!(breach["count"].as_u64().unwrap() > GIB);
    assert_eq!(breach["limit"], json!({ "max_store_gib": 1 }));
}

#[test]
fn without_a_backup_folder_no_copies_are_said_to_be_counted() {
    let fixture = fixture("");
    recorder_off(&fixture, "");
    let (code, _, text) = call(&fixture, health::answer, &[]);
    assert_eq!(code, DONE, "{text}");
    assert!(text.contains("no backup folder is configured"), "{text}");
    assert!(!text.contains("copies: 0"), "{text}");
    let (_, found) = json_of(&fixture, health::answer, &[]);
    assert_eq!(found["backups"], Value::Null);
    assert_eq!(found["backup_directory_refused"], false);
}

#[test]
fn a_backup_folder_that_backup_refuses_does_not_stop_the_other_checks() {
    let fixture = with_old_events();
    with_incomplete_folder(&fixture);
    let (code, printed, text) = call(&fixture, health::answer, &[]);
    assert_eq!((code, printed), (REFUSED, true), "{text}");
    let told = "Backup copies: not counted: memory: set backup.directory to an absolute path";
    assert!(text.contains(told), "{text}");
    assert!(text.contains("StaleObservations: 3 events"), "{text}");
    let (_, found) = json_of(&fixture, health::answer, &[]);
    assert_eq!(found["backups"], Value::Null);
    assert_eq!(found["backup_directory_refused"], true);
    assert_eq!(found["breaches"][0]["name"], "StaleObservations");
}

#[test]
fn health_leaves_every_file_as_it_was() {
    let fixture = with_old_events();
    wait_with(&fixture, "waiting");
    with_copies(&fixture, 2);
    let before = files(&fixture.root);
    let (code, _, text) = call(&fixture, health::answer, &[]);
    assert_eq!(code, REFUSED, "{text}");
    assert!(text.contains("1 events were waiting"), "{text}");
    let after = files(&fixture.root);
    assert!(before.keys().eq(after.keys()), "{:?}", after.keys());
    for (path, bytes) in &before {
        assert!(after[path] == *bytes, "{} changed", path.display());
    }
}

#[test]
fn prune_counts_first_and_removes_only_with_the_code() {
    let fixture = with_old_events();
    let (done, printed, text) = call(&fixture, prune::answer, &[]);
    assert_eq!((done, printed), (DONE, true), "{text}");
    let code = code(&fixture);
    let counts = "2 events recorded here, 1 imported events and 0 deletion marks";
    for part in [
        counts,
        "Nothing was removed yet",
        &format!("--confirm {code}"),
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_private(&text);
    let (_, count) = json_of(&fixture, prune::answer, &[]);
    let fields = [
        "backups",
        "code",
        "command",
        "imported",
        "notice",
        "observations",
        "removed",
        "tombstones",
        "version",
        "waiting",
    ];
    assert_eq!(keys(&count), fields);
    assert_eq!(count["command"], "prune");
    assert_eq!(count["removed"], false);
    assert_eq!(
        [
            &count["observations"],
            &count["imported"],
            &count["tombstones"]
        ],
        [2, 1, 0]
    );
    assert_eq!(ids(&fixture).len(), 5, "a count must not remove");

    let (done, removed) = json_of(&fixture, prune::answer, &["--confirm", &code]);
    assert_eq!(done, DONE);
    let fields = [
        "backups",
        "command",
        "file_rewritten",
        "imported",
        "log_emptied",
        "notice",
        "observations",
        "removed",
        "space_reclaimed",
        "tombstones",
        "version",
        "waiting",
    ];
    assert_eq!(keys(&removed), fields);
    assert_eq!(
        (&removed["removed"], &removed["log_emptied"]),
        (&true.into(), &true.into())
    );
    assert_eq!(
        (&removed["observations"], &removed["imported"]),
        (&2.into(), &1.into())
    );
    // Not asked for.
    assert_eq!(removed["file_rewritten"], Value::Null);
    assert_eq!(removed["space_reclaimed"], Value::Null);
    assert_eq!(ids(&fixture), ["imported-within", "own-within"]);
}

#[test]
fn deletion_marks_past_their_limit_are_removed_too() {
    let fixture = fixture("[delete]\nkeep_tombstones_days = 7\n");
    let mut store = fixture.store();
    let selection = Selection::Session(SESSION.into());
    let code = store.preview(&selection).unwrap().code;
    store.delete(&selection, &code, now() - 8 * DAY).unwrap();
    drop(store);
    let (_, count) = json_of(&fixture, prune::answer, &[]);
    assert_eq!(count["tombstones"], 1);
    let confirm = ["--confirm", count["code"].as_str().unwrap()];
    let (done, _, text) = call(&fixture, prune::answer, &confirm);
    assert_eq!(done, DONE, "{text}");
    assert!(text.contains("1 deletion marks"), "{text}");
    let (_, count) = json_of(&fixture, prune::answer, &[]);
    assert_eq!(count["tombstones"], 0);
}

#[test]
fn with_nothing_past_a_limit_there_is_no_code() {
    let fixture = fixture("");
    let (code, printed, text) = call(&fixture, prune::answer, &[]);
    assert_eq!((code, printed), (DONE, true));
    assert!(text.contains("Nothing is past its limit"), "{text}");
    assert!(!text.contains("--confirm"), "{text}");
    let (_, count) = json_of(&fixture, prune::answer, &[]);
    assert_eq!(
        (&count["removed"], &count["code"]),
        (&false.into(), &Value::Null)
    );
}

#[test]
fn an_old_or_wrong_code_removes_nothing() {
    let fixture = with_old_events();
    let old = code(&fixture);
    let mut store = fixture.store();
    store.write(&[event("own-3", 100, false)]).unwrap();
    drop(store);
    for wrong in [&old[..], "0000000000000000", ""] {
        for more in [&[][..], &["--reclaim"], &["--json"]] {
            let args = [&["--confirm", wrong], more].concat();
            let (code, printed, text) = call(&fixture, prune::answer, &args);
            assert_eq!((code, printed), (REFUSED, false), "{args:?} {text}");
            assert!(text.contains("code does not match"), "{text}");
        }
    }
    assert_eq!(ids(&fixture).len(), 6);
}

/// An event also enters the selection when it gets old, without any write.
#[test]
fn the_code_ends_when_time_adds_an_event_to_the_selection() {
    let fixture = with_old_events();
    let old = code(&fixture);
    let later = now() + 2 * DAY;
    let confirm = ["--confirm", &old];
    let (code, _, text) = call_at(&fixture, prune::answer, &confirm, later);
    assert_eq!(code, REFUSED, "{text}");
    assert_eq!(ids(&fixture).len(), 5);
}

fn with_many_old_events() -> Fixture {
    let fixture = fixture("");
    let many: Vec<_> = (0..500)
        .map(|n| event(&format!("old-{n}"), 100, false))
        .collect();
    fixture.store().write(&many).unwrap();
    fixture
}

#[test]
fn reclaim_makes_the_file_smaller() {
    let fixture = with_many_old_events();
    let code = code(&fixture);
    let before = fixture.database().metadata().unwrap().len();
    let args = ["--confirm", &code, "--reclaim"];
    let (done, removed) = json_of(&fixture, prune::answer, &args);
    assert_eq!((done, &removed["observations"]), (DONE, &500.into()));
    assert_eq!(removed["file_rewritten"], true);
    assert_eq!(removed["space_reclaimed"], true);
    assert_eq!(removed["log_emptied"], true);
    let after = fixture.database().metadata().unwrap().len();
    assert!(after < before / 2, "{before} {after}");
    assert_eq!(fixture.stored().len(), 1);
}

#[test]
fn a_held_log_is_told_after_a_removal_that_is_done() {
    for reclaim in [false, true] {
        let fixture = with_many_old_events();
        let code = code(&fixture);
        let reader = Connection::open(fixture.database()).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let count = |sql| reader.query_row(sql, [], |row| row.get::<_, i64>(0));
        assert_eq!(count("SELECT count(*) FROM event").unwrap(), 501);
        let args = ["--confirm", &code, "--reclaim"];
        let args = if reclaim { &args[..] } else { &args[..2] };
        let (done, printed, text) = call(&fixture, prune::answer, args);
        assert_eq!((done, printed), (DONE, true), "{text}");
        assert!(text.contains("500 events recorded here"), "{text}");
        assert!(text.contains("holds the log"), "{text}");
        assert_eq!(text.contains("space"), reclaim, "{text}");
        let rewritten = "rewritten without the freed space, but keeps its size";
        assert_eq!(text.contains(rewritten), reclaim, "{text}");
        reader.execute_batch("ROLLBACK").unwrap();
        drop(reader);
        assert_eq!(fixture.stored().len(), 1);
    }
}

#[test]
fn prune_neither_stores_nor_drops_the_events_that_wait() {
    let fixture = with_old_events();
    wait_with(&fixture, "waiting");
    let code = code(&fixture);
    for args in [&[][..], &["--confirm", &code]] {
        let (done, _, text) = call(&fixture, prune::answer, args);
        assert_eq!(done, DONE, "{text}");
        assert!(text.contains("1 events were waiting"), "{text}");
        assert_eq!(fixture.spooled().len(), 1);
    }
    let (_, count) = json_of(&fixture, prune::answer, &[]);
    assert_eq!(count["waiting"], 1);
}
