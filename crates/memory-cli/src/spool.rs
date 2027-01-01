//! Events that found the store busy: one encrypted file each, until a later hook stores them.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use ads_core::memory_layers::{CaptureEvent, MemoryLayersPolicy};
use ads_memory::store::{MemoryError, Record, Store};
use ads_private_dir::{ControlDir, created_id, is_held};
use ads_storage::cipher::{
    AssociatedData, Ciphertext, DATA_TAG_BYTES, KeyProvider, decrypt, encrypt,
};
use zeroize::Zeroizing;

use crate::hook::{MAX_INPUT_BYTES, MemoryKey, Reason, Recorder, count, recorder, write_kept};

/// Folder of the waiting events, inside the private folder of the user.
pub const FOLDER: &str = "memory-spool";
/// Waiting events that one hook stores, so that no call pays for a long queue.
pub const DRAINED_PER_CALL: usize = 8;
/// Files with the name of an event that one hook looks at to find them, and as many unfinished ones,
/// counted apart so that those that stay never hold an event.
pub const LOOKED_AT_PER_CALL: usize = 256;

const LABEL: &[u8] = b"urn:ads:memory:spool:1";
/// What `seal` adds to the texts: the nonce, the tag, the id, the kind, the time and the marks of
/// the list.
const ENVELOPE_BYTES: usize = 24 + DATA_TAG_BYTES + 256;
/// Largest file of an event, written or read. A text takes in the payload at least the bytes that
/// it takes here, because both are JSON.
const MAX_SEALED_BYTES: usize = MAX_INPUT_BYTES + ENVELOPE_BYTES;
/// A small file, even an empty one, still counts as a block of the disk.
const BLOCK: u64 = 4096;
/// A temporary file this old was left by a process that ended while writing it.
const ABANDONED: Duration = Duration::from_secs(3600);

/// As the policy reads it back.
fn kind_name(kind: CaptureEvent) -> &'static str {
    match kind {
        CaptureEvent::Start => "start",
        CaptureEvent::Prompt => "prompt",
        CaptureEvent::Tool => "tool",
        CaptureEvent::Failure => "failure",
        CaptureEvent::Stop => "stop",
        CaptureEvent::End => "end",
    }
}

pub fn run(_args: &[OsString]) -> ExitCode {
    crate::unfinished("spool")
}

/// Keeps an event for later, unless the spool is off or would pass its limit.
pub(crate) fn add(
    home: &ControlDir,
    key: &MemoryKey,
    record: &Record,
    max_mib: u32,
) -> Result<(), Reason> {
    if max_mib == 0 {
        return Err(Reason::StoreBusy);
    }
    let sealed = seal(key, record).ok_or(Reason::SpoolFailed)?;
    let kept = ControlDir::open_user_owned(&home.path().join(FOLDER), true)
        .and_then(|folder| Ok((used(&folder)?, folder)));
    let (used, folder) = kept.map_err(|_| Reason::SpoolFailed)?;
    if used + on_disk(sealed.len() as u64) > u64::from(max_mib) << 20 {
        return Err(Reason::SpoolFull);
    }
    let published = folder.publish(&record.id, &sealed);
    published.map_err(|_| Reason::SpoolFailed)
}

fn on_disk(bytes: u64) -> u64 {
    bytes.max(1).next_multiple_of(BLOCK)
}

fn used(folder: &ControlDir) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(folder.path())? {
        // An event without size was stored by another hook meanwhile.
        total += on_disk(entry?.metadata().map_or(0, |meta| meta.len()));
    }
    Ok(total)
}

/// Whether the hook gives this name to an event: its id, as `hook::to_record` writes it. Any other
/// entry of the folder is not of the spool, which neither counts nor removes it.
fn is_event(name: &str) -> bool {
    name.len() == 32
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `ControlDir::publish` gives this name to an event that it is still writing.
fn is_unfinished(name: &str) -> bool {
    let parts = name
        .strip_suffix(".tmp")
        .and_then(|name| name.split_once('.'));
    parts.is_some_and(|(id, _)| is_event(id))
}

/// What opening the folder of the waiting events, or an event in it, finds.
enum Found<T> {
    Open(T),
    /// Another process has it for a moment.
    Held,
    Gone,
    /// It cannot be opened now nor later: a subfolder with the name of an event, for example, or a
    /// file that another account may reach.
    Blocked,
}

/// The one rule of what can be read as an event, for whoever counts, reports or stores them.
fn found<T>(opened: io::Result<T>) -> Found<T> {
    match opened {
        Ok(open) => Found::Open(open),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Found::Gone,
        Err(error) if is_held(&error) => Found::Held,
        Err(_) => Found::Blocked,
    }
}

fn find_folder(home: &ControlDir) -> Found<ControlDir> {
    found(ControlDir::open_user_owned(
        &home.path().join(FOLDER),
        false,
    ))
}

/// Shared, so that a hook may remove the file meanwhile.
fn find_file(folder: &ControlDir, name: &str) -> Found<fs::File> {
    found(folder.open_shared_file(name))
}

/// How many events wait; `None` when it is not known. Neither an unfinished file nor an entry that
/// never opens is an event.
pub(crate) fn pending(home: &ControlDir) -> Option<usize> {
    let folder = match find_folder(home) {
        Found::Open(folder) => folder,
        Found::Gone => return Some(0),
        Found::Held | Found::Blocked => return None,
    };
    let mut events = 0;
    for entry in fs::read_dir(folder.path()).ok()? {
        let name = entry.ok()?.file_name();
        let event = name.to_str().filter(|name| is_event(name));
        let waits = |name| matches!(find_file(&folder, name), Found::Open(_) | Found::Held);
        events += usize::from(event.is_some_and(waits));
    }
    Some(events)
}

/// The folder of the waiting events, when it or an event in it never opens.
pub(crate) fn blocked(home: &ControlDir) -> Option<PathBuf> {
    let path = home.path().join(FOLDER);
    let blocked = match find_folder(home) {
        Found::Blocked => true,
        Found::Held | Found::Gone => false,
        Found::Open(folder) => fs::read_dir(&path).ok()?.flatten().any(|entry| {
            let name = entry.file_name();
            let event = name.to_str().filter(|name| is_event(name));
            event.is_some_and(|name| matches!(find_file(&folder, name), Found::Blocked))
        }),
    };
    blocked.then_some(path)
}

/// Whether an empty vault may receive `key`: only when it opens everything that waits, because the
/// drain removes what does not open. What cannot be read, or is no event, is not known to open. The
/// caller holds `KEY_LOCK` alone, so no hook has a key to add or drain events with.
pub(crate) fn admits(home: &ControlDir, key: &MemoryKey) -> bool {
    let folder = match find_folder(home) {
        Found::Gone => return true,
        Found::Open(folder) => folder,
        Found::Held | Found::Blocked => return false,
    };
    let opens = |entry: io::Result<fs::DirEntry>| {
        let name = entry.ok()?.file_name().into_string().ok()?;
        let Found::Open(file) = find_file(&folder, &name) else {
            return None;
        };
        open(key, &name, &read_sealed(&file)?)
    };
    fs::read_dir(folder.path()).is_ok_and(|mut entries| entries.all(|entry| opens(entry).is_some()))
}

/// Stores some of the waiting events that the policy still keeps, in one transaction, so that the
/// call waits for the store once. The store refuses the ids that were deleted and those it already
/// has, so an event read by two hooks, or left by a crash, is stored once. Returns how many files
/// the call removed and how many of them were dropped instead of stored. While the recorder may not
/// write, every event waits on.
pub(crate) fn drain(
    home: &ControlDir,
    key: &MemoryKey,
    policy: &MemoryLayersPolicy,
    store: &mut Store,
) -> (usize, usize) {
    if recorder(policy, Some(store)) != Ok(Recorder::On) {
        return (0, 0);
    }
    let Found::Open(folder) = find_folder(home) else {
        return (0, 0);
    };
    let events: Vec<_> = waiting(&folder).take(DRAINED_PER_CALL).collect();
    let (taken, dropped) = (Cell::new(0), Cell::new(0));
    let remove = |id: &str, lost: Option<Reason>| {
        let read = events.iter().find(|event| event.name == id);
        let removed = read.is_some_and(|event| {
            let removed = created_id(&event.file).and_then(|file| folder.remove_file(id, file));
            removed.is_ok_and(|was_there| was_there)
        });
        taken.set(taken.get() + usize::from(removed));
        if let Some(reason) = lost.filter(|_| removed) {
            count(home, reason);
            dropped.set(dropped.get() + 1);
        }
    };
    let mut records = Vec::new();
    for event in &events {
        match open(key, &event.name, &event.sealed) {
            Some(record) => records.push(record),
            None => remove(&event.name, Some(Reason::SpoolUnreadable)),
        }
    }
    let mut batches = vec![records];
    while let Some(mut batch) = batches.pop() {
        let (refused, written) = write_kept(policy, store, &mut batch);
        refused.iter().for_each(|(id, why)| remove(id, Some(*why)));
        match (written, batch.as_slice()) {
            (Ok(()), []) => {}
            // The other batches would wait for the store again; a later hook takes them.
            (Ok(()), stored) => {
                stored.iter().for_each(|record| remove(&record.id, None));
                break;
            }
            // The store refuses a name before it waits, but does not tell of which record.
            (Err(MemoryError::InvalidField(_)), [record]) => {
                remove(&record.id, Some(Reason::SpoolUnreadable));
            }
            (Err(MemoryError::InvalidField(_)), _) => {
                batches.extend(batch.into_iter().map(|record| vec![record]));
            }
            (Err(_), _) => break,
        }
    }
    (taken.get(), dropped.get())
}

/// A file with the name of an event, as it was read.
struct Waiting {
    name: String,
    sealed: Vec<u8>,
    /// The file that was read, open until the removal, so that only this one is removed.
    file: fs::File,
}

/// The files with the name of an event, with their content. An abandoned temporary file of an
/// event is removed.
fn waiting(folder: &ControlDir) -> impl Iterator<Item = Waiting> {
    let entries = fs::read_dir(folder.path()).into_iter().flatten();
    let (mut events, mut unfinished) = (0, 0);
    let named = entries.filter_map(move |entry| {
        let name = entry.ok()?.file_name().into_string().ok()?;
        let looked_at = match (is_event(&name), is_unfinished(&name)) {
            (true, _) => &mut events,
            (_, true) => &mut unfinished,
            _ => return None,
        };
        *looked_at += 1;
        (*looked_at <= LOOKED_AT_PER_CALL).then_some(name)
    });
    named.filter_map(|name| {
        // Another hook may have stored it meanwhile.
        let Found::Open(file) = find_file(folder, &name) else {
            return None;
        };
        if is_unfinished(&name) {
            let modified = file.metadata().and_then(|meta| meta.modified()).ok()?;
            if modified.elapsed().is_ok_and(|age| age > ABANDONED) {
                let _ = created_id(&file).and_then(|id| folder.remove_file(&name, id));
            }
            return None;
        }
        let sealed = read_sealed(&file)?;
        Some(Waiting { name, sealed, file })
    })
}

fn read_sealed(file: &fs::File) -> Option<Vec<u8>> {
    let mut sealed = Vec::new();
    let limit = MAX_SEALED_BYTES as u64 + 1;
    file.take(limit).read_to_end(&mut sealed).ok()?;
    if sealed.len() > MAX_SEALED_BYTES {
        // No event is this large, so what is left does not open.
        sealed.clear();
    }
    Some(sealed)
}

/// The nonce followed by the ciphertext of every field, bound to the name of the file.
fn seal(key: &MemoryKey, record: &Record) -> Option<Vec<u8>> {
    let Record {
        id,
        session,
        tool,
        folder,
        title,
        body,
        ..
    } = record;
    let (kind, time_ms) = (kind_name(record.kind), record.time_ms);
    let fields = (id, session, tool, kind, time_ms, folder, title, body);
    let text = Zeroizing::new(serde_json::to_vec(&fields).ok()?);
    let data = AssociatedData(&[Some(LABEL), Some(id.as_bytes())]);
    let sealed = encrypt(key, &data, &text).ok()?;
    let sealed = [&sealed.nonce[..], &sealed.bytes].concat();
    // Only marks of replaced secrets, longer than the secrets, can make it larger.
    (sealed.len() <= MAX_SEALED_BYTES).then_some(sealed)
}

fn open(key: &MemoryKey, name: &str, sealed: &[u8]) -> Option<Record> {
    let (nonce, bytes) = sealed.split_first_chunk()?;
    let sealed = Ciphertext {
        key_id: key.current().ok()?.0,
        nonce: *nonce,
        bytes: bytes.to_vec(),
    };
    let data = AssociatedData(&[Some(LABEL), Some(name.as_bytes())]);
    let text = decrypt(key, &data, &sealed).ok()?;
    let (id, session, tool, kind, time_ms, folder, title, body) =
        serde_json::from_slice(&text).ok()?;
    // The name is what the drain removes and counts.
    (id == name).then_some(Record {
        id,
        session,
        tool,
        kind,
        time_ms,
        imported: false,
        folder,
        title,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_larger_than_any_event_is_not_read_whole_and_does_not_open() {
        let path = std::env::temp_dir().join(format!("ads-memory-spool-{}", std::process::id()));
        let folder = ControlDir::open_user_owned(&path, true).unwrap();
        let key = MemoryKey::new([7; 32]);
        for (id, bytes, opens) in [
            ("a".repeat(32), MAX_SEALED_BYTES, true),
            ("b".repeat(32), MAX_SEALED_BYTES + 1, false),
        ] {
            let id = id.as_str();
            let sealed = |title: &str| {
                let fields = (id, "session", "claude", "tool", 1, "C:/dev", title, "");
                let text = serde_json::to_vec(&fields).unwrap();
                let data = AssociatedData(&[Some(LABEL), Some(id.as_bytes())]);
                let sealed = encrypt(&key, &data, &text).unwrap();
                [&sealed.nonce[..], &sealed.bytes].concat()
            };
            let file = sealed(&"x".repeat(bytes - sealed("").len()));
            assert_eq!(file.len(), bytes);
            assert!(open(&key, id, &file).is_some());
            folder.publish(id, &file).unwrap();
            let read = waiting(&folder).next().unwrap();
            assert_eq!(read.name, id);
            assert_eq!(open(&key, id, &read.sealed).is_some(), opens, "{id}");
            fs::remove_file(path.join(id)).unwrap();
        }
        drop(folder);
        fs::remove_dir(&path).unwrap();
    }

    #[test]
    fn a_file_with_the_id_of_another_event_is_refused() {
        let key = MemoryKey::new([7; 32]);
        let opened = |name: &str, id: &str| {
            let fields = (id, "session", "claude", "prompt", 1, "C:/dev", "", "text");
            let text = serde_json::to_vec(&fields).unwrap();
            let data = AssociatedData(&[Some(LABEL), Some(name.as_bytes())]);
            let sealed = encrypt(&key, &data, &text).unwrap();
            open(&key, name, &[&sealed.nonce[..], &sealed.bytes].concat())
        };
        assert_eq!(opened("event-1", "event-1").unwrap().id, "event-1");
        assert!(opened("event-1", "event-2").is_none());
    }
}
