//! `restore` over synthetic copies: exit code, text, `--json`, and what is on the disk and in the
//! vault after it.

mod support;

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::backup::KeyEntry;
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory::recovery::Code;
use ads_memory::store::{Record, Store};
use ads_memory_cli::commands::restore::{restore, type_code};
use ads_memory_cli::commands::{
    BAD_ARGUMENT, DONE, FAILED, JSON_VERSION, REFUSED, Report, backup, delete, health, search,
};
use ads_memory_cli::hook::{Outcome, POLICY_FILE, Reason, Setup};
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use serde_json::{Value, json};
use support::*;

/// 2026-01-15, 08:00 UTC.
const NOW: i64 = 1_768_464_000_000;
const COPY: &str = "memory-backup-20260115T080000000Z.db";
const PROFILE: &str = if cfg!(windows) {
    r"C:\no-such-profile"
} else {
    "/no-such-profile"
};
const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";

/// A copy with one prompt, made by the command, and the code that opens it.
struct Source {
    fixture: Fixture,
    copy: PathBuf,
    code: String,
}

fn setup(fixture: &Fixture) -> Setup<'_> {
    Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    }
}

fn words(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn source() -> Source {
    let fixture = Fixture::new(&format!("{ISOLATION}{QUICK}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    let code = fixture.confirm_code().groups().to_string();
    fixture.set_policy_with_code("required", &format!("{ISOLATION}{QUICK}"));
    let made = backup::make(&setup(&fixture), Some(Path::new(PROFILE)), &[], NOW);
    assert_eq!(made.unwrap().code, DONE);
    let copy = fixture.root.join("copies").join(COPY);
    Source {
        fixture,
        copy,
        code,
    }
}

/// Exit code, whether it goes to the standard output, and what is shown.
type Shown = (u8, bool, String);

fn shown(answer: Result<Report, Report>) -> Shown {
    match answer {
        Ok(answer) => (answer.code, true, answer.text),
        Err(failure) => (failure.code, false, failure.text),
    }
}

fn run(
    fixture: &Fixture,
    vault: &dyn Vault,
    args: &[&str],
    code: impl FnOnce() -> Result<Code, Report>,
) -> Shown {
    let home = &fixture.home;
    shown(restore(&Setup { home, vault }, &words(args), code))
}

/// With `typed` as what the person types, and a check that it is not shown.
fn typing(fixture: &Fixture, args: &[&str], typed: &str) -> Shown {
    let mut screen = Vec::new();
    let answer = run(fixture, &fixture.vault, args, || {
        type_code(&mut typed.as_bytes(), &mut screen)
    });
    let screen = String::from_utf8(screen).unwrap();
    assert!(screen.starts_with("Type the recovery code"), "{screen}");
    for line in typed.lines().filter(|line| !line.is_empty()) {
        assert!(!screen.contains(line) && !answer.2.contains(line));
    }
    answer
}

fn without_code(fixture: &Fixture, args: &[&str]) -> Shown {
    run(fixture, &fixture.vault, args, || {
        panic!("a code was asked for")
    })
}

/// A failure names no path and no text, and leaves neither a new file nor a new key.
#[track_caller]
fn assert_refused(fixture: &Fixture, answer: Shown, code: u8, part: &str) {
    let (found, printed, text) = answer;
    assert_eq!((found, printed), (code, false), "{text}");
    assert!(text.contains(part), "{text}");
    for private in ["hook-", SENTINEL, FOLDER, "session-1"] {
        assert!(!text.contains(private), "{text}");
    }
    assert!(holding(&fixture.root, "memory.db").is_empty());
}

fn key(fixture: &Fixture) -> Option<Vec<u8>> {
    fixture.vault.key.lock().unwrap().clone()
}

#[test]
fn a_store_is_recorded_copied_restored_with_the_code_and_searched() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    // A new computer: no folder, no policy and an empty vault.
    let new = Fixture::empty();
    fs::remove_dir(&new.home).unwrap();
    let typed = format!("{}\n", source.code.to_lowercase());
    let (code, printed, text) = typing(&new, &[copy], &typed);
    assert_eq!((code, printed), (DONE, true), "{text}");
    for part in [
        new.database().to_str().unwrap(),
        "1 events",
        "key was put into the vault",
        "deleted after the copy was made are there again",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(key(&new), key(&source.fixture));

    let found = search::answer(&setup(&new), &words(&[SENTINEL]), NOW).unwrap();
    assert!(found.text.contains("session-1"), "{}", found.text);
    let health = health::answer(&setup(&new), &[], NOW).unwrap();
    assert_eq!(health.code, DONE, "{}", health.text);
    assert!(new.stored() == source.fixture.stored());
}

#[test]
fn with_the_key_in_the_vault_no_code_is_asked_for_and_deleted_events_are_back() {
    let source = source();
    let fixture = &source.fixture;
    let selection = ["--session", "session-1", "--json"];
    let counted = delete::answer(&setup(fixture), &words(&selection), NOW).unwrap();
    let counted: Value = serde_json::from_str(&counted.text).unwrap();
    let confirm = counted["code"].as_str().unwrap();
    let confirmed = [&selection[..], &["--confirm", confirm]].concat();
    delete::answer(&setup(fixture), &words(&confirmed), NOW).unwrap();
    assert!(fixture.stored().is_empty());

    let target = fixture.root.join("restored").join("other.db");
    let (copy, to) = (source.copy.to_str().unwrap(), target.to_str().unwrap());
    let (code, printed, text) = without_code(fixture, &[copy, "--to", to, "--json"]);
    assert_eq!((code, printed), (DONE, true), "{text}");
    let expected = json!({
        "version": JSON_VERSION,
        "command": "restore",
        "path": to,
        "events": 1,
        "key_stored": false,
        "deleted_after_copy_restored": true,
        "flush_failed": false,
        "left": [],
        "waiting": 0,
    });
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), expected);
    assert!(target.exists() && fixture.stored().is_empty());
}

#[test]
fn the_place_of_the_store_comes_from_the_policy() {
    let source = source();
    let fixture = Fixture::empty();
    let place = fixture.root.join("place").join("own.db");
    let policy = format!("[store]\n{}\n", path_line("path", &place));
    fixture.write(POLICY_FILE, policy.as_bytes());
    *fixture.vault.key.lock().unwrap() = key(&source.fixture);
    let (code, _, text) = without_code(&fixture, &[source.copy.to_str().unwrap()]);
    assert_eq!(code, DONE, "{text}");
    assert!(text.contains(place.to_str().unwrap()), "{text}");
    assert!(text.contains("already had the memory key"), "{text}");
    assert!(place.exists() && !fixture.database().exists());
}

#[test]
fn a_file_that_is_there_is_refused_and_stays() {
    let source = source();
    let before = fs::read(source.fixture.database()).unwrap();
    let args = [source.copy.to_str().unwrap()];
    let (code, printed, text) = without_code(&source.fixture, &args);
    assert_eq!((code, printed), (REFUSED, false), "{text}");
    for part in ["already exists", "move it away", "--to"] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains(source.fixture.root.to_str().unwrap()));
    assert!(fs::read(source.fixture.database()).unwrap() == before);
}

#[test]
fn a_code_that_does_not_open_the_copy_leaves_nothing() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let new = Fixture::empty();
    // A later code of the same store, and the one of another store.
    let later = source.fixture.confirm_code().groups().to_string();
    let other = self::source().code;
    for (code, part) in [(later, "does not open this copy"), (other, "another store")] {
        let answer = typing(&new, &[copy], &format!("{code}\n"));
        assert_refused(&new, answer, REFUSED, part);
        assert_eq!(key(&new), None);
    }
}

#[test]
fn a_copy_without_a_code_is_told() {
    let source = source();
    let fixture = &source.fixture;
    fixture.set_policy_with_code("off", &format!("{ISOLATION}{QUICK}"));
    let profile = Some(Path::new(PROFILE));
    backup::make(&setup(fixture), profile, &[], NOW + 1).unwrap();
    let copy = source
        .copy
        .with_file_name("memory-backup-20260115T080000001Z.db");
    let new = Fixture::empty();
    let typed = format!("{}\n", source.code);
    let answer = typing(&new, &[copy.to_str().unwrap()], &typed);
    assert_refused(&new, answer, REFUSED, "no recovery code");
    assert_eq!(key(&new), None);
}

/// With `--code` the code is asked for also with a key in the vault.
#[test]
fn another_key_in_the_vault_is_never_replaced() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let new = Fixture::empty();
    *new.vault.key.lock().unwrap() = Some(vec![7; 32]);
    let answer = without_code(&new, &[copy]);
    assert_refused(&new, answer, FAILED, "store with another memory key");
    let answer = typing(&new, &[copy, "--code"], &format!("{}\n", source.code));
    assert_refused(&new, answer, FAILED, "vault has another memory key");
    assert_eq!(key(&new), Some(vec![7; 32]));

    *new.vault.key.lock().unwrap() = key(&source.fixture);
    let (code, _, text) = typing(&new, &[copy, "--code"], &format!("{}\n", source.code));
    assert_eq!(code, DONE, "{text}");
}

#[test]
fn a_damaged_copy_and_a_file_that_is_no_copy_leave_nothing() {
    let source = source();
    let mut damaged = fs::read(&source.copy).unwrap();
    let middle = damaged.len() / 2;
    damaged[middle..].fill(0x5a);
    let new = Fixture::empty();
    let copy = new.root.join("copy.db");
    for bytes in [&damaged[..], b"", b"a plain text that is no copy at all"] {
        fs::write(&copy, bytes).unwrap();
        let typed = format!("{}\n", source.code);
        let answer = typing(&new, &[copy.to_str().unwrap()], &typed);
        assert_refused(&new, answer, FAILED, "damaged or is not a memory copy");
        assert_eq!(key(&new), None);
    }
    fs::remove_file(&copy).unwrap();
    let typed = format!("{}\n", source.code);
    let answer = typing(&new, &[copy.to_str().unwrap()], &typed);
    assert_refused(&new, answer, FAILED, "that the copy exists");
    assert_eq!(key(&new), None);
}

/// The same limit and the same refusal as in `recovery-code`.
#[test]
fn a_wrong_text_can_be_typed_again_and_no_text_leaves() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let new = Fixture::empty();
    let long = format!("{:257}", source.code);
    let typed = format!("synthetic-text\n{long}\n\n");
    let answer = typing(&new, &[copy], &typed);
    assert_refused(&new, answer, REFUSED, "no code was typed");
    let answer = typing(&new, &[copy], "");
    assert_refused(&new, answer, REFUSED, "no code was typed");
    let typed = format!("{long}\n{:256}\r\n", source.code);
    let (code, _, text) = typing(&new, &[copy], &typed);
    assert_eq!(code, DONE, "{text}");
}

#[test]
fn a_wrong_argument_is_refused_and_not_repeated() {
    let new = Fixture::empty();
    fs::remove_dir(&new.home).unwrap();
    for args in [
        &[][..],
        &["--code"],
        &["copy.db", SENTINEL],
        &["copy.db", "--code", SENTINEL],
        &["copy.db", "--to"],
        &["copy.db", "--to", SENTINEL],
        &["copy.db", "--other", SENTINEL],
    ] {
        let answer = without_code(&new, args);
        assert_refused(&new, answer, BAD_ARGUMENT, "usage: ads-memory restore");
    }
    assert!(!new.home.exists());
}

#[test]
fn a_vault_a_lock_or_a_policy_that_cannot_be_used_exits_3() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let mut new = Fixture::empty();
    *new.vault.key.lock().unwrap() = key(&source.fixture);
    let held = lock::hold(&new.folder(), KEY_LOCK).unwrap();
    let answer = without_code(&new, &[copy]);
    drop(held);
    assert_refused(&new, answer, FAILED, "Busy");
    new.vault.broken = true;
    let answer = without_code(&new, &[copy]);
    assert_refused(&new, answer, FAILED, "vault of the system");
    new.write(POLICY_FILE, b"[retention]\nbackups_kept = 0\n");
    let answer = without_code(&new, &[copy]);
    assert_refused(&new, answer, FAILED, "memory-layers.toml is not valid");
}

/// Has the key only the first time it is read, or never gives it back.
struct OddVault {
    inner: FakeVault,
    loses_the_key: bool,
    was_read: AtomicBool,
}

impl OddVault {
    fn new(key: Option<Vec<u8>>, loses_the_key: bool) -> Self {
        let inner = FakeVault::default();
        *inner.key.lock().unwrap() = key;
        Self {
            inner,
            loses_the_key,
            was_read: AtomicBool::new(false),
        }
    }
}

impl Vault for OddVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.inner.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        let again = self.was_read.swap(true, Ordering::Relaxed);
        if self.loses_the_key && again {
            return Ok(None);
        }
        self.inner.read(name)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }
}

/// The error of the library tells it, and what to do.
#[test]
fn a_key_that_changes_after_the_first_look_is_told() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let new = Fixture::empty();
    let vault = OddVault::new(key(&source.fixture), true);
    let answer = run(&new, &vault, &[copy], || panic!("a code was asked for"));
    assert_refused(&new, answer, FAILED, "repeat the command");

    let answer = run(&new, &new.vault, &[copy], || {
        *new.vault.key.lock().unwrap() = Some(vec![7; 32]);
        Ok(Code::parse(&source.code).unwrap())
    });
    assert_refused(&new, answer, FAILED, "vault has another memory key");
    assert_eq!(key(&new), Some(vec![7; 32]));
}

#[cfg(unix)]
#[test]
fn a_key_that_could_not_be_removed_is_told() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let new = Fixture::empty();
    let vault = OddVault::new(None, false);
    let code = || Ok(Code::parse(&source.code).unwrap());
    let failure = std::io::Error::from_raw_os_error(1);
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let answer = run(&new, &vault, &[copy], code);
    assert_refused(&new, answer, FAILED, "memory key in the vault");
    // As the answer says, the next try accepts that key.
    let (code, _, text) = run(&new, &vault, &[copy], || panic!("a code was asked for"));
    assert_eq!(code, DONE, "{text}");
}

/// Leaves one event waiting in a store that has another.
fn spooled(fixture: &Fixture) {
    assert_eq!(fixture.hook(&prompt(FOLDER, "stored")), Outcome::Stored);
    let other = rusqlite::Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(fixture.hook(&prompt(FOLDER, "waits")), Outcome::Spooled);
    other.execute_batch("ROLLBACK").unwrap();
}

/// Two stores with two keys: the key of one would leave the waiting event of the other unreadable.
#[test]
fn a_key_that_does_not_open_the_waiting_events_is_not_installed() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let typed = format!("{}\n", source.code);
    let other = Fixture::new(&format!("{ISOLATION}{QUICK}"));
    spooled(&other);
    let own_key = other.vault.key.lock().unwrap().take();
    let target = other.root.join("restored").join("new.db");
    let to = target.to_str().unwrap();
    let (code, printed, text) = typing(&other, &[copy, "--to", to], &typed);
    assert_eq!((code, printed), (REFUSED, false), "{text}");
    assert!(text.contains("memory-spool"), "{text}");
    assert_eq!(key(&other), None);
    assert!(!target.exists());

    // With its own key back, the event is stored.
    *other.vault.key.lock().unwrap() = own_key;
    assert_eq!(other.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(other.stored().len(), 3);
}

/// The copy of the same store has the key of the events that wait.
#[test]
fn a_key_that_opens_the_waiting_events_is_installed() {
    let source = source();
    let fixture = &source.fixture;
    let policy = format!("{ISOLATION}{QUICK}");
    spooled(fixture);
    fixture.vault.key.lock().unwrap().take();
    fs::remove_file(fixture.database()).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(fixture.home.join(format!("memory.db{suffix}")));
    }
    let copy = source.copy.to_str().unwrap();
    let (code, _, text) = typing(fixture, &[copy], &format!("{}\n", source.code));
    assert_eq!(code, DONE, "{text}");
    assert!(text.contains("1 events were waiting"), "{text}");
    fixture.set_policy(&policy);
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert!(fixture.stored().iter().any(|event| event.body == "waits"));
}

/// The recorder takes such a file for an event, and removes it.
#[test]
fn a_store_does_not_go_to_the_folders_of_the_program() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    let event = "0123456789abcdef0123456789abcdef";
    for made in [true, false] {
        for name in [
            &format!("memory-spool/{event}"),
            "memory-drops",
            "new/memory.db",
        ] {
            let new = Fixture::empty();
            *new.vault.key.lock().unwrap() = key(&source.fixture);
            let spool = new.home.join("memory-spool");
            if made {
                ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
            }
            let target = new.home.join(name);
            let answer = without_code(&new, &[copy, "--to", target.to_str().unwrap()]);
            assert_refused(&new, answer, REFUSED, "private folder of the memory");
            let policy = format!("[store]\n{}\n", path_line("path", &target));
            new.write(POLICY_FILE, policy.as_bytes());
            let (code, printed, text) = without_code(&new, &[copy]);
            assert_eq!((code, printed), (FAILED, false), "{text}");
            assert!(text.contains("store.path is not accepted"), "{text}");
            assert!(!text.contains(new.root.to_str().unwrap()), "{text}");
            assert!(!target.exists() && spool.exists() == made);
        }
    }
}

/// By the real path of the folder, whatever link leads to it.
#[cfg(unix)]
#[test]
fn a_link_to_the_folder_of_the_waiting_events_is_refused() {
    let source = source();
    let new = Fixture::empty();
    *new.vault.key.lock().unwrap() = key(&source.fixture);
    let spool = new.home.join("memory-spool");
    ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    // Outside the folder that is searched afterwards.
    let link = source.fixture.root.join("link");
    std::os::unix::fs::symlink(&new.root, &link).unwrap();
    let target = link.join("ads/memory-spool/0123456789abcdef0123456789abcdef");
    let args = [
        source.copy.to_str().unwrap(),
        "--to",
        target.to_str().unwrap(),
    ];
    let answer = without_code(&new, &args);
    assert_refused(&new, answer, REFUSED, "private folder of the memory");
    assert!(new.spooled().is_empty());
    // The usual place of the store is allowed by any path.
    let usual = link.join("ads/memory.db");
    let (code, _, text) = without_code(&new, &[args[0], "--to", usual.to_str().unwrap()]);
    assert_eq!(code, DONE, "{text}");
}

#[test]
fn a_target_that_does_not_end_with_its_name_is_refused() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    for end in ["/", "/."] {
        let new = Fixture::empty();
        *new.vault.key.lock().unwrap() = key(&source.fixture);
        let target = format!(
            "{}{end}",
            new.root.join("restored").join("new.db").display()
        );
        let answer = without_code(&new, &[copy, "--to", &target]);
        assert_refused(&new, answer, BAD_ARGUMENT, "ends with the name");
        assert!(!new.root.join("restored").exists());
    }
}

/// Empties the queue when the library looks at the key: the first look is of the command.
struct Draining<'a>(&'a Fixture, AtomicBool);

impl Vault for Draining<'_> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.0.vault.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        if self.1.swap(true, Ordering::Relaxed) {
            for event in self.0.spooled() {
                fs::remove_file(self.0.home.join("memory-spool").join(event)).unwrap();
            }
        }
        self.0.vault.read(name)
    }
    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        self.0.vault.remove(name)
    }
}

#[test]
fn the_waiting_events_are_counted_before_the_copy_is_read() {
    let source = source();
    let fixture = &source.fixture;
    spooled(fixture);
    let vault = Draining(fixture, AtomicBool::new(false));
    let target = fixture.root.join("restored").join("new.db");
    let args = [
        source.copy.to_str().unwrap(),
        "--to",
        target.to_str().unwrap(),
    ];
    let (code, _, text) = run(fixture, &vault, &args, || panic!("a code was asked for"));
    assert_eq!(code, DONE, "{text}");
    assert!(fixture.spooled().is_empty());
    assert!(text.contains("1 events were waiting"), "{text}");
}

/// The policy of `source`, with the store at `path`.
fn with_store_at(path: &Path) -> String {
    format!("{ISOLATION}{QUICK}[store]\n{}\n", path_line("path", path))
}

/// SQLite would take the restored file for its own beside the live store, and refuse that store.
#[test]
fn a_store_is_not_restored_to_the_name_of_a_file_of_another() {
    let source = source();
    let (fixture, copy) = (&source.fixture, source.copy.to_str().unwrap());
    let mut found = Vec::new();
    for suffix in ["-journal", "-wal", "-shm", "-JOURNAL", "-Wal", "-shM"] {
        let folder = fixture.root.join(format!("live{suffix}"));
        let live = folder.join("live.db");
        ads_private_dir::ControlDir::open_user_owned(&folder, true).unwrap();
        fixture.set_policy(&with_store_at(&live));
        assert_eq!(fixture.hook(&prompt(FOLDER, "before")), Outcome::Stored);
        let target = folder.join(format!("live.db{suffix}"));
        let (code, ..) = without_code(fixture, &[copy, "--to", target.to_str().unwrap()]);
        let after = fixture.hook(&prompt(FOLDER, "after"));
        found.push((suffix, code, target.exists(), after));
    }
    let expected = found
        .iter()
        .map(|(suffix, ..)| (*suffix, REFUSED, false, Outcome::Stored));
    assert_eq!(found, expected.collect::<Vec<_>>());
}

/// The file tells a store from a copy: its name does not.
#[test]
fn a_copy_is_no_store_and_a_store_may_have_the_name_of_one() {
    let source = source();
    let fixture = &source.fixture;
    let bytes = fs::read(&source.copy).unwrap();
    let renamed = source.copy.with_file_name("renamed.db");
    for path in [&source.copy, &renamed] {
        if path == &renamed {
            fs::rename(&source.copy, path).unwrap();
        }
        fixture.set_policy(&with_store_at(path));
        let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
        assert_eq!(outcome, Outcome::Dropped(Reason::StoreFailed));
        let (code, _, text) = shown(search::answer(&setup(fixture), &words(&[SENTINEL]), NOW));
        assert_eq!(code, FAILED, "{text}");
        assert!(text.contains("restore"), "{text}");
        assert!(fs::read(path).unwrap() == bytes);
    }

    let target = source
        .copy
        .with_file_name("memory-backup-20250101T000000000Z.db");
    let args = [renamed.to_str().unwrap(), "--to", target.to_str().unwrap()];
    let (code, _, text) = without_code(fixture, &args);
    assert_eq!(code, DONE, "{text}");
    fixture.set_policy(&with_store_at(&target));
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
}

/// Runs `act` before the `call`th folder that is opened from now, counted from 1.
fn before_open(call: u32, act: Box<dyn FnOnce()>) {
    let act = match call {
        1 => act,
        _ => Box::new(move || before_open(call - 1, act)),
    };
    ads_private_dir::BEFORE_OPEN.with(|next| *next.borrow_mut() = Some(act));
}

/// The recorder has the earlier key and found the store busy; its event is not in the queue yet.
#[test]
fn a_restore_does_not_change_the_key_of_an_event_on_its_way_to_the_queue() {
    let source = source();
    let other = Rc::new(Fixture::new(&format!("{ISOLATION}{QUICK}")));
    assert_eq!(other.hook(&prompt(FOLDER, "stored")), Outcome::Stored);
    let earlier = key(&other);
    let target = other.root.join("restored").join("new.db");
    let answer = Rc::new(RefCell::new(None));
    let restore = {
        let (other, target, answer) = (other.clone(), target.clone(), answer.clone());
        let (copy, code) = (source.copy.clone(), source.code.clone());
        move || {
            assert!(other.home.join("memory-spool").exists() && other.spooled().is_empty());
            other.vault.key.lock().unwrap().take();
            let args = [copy.to_str().unwrap(), "--to", target.to_str().unwrap()];
            let code = || Ok(Code::parse(&code).unwrap());
            *answer.borrow_mut() = Some(run(&other, &other.vault, &args, code));
        }
    };
    let busy = rusqlite::Connection::open(other.database()).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The folders of the program, of the store and of the queue.
    before_open(3, Box::new(restore));
    assert_eq!(other.hook(&prompt(FOLDER, "waits")), Outcome::Spooled);
    busy.execute_batch("ROLLBACK").unwrap();

    let (code, _, text) = answer.take().unwrap();
    if code == DONE {
        // What the next recorder of the restored store then does with the event.
        other.set_policy(&with_store_at(&target));
        assert_eq!(other.hook(&prompt(FOLDER, "next")), Outcome::Stored);
        let unreadable = lost(&other.folder(), Reason::SpoolUnreadable);
        panic!("the key was replaced, and {unreadable} waiting events were removed");
    }
    assert_eq!(code, FAILED, "{text}");
    assert!(text.contains("Busy"), "{text}");
    assert!(key(&other).is_none() && !target.exists());
    *other.vault.key.lock().unwrap() = earlier;
    assert_eq!(other.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(other.stored().len(), 3);
}

/// A key under a name of its own, as a program that uses the library may give it.
#[derive(Clone, Copy)]
struct Named(&'static str);

const NAMED_KEY: [u8; 32] = [5; 32];

impl KeyProvider for Named {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        let id = KeyId::new(self.0)?;
        let key = self.by_id(&id)?;
        Ok((id, key))
    }
    fn by_id(&self, id: &KeyId) -> Result<SecretKey, CipherError> {
        let own = id.as_str() == self.0;
        own.then(|| SecretKey::new(&NAMED_KEY))
            .ok_or(CipherError::KeyUnavailable)
    }
}

/// `source` for a store with one event, made by the library with this name for its key.
fn source_named(name: &'static str) -> Source {
    let fixture = Fixture::empty();
    *fixture.vault.key.lock().unwrap() = Some(NAMED_KEY.to_vec());
    let path = fixture.root.join("library").join("own.db");
    let wait = std::time::Duration::from_secs(5);
    let keys = Box::new(Named(name));
    let mut store = Store::open(&path, &fixture.folder(), keys, Box::new(|_| None), wait).unwrap();
    let event = Record {
        id: "event-1".into(),
        session: "session-1".into(),
        tool: "claude".into(),
        kind: CaptureEvent::Prompt,
        time_ms: NOW,
        imported: false,
        folder: None,
        title: String::new(),
        body: SENTINEL.into(),
    };
    store.write(&[event]).unwrap();
    let new = store.create_recovery_code(&fixture.vault, SecretName::MemoryKey);
    let new = new.unwrap();
    let code = new.groups().to_string();
    let typed = Code::parse(&code).unwrap();
    store.confirm_recovery_code(&new, &typed).unwrap();
    let copies = backup_folder(&fixture.root.join("copies"));
    let policy = DEFAULT_POLICY.replace("directory = \"\"", &copies);
    let policy = MemoryLayersPolicy::from_toml(&policy).unwrap();
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    Source {
        fixture,
        copy,
        code,
    }
}

#[test]
fn a_copy_with_another_name_for_its_key_is_refused_before_anything_is_written() {
    let source = source_named("memory-1");
    let copy = source.copy.to_str().unwrap();
    for own_key in [None, Some(NAMED_KEY.to_vec())] {
        let new = Fixture::empty();
        *new.vault.key.lock().unwrap() = own_key.clone();
        let answer = match own_key {
            None => typing(&new, &[copy], &format!("{}\n", source.code)),
            Some(_) => without_code(&new, &[copy]),
        };
        assert_refused(&new, answer, FAILED, "store whose key has another name");
        assert_eq!(key(&new), own_key);
        assert_eq!(fs::read_dir(&new.home).unwrap().count(), 0);
    }
}

/// The recorder is asked, not only the answer of the restore.
#[test]
fn the_recorder_opens_every_store_that_the_command_restores() {
    let found = ["memory-key", "memory-1"].map(|name| {
        let source = source_named(name);
        let new = Fixture::new(&format!("{ISOLATION}{QUICK}"));
        let typed = format!("{}\n", source.code);
        let (code, ..) = typing(&new, &[source.copy.to_str().unwrap()], &typed);
        let next = (code == DONE).then(|| new.hook(&prompt(FOLDER, "next")));
        let events = (next == Some(Outcome::Stored)).then(|| new.stored().len());
        (name, code, next, events)
    });
    let expected = [
        ("memory-key", DONE, Some(Outcome::Stored), Some(2)),
        ("memory-1", FAILED, None, None),
    ];
    assert_eq!(found, expected);
}

/// The program of the library restores its own copy: the entry of its vault has one name, and its
/// provider answers for another.
#[test]
fn a_program_restores_the_copy_of_a_store_with_its_own_names() {
    let source = source_named("memory-1");
    for own_key in [None, Some(NAMED_KEY.to_vec())] {
        let new = Fixture::empty();
        *new.vault.key.lock().unwrap() = own_key;
        let entry = KeyEntry {
            vault: &new.vault,
            name: SecretName::MemoryKey,
            key_id: "memory-1",
            admits: &|_| true,
        };
        let code = Code::parse(&source.code).unwrap();
        let (home, target) = (new.folder(), new.root.join("restored").join("own.db"));
        let restored =
            ads_memory::backup::restore(&home, &source.copy, &target, &entry, Some(&code));
        assert_eq!(restored.map(|restored| restored.events), Ok(1));
        let wait = std::time::Duration::from_secs(5);
        let keys = Box::new(Named("memory-1"));
        let store = Store::open_existing(&target, &home, keys, Box::new(|_| None), wait).unwrap();
        let events = store.session("session-1").unwrap();
        assert_eq!((events.len(), &*events[0].body), (1, SENTINEL));
    }
}

/// Runs `act` when the restored store has its name; the flush of its folder then fails.
fn fail_the_flush_after(act: impl FnOnce() + 'static) {
    let hook = move || {
        act();
        let failure = std::io::Error::other("synthetic");
        ads_private_dir::SYNC_DIRECTORY_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    };
    // The temporary name is removed just after the final one was given.
    ads_private_dir::BEFORE_REMOVE.with(|next| *next.borrow_mut() = Some(Box::new(hook)));
}

const NOT_CONFIRMED: &str = "did not confirm yet that it is on the disk";

#[test]
fn an_event_that_is_stored_before_the_flush_fails_stays() {
    let source = source();
    let new = Rc::new(Fixture::new(&format!("{ISOLATION}{QUICK}")));
    *new.vault.key.lock().unwrap() = key(&source.fixture);
    let outcome = Rc::new(RefCell::new(None));
    let (recorder, seen) = (new.clone(), outcome.clone());
    fail_the_flush_after(move || {
        *seen.borrow_mut() = Some(recorder.hook(&prompt(FOLDER, "meanwhile")));
    });
    let answer = without_code(&new, &[source.copy.to_str().unwrap()]);
    assert_eq!(outcome.take(), Some(Outcome::Stored));
    assert!(new.database().exists(), "the event is gone: {answer:?}");
    assert!(new.stored().iter().any(|event| event.body == "meanwhile"));
    let (code, printed, text) = answer;
    assert_eq!((code, printed), (DONE, true), "{text}");
    assert!(text.contains(NOT_CONFIRMED), "{text}");
}

#[test]
fn a_store_and_its_new_key_stay_together_when_the_flush_fails() {
    let source = source();
    let new = Fixture::new(&format!("{ISOLATION}{QUICK}"));
    fail_the_flush_after(|| ());
    let copy = source.copy.to_str().unwrap();
    let typed = format!("{}\n", source.code);
    let (code, printed, text) = typing(&new, &[copy, "--json"], &typed);
    assert_eq!((code, printed), (DONE, true), "{text}");
    let fields: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&fields["flush_failed"], &fields["key_stored"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(key(&new), key(&source.fixture));
    assert_eq!(new.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(new.stored().len(), 2);
}

/// On Unix the new store has both names for a moment.
#[cfg(unix)]
#[test]
fn a_temporary_name_that_stays_is_told_and_the_store_is_kept() {
    let source = source();
    let new = Fixture::new(&format!("{ISOLATION}{QUICK}"));
    *new.vault.key.lock().unwrap() = key(&source.fixture);
    ads_private_dir::BEFORE_REMOVE.with(|next| {
        *next.borrow_mut() = Some(Box::new(|| {
            let failure = std::io::ErrorKind::PermissionDenied.into();
            ads_private_dir::ASIDE_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
        }));
    });
    let copy = source.copy.to_str().unwrap();
    let (code, _, text) = without_code(&new, &[copy, "--json"]);
    assert_eq!(code, DONE, "{text}");
    let fields: Value = serde_json::from_str(&text).unwrap();
    let left = fields["left"][0].as_str().unwrap();
    assert!(new.home.join(left).is_file(), "{text}");
    assert_eq!(new.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(new.stored().len(), 2);
}

/// Runs `act` with the temporary name, once the restored store has its final one.
#[cfg(unix)]
fn with_the_temporary_name(home: &Path, act: impl FnOnce(PathBuf) + 'static) {
    let home = home.to_owned();
    ads_private_dir::BEFORE_REMOVE.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || {
            assert!(home.join("memory.db").is_file());
            let mut entries = fs::read_dir(&home)
                .unwrap()
                .map(|entry| entry.unwrap().path());
            act(entries
                .find(|path| path.extension() == Some("tmp".as_ref()))
                .unwrap());
        }));
    });
}

#[cfg(unix)]
#[test]
fn another_file_under_the_temporary_name_is_not_told_as_left() {
    let source = source();
    let copy = source.copy.to_str().unwrap();
    for args in [&[copy][..], &[copy, "--json"]] {
        let new = Fixture::new(&format!("{ISOLATION}{QUICK}"));
        *new.vault.key.lock().unwrap() = key(&source.fixture);
        let other = Rc::new(RefCell::new(PathBuf::new()));
        let seen = other.clone();
        with_the_temporary_name(&new.home, move |path| {
            fs::remove_file(&path).unwrap();
            fs::write(&path, "mine").unwrap();
            *seen.borrow_mut() = path;
        });
        let (code, _, text) = without_code(&new, args);
        assert_eq!(code, DONE, "{text}");
        let other = other.take();
        assert_eq!(fs::read(&other).unwrap(), b"mine");
        let name = other.file_name().unwrap().to_str().unwrap();
        assert!(!text.contains(name) && !text.contains("remove"), "{text}");
        if args.contains(&"--json") {
            let fields: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(fields["left"], json!([]));
        }
        assert_eq!(new.hook(&prompt(FOLDER, "next")), Outcome::Stored);
        assert_eq!(new.stored().len(), 2);
    }
}

/// The removal fails before it gives the file another name.
#[cfg(unix)]
#[test]
fn a_temporary_name_is_told_only_while_its_file_is_there() {
    let source = source();
    for gone in [false, true] {
        let new = Fixture::new(&format!("{ISOLATION}{QUICK}"));
        *new.vault.key.lock().unwrap() = key(&source.fixture);
        with_the_temporary_name(&new.home, move |path| {
            let failure = std::io::ErrorKind::PermissionDenied.into();
            ads_private_dir::RENAME_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
            let remove = move || fs::remove_file(path).unwrap();
            ads_private_dir::AFTER_CHECK
                .with(|next| *next.borrow_mut() = gone.then_some(Box::new(remove) as _));
        });
        let (code, _, text) = without_code(&new, &[source.copy.to_str().unwrap(), "--json"]);
        assert_eq!(code, DONE, "{text}");
        let fields: Value = serde_json::from_str(&text).unwrap();
        let left = fields["left"].as_array().unwrap();
        assert_eq!(left.len(), usize::from(!gone), "{text}");
        let is_there = |name: &Value| new.home.join(name.as_str().unwrap()).is_file();
        assert!(left.iter().all(is_there), "{text}");
    }
}

/// The store stays in the folder that was opened, wherever the link of the argument leads later.
#[cfg(unix)]
#[test]
fn the_answer_names_the_folder_where_the_store_is() {
    let source = source();
    for json in [false, true] {
        let new = Fixture::empty();
        *new.vault.key.lock().unwrap() = key(&source.fixture);
        let root = new.root.canonicalize().unwrap();
        let [first, second, link] = ["first", "second", "link"].map(|name| root.join(name));
        for folder in [&first, &second] {
            fs::create_dir(folder).unwrap();
            ads_private_dir::ControlDir::open_user_owned(&folder.join("sub"), true).unwrap();
        }
        std::os::unix::fs::symlink(&first, &link).unwrap();
        let changed = link.clone();
        ads_private_dir::BEFORE_REMOVE.with(|next| {
            *next.borrow_mut() = Some(Box::new(move || {
                fs::remove_file(&changed).unwrap();
                std::os::unix::fs::symlink(second, &changed).unwrap();
            }));
        });
        let to = link.join("sub/new.db");
        let mut args = vec![source.copy.to_str().unwrap(), "--to", to.to_str().unwrap()];
        args.extend(json.then_some("--json"));
        let (code, _, text) = without_code(&new, &args);
        assert_eq!(code, DONE, "{text}");
        let made = first.join("sub/new.db");
        assert!(made.is_file() && !to.exists());
        let shown = if json {
            let fields: Value = serde_json::from_str(&text).unwrap();
            fields["path"].as_str().unwrap().to_owned()
        } else {
            let line = text.lines().next().unwrap();
            line.strip_prefix("Restored store: ").unwrap().to_owned()
        };
        assert_eq!(Path::new(&shown), made);
    }
}
