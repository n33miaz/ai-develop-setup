//! The recovery command against a database whose anchor was left ahead by a power cut.

#[path = "../src/recover.rs"]
mod recover;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_daemon::audit::{
    HeldLock, ProductLog, RECOVERY_COMMAND, RECOVERY_HINT, RecoveryError, open_local_log,
};
use ads_private_dir::{Identity, create_dir};
use ads_storage::{HandoffArtifact, HandoffArtifactKind, StorageConfig, StorageError};
use recover::Request;

type Entries = BTreeMap<String, Vec<u8>>;
type Files = Vec<(PathBuf, Option<Vec<u8>>)>;

#[derive(Clone, Default)]
struct MemoryVault(Arc<Mutex<Entries>>);

impl Vault for MemoryVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        let bytes = secret.expose().to_vec();
        self.0.lock().unwrap().insert(name.as_str().into(), bytes);
        Ok(())
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        let entries = self.0.lock().unwrap();
        let bytes = entries.get(name.as_str().as_ref()).cloned();
        bytes.map(Secret::new).transpose()
    }

    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        panic!("the recovery never removes a vault entry");
    }
}

struct Fixture {
    root: PathBuf,
    vault: MemoryVault,
}

impl Fixture {
    fn new() -> Self {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
            .join(".test-tmp");
        fs::create_dir_all(&base).unwrap();
        let id = ads_daemon::events::new_id().unwrap();
        let root = base.join(format!("audit-recovery-{id}"));
        let user = Identity::current().unwrap();
        for folder in ["", "home", "audit"] {
            create_dir(&root.join(folder), &user).unwrap();
        }
        Self {
            root,
            vault: MemoryVault::default(),
        }
    }

    fn database(&self) -> PathBuf {
        self.root.join("audit/audit.db")
    }

    fn config(&self) -> StorageConfig {
        let path = serde_json::to_string(&self.database()).unwrap();
        StorageConfig::from_toml_str(&format!("audit_database_path = {path}")).unwrap()
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn entries(&self) -> Entries {
        self.vault.0.lock().unwrap().clone()
    }

    fn put_back_entries(&self, entries: Entries) {
        *self.vault.0.lock().unwrap() = entries;
    }

    /// A normal start of the daemon's persistent controls.
    fn start(&self) -> Result<ProductLog, StorageError> {
        self.start_with_lock().map_err(|(error, _)| error)
    }

    fn start_with_lock(&self) -> Result<ProductLog, (StorageError, Option<HeldLock>)> {
        open_local_log(&self.home(), &self.config(), self.vault.clone(), &[])
    }

    fn append(&self, seqs: RangeInclusive<u64>) {
        let log = self.start().unwrap();
        for seq in seqs {
            log.log().unwrap().append(&event(seq)).unwrap();
        }
    }

    fn files(&self) -> Files {
        ["", "-wal", "-shm", "-journal"]
            .iter()
            .map(|suffix| {
                let mut path = self.database().into_os_string();
                path.push(suffix);
                let path = PathBuf::from(path);
                let bytes = fs::read(&path).ok();
                (path, bytes)
            })
            .collect()
    }

    fn put_back(&self, files: &Files) {
        for (path, bytes) in files {
            match bytes {
                Some(bytes) => fs::write(path, bytes).unwrap(),
                None if path.exists() => fs::remove_file(path).unwrap(),
                None => {}
            }
        }
    }

    /// What a power cut leaves: the vault has the anchor of `lost` more records than the
    /// database kept.
    fn interrupted(kept: u64, lost: u64) -> Self {
        let fixture = Self::new();
        drop(fixture.start().unwrap());
        if kept > 0 {
            fixture.append(1..=kept);
        }
        let before = fixture.files();
        fixture.append(kept + 1..=kept + lost);
        fixture.put_back(&before);
        fixture
    }

    fn run(&self, confirm: Option<&str>) -> Result<String, RecoveryError> {
        let request = Request {
            confirm: confirm.map(str::to_owned),
        };
        let mut out = Vec::new();
        recover::run(
            &request,
            &self.home(),
            &self.config(),
            self.vault.clone(),
            &[],
            &mut out,
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn plan(&self) -> String {
        confirmation(&self.run(None).unwrap())
    }

    fn backups(&self) -> Vec<PathBuf> {
        fs::read_dir(self.root.join("audit"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect()
    }

    /// Changes rows behind the append-only triggers and puts the triggers back.
    fn tamper(&self, sql: &str) {
        let connection = rusqlite::Connection::open(self.database()).unwrap();
        let triggers: Vec<(String, String)> = connection
            .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'trigger'")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (name, _) in &triggers {
            connection
                .execute_batch(&format!("DROP TRIGGER {name}"))
                .unwrap();
        }
        assert_eq!(connection.execute(sql, []).unwrap(), 1);
        for (_, sql) in &triggers {
            connection.execute_batch(sql).unwrap();
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.test-tmp");
        assert_eq!(self.root.parent(), base.canonicalize().ok().as_deref());
        let own = ["home", "audit", ""].map(|name| self.root.join(name));
        for folder in self.backups().into_iter().chain(own) {
            for entry in fs::read_dir(&folder).unwrap().flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = fs::remove_file(entry.path());
                }
            }
            let _ = fs::remove_dir(&folder);
        }
    }
}

fn event(seq: u64) -> ads_contracts::EventEnvelopeV1 {
    serde_json::from_value(serde_json::json!({
        "id": format!("01J{seq:023}"),
        "type": "urn:ads:event:task.noted:1",
        "ts": "2026-11-19T12:00:00Z",
        "stream": "task/t1",
        "seq": seq,
        "actor": {"kind": "device", "id": "test-device"},
        "cause": null,
        "data_class": "private",
        "data": {}
    }))
    .unwrap()
}

fn confirmation(plan: &str) -> String {
    let (_, id) = plan.split_once("--confirm ").expect(plan);
    id.split_whitespace().next().unwrap().to_owned()
}

fn recorded(log: &ProductLog) -> Vec<serde_json::Value> {
    let stream = "audit/recovery".to_owned().try_into().unwrap();
    let events = log.log().unwrap().read_stream(&stream, 1, 10).unwrap();
    events
        .into_iter()
        .map(|stored| serde_json::to_value(stored.event).unwrap())
        .collect()
}

#[test]
fn an_anchor_one_record_ahead_is_recovered_and_the_daemon_starts() {
    let fixture = Fixture::interrupted(3, 1);
    assert_eq!(fixture.start().err(), Some(StorageError::AnchorMismatch));
    let vault = fixture.entries();

    let shown = fixture.run(None).unwrap();
    for part in [
        "anchor: 4 records",
        "database: 3 records",
        "affected: 1 record ",
    ] {
        assert!(shown.contains(part), "{shown}");
    }
    assert_eq!(fixture.entries(), vault, "the plan changes nothing");
    assert!(fixture.backups().is_empty());
    assert_eq!(fixture.start().err(), Some(StorageError::AnchorMismatch));

    let id = confirmation(&shown);
    let before = fixture.files()[0].1.clone();
    let done = fixture.run(Some(&id)).unwrap();
    let backups = fixture.backups();
    assert_eq!(backups.len(), 1);
    let name = backups[0].file_name().unwrap().to_str().unwrap();
    assert!(done.contains(name), "{done}");
    assert_eq!(fs::read(backups[0].join("audit.db")).ok(), before);
    let plan = fs::read_to_string(backups[0].join("plan.txt")).unwrap();
    assert!(plan.contains(&id), "{plan}");

    let log = fixture.start().unwrap();
    assert_eq!(log.log().unwrap().head(&event(1).stream), Ok(3));
    let events = recorded(&log);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["type"], "urn:ads:event:audit.anchor_recovered:1");
    assert_eq!(
        events[0]["data"],
        serde_json::json!({
            "plan_id": id,
            "anchor_position": 4,
            "database_position": 3,
            "backup": name,
        })
    );
    log.log().unwrap().append(&event(4)).unwrap();
    drop(log);
    assert_eq!(fixture.run(None), Err(RecoveryError::NothingToRecover));
    assert_eq!(fixture.run(Some(&id)), Err(RecoveryError::NothingToRecover));
}

#[test]
fn a_lost_first_record_and_a_lost_batch_are_recovered() {
    for (kept, lost) in [(0, 1), (2, 3)] {
        let fixture = Fixture::interrupted(kept, lost);
        fixture.run(Some(&fixture.plan())).unwrap();
        let log = fixture.start().unwrap();
        assert_eq!(log.log().unwrap().head(&event(1).stream), Ok(kept));
        assert_eq!(recorded(&log).len(), 1);
    }
}

#[test]
fn records_the_anchor_does_not_cover_are_shown_as_such() {
    let fixture = Fixture::new();
    fixture.append(1..=2);
    let entries = fixture.entries();
    fixture.append(3..=3);
    fixture.put_back_entries(entries);
    let shown = fixture.run(None).unwrap();
    assert!(
        shown.contains("affected: 1 record in the database"),
        "{shown}"
    );
    fixture.run(Some(&confirmation(&shown))).unwrap();
    let log = fixture.start().unwrap();
    assert_eq!(log.log().unwrap().head(&event(1).stream), Ok(3));
}

#[test]
fn a_changed_or_cut_record_in_the_middle_is_refused() {
    for (sql, position) in [
        ("UPDATE event SET actor_id = 'other' WHERE position = 2", 2),
        ("DELETE FROM event WHERE position = 2", 3),
    ] {
        let fixture = Fixture::interrupted(4, 1);
        let old_plan = fixture.plan();
        fixture.tamper(sql);
        let entries = fixture.entries();
        for confirm in [None, Some(old_plan.as_str())] {
            assert_eq!(
                fixture.run(confirm),
                Err(StorageError::ChainBroken { position }.into()),
                "{sql}"
            );
        }
        assert_eq!(fixture.entries(), entries);
        assert!(fixture.backups().is_empty());
    }
}

#[test]
fn an_old_plan_is_refused_after_the_database_or_the_anchor_changes() {
    let fixture = Fixture::new();
    fixture.append(1..=2);
    let two = fixture.files();
    fixture.append(3..=3);
    let (three, anchor_three) = (fixture.files(), fixture.entries());
    fixture.append(4..=4);
    let anchor_four = fixture.entries();

    fixture.put_back(&three);
    let plan = fixture.plan();
    fixture.put_back(&two);
    let refused = |entries: Entries| {
        assert_eq!(fixture.run(Some(&plan)), Err(RecoveryError::StalePlan));
        assert_eq!(fixture.entries(), entries);
        assert!(fixture.backups().is_empty());
    };
    refused(anchor_four.clone());
    fixture.put_back_entries(anchor_three.clone());
    refused(anchor_three);

    fixture.put_back(&three);
    fixture.put_back_entries(anchor_four);
    fixture.run(Some(&plan)).unwrap();
}

#[test]
fn an_equal_count_with_other_contents_is_refused() {
    let fixture = Fixture::new();
    fixture.append(1..=2);
    let (files, entries) = (fixture.files(), fixture.entries());
    fixture.append(3..=3);
    let fork = fixture.files();
    fixture.put_back(&files);
    fixture.put_back_entries(entries);
    fixture.append(3..=3);
    fixture.put_back(&fork);
    assert_eq!(fixture.run(None), Err(RecoveryError::Diverged));
}

/// A stored handoff pair adds no record, so both sides count the same.
#[test]
fn a_lost_handoff_pair_is_recovered() {
    for records in [0, 2] {
        let fixture = Fixture::new();
        drop(fixture.start().unwrap());
        if records > 0 {
            fixture.append(1..=records);
        }
        let kept = fixture.files();
        store_handoff(&fixture);
        fixture.put_back(&kept);
        assert!(fixture.start().is_err());

        let shown = fixture.run(None).unwrap();
        assert!(
            shown.contains("only the stored handoff documents"),
            "{shown}"
        );
        fixture.run(Some(&confirmation(&shown))).unwrap();
        store_handoff(&fixture);
        drop(fixture.start().unwrap());
    }
}

fn store_handoff(fixture: &Fixture) {
    let artifact = |id: &str, kind| HandoffArtifact {
        artifact_id: id.to_owned().try_into().unwrap(),
        user_id: "user-a".to_owned().try_into().unwrap(),
        kind,
        created_at: "2030-01-02T03:04:05Z".to_owned().try_into().unwrap(),
        body: "text".to_owned(),
    };
    let log = fixture.start().unwrap();
    let state = artifact("state-1", HandoffArtifactKind::StateDocument);
    let prompt = artifact("prompt-1", HandoffArtifactKind::OpeningPrompt);
    log.log()
        .unwrap()
        .store_handoff_artifacts(&state, &prompt)
        .unwrap();
}

#[test]
fn an_absent_anchor_is_refused() {
    let fixture = Fixture::interrupted(2, 1);
    let mut entries = fixture.entries();
    entries.retain(|name, _| !name.starts_with("audit-anchor"));
    fixture.put_back_entries(entries);
    assert_eq!(fixture.run(None), Err(RecoveryError::OtherDatabase));
}

#[test]
fn a_running_daemon_is_refused_even_after_its_start_was_refused() {
    let fixture = Fixture::new();
    let running = fixture.start().unwrap();
    assert_eq!(fixture.run(None), Err(RecoveryError::Running));
    let refused = fixture.start_with_lock().err().unwrap();
    assert!(matches!(refused, (StorageError::Busy, None)));
    drop(running);

    let fixture = Fixture::interrupted(2, 1);
    let plan = fixture.plan();
    let (error, held) = fixture.start_with_lock().err().unwrap();
    assert_eq!(error, StorageError::AnchorMismatch);
    assert!(held.is_some());
    for confirm in [None, Some(plan.as_str())] {
        assert_eq!(fixture.run(confirm), Err(RecoveryError::Running));
    }
    drop(held);
    fixture.run(Some(&plan)).unwrap();
}

#[cfg(windows)]
#[test]
fn a_lock_file_that_is_only_held_is_busy_and_not_a_running_daemon() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::interrupted(2, 1);
    let plan = fixture.plan();
    for name in ["audit-binding.lock", "local-runtime.lock"] {
        let mut options = fs::OpenOptions::new();
        let path = fixture.home().join(name);
        let held = options.read(true).share_mode(0).open(path).unwrap();
        for confirm in [None, Some(plan.as_str())] {
            let busy = Err(RecoveryError::Storage(StorageError::Busy));
            assert_eq!(fixture.run(confirm), busy, "{name}");
        }
        drop(held);
    }
    fixture.run(Some(&plan)).unwrap();
}

#[test]
fn the_start_message_names_the_command() {
    assert!(RECOVERY_HINT.contains(&format!("`ads-daemon {RECOVERY_COMMAND}`")));
}

#[test]
fn the_command_and_its_confirmation_are_taken_from_the_arguments() {
    let take = |args: &[&str]| {
        let mut args = args.iter().map(OsString::from).peekable();
        let request = Request::take(&mut args).map(|found| found.map(|found| found.confirm));
        (request, args.count())
    };
    assert_eq!(take(&["--config", "x"]), (Ok(None), 2));
    assert_eq!(
        take(&[RECOVERY_COMMAND, "--config", "x"]),
        (Ok(Some(None)), 2)
    );
    assert_eq!(
        take(&[RECOVERY_COMMAND, "--confirm", "ab", "--config", "x"]),
        (Ok(Some(Some("ab".into()))), 2)
    );
    assert!(take(&[RECOVERY_COMMAND, "--confirm"]).0.is_err());
}

#[test]
fn the_program_refuses_without_a_database_and_creates_nothing() {
    let fixture = Fixture::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ads-daemon"));
    command.arg(RECOVERY_COMMAND).env_clear();
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    let output = command
        .env("LOCALAPPDATA", fixture.home())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.starts_with("ads-daemon: storage: "), "{error}");
    assert_eq!(fs::read_dir(fixture.home()).unwrap().count(), 0);
}
