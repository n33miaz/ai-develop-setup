//! Events that found the store busy: one encrypted file each, until a later hook stores them.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::process::ExitCode;
use std::time::Duration;

use ads_core::memory_layers::CaptureEvent;
use ads_memory::store::{MemoryError, Record, Store};
use ads_private_dir::ControlDir;
use ads_storage::cipher::{AssociatedData, Ciphertext, KeyProvider, decrypt, encrypt};
use zeroize::Zeroizing;

use crate::hook::{MemoryKey, Reason, count};

/// Folder of the waiting events, inside the private folder of the user.
pub const FOLDER: &str = "memory-spool";
/// Waiting events that one hook stores, so that no call pays for a long queue.
pub const DRAINED_PER_CALL: usize = 8;

const LABEL: &[u8] = b"urn:ads:memory:spool:1";
/// A small file still takes a block of the disk.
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
    bytes.next_multiple_of(BLOCK)
}

fn used(folder: &ControlDir) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(folder.path())? {
        // An event without size was stored by another hook meanwhile.
        total += on_disk(entry?.metadata().map_or(0, |meta| meta.len()));
    }
    Ok(total)
}

/// How many events wait; `None` when it is not known. An unfinished file is not an event yet.
pub(crate) fn waiting(home: &ControlDir) -> Option<usize> {
    let entries = match fs::read_dir(home.path().join(FOLDER)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(0),
        entries => entries.ok()?,
    };
    let names = entries.map(|entry| Some(entry.ok()?.file_name()));
    let names = names.collect::<Option<Vec<_>>>()?;
    let unfinished = |name: &OsString| name.to_string_lossy().ends_with(".tmp");
    Some(names.iter().filter(|name| !unfinished(name)).count())
}

/// Stores up to `limit` waiting events. The store refuses the ids that were deleted and those it
/// already has, so an event read by two hooks, or left by a crash, is stored once.
pub(crate) fn drain(home: &ControlDir, key: &MemoryKey, store: &mut Store, limit: usize) {
    let Ok(folder) = ControlDir::open_user_owned(&home.path().join(FOLDER), false) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder.path()) else {
        return;
    };
    let remove = |name: &str| fs::remove_file(folder.path().join(name));
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    for name in names.take(limit) {
        if name.ends_with(".tmp") {
            let modified = fs::symlink_metadata(folder.path().join(&name));
            let modified = modified.and_then(|meta| meta.modified()).ok();
            let age = modified.and_then(|time| time.elapsed().ok());
            if age.is_some_and(|age| age > ABANDONED) {
                let _ = remove(&name);
            }
            continue;
        }
        let mut sealed = Vec::new();
        let file = folder.open_private_file(&name);
        // Another hook may be storing it; a later one tries again.
        if file.and_then(|mut f| f.read_to_end(&mut sealed)).is_err() {
            continue;
        }
        let stored = match open(key, &name, &sealed) {
            Some(record) => store.write(&[record]).map(drop),
            None => Err(MemoryError::InvalidField("spool")),
        };
        match stored {
            Ok(()) => drop(remove(&name)),
            // It would never be accepted, and must not hold the others.
            Err(MemoryError::InvalidField(_)) => {
                if remove(&name).is_ok() {
                    count(home, Reason::SpoolUnreadable);
                }
            }
            Err(_) => return,
        }
    }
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
    Some([&sealed.nonce[..], &sealed.bytes].concat())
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
    Some(Record {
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
