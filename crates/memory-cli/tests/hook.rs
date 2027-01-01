//! What the hook records, what it drops, and that a caller sees nothing of it.

mod support;

use std::cell::Cell;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ads_core::memory_event::MemoryEvent;
use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::backup::{self, CopyError};
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory::recovery::Code;
use ads_memory::store::{Filter, MemoryError};
use ads_memory_cli::hook::{MAX_INPUT_BYTES, Outcome, POLICY_FILE, Reason, Setup, record};
use serde_json::json;
use support::*;

#[track_caller]
fn dropped(fixture: &Fixture, payload: &str, reason: Reason) {
    let before = lost(&fixture.folder(), reason);
    assert_eq!(fixture.hook(payload), Outcome::Dropped(reason));
    assert_eq!(lost(&fixture.folder(), reason), before + 1);
    nothing_stored(fixture);
}

#[track_caller]
fn nothing_stored(fixture: &Fixture) {
    assert!(!fixture.database().exists());
    assert!(fixture.spooled().is_empty());
    assert_eq!(
        holding(&fixture.home, SENTINEL),
        Vec::<std::path::PathBuf>::new()
    );
}

#[test]
fn an_event_of_a_listed_folder_is_stored_encrypted() {
    let fixture = Fixture::new(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Stored);
    assert_eq!(
        holding(&fixture.root, SENTINEL),
        Vec::<std::path::PathBuf>::new()
    );
    let stored = fixture.stored();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].body, SENTINEL);
    assert_eq!(stored[0].tool, "claude");
    assert_eq!(stored[0].session, "session-1");
    assert_eq!(stored[0].kind, CaptureEvent::Prompt);
    assert_eq!(stored[0].folder.as_deref(), Some(FOLDER));
    assert!(stored[0].time_ms > 1_700_000_000_000);

    assert_eq!(
        fixture.hook_as("codex", prompt(FOLDER, "second").as_bytes()),
        Outcome::Stored
    );
    assert_eq!(fixture.stored().len(), 2);
}

#[test]
fn a_recorder_that_is_off_writes_nothing_at_all() {
    let fixture = Fixture::empty();
    let listed = || fs::read_dir(&fixture.home).unwrap().count();
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Ignored);
    assert_eq!(fixture.hook("not json"), Outcome::Ignored);
    assert_eq!(listed(), 0);
    fixture.write(POLICY_FILE, ISOLATION.as_bytes());
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Ignored);
    assert_eq!(listed(), 1);
}

fn listed(fixture: &Fixture) -> Vec<String> {
    let entries = fs::read_dir(&fixture.home).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Like the recorder that is off: no store, no key, no counter, and nothing said.
#[test]
fn without_a_store_a_required_code_stops_the_recorder() {
    let fixture = Fixture::empty();
    fixture.set_policy_with_code("required", ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Ignored);
    assert_eq!(fixture.hook("not json"), Outcome::Ignored);
    silent(
        &fixture,
        &["--tool", "claude"],
        prompt(FOLDER, SENTINEL).as_bytes(),
    );
    assert_eq!(listed(&fixture), [POLICY_FILE]);
    assert!(fixture.vault.key.lock().unwrap().is_none());
}

#[test]
fn only_a_confirmed_code_lets_the_recorder_write_when_it_is_required() {
    let fixture = Fixture::new(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture.set_policy_with_code("required", ISOLATION);
    let ignored = |fixture: &Fixture| {
        let before = listed(fixture);
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Ignored);
        assert_eq!(listed(fixture), before);
        assert_eq!(fixture.stored().len(), 1);
    };
    ignored(&fixture);

    let new = fixture
        .store()
        .create_recovery_code(&fixture.vault, SecretName::MemoryKey);
    ignored(&fixture);
    drop(new);

    fixture.confirm_code();
    assert_eq!(fixture.hook(&prompt(FOLDER, "second")), Outcome::Stored);
    assert_eq!(fixture.stored().len(), 2);
}

/// A vault without a key; the store goes away when it is asked for one.
struct LosesTheStore<'a>(&'a Fixture);

impl Vault for LosesTheStore<'_> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.0.vault.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        for name in ["memory.db", "memory.db-wal", "memory.db-shm"] {
            let _ = fs::remove_file(self.0.home.join(name));
        }
        self.0.vault.read(name)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("the hook removes nothing from the vault")
    }
}

/// Without a store there is no confirmed code, so the hook may not make a key for a new one.
#[test]
fn a_store_that_goes_away_leaves_the_vault_empty_when_a_code_is_required() {
    let fixture = Fixture::new(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture.set_policy_with_code("required", ISOLATION);
    *fixture.vault.key.lock().unwrap() = None;
    let setup = Setup {
        home: &fixture.home,
        vault: &LosesTheStore(&fixture),
    };
    let payload = prompt(FOLDER, SENTINEL);
    let outcome = record(&setup, "claude", &mut payload.as_bytes());
    assert_eq!(outcome, Outcome::Dropped(Reason::VaultUnavailable));
    assert!(fixture.vault.key.lock().unwrap().is_none());
    assert!(!fixture.database().exists());
}

#[test]
fn a_code_stored_without_confirmation_does_not_let_the_recorder_write() {
    let fixture = Fixture::new(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture.confirm_code();
    fixture.take_the_confirmation_back();
    fixture.set_policy_with_code("required", ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Ignored);
    assert_eq!(fixture.stored().len(), 1);
}

/// The store that is being written can be read, so whether it has a code is known.
#[test]
fn a_busy_store_without_the_required_code_leaves_no_event_waiting() {
    let policy = format!("{ISOLATION}[capture]\nbusy_timeout_ms = 20\n");
    let fixture = Fixture::new(&policy);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture.set_policy_with_code("required", &policy);
    let busy = |expected| {
        let other = rusqlite::Connection::open(fixture.database()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), expected);
        other.execute_batch("ROLLBACK").unwrap();
    };
    busy(Outcome::Ignored);
    assert!(fixture.spooled().is_empty());
    fixture.confirm_code();
    busy(Outcome::Spooled);
    assert_eq!(fixture.spooled().len(), 1);
}

/// Nobody can say then that the store has the code, so the event is lost and counted.
#[test]
fn a_store_that_cannot_be_read_does_not_prove_its_code() {
    let policy = format!("{ISOLATION}[capture]\nbusy_timeout_ms = 20\n");
    let fixture = Fixture::new(&policy);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture.set_policy_with_code("required", &policy);
    let other = rusqlite::Connection::open(fixture.database()).unwrap();
    let exclusive = "PRAGMA locking_mode = EXCLUSIVE; BEGIN IMMEDIATE; COMMIT; BEGIN EXCLUSIVE";
    other.execute_batch(exclusive).unwrap();
    let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(outcome, Outcome::Dropped(Reason::StoreBusy));
    assert!(fixture.spooled().is_empty());
    assert_eq!(lost(&fixture.folder(), Reason::StoreBusy), 1);
}

#[test]
fn a_folder_that_is_not_listed_or_is_excluded_is_dropped() {
    let fixture = Fixture::new(ISOLATION);
    for (folder, reason) in [
        ("C:/other", Reason::FolderNotAllowed),
        ("C:/dev/../other", Reason::WorkFolder),
        ("", Reason::FolderMissing),
        ("C:/corp", Reason::WorkFolder),
        ("C:/corp/app", Reason::WorkFolder),
        ("/mnt/c/corp/app", Reason::WorkFolder),
    ] {
        dropped(&fixture, &prompt(folder, SENTINEL), reason);
    }
    let unlisted = Fixture::new("");
    dropped(
        &unlisted,
        &prompt(FOLDER, SENTINEL),
        Reason::FolderNotAllowed,
    );
}

#[test]
fn every_path_form_that_cites_an_excluded_folder_is_dropped() {
    let fixture = Fixture::new(ISOLATION);
    for path in [
        "C:/corp/app",
        r"C:\corp\app",
        r"c:\\corp\\app",
        "C://corp//app",
        "C:/./corp/app",
        "/c/corp/app",
        "/mnt/c/corp/app",
        "/cygdrive/c/corp/app",
        "C--corp-app",
        r"C:\u005ccorp\u005capp",
    ] {
        let text = format!("{SENTINEL} open {path} now");
        dropped(&fixture, &prompt(FOLDER, &text), Reason::CitesWorkFolder);
        let command = json!({
            "session_id": "session-1",
            "cwd": FOLDER,
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": format!("cat {path}") },
        });
        dropped(&fixture, &command.to_string(), Reason::CitesWorkFolder);
    }
}

/// The assistant text is judged even when it would not be kept, and also after the cut.
#[test]
fn the_decision_comes_before_the_text_is_reduced() {
    let policy = format!("{ISOLATION}[capture]\nassistant = false\nmax_body_bytes = 256\n");
    let fixture = Fixture::new(&policy);
    let stop = |text: &str| {
        let name = "Stop";
        json!({ "session_id": "s", "cwd": FOLDER, "hook_event_name": name, "last_assistant_message": text })
            .to_string()
    };
    dropped(&fixture, &stop("see C:/corp/app"), Reason::CitesWorkFolder);
    let long = format!("{} C:/corp/app", "word ".repeat(100));
    dropped(&fixture, &prompt(FOLDER, &long), Reason::CitesWorkFolder);

    assert_eq!(fixture.hook(&stop(SENTINEL)), Outcome::Stored);
    assert_eq!(fixture.stored()[0].body, "");
}

/// The cut turns a longer name into the one of the work folder, with nothing written before.
#[test]
fn a_cut_that_leaves_a_work_folder_drops_the_event() {
    let policy = format!("{ISOLATION}[capture]\nmax_body_bytes = 256\nbusy_timeout_ms = 20\n");
    let fixture = Fixture::new(&policy);
    let text = format!("{}C:/corporal", " ".repeat(249));
    assert_eq!(text.len(), 260);
    dropped(&fixture, &prompt(FOLDER, &text), Reason::CitesWorkFolder);
    assert!(fixture.vault.key.lock().unwrap().is_none());

    // With a busy store it does not wait either.
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    let other = rusqlite::Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let outcome = fixture.hook(&prompt(FOLDER, &text));
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(outcome, Outcome::Dropped(Reason::CitesWorkFolder));
    assert!(fixture.spooled().is_empty());
}

#[test]
fn secrets_are_replaced_before_the_body_is_cut() {
    let fixture = Fixture::new(&format!("{ISOLATION}[capture]\nmax_body_bytes = 256\n"));
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let text = format!("{} {secret} {}", "x".repeat(230), "y".repeat(500));
    assert_eq!(fixture.hook(&prompt(FOLDER, &text)), Outcome::Stored);
    let body = &fixture.stored()[0].body;
    assert!(!body.contains("ghp_"), "{body}");
    assert!(body.contains("[redacted]") && body.len() <= 256, "{body}");
}

#[test]
fn only_the_events_of_the_policy_are_recorded() {
    let fixture = Fixture::new(&format!("{ISOLATION}[capture]\nevents = [\"stop\"]\n"));
    dropped(&fixture, &prompt(FOLDER, SENTINEL), Reason::KindNotCaptured);
    let unknown = prompt(FOLDER, SENTINEL).replace("UserPromptSubmit", "Notification");
    assert_eq!(fixture.hook(&unknown), Outcome::Ignored);
    nothing_stored(&fixture);
}

#[test]
fn with_only_failures_captured_a_tool_that_works_leaves_nothing() {
    let fixture = Fixture::new(&format!("{ISOLATION}[capture]\nevents = [\"failure\"]\n"));
    let used = |response: &str| {
        let payload = json!({
            "session_id": "session-1", "cwd": FOLDER, "hook_event_name": "PostToolUse",
            "tool_name": "Bash", "tool_input": {"command": SENTINEL}, "tool_response": response,
        });
        payload.to_string()
    };
    for response in ["", "ok", "Exit code 0\nok", "Exit code 00"] {
        dropped(&fixture, &used(response), Reason::KindNotCaptured);
    }
    assert_eq!(fixture.hook(&used("Exit code 1\nno")), Outcome::Stored);
    assert_eq!(fixture.stored()[0].kind, CaptureEvent::Failure);
}

#[test]
fn invalid_input_is_dropped() {
    let fixture = Fixture::new(ISOLATION);
    let bad_session = prompt(FOLDER, SENTINEL).replace("session-1", SENTINEL.repeat(9).as_str());
    let spaced = prompt(FOLDER, "x").replace("session-1", "free text");
    for payload in ["", "{}", "{\"prompt\":\"heron", "[]", &"[".repeat(100_000)] {
        dropped(&fixture, payload, Reason::InputInvalid);
    }
    for payload in [bad_session, spaced] {
        let reason = Reason::InputInvalid;
        assert_eq!(fixture.hook(&payload), Outcome::Dropped(reason));
        assert!(fixture.stored().is_empty());
    }
    assert_eq!(
        fixture.hook_as("other", prompt(FOLDER, SENTINEL).as_bytes()),
        Outcome::Dropped(Reason::ToolUnknown)
    );
}

#[test]
fn input_over_the_limit_is_dropped_but_read() {
    let fixture = Fixture::new(ISOLATION);
    let fits = prompt(FOLDER, &"x".repeat(MAX_INPUT_BYTES));
    let mut fits = fits.into_bytes();
    dropped(
        &fixture,
        std::str::from_utf8(&fits).unwrap(),
        Reason::InputTooLarge,
    );
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    let mut rest: &[u8] = &fits;
    record(&setup, "claude", &mut rest);
    assert!(rest.is_empty(), "the tool would see a closed pipe");
    // Exactly at the limit is accepted.
    let extra = fits.len() - MAX_INPUT_BYTES;
    let text = prompt(FOLDER, &"x".repeat(MAX_INPUT_BYTES - extra));
    fits = text.into_bytes();
    assert_eq!(fits.len(), MAX_INPUT_BYTES);
    assert_eq!(fixture.hook_as("claude", &fits), Outcome::Stored);
}

#[test]
fn an_invalid_policy_records_nothing() {
    for policy in [
        "[recorder]\nenabled = true\n", // no backup folder
        "[recorder]\nenabled = \"yes\"\n",
        "[unknown]\nkey = 1\n",
        "recorder = 1\n",
        "not toml",
    ] {
        let fixture = Fixture::empty();
        fixture.write(POLICY_FILE, policy.as_bytes());
        dropped(&fixture, &prompt(FOLDER, SENTINEL), Reason::PolicyInvalid);
    }
}

#[test]
fn without_the_key_nothing_is_written() {
    let mut fixture = Fixture::new(ISOLATION);
    fixture.vault.broken = true;
    dropped(
        &fixture,
        &prompt(FOLDER, SENTINEL),
        Reason::VaultUnavailable,
    );

    // A lost key is not replaced: the stored events would be out of reach for good.
    fixture.vault.broken = false;
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    let key = fixture.vault.key.lock().unwrap().take();
    let reason = Reason::VaultUnavailable;
    assert_eq!(fixture.hook(&prompt(FOLDER, "x")), Outcome::Dropped(reason));
    assert!(fixture.vault.key.lock().unwrap().is_none());
    fixture.vault = FakeVault::default();
    *fixture.vault.key.lock().unwrap() = key;
    assert_eq!(fixture.stored().len(), 1);
}

/// A new key would leave what the lost one encrypted out of reach, wherever it is.
#[test]
fn a_lost_key_is_not_replaced_while_anything_may_need_it() {
    let refused = |fixture: &Fixture| {
        let reason = Reason::VaultUnavailable;
        let outcome = fixture.hook(&prompt(FOLDER, "x"));
        assert_eq!(outcome, Outcome::Dropped(reason));
        assert!(fixture.vault.key.lock().unwrap().is_none());
    };
    // The policy names another store now, and the default one is still there.
    let mut fixture = Fixture::new(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    let moved = fixture.root.join("moved").join("memory.db");
    let path = path_line("path", &moved);
    fixture.set_policy(&format!("{ISOLATION}[store]\n{path}\n"));
    fixture.vault = FakeVault::default();
    refused(&fixture);

    // No store at all, but an event that waits for one.
    let fixture = Fixture::new(ISOLATION);
    let spool = fixture.home.join(ads_memory_cli::spool::FOLDER);
    let spool = ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    spool
        .publish("waiting", b"encrypted with the lost key")
        .unwrap();
    refused(&fixture);
    assert_eq!(fixture.spooled(), ["waiting"]);
}

#[test]
fn spellings_of_a_folder_share_one_project() {
    let fixture = Fixture::new(ISOLATION);
    for folder in [FOLDER, r"c:\DEV\.\app\"] {
        assert_eq!(fixture.hook(&prompt(folder, "x")), Outcome::Stored);
    }
    let store = fixture.store();
    let project = store.project_key("C:/Dev//App");
    assert!(project.is_some());
    let filter = Filter {
        project,
        ..Filter::default()
    };
    assert_eq!(store.count(&filter).unwrap(), 2);
}

#[test]
fn a_damaged_store_is_left_as_it_is() {
    let fixture = Fixture::new(ISOLATION);
    *fixture.vault.key.lock().unwrap() = Some(vec![7; 32]);
    let damaged = b"this is not a database, and it is longer than one header".repeat(100);
    fixture.write("memory.db", &damaged);
    let reason = Reason::StoreFailed;
    assert_eq!(
        fixture.hook(&prompt(FOLDER, SENTINEL)),
        Outcome::Dropped(reason)
    );
    assert_eq!(lost(&fixture.folder(), reason), 1);
    assert_eq!(fs::read(fixture.database()).unwrap(), damaged);
    assert!(fixture.spooled().is_empty());
    assert!(holding(&fixture.home, SENTINEL).is_empty());
}

#[test]
fn first_hooks_at_once_agree_on_one_key() {
    let policy = format!("{ISOLATION}[capture]\nbusy_timeout_ms = 5000\n");
    let fixture = Fixture::new(&policy);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| assert_eq!(fixture.hook(&prompt(FOLDER, "x")), Outcome::Stored));
        }
    });
    assert_eq!(fixture.stored().len(), 8);
}

/// Looks at the lock of the key before the first folder that is opened after a key was stored: the
/// one of the store.
struct LooksAtTheLock(Rc<Fixture>, Rc<Cell<Option<[bool; 2]>>>);

impl Vault for LooksAtTheLock {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        let (fixture, free) = (self.0.clone(), self.1.clone());
        let look = move || {
            let home = fixture.folder();
            let alone = lock::hold(&home, KEY_LOCK).is_ok();
            free.set(Some([alone, lock::share(&home, KEY_LOCK).is_ok()]));
        };
        ads_private_dir::BEFORE_OPEN.with(|next| *next.borrow_mut() = Some(Box::new(look)));
        self.0.vault.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        self.0.vault.read(name)
    }
    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        self.0.vault.remove(name)
    }
}

/// Other hooks may use the new key at once, and no restore may replace it.
#[test]
fn the_hook_that_makes_the_key_shares_its_lock_while_it_records() {
    let fixture = Rc::new(Fixture::new(ISOLATION));
    let vault = LooksAtTheLock(fixture.clone(), Rc::default());
    let setup = Setup {
        home: &fixture.home,
        vault: &vault,
    };
    let payload = prompt(FOLDER, "first");
    let outcome = record(&setup, "claude", &mut payload.as_bytes());
    assert_eq!(outcome, Outcome::Stored);
    assert_eq!(vault.1.get(), Some([false, true]));
}

/// A copy of a store of another installation, and its recovery code.
fn copy_of_another() -> (Fixture, PathBuf, Code) {
    let other = Fixture::new(ISOLATION);
    assert_eq!(other.hook(&prompt(FOLDER, "copied")), Outcome::Stored);
    let code = other.confirm_code();
    let store = other.store();
    let copies = other.root.join("copies");
    let list = backup_folder(&copies);
    let policy = DEFAULT_POLICY.replace("directory = \"\"", &list);
    let policy = MemoryLayersPolicy::from_toml(&policy).unwrap();
    let profile = if cfg!(windows) { "C:\\none" } else { "/none" };
    let copy = store.backup(&policy, profile, None, 0).unwrap().path;
    drop(store);
    (other, copy, code)
}

/// The entry of the memory key, with nothing that waits.
fn entry(vault: &dyn Vault) -> backup::KeyEntry<'_> {
    backup::KeyEntry {
        vault,
        name: SecretName::MemoryKey,
        key_id: "memory-key",
        admits: &|_| true,
    }
}

/// Runs `beside` once, when the vault is asked for the key for the time `at`. `has_key` says whether
/// it has one by then.
struct Meanwhile<'a> {
    vault: &'a FakeVault,
    at: usize,
    has_key: bool,
    reads: AtomicUsize,
    beside: &'a (dyn Fn() + Sync),
}

impl Vault for Meanwhile<'_> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.vault.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        let found = self.vault.read(name);
        if self.reads.fetch_add(1, Ordering::Relaxed) == self.at {
            assert_eq!(found.as_ref().is_ok_and(Option::is_some), self.has_key);
            (self.beside)();
        }
        found
    }
    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        self.vault.remove(name)
    }
}

#[test]
fn a_restore_and_a_first_hook_do_not_replace_the_key_of_each_other() {
    let (_other, copy, code) = copy_of_another();
    let target = |fixture: &Fixture| fixture.root.join("restored/memory.db");
    let restore = |fixture: &Fixture, vault: &dyn Vault| {
        let home = fixture.folder();
        backup::restore(&home, &copy, &target(fixture), &entry(vault), Some(&code))
    };

    // The hook runs between the last look of the restore at the vault and the key it stores.
    let fixture = Fixture::new(ISOLATION);
    let hook = || {
        let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
        assert_eq!(outcome, Outcome::Dropped(Reason::VaultUnavailable));
    };
    let vault = Meanwhile {
        vault: &fixture.vault,
        at: 1,
        has_key: false,
        reads: AtomicUsize::new(0),
        beside: &hook,
    };
    assert!(restore(&fixture, &vault).unwrap().key_stored);
    nothing_stored(&fixture);
    assert_eq!(fixture.hook(&prompt(FOLDER, "later")), Outcome::Stored);

    // The restore runs between the last look of the hook and the key it stores.
    let fixture = Fixture::new(ISOLATION);
    let beside = || {
        let refused = restore(&fixture, &fixture.vault).unwrap_err();
        let busy = MemoryError::Storage(ads_storage::StorageError::Busy);
        assert_eq!(refused, CopyError::Memory(busy));
    };
    let vault = Meanwhile {
        vault: &fixture.vault,
        at: 1,
        has_key: false,
        reads: AtomicUsize::new(0),
        beside: &beside,
    };
    let setup = Setup {
        home: &fixture.home,
        vault: &vault,
    };
    let payload = prompt(FOLDER, "first");
    let outcome = record(&setup, "claude", &mut payload.as_bytes());
    assert_eq!(outcome, Outcome::Stored);
    assert!(!target(&fixture).exists());
    assert_eq!(fixture.stored().len(), 1);
}

/// Runs `beside` when the vault has just stored a key, and then fails, so that a restore takes the
/// key back.
struct FailsAfter<'a> {
    vault: &'a FakeVault,
    beside: &'a (dyn Fn() + Sync),
}

impl Vault for FailsAfter<'_> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.vault.store(name, secret)?;
        (self.beside)();
        Err(VaultError::Unavailable)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        self.vault.read(name)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        *self.vault.key.lock().unwrap() = None;
        Ok(())
    }
}

#[test]
fn a_hook_does_not_use_a_key_that_a_restore_takes_back() {
    let (_other, copy, code) = copy_of_another();
    let fixture = Fixture::new(ISOLATION);
    let hook = || {
        let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
        assert_eq!(outcome, Outcome::Dropped(Reason::VaultUnavailable));
    };
    let vault = FailsAfter {
        vault: &fixture.vault,
        beside: &hook,
    };
    let target = fixture.root.join("restored/memory.db");
    let entry = entry(&vault);
    let failed = backup::restore(&fixture.folder(), &copy, &target, &entry, Some(&code));
    assert!(failed.is_err() && !target.exists());
    assert!(fixture.vault.key.lock().unwrap().is_none());
    nothing_stored(&fixture);
    assert_eq!(fixture.hook(&prompt(FOLDER, "later")), Outcome::Stored);
    assert_eq!(fixture.stored().len(), 1);
}

/// Such a restore never takes the key back, however long it runs.
#[test]
fn a_restore_with_the_key_of_the_vault_does_not_stop_the_hooks() {
    let (other, copy, _) = copy_of_another();
    let restore = |vault: &dyn Vault, file: &str| {
        let target = other.root.join("restored").join(file);
        backup::restore(&other.folder(), &copy, &target, &entry(vault), None)
    };
    let beside = || {
        assert_eq!(other.hook(&prompt(FOLDER, "beside")), Outcome::Stored);
        let refused = restore(&other.vault, "second.db").unwrap_err();
        let busy = MemoryError::Storage(ads_storage::StorageError::Busy);
        assert_eq!(refused, CopyError::Memory(busy));
    };
    let vault = Meanwhile {
        vault: &other.vault,
        at: 1,
        has_key: true,
        reads: AtomicUsize::new(0),
        beside: &beside,
    };
    assert!(!restore(&vault, "first.db").unwrap().key_stored);
    assert_eq!(vault.reads.into_inner(), 2);
    assert_eq!(other.stored().len(), 2);
}

#[test]
fn lost_events_are_counted_by_several_hooks_at_once() {
    let fixture = Fixture::new(ISOLATION);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| (0..10).for_each(|_| dropped_once(&fixture)));
        }
    });
    assert_eq!(lost(&fixture.folder(), Reason::InputInvalid), 40);
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 0);
}

fn dropped_once(fixture: &Fixture) {
    let outcome = fixture.hook("{}");
    assert_eq!(outcome, Outcome::Dropped(Reason::InputInvalid));
}

/// The program itself, with the private folder of `fixture`.
#[track_caller]
fn silent(fixture: &Fixture, args: &[&str], input: &[u8]) {
    assert_eq!(told(fixture, args, input), "");
    nothing_stored(fixture);
}

/// What the program writes on the standard error, when it exits with 0 and prints nothing else.
#[track_caller]
fn told(fixture: &Fixture, args: &[&str], input: &[u8]) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-memory"))
        .arg("hook")
        .args(args)
        .env("LOCALAPPDATA", &fixture.root)
        .env("XDG_DATA_HOME", &fixture.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    match child.stdin.take().unwrap().write_all(input) {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => panic!("{error}"),
        written => written.expect("the hook reads the whole payload"),
    }
    let (mut out, mut err) = (Vec::new(), Vec::new());
    child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
    child.stderr.take().unwrap().read_to_end(&mut err).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert!(out.is_empty());
    String::from_utf8(err).unwrap()
}

/// A folder refused for `fixture` has its own answer and one line that names nothing.
#[track_caller]
fn refused(fixture: &Fixture) {
    let kept = prompt(FOLDER, SENTINEL);
    assert_eq!(fixture.hook(&kept), Outcome::FolderRefused);
    let text = told(fixture, &["--tool", "claude"], kept.as_bytes());
    assert!(text.contains("only your account"), "{text}");
    assert_eq!(text.lines().count(), 1);
    assert!(!text.contains(SENTINEL) && !text.contains(fixture.home.to_str().unwrap()));
}

#[test]
fn a_refused_folder_has_an_answer_of_its_own_and_does_not_fail_the_tool() {
    let fixture = Fixture::empty();
    fs::remove_dir(&fixture.home).unwrap();
    fs::write(&fixture.home, "a file").unwrap();
    refused(&fixture);
    assert_eq!(fs::read(&fixture.home).unwrap(), b"a file");
    assert_eq!(fs::read_dir(&fixture.root).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn a_folder_that_another_account_may_reach_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(ISOLATION);
    let allow = |mode| fs::set_permissions(&fixture.home, fs::Permissions::from_mode(mode));
    allow(0o755).unwrap();
    refused(&fixture);
    allow(0o700).unwrap();
    nothing_stored(&fixture);
}

/// Only Windows refuses a folder because another process holds it.
#[cfg(windows)]
#[test]
fn a_folder_that_is_only_held_is_busy_and_not_refused() {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let fixture = Fixture::new(ISOLATION);
    let mut options = fs::OpenOptions::new();
    options.access_mode(DELETE).custom_flags(BACKUP_SEMANTICS);
    let holder = options.open(&fixture.home).unwrap();
    let kept = prompt(FOLDER, SENTINEL);
    let outcome = fixture.hook(&kept);
    let text = told(&fixture, &["--tool", "claude"], kept.as_bytes());
    drop(holder);
    assert_eq!(outcome, Outcome::Dropped(Reason::StoreBusy));
    assert_eq!(text, "");
    nothing_stored(&fixture);
}

#[test]
fn the_program_is_silent_in_every_case() {
    let tool = &["--tool", "claude"][..];
    let kept = prompt(FOLDER, SENTINEL);
    let large = vec![b'x'; MAX_INPUT_BYTES + (1 << 20)];
    silent(&Fixture::empty(), tool, kept.as_bytes());

    let fixture = Fixture::new(ISOLATION);
    for (args, input, reason) in [
        (
            tool,
            prompt("C:/other", SENTINEL).as_bytes(),
            Reason::FolderNotAllowed,
        ),
        (
            tool,
            prompt("C:/corp", SENTINEL).as_bytes(),
            Reason::WorkFolder,
        ),
        (
            tool,
            prompt(FOLDER, "C:/corp/x").as_bytes(),
            Reason::CitesWorkFolder,
        ),
        (tool, b"\xff{[", Reason::InputInvalid),
        (tool, &large, Reason::InputTooLarge),
        (&[], kept.as_bytes(), Reason::ToolUnknown),
        (&["--tool", "other"], kept.as_bytes(), Reason::ToolUnknown),
    ] {
        let before = lost(&fixture.folder(), reason);
        silent(&fixture, args, input);
        assert_eq!(lost(&fixture.folder(), reason), before + 1, "{reason:?}");
    }

    // Not on Windows: an accepted event would reach the vault entry of the product.
    #[cfg(not(windows))]
    {
        silent(&fixture, tool, kept.as_bytes());
        assert_eq!(lost(&fixture.folder(), Reason::VaultUnavailable), 1);
    }
}

#[test]
fn the_program_reads_the_input_even_without_a_data_folder() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ads-memory"))
        .args(["hook", "--tool", "claude"])
        .env_remove("LOCALAPPDATA")
        .env_remove("XDG_DATA_HOME")
        .env_remove("HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let large = vec![b'x'; 4 << 20];
    let written = child.stdin.take().unwrap().write_all(&large);
    written.expect("the hook reads the whole payload");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

/// On Windows nobody reads a part of a file that another handle has locked.
#[test]
fn a_counter_being_written_is_waited_for_and_never_read_as_zero() {
    let fixture = Fixture::new(ISOLATION);
    let reason = Reason::InputInvalid;
    dropped_once(&fixture);
    let folder = fixture.folder();
    let writer = folder.lock_file("memory-drops").unwrap();
    writer.lock().unwrap();
    assert!(ads_memory_cli::hook::lost(&folder, reason).is_err());
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| lost(&fixture.folder(), reason));
        std::thread::sleep(std::time::Duration::from_millis(40));
        writer.unlock().unwrap();
        assert_eq!(reader.join().unwrap(), 1);
    });
    // A counter that does not exist yet, or was cut short, is zero.
    assert_eq!(lost(&folder, Reason::KindNotCaptured), 0);
    assert_eq!(lost(&Fixture::empty().folder(), reason), 0);
}

/// Each of these texts changes again when it is cleaned only once.
#[test]
fn the_stored_text_does_not_change_when_it_is_cleaned_again() {
    let policy = format!("{ISOLATION}[capture]\nmax_body_bytes = 256\n");
    let fixture = Fixture::new(&policy);
    let key = "-----BEGIN PRIVATE KEY-----x-----END PRIVATE KEY-----";
    let near_the_cut = format!("{} --password=Bearer", "x".repeat(238));
    for text in [
        near_the_cut.as_str(),
        "eyJ, authorization: _pwd=abc",
        &format!("--password: {key}longervalue12345678&next"),
        &format!("_pwd://{key}cookie"),
    ] {
        assert_eq!(fixture.hook(&prompt(FOLDER, text)), Outcome::Stored);
    }
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    let mut capture = policy.capture;
    capture.max_body_bytes = 256;
    let stored = fixture.stored();
    assert_eq!(stored.len(), 4);
    for record in stored {
        let mut again = MemoryEvent {
            tool: record.tool,
            session_id: record.session,
            kind: record.kind,
            time: "2026-01-02T03:04:05Z".to_owned().try_into().unwrap(),
            folder: String::new(),
            title: record.title,
            body: record.body.clone(),
        };
        again.clean(&capture);
        assert_eq!(again.body, record.body);
    }
}
