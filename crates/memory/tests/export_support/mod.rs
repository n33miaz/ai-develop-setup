//! A synthetic store, policy and folders for the export tests.
#![allow(dead_code)]

use ads_core::memory_layers::{CaptureEvent, DEFAULT_POLICY, MemoryLayersPolicy};
use ads_memory::store::{Normalize, Record, Store};
use ads_private_dir::ControlDir;
use ads_storage::cipher::{CipherError, KeyId, KeyProvider, SecretKey};
use serde_json::Value;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const HERON: &str = "/work/heron";
pub const EGRET: &str = "/work/egret";
pub const PAGE: NonZeroU32 = NonZeroU32::new(7).unwrap();

pub type Hook = Arc<Mutex<Option<(u32, Box<dyn FnOnce() + Send>)>>>;

/// Runs the hook after a number of values were decrypted, to act in the middle of an export.
#[derive(Clone, Default)]
pub struct Keys(pub Hook);

impl KeyProvider for Keys {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Ok((KeyId::new("memory-1")?, SecretKey::new(&[7; 32])))
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        let mut hook = self.0.lock().unwrap();
        match hook.take() {
            Some((0, act)) => act(),
            Some((left, act)) => *hook = Some((left - 1, act)),
            None => {}
        }
        Ok(SecretKey::new(&[7; 32]))
    }
}

pub fn folder_names() -> Normalize {
    let policy = MemoryLayersPolicy::from_toml(DEFAULT_POLICY).unwrap();
    Box::new(move |folder| policy.folder_name(folder))
}

/// A new private folder, with the store and the exports of one test.
pub fn folder() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&root).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("export-{}-{stamp}-{next}", std::process::id()));
    ControlDir::open_user_owned(&folder, true).unwrap();
    folder
}

pub fn open_with(folder: &Path, keys: Keys) -> Store {
    let path = folder.join("memory.db");
    Store::open(
        &path,
        &ControlDir::open_user_owned(folder, false).unwrap(),
        Box::new(keys),
        folder_names(),
        Duration::from_secs(10),
    )
    .unwrap()
}

pub fn open(folder: &Path) -> Store {
    open_with(folder, Keys::default())
}

pub fn policy(enabled: bool, work_folders: &[&str]) -> MemoryLayersPolicy {
    policy_with(enabled, work_folders, true)
}

pub fn policy_with(
    enabled: bool,
    work_folders: &[&str],
    drop_mentions: bool,
) -> MemoryLayersPolicy {
    let list: Vec<_> = work_folders.iter().map(|f| format!("'{f}'")).collect();
    let text = DEFAULT_POLICY
        .replacen("enabled = false", &format!("enabled = {enabled}"), 1)
        .replacen("directory = \"\"", "directory = \"/backup\"", 1)
        .replacen(
            "work_folders = []",
            &format!("work_folders = [{}]", list.join(", ")),
            1,
        )
        .replacen(
            "drop_mentions = true",
            &format!("drop_mentions = {drop_mentions}"),
            1,
        );
    MemoryLayersPolicy::from_toml(&text).unwrap()
}

pub fn record(id: &str, session: &str, folder: Option<&str>, time_ms: i64) -> Record {
    Record {
        id: id.into(),
        session: session.into(),
        tool: "tool-a".into(),
        kind: CaptureEvent::Prompt,
        time_ms,
        imported: false,
        folder: folder.map(str::to_owned),
        title: format!("title of {id}"),
        body: format!("body of {id}"),
    }
}

/// 40 events, several to a millisecond, so that pages end between equal times.
pub fn many() -> Vec<Record> {
    let kinds = [
        CaptureEvent::Start,
        CaptureEvent::Prompt,
        CaptureEvent::Tool,
        CaptureEvent::Failure,
        CaptureEvent::Stop,
        CaptureEvent::End,
    ];
    let one = |i: usize| Record {
        tool: ["tool-a", "tool-b"][i % 2].into(),
        kind: kinds[i % 6],
        imported: i.is_multiple_of(5),
        ..record(
            &format!("e{i:02}"),
            &format!("s{}", i % 3),
            [Some(HERON), Some(EGRET), None][i % 3],
            (i / 4) as i64,
        )
    };
    (0..40).map(one).collect()
}

pub fn lines(target: &Path) -> Vec<Value> {
    let text = fs::read_to_string(target).unwrap();
    assert!(text.ends_with('\n'));
    let parse = |line| serde_json::from_str(line).unwrap();
    text.lines().map(parse).collect()
}

pub fn read_back(target: &Path) -> (Value, Vec<Record>) {
    let mut lines = lines(target);
    let header = lines.remove(0);
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let event = |line: Value| Record {
        id: text(&line["id"]),
        session: text(&line["session"]),
        tool: text(&line["tool"]),
        kind: serde_json::from_value(line["kind"].clone()).unwrap(),
        time_ms: line["time_ms"].as_i64().unwrap(),
        imported: line["imported"].as_bool().unwrap(),
        folder: line["folder"].as_str().map(str::to_owned),
        title: text(&line["title"]),
        body: text(&line["body"]),
    };
    (header, lines.into_iter().map(event).collect())
}

pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
    let mut names: Vec<_> = entries
        .map(|entry| name(entry).into_string().unwrap())
        .filter(|name| !name.starts_with("memory.db"))
        .collect();
    names.sort();
    names
}

/// Makes `link` lead to the folder `to`. On Windows it is a junction, which needs no privilege.
pub fn point(link: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let _ = fs::remove_file(link);
        std::os::unix::fs::symlink(to, link).unwrap();
    }
    #[cfg(windows)]
    {
        let _ = fs::remove_dir(link);
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// Two private folders, each with a private `sub`, and a link that leads to the first one.
pub fn two_folders_and_a_link(folder: &Path) -> [PathBuf; 3] {
    let [first, second, link] = ["first", "second", "link"].map(|name| folder.join(name));
    for path in [&first, &second] {
        ControlDir::open_user_owned(path, true).unwrap();
        ControlDir::open_user_owned(&path.join("sub"), true).unwrap();
    }
    point(&link, &first);
    [first, second, link]
}

pub fn partial_file(folder: &Path) -> Option<PathBuf> {
    let name = names(folder)
        .into_iter()
        .find(|name| name.ends_with(".tmp"))?;
    Some(folder.join(name))
}
