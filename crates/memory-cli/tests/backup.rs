//! `backup` over a synthetic store: exit code, text, `--json` and what is in the folder.

mod support;

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;

use ads_core::memory_layers::MemoryLayersPolicy;
use ads_core::vault::SecretName;
use ads_memory::backup::{KeyEntry, restore};
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory::store::{Filter, Record, Store};
use ads_memory_cli::commands::backup::{answer, make};
use ads_memory_cli::commands::{BAD_ARGUMENT, DONE, FAILED, JSON_VERSION, REFUSED, health};
use ads_memory_cli::hook::{MemoryKey, Outcome, POLICY_FILE, Setup, folder_rule};
use ads_private_dir::{BEFORE_CREATE, ControlDir};
use serde_json::{Value, json};
use support::*;

/// 2026-01-15, 08:00 UTC.
const NOW: i64 = 1_768_464_000_000;
const FIRST: &str = "memory-backup-20260115T080000000Z.db";
const LOCK: &str = "memory-backup.lock";
/// Stands for the user profile; no test folder is inside it.
const PROFILE: &str = if cfg!(windows) {
    r"C:\no-such-profile"
} else {
    "/no-such-profile"
};
const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";

/// Exit code, whether it goes to the standard output, and what is shown.
fn call_in(fixture: &Fixture, profile: &Path, args: &[&str], now: i64) -> (u8, bool, String) {
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    match make(&setup, Some(profile), &args, now) {
        Ok(answer) => (answer.code, true, answer.text),
        Err(failure) => (failure.code, false, failure.text),
    }
}

fn call(fixture: &Fixture, args: &[&str], now: i64) -> (u8, bool, String) {
    call_in(fixture, PROFILE.as_ref(), args, now)
}

fn json_of(fixture: &Fixture, now: i64) -> Value {
    let (code, printed, text) = call(fixture, &["--json"], now);
    assert_eq!((code, printed), (DONE, true), "{text}");
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"))
}

/// The refusal with this code, which names no folder, session or text.
#[track_caller]
fn refused(fixture: &Fixture, code: u8) -> String {
    let (found, printed, text) = call(fixture, &[], NOW);
    assert_eq!((found, printed), (code, false), "{text}");
    assert_silent(fixture, &text);
    text
}

#[track_caller]
fn assert_silent(fixture: &Fixture, text: &str) {
    let root = fixture.root.to_str().unwrap();
    for private in [root, SENTINEL, FOLDER, "session-1"] {
        assert!(!text.contains(private), "{text}");
    }
}

/// A store with one prompt.
fn fixture(policy: &str) -> Fixture {
    let fixture = Fixture::new(&format!("{ISOLATION}{QUICK}{policy}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    fixture
}

fn copies(fixture: &Fixture) -> PathBuf {
    fixture.root.join("copies")
}

/// The names in the folder of the copies, which may not exist, without the lock of a backup.
fn names(fixture: &Fixture) -> Vec<String> {
    let entries = fs::read_dir(copies(fixture)).into_iter().flatten();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.retain(|name| name != LOCK);
    names.sort();
    names
}

/// What a copy holds, read from the store that it is restored to with the key of the vault.
fn read(fixture: &Fixture, copy: &Path) -> Vec<Record> {
    let key = fixture.vault.key.lock().unwrap().clone().unwrap();
    let key = Box::new(MemoryKey::new(key.try_into().unwrap()));
    let text = ads_core::memory_layers::DEFAULT_POLICY;
    let rule = folder_rule(MemoryLayersPolicy::from_toml(text).unwrap().into());
    let name = copy.file_name().unwrap().to_str().unwrap();
    let folder = ControlDir::open_user_owned(&fixture.root.join("read"), true).unwrap();
    let target = folder.path().join(name);
    let entry = KeyEntry {
        vault: &fixture.vault,
        name: SecretName::MemoryKey,
        key_id: "memory-key",
        admits: &|_| false,
    };
    restore(&fixture.folder(), copy, &target, &entry, None).unwrap();
    let store = Store::open_existing(
        &target,
        &fixture.folder(),
        key,
        rule,
        std::time::Duration::from_secs(5),
    );
    let store = store.unwrap();
    store.page(&Filter::default(), None, 1000).unwrap()
}

#[test]
fn it_says_where_the_copy_is_and_what_left_the_rotation() {
    let fixture = fixture("[retention]\nbackups_kept = 2\n");
    let (code, printed, text) = call(&fixture, &[], NOW);
    let copy = copies(&fixture).join(FIRST);
    assert_eq!((code, printed), (DONE, true), "{text}");
    assert!(text.contains(copy.to_str().unwrap()), "{text}");
    assert!(text.contains("1 events"), "{text}");
    assert!(text.contains("0 older copies"), "{text}");
    assert_eq!(text.lines().count(), 2, "{text}");
    assert_eq!(names(&fixture), [FIRST]);
    assert!(read(&fixture, &copy) == fixture.stored());

    assert_eq!(fixture.hook(&prompt(FOLDER, "second")), Outcome::Stored);
    json_of(&fixture, NOW + 1);
    let third = json_of(&fixture, NOW + 2);
    let copy = copies(&fixture).join("memory-backup-20260115T080000002Z.db");
    let expected = json!({
        "version": JSON_VERSION,
        "command": "backup",
        "path": copy.to_str().unwrap(),
        "events": 2,
        "removed": 1,
        "rotated": true,
        "left": [],
        "waiting": 0,
    });
    assert_eq!(third, expected);
    assert_eq!(names(&fixture).len(), 2);
    assert!(!names(&fixture).contains(&FIRST.to_owned()));
}

#[test]
fn health_counts_the_copies_it_makes() {
    let fixture = fixture("");
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    for count in 0..3 {
        let health = health::answer(&setup, &["--json".into()], NOW).unwrap();
        let health: Value = serde_json::from_str(&health.text).unwrap();
        assert_eq!(health["backups"], count);
        json_of(&fixture, NOW + count);
    }
}

#[test]
fn without_a_configured_folder_it_says_what_to_set() {
    let fixture = fixture("");
    fixture.write(POLICY_FILE, b"[backup]\nrecovery_code = \"off\"\n");
    let text = refused(&fixture, REFUSED);
    assert!(text.contains("set backup.directory"), "{text}");
    assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);
}

#[test]
fn without_a_store_nothing_is_created() {
    for code in ["off", "required"] {
        let fixture = Fixture::empty();
        fixture.set_policy_with_code(code, ISOLATION);
        let text = refused(&fixture, FAILED);
        assert!(text.contains("nothing is recorded yet"), "{text}");
        let advice = text.contains("`ads-memory recovery-code`");
        assert_eq!(advice, code == "required", "{text}");
        assert!(!fixture.database().exists() && !copies(&fixture).exists());
        assert!(fixture.vault.key.lock().unwrap().is_none());
    }
}

/// Not even for the events that wait, which other commands may store.
#[test]
fn a_store_that_is_lost_is_not_made_again() {
    let fixture = fixture("");
    let other = rusqlite::Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, "x")), Outcome::Spooled);
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    let (_, _, text) = call(&fixture, &[], NOW);
    assert!(text.contains("1 events were waiting"), "{text}");
    fs::remove_file(fixture.database()).unwrap();
    let text = refused(&fixture, FAILED);
    assert!(text.contains("nothing is recorded yet"), "{text}");
    assert!(!fixture.database().exists());
    assert_eq!(names(&fixture), [FIRST]);
}

#[test]
fn without_the_required_code_it_names_the_command_that_makes_one() {
    let fixture = fixture("");
    fixture.set_policy_with_code("required", ISOLATION);
    let text = refused(&fixture, REFUSED);
    assert!(text.contains("`ads-memory recovery-code`"), "{text}");
    assert!(!copies(&fixture).exists());

    let code = fixture.confirm_code();
    let (done, _, text) = call(&fixture, &[], NOW);
    assert_eq!(done, DONE, "{text}");
    assert!(!text.contains(&*code.groups()));
    assert_eq!(names(&fixture), [FIRST]);
}

#[test]
fn a_folder_inside_the_profile_is_refused() {
    let fixture = fixture("");
    let (code, printed, text) = call_in(&fixture, &fixture.root, &[], NOW);
    assert_eq!((code, printed), (REFUSED, false), "{text}");
    assert!(text.contains("outside the user profile"), "{text}");
    assert_silent(&fixture, &text);
    assert!(!copies(&fixture).exists());
}

#[test]
fn a_profile_that_cannot_be_compared_exits_3() {
    let fixture = fixture("");
    let above = if cfg!(windows) { r"C:\.." } else { "/.." };
    let (code, printed, text) = call_in(&fixture, above.as_ref(), &[], NOW);
    assert_eq!((code, printed), (FAILED, false), "{text}");
    assert!(text.contains("user profile"), "{text}");
    assert_silent(&fixture, &text);
    assert!(!copies(&fixture).exists());
}

#[test]
fn an_argument_is_refused_and_not_repeated() {
    let fixture = fixture("");
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    for args in [&[SENTINEL][..], &["--to", SENTINEL]] {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let refused = answer(&setup, &args, NOW).unwrap_err();
        assert_eq!(refused.code, BAD_ARGUMENT);
        assert!(refused.text.contains("usage: ads-memory backup [--json]"));
        assert!(!refused.text.contains(SENTINEL));
    }
    assert!(!copies(&fixture).exists());
}

#[test]
fn a_vault_or_policy_that_cannot_be_used_exits_3() {
    let mut fixture = fixture("");
    let restoring = lock::hold(&fixture.folder(), KEY_LOCK).unwrap();
    assert!(refused(&fixture, FAILED).contains("in use, try again"));
    drop(restoring);
    let key = fixture.vault.key.lock().unwrap().take();
    assert!(refused(&fixture, FAILED).contains("no memory key"));
    assert!(fixture.vault.key.lock().unwrap().is_none());
    *fixture.vault.key.lock().unwrap() = key;
    fixture.vault.broken = true;
    assert!(refused(&fixture, FAILED).contains("vault of the system"));
    fixture.write(POLICY_FILE, b"[retention]\nbackups_kept = 0\n");
    assert!(refused(&fixture, FAILED).contains("memory-layers.toml is not valid"));
    assert!(!copies(&fixture).exists());
}

#[cfg(unix)]
#[test]
fn a_disk_without_hard_links_is_refused() {
    const NOT_PERMITTED: i32 = 1;
    let fixture = fixture("");
    let failure = std::io::Error::from_raw_os_error(NOT_PERMITTED);
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let text = refused(&fixture, REFUSED);
    assert!(text.contains("disk with hard links"), "{text}");
    assert!(names(&fixture).is_empty());
}

/// As on a disk that is not connected.
#[test]
fn a_missing_folder_above_the_copies_is_told() {
    let fixture = fixture("");
    let folder = backup_folder(&fixture.root.join("absent").join("copies"));
    let policy = format!("[backup]\n{folder}\nrecovery_code = \"off\"\n");
    fixture.write(POLICY_FILE, policy.as_bytes());
    let text = refused(&fixture, FAILED);
    assert!(text.contains("above backup.directory"), "{text}");
    assert!(!fixture.root.join("absent").exists());
}

#[test]
fn a_name_that_is_taken_is_never_replaced() {
    let fixture = fixture("");
    json_of(&fixture, NOW);
    let before = fs::read(copies(&fixture).join(FIRST)).unwrap();
    let text = refused(&fixture, REFUSED);
    assert!(text.contains("already exists"), "{text}");
    assert!(fs::read(copies(&fixture).join(FIRST)).unwrap() == before);
}

/// The rename of an older copy works and its removal does not.
#[cfg(unix)]
#[test]
fn a_rotation_that_did_not_finish_and_a_file_left_are_told() {
    for json in [false, true] {
        let fixture = fixture("[retention]\nbackups_kept = 1\n");
        json_of(&fixture, NOW);
        // The first removal is of the temporary name of the new copy.
        ads_private_dir::BEFORE_REMOVE.with(|next| {
            *next.borrow_mut() = Some(Box::new(|| {
                ads_private_dir::BEFORE_REMOVE.with(|next| {
                    *next.borrow_mut() = Some(Box::new(|| {
                        let failure = std::io::ErrorKind::PermissionDenied.into();
                        ads_private_dir::ASIDE_FAILURE
                            .with(|next| *next.borrow_mut() = Some(failure));
                    }));
                });
            }));
        });
        let args: &[&str] = if json { &["--json"] } else { &[] };
        let (code, printed, text) = call(&fixture, args, NOW + 1);
        assert_eq!((code, printed), (DONE, true), "{text}");
        let names = names(&fixture);
        let left = names.iter().find(|name| name.starts_with(".ads-remove-"));
        let left = left.unwrap();
        if json {
            let found: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                (&found["removed"], &found["rotated"]),
                (&json!(0), &json!(false))
            );
            assert_eq!(found["left"], json!([left]));
        } else {
            assert!(text.contains("rotation did not finish"), "{text}");
            assert!(text.contains(left), "{text}");
        }
        let copy = copies(&fixture).join("memory-backup-20260115T080000001Z.db");
        assert_eq!(read(&fixture, &copy).len(), 1);
    }
}

/// The hook starts when the file of the copy is about to be made. It writes once, so at most one
/// attempt of the copy is lost.
#[test]
fn a_copy_made_while_a_hook_records_is_good_and_complete() {
    let fixture = Arc::new(fixture(""));
    let beside = fixture.clone();
    let started = Rc::new(RefCell::new(None));
    let handle = started.clone();
    BEFORE_CREATE.with(|next| {
        *next.borrow_mut() = Some(Box::new(move |_: &Path| {
            let hook = thread::spawn(move || beside.hook(&prompt(FOLDER, "beside")));
            *handle.borrow_mut() = Some(hook);
        }));
    });
    let made = json_of(&fixture, NOW);
    let hook = started.borrow_mut().take().expect("a hook ran");
    assert_eq!(hook.join().unwrap(), Outcome::Stored);
    let copy = read(&fixture, &copies(&fixture).join(FIRST));
    let stored = fixture.stored();
    assert_eq!(stored.len(), 2);
    assert_eq!(made["events"], copy.len());
    // Either the whole event of the hook is in it, or nothing of it.
    assert!(!copy.is_empty() && stored.ends_with(&copy));
    assert_eq!(names(&fixture), [FIRST]);
}

/// The policy is refused with the recorder on, and the folder with it off.
#[test]
fn an_empty_folder_is_named_with_the_recorder_on_and_off() {
    let fixture = fixture("");
    for (enabled, code) in [(true, FAILED), (false, REFUSED)] {
        let policy = format!(
            "[recorder]\nenabled = {enabled}\n[backup]\ndirectory = \"\"\n\
             recovery_code = \"off\"\n"
        );
        fixture.write(POLICY_FILE, policy.as_bytes());
        let text = refused(&fixture, code);
        assert!(text.contains("backup.directory"), "{text}");
    }
    // The file is read with both states of the recorder, so every command ends the same way.
    for enabled in [true, false] {
        for folder in ["copies", r"\\.\C:\copies"] {
            let policy =
                format!("[recorder]\nenabled = {enabled}\n[backup]\ndirectory = '{folder}'\n");
            fixture.write(POLICY_FILE, policy.as_bytes());
            let text = refused(&fixture, FAILED);
            assert!(text.contains("backup.directory must"), "{text}");
        }
    }
    // The parser quotes the line it refuses.
    let policy = format!("[backup]\ndirectory = \"{SENTINEL}\n");
    fixture.write(POLICY_FILE, policy.as_bytes());
    let text = refused(&fixture, FAILED);
    assert!(text.contains("memory-layers.toml is not valid"), "{text}");
}

#[test]
fn a_second_backup_is_refused_as_busy() {
    let fixture = fixture("");
    let folder = ControlDir::open_user_owned(&copies(&fixture), true).unwrap();
    let _first = lock::hold(&folder, LOCK).unwrap();
    let text = refused(&fixture, FAILED);
    assert!(text.contains("memory: Busy"), "{text}");
    assert!(names(&fixture).is_empty());
}

#[test]
fn the_copies_do_not_go_to_the_folders_of_the_program() {
    let fixture = fixture("");
    let queue = fixture.home.join("memory-spool");
    for folder in [&queue, &fixture.home] {
        let policy = format!(
            "[backup]\n{}\nrecovery_code = \"off\"\n",
            backup_folder(folder)
        );
        fixture.write(ads_memory_cli::hook::POLICY_FILE, policy.as_bytes());
        let text = refused(&fixture, REFUSED);
        assert!(text.contains("private folder of the memory"), "{text}");
        assert!(!queue.exists() && holding(&fixture.home, "memory-backup-").is_empty());
    }
}
