//! Deletes records.

use std::ffi::OsString;

use ads_memory::delete::Selection;
use ads_private_dir::ControlDir;
use serde_json::{Value, json};

use super::{
    Args, CODE_ADVICE, DONE, Memory, REFUSED, Report, blocked_note, copies, failure, open,
};
use crate::hook::{Recorder, Setup, recorder};
use crate::spool;

const USAGE: &str = "delete (--session <id> | --folder <path> | --from <date> --until <date>) \
    [--confirm <code>] [--json]";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    let selection = selection(&args)?;
    let mut memory = open(setup)?;
    args.read("--folder", |folder| memory.store.project_key(folder))?;
    // An event stored after the deletion would bring back what the owner deleted.
    let dropped = store_waiting(&mut memory);
    let waiting = spool::pending(&memory.home);
    let confirm = args.get("--confirm");
    let applied = apply(&mut memory, &selection, confirm.as_deref(), waiting, now_ms);
    let (code, mut text, mut fields) = match applied {
        Ok((text, fields)) => (DONE, text, fields),
        Err(Report { code, text }) => (code, text.clone(), json!({ "error": text })),
    };
    if dropped > 0 {
        text += &format!(
            "\n{dropped} waiting events were dropped: the policy refuses them now, or they cannot \
             be read."
        );
    }
    fields["waiting_dropped"] = dropped.into();
    let report = args.done(text, fields, waiting);
    // An object goes to the standard output also when it tells of a refusal.
    if code == DONE || args.json {
        Ok(Report { code, ..report })
    } else {
        Err(Report { code, ..report })
    }
}

fn apply(
    memory: &mut Memory,
    selection: &Selection,
    confirm: Option<&str>,
    waiting: Option<usize>,
    now_ms: i64,
) -> Result<(String, Value), Report> {
    // Once corrected, an entry that does not open now may be an event of this selection.
    let blocked = blocked_note(&memory.home);
    let waits = waiting != Some(0) || blocked.is_some();
    let recorder = recorder(&memory.policy, Some(&memory.store))?;
    if waits && recorder == Recorder::On {
        let reason = "not all waiting events could be stored, so no stored event was deleted";
        let advice = blocked.map_or("try again".to_owned(), |note| note + ", and repeat");
        return Err(failure(REFUSED, format!("{reason}; {advice}")));
    }
    let Some(code) = confirm else {
        let preview = memory.store.preview(selection)?;
        let (events, code) = (preview.events, preview.code);
        let (backups, notice) = copies(memory);
        let text = format!(
            "{events} events would be deleted. Nothing was deleted yet.\n\
             To delete exactly these, repeat the command with --confirm {code}\n{notice}"
        );
        let fields = json!({
            "deleted": false,
            "events": events,
            "code": code,
            "backups": backups,
            "notice": notice,
        });
        return Ok((text, fields));
    };
    if waits {
        let reason = "the recorder does not write now, and a waiting event of this selection \
            would come back when it does, so nothing was deleted";
        let write = match recorder {
            Recorder::NeedsCode => CODE_ADVICE,
            _ => "the recorder is off: turn the recorder on",
        };
        let write = (waiting != Some(0)).then(|| write.to_owned());
        let advice: Vec<_> = blocked.into_iter().chain(write).collect();
        let advice = advice.join(", and ");
        return Err(failure(REFUSED, format!("{reason}; {advice}, and repeat")));
    }
    let deleted = memory.store.delete(selection, code, now_ms)?;
    let (events, emptied) = (deleted.events, deleted.log_truncated);
    let (backups, notice) = copies(memory);
    let mut text = format!("{events} events deleted.\n{notice}");
    if !emptied {
        text += "\nAnother program holds the log of the store: their encrypted bytes may stay in \
            it until that program closes the store.";
    }
    let fields = json!({
        "deleted": true,
        "events": events,
        "log_emptied": emptied,
        "backups": backups,
        "notice": notice,
    });
    Ok((text, fields))
}

/// Stores the waiting events, a few at a time, while their number falls. Counts them only after as
/// many left the folder as it had. Returns how many the policy of now dropped.
fn store_waiting(memory: &mut Memory) -> usize {
    let (mut dropped, mut before) = (0, usize::MAX);
    while let Some(left) = count(&memory.home).filter(|left| (1..before).contains(left)) {
        before = left;
        let mut taken = 0;
        while taken < left {
            let (removed, refused) =
                spool::drain(&memory.home, &memory.key, &memory.policy, &mut memory.store);
            dropped += refused;
            if removed == 0 {
                break;
            }
            taken += removed;
        }
    }
    dropped
}

#[cfg(test)]
thread_local! {
    static COUNTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One pass over the whole folder of the waiting events.
fn count(home: &ControlDir) -> Option<usize> {
    #[cfg(test)]
    COUNTS.set(COUNTS.get() + 1);
    spool::pending(home)
}

/// Exactly one of a session, a folder and a whole period.
fn selection(args: &Args) -> Result<Selection, Report> {
    let filter = args.filter()?;
    let period = (filter.from_ms, filter.until_ms);
    match (filter.session, args.get("--folder"), period) {
        (Some(session), None, (None, None)) => Ok(Selection::Session(session)),
        (None, Some(folder), (None, None)) => Ok(Selection::Folder(folder)),
        (None, None, (Some(from_ms), Some(until_ms))) if from_ms < until_ms => {
            Ok(Selection::Period { from_ms, until_ms })
        }
        _ => Err(args.bad("give one session, one folder or one period")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use ads_core::memory_layers::CaptureEvent;
    use ads_memory::lock::{self, KEY_LOCK};
    use ads_memory::store::{Record, Store};

    use super::*;
    use crate::hook::{LockedKey, MemoryKey, POLICY_FILE, folder_rule, policy};

    /// Counting lists the whole folder, so one count for each batch grows with the square of it.
    #[test]
    fn a_long_queue_is_not_counted_again_for_every_batch() {
        let path = std::env::temp_dir().join(format!("ads-memory-delete-{}", std::process::id()));
        let home = ControlDir::open_user_owned(&path, true).unwrap();
        let rules = "[recorder]\nenabled = true\n[backup]\ndirectory = \"D:/copies\"\n\
            recovery_code = \"off\"\n[isolation]\ncapture_folders = [\"C:/dev\"]\n";
        home.publish(POLICY_FILE, rules.as_bytes()).unwrap();
        let policy = Arc::new(policy(&home, toml::Table::new()).unwrap());
        let key = MemoryKey::new([7; 32]);
        let database = path.join("memory.db");
        let rule = folder_rule(policy.clone());
        let wait = Duration::from_secs(5);
        let store = Store::open(&database, &home, Box::new(key.clone()), rule, wait).unwrap();
        let events = spool::DRAINED_PER_CALL * 2 + 4;
        for index in 0..events {
            let record = Record {
                id: format!("{index:032x}"),
                session: "session".into(),
                tool: "claude".into(),
                kind: CaptureEvent::Prompt,
                time_ms: 1,
                imported: false,
                folder: Some("C:/dev/app".into()),
                title: "title".into(),
                body: "text".into(),
            };
            spool::add(&home, &key, &record, 64).ok().unwrap();
        }
        let _lock = lock::share(&home, KEY_LOCK).unwrap();
        let mut memory = Memory {
            home,
            key: LockedKey { key, _lock },
            policy,
            store,
            waiting: None,
        };

        COUNTS.set(0);
        assert_eq!(store_waiting(&mut memory), 0);
        assert_eq!(COUNTS.get(), 2);
        assert_eq!(spool::pending(&memory.home), Some(0));
        let stored = memory.store.session("session").unwrap();
        assert_eq!(stored.len(), events);

        drop(memory);
        let spool = path.join(spool::FOLDER);
        fs::remove_dir(spool).unwrap();
        for file in fs::read_dir(&path).unwrap() {
            fs::remove_file(file.unwrap().path()).unwrap();
        }
        fs::remove_dir(&path).unwrap();
    }
}
