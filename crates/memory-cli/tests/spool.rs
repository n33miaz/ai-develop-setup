//! Events that find the store busy wait encrypted, and are stored once.

mod support;

use std::fs;

use ads_core::memory_layers::CaptureEvent;
use ads_memory::delete::Selection;
use ads_memory_cli::hook::{MAX_INPUT_BYTES, Outcome, Reason};
use ads_memory_cli::spool::{DRAINED_PER_CALL, FOLDER as SPOOL, LOOKED_AT_PER_CALL};
use rusqlite::Connection;
use serde_json::json;
use support::*;

const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";

/// A store that exists, with one event.
fn fixture(capture: &str) -> Fixture {
    let fixture = Fixture::new(&format!("{ISOLATION}{QUICK}{capture}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, "first")), Outcome::Stored);
    fixture
}

/// Runs `body` while another connection holds the store for writing.
fn while_busy(fixture: &Fixture, body: impl FnOnce()) {
    let other = Connection::open(fixture.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    body();
    other.execute_batch("ROLLBACK").unwrap();
}

fn bodies(fixture: &Fixture, body: &str) -> usize {
    let stored = fixture.stored();
    stored.iter().filter(|record| record.body == body).count()
}

#[test]
fn a_busy_store_leaves_the_event_encrypted_until_the_next_hook() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    assert_eq!(bodies(&fixture, SENTINEL), 0);
    assert_eq!(fixture.spooled().len(), 1);
    for clear in [SENTINEL, FOLDER, "session-1", "claude", "prompt"] {
        let spool = fixture.home.join(SPOOL);
        assert!(holding(&spool, clear).is_empty(), "{clear}");
    }
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
    assert!(fixture.spooled().is_empty());
    assert_eq!(fixture.hook(&prompt(FOLDER, "last")), Outcome::Stored);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
}

#[test]
fn a_waiting_event_comes_back_whole_for_every_kind() {
    let fixture = fixture("");
    let native = ads_adapter_claude::NATIVE_EVENTS;
    while_busy(&fixture, || {
        for (name, _) in native {
            let payload = json!({
                "session_id": "waiting", "cwd": FOLDER, "hook_event_name": name,
                "source": "title", "reason": "title", "tool_name": "Read", "error": "title",
            });
            assert_eq!(fixture.hook(&payload.to_string()), Outcome::Spooled);
        }
    });
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    let mut stored = fixture.store().session("waiting").unwrap();
    let kinds: Vec<CaptureEvent> = stored.iter().map(|record| record.kind).collect();
    for (_, kind) in native {
        assert!(kinds.contains(kind), "{kind:?}");
    }
    assert_eq!(stored.len(), native.len());
    stored.retain(|record| record.kind == CaptureEvent::Start);
    assert_eq!(stored[0].title, "title");
    assert_eq!(stored[0].folder.as_deref(), Some(FOLDER));
}

#[test]
fn one_hook_stores_a_bounded_number_of_waiting_events() {
    let fixture = fixture("");
    let waiting = DRAINED_PER_CALL * 2 + 1;
    while_busy(&fixture, || {
        for _ in 0..waiting {
            assert_eq!(fixture.hook(&prompt(FOLDER, "waiting")), Outcome::Spooled);
        }
    });
    for stored in [DRAINED_PER_CALL, DRAINED_PER_CALL * 2, waiting] {
        assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
        assert_eq!(bodies(&fixture, "waiting"), stored);
        assert_eq!(fixture.spooled().len(), waiting - stored);
    }
}

#[test]
fn an_event_that_comes_back_to_the_spool_is_stored_once_and_not_after_deletion() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    let name = fixture.spooled().remove(0);
    let folder = ads_private_dir::ControlDir::open_user_owned(&fixture.home.join(SPOOL), false);
    let folder = folder.unwrap();
    let sealed = fs::read(folder.path().join(&name)).unwrap();
    fixture.hook(&prompt(FOLDER, "next"));

    // A hook that ended after storing the event and before removing the file.
    folder.publish(&name, &sealed).unwrap();
    fixture.hook(&prompt(FOLDER, "next"));
    assert_eq!(bodies(&fixture, SENTINEL), 1);

    let mut store = fixture.store();
    let selection = Selection::Session("session-1".into());
    let code = store.preview(&selection).unwrap().code;
    store.delete(&selection, &code, 1).unwrap();
    drop(store);
    folder.publish(&name, &sealed).unwrap();
    fixture.hook(&prompt(FOLDER, "next"));
    assert_eq!(bodies(&fixture, SENTINEL), 0);
    assert!(fixture.spooled().is_empty());
}

/// No text grows when it is written as JSON again, so the largest payload fits in the read limit.
#[test]
fn the_largest_event_waits_and_comes_back() {
    let fixture = fixture("");
    let tool = |name: &str| {
        json!({
            "session_id": "waiting", "cwd": FOLDER, "hook_event_name": "PostToolUse",
            "tool_name": name,
        })
        .to_string()
    };
    // One byte that takes six in JSON, in the only text that is not cut.
    let name = "\u{1}".repeat((MAX_INPUT_BYTES - tool("").len()) / 6);
    let payload = tool(&name);
    assert!(payload.len() > MAX_INPUT_BYTES - 6);
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&payload), Outcome::Spooled);
    });
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert!(fixture.spooled().is_empty());
    let stored = fixture.store().session("waiting").unwrap();
    assert!(stored.len() == 1 && stored[0].title == name);
}

#[test]
fn a_full_spool_drops_the_new_event() {
    let fixture = fixture("spool_max_mib = 1\n");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, "waiting")), Outcome::Spooled);
        // One block less than the limit leaves room for exactly the event above.
        let spool = ads_private_dir::ControlDir::open_user_owned(&fixture.home.join(SPOOL), false);
        let spool = spool.unwrap();
        spool
            .publish(&"f".repeat(32), &vec![0; (1 << 20) - 2 * 4096])
            .unwrap();
        assert_eq!(fixture.hook(&prompt(FOLDER, "fits")), Outcome::Spooled);
        let full = Outcome::Dropped(Reason::SpoolFull);
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), full);
    });
    assert_eq!(lost(&fixture.folder(), Reason::SpoolFull), 1);
    assert_eq!(fixture.spooled().len(), 3);

    // The filler has the name of an event and does not open: it goes away without holding the others.
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert!(fixture.spooled().is_empty());
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 1);
    assert_eq!(bodies(&fixture, "waiting") + bodies(&fixture, "fits"), 2);
    assert_eq!(bodies(&fixture, SENTINEL), 0);
}

#[test]
fn a_spool_of_zero_is_off() {
    let fixture = fixture("spool_max_mib = 0\n");
    while_busy(&fixture, || {
        let busy = Outcome::Dropped(Reason::StoreBusy);
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), busy);
    });
    assert_eq!(lost(&fixture.folder(), Reason::StoreBusy), 1);
    assert!(!fixture.home.join(SPOOL).exists());
}

#[test]
fn an_event_that_cannot_wait_is_counted_as_a_failure_of_the_spool() {
    let fixture = fixture("");
    fixture.write(SPOOL, b"a file where the folder goes");
    while_busy(&fixture, || {
        let failed = Outcome::Dropped(Reason::SpoolFailed);
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), failed);
    });
    assert_eq!(lost(&fixture.folder(), Reason::SpoolFailed), 1);
    assert!(holding(&fixture.home, SENTINEL).is_empty());
    assert_eq!(bodies(&fixture, SENTINEL), 0);
}

#[test]
fn an_unfinished_file_is_removed_only_when_it_is_old() {
    let fixture = fixture("");
    let spool = fixture.home.join(SPOOL);
    let folder = ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    let [new, old] = ["a", "b"].map(|digit| format!("{}.1-1.tmp", digit.repeat(32)));
    for name in [&new, &old] {
        folder.publish(name, b"half").unwrap();
    }
    let old = fs::File::options()
        .write(true)
        .open(spool.join(&old))
        .unwrap();
    let two_hours = std::time::Duration::from_secs(7200);
    old.set_modified(std::time::SystemTime::now() - two_hours)
        .unwrap();
    drop(old);
    fixture.hook(&prompt(FOLDER, "next"));
    assert_eq!(fixture.spooled(), [new]);
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 0);
}

/// Runs a hook that finds `name` in the spool, and puts another file there before its removal.
fn replaced_before_the_removal(fixture: &Fixture, name: &str) {
    let (path, moved) = (
        fixture.home.join(SPOOL).join(name),
        fixture.home.join("moved"),
    );
    let replaced = path.clone();
    let swap = move || {
        fs::rename(&replaced, moved).unwrap();
        fs::write(&replaced, "other").unwrap();
    };
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(Box::new(swap)));
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(fs::read_to_string(path).unwrap(), "other");
}

#[test]
fn a_file_that_replaces_a_stored_event_is_kept() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    replaced_before_the_removal(&fixture, &fixture.spooled().remove(0));
    assert_eq!(bodies(&fixture, SENTINEL), 1);
}

#[test]
fn a_file_that_replaces_an_abandoned_one_is_kept() {
    let fixture = fixture("");
    let spool = fixture.home.join(SPOOL);
    let folder = ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    let name = format!("{}.1-1.tmp", "a".repeat(32));
    folder.publish(&name, b"half").unwrap();
    let file = fs::File::options().write(true).open(spool.join(&name));
    let two_hours = std::time::Duration::from_secs(7200);
    let old = std::time::SystemTime::now() - two_hours;
    file.unwrap().set_modified(old).unwrap();
    replaced_before_the_removal(&fixture, &name);
}

/// Another file has the name of the event only while the content is read.
#[test]
fn an_event_is_not_removed_for_the_content_of_another_file() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    let spool = fixture.home.join(SPOOL);
    let path = spool.join(fixture.spooled().remove(0));
    let folder = ads_private_dir::ControlDir::open_user_owned(&spool, false).unwrap();
    folder.publish("other", b"does not open").unwrap();
    let [event, other] = ["event", "other"].map(|name| spool.join(name));
    let swap = |from: &std::path::Path, aside: &std::path::Path| {
        let (from, aside, path) = (from.to_owned(), aside.to_owned(), path.clone());
        Box::new(move || {
            fs::rename(&path, aside).unwrap();
            fs::rename(from, &path).unwrap();
        })
    };
    ads_private_dir::BEFORE_READ
        .with(|hook| *hook.borrow_mut() = Some((path.clone(), swap(&other, &event))));
    ads_private_dir::BEFORE_REMOVE.with(|hook| *hook.borrow_mut() = Some(swap(&event, &other)));
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 0);
    assert_eq!(fixture.hook(&prompt(FOLDER, "last")), Outcome::Stored);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
    assert!(!path.exists());
}

/// What has the name of an unfinished event and is not a plain file is never removed.
#[test]
fn names_that_stay_do_not_hold_an_event() {
    let fixture = fixture("");
    let spool = fixture.home.join(SPOOL);
    ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    let stay = |numbers: std::ops::Range<usize>| {
        for number in numbers {
            let path = spool.join(format!("{number:032x}.1-1.tmp"));
            #[cfg(unix)]
            std::os::unix::fs::symlink("nowhere", path).unwrap();
            // A link needs a privilege there.
            #[cfg(windows)]
            fs::create_dir(path).unwrap();
        }
    };
    let batch = LOOKED_AT_PER_CALL * 2;
    // Before and after the event, since a folder may list the oldest or the newest name first.
    stay(0..batch);
    let mut rest = batch..batch * 2;
    // Or in an order that comes from the names: then another event takes the place of this one.
    loop {
        while_busy(&fixture, || {
            assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
        });
        stay(std::mem::take(&mut rest));
        let names = fixture.spooled();
        let place = names.iter().position(|name| name.len() == 32).unwrap();
        if place >= LOOKED_AT_PER_CALL {
            break;
        }
        fs::remove_file(spool.join(&names[place])).unwrap();
    }
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
    assert_eq!(fixture.spooled().len(), batch * 2);
}

/// Only the names that the hook gives are its own to remove, also for an unfinished file.
#[test]
fn a_file_that_is_not_an_event_stays_and_does_not_hold_the_others() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    let spool = fixture.home.join(SPOOL);
    let folder = ads_private_dir::ControlDir::open_user_owned(&spool, false).unwrap();
    let names = ["copy.jsonl", "copy.tmp"];
    for name in names {
        folder.publish(name, b"exported").unwrap();
        let file = fs::File::options().write(true).open(spool.join(name));
        let two_hours = std::time::Duration::from_secs(7200);
        let old = std::time::SystemTime::now() - two_hours;
        file.unwrap().set_modified(old).unwrap();
    }
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    let mut left = fixture.spooled();
    left.sort();
    assert_eq!(left, names);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 0);
}

#[test]
fn a_waiting_event_is_judged_again_by_the_policy_of_the_day() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    let excluded = ISOLATION.replace(r#"["C:/corp"]"#, r#"["C:/corp", "C:/dev/app"]"#);
    assert_ne!(excluded, ISOLATION);
    fixture.set_policy(&format!("{excluded}{QUICK}"));
    let other = prompt("C:/dev/other", "second");
    assert_eq!(fixture.hook(&other), Outcome::Stored);
    assert_eq!(bodies(&fixture, "second"), 1);
    assert_eq!(bodies(&fixture, SENTINEL), 0);
    assert!(fixture.spooled().is_empty());
    assert_eq!(lost(&fixture.folder(), Reason::WorkFolder), 1);
}

#[test]
fn entries_that_cannot_be_opened_do_not_hold_the_others() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), Outcome::Spooled);
    });
    // The names sort first; there are many because not every system lists them in that order.
    for index in 0..100 {
        fs::create_dir(fixture.home.join(SPOOL).join(format!("{index:032x}"))).unwrap();
    }
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(bodies(&fixture, SENTINEL), 1);
    assert_eq!(fixture.spooled().len(), 100);
}

/// Commits in the log of the store, which another open connection keeps from being removed.
fn commits(fixture: &Fixture) -> usize {
    let log = fs::read(fixture.home.join("memory.db-wal")).unwrap();
    let word = |at: usize| u32::from_be_bytes(log[at..at + 4].try_into().unwrap());
    let frame = 24 + word(8) as usize;
    let starts = (32..log.len()).step_by(frame);
    starts.filter(|at| word(at + 4) != 0).count()
}

/// Each transaction may wait for the whole `busy_timeout_ms`, so the drain has only one.
#[test]
fn the_waiting_events_are_stored_in_one_transaction() {
    let fixture = fixture("");
    while_busy(&fixture, || {
        for _ in 0..DRAINED_PER_CALL {
            assert_eq!(fixture.hook(&prompt(FOLDER, "waiting")), Outcome::Spooled);
        }
    });
    let other = Connection::open(fixture.database()).unwrap();
    let count = "SELECT count(*) FROM event";
    let events: i64 = other.query_row(count, [], |row| row.get(0)).unwrap();
    assert_eq!(events, 1);
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
    assert_eq!(commits(&fixture), 2);
    drop(other);
    assert_eq!(bodies(&fixture, "waiting"), DRAINED_PER_CALL);
}

#[test]
fn waiting_events_that_the_store_refuses_do_not_hold_the_others() {
    let fixture = fixture("");
    // Nobody else can even open the store, so nothing checks the session name yet.
    let other = Connection::open(fixture.database()).unwrap();
    let exclusive = "PRAGMA locking_mode = EXCLUSIVE; BEGIN IMMEDIATE; COMMIT; BEGIN EXCLUSIVE";
    other.execute_batch(exclusive).unwrap();
    for text in ["one", "two"] {
        let refused = prompt(FOLDER, text).replace("session-1", "free text");
        assert_eq!(fixture.hook(&refused), Outcome::Spooled);
        assert_eq!(fixture.hook(&prompt(FOLDER, "waiting")), Outcome::Spooled);
    }
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    // One transaction for each hook, even when the events have to be told apart.
    for stored in 1..=2 {
        assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);
        assert_eq!(bodies(&fixture, "waiting"), stored);
    }
    fixture.hook(&prompt(FOLDER, "next"));
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 2);
    assert!(fixture.spooled().is_empty());
}

#[test]
fn a_waiting_event_follows_the_capture_rules_of_the_day() {
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let stop = |text: &str| {
        let name = "Stop";
        json!({ "session_id": "s", "cwd": FOLDER, "hook_event_name": name, "last_assistant_message": text })
            .to_string()
    };
    let end = json!({ "session_id": "s", "cwd": FOLDER, "hook_event_name": "SessionEnd" });
    let fixture = fixture("redact = false\n");
    while_busy(&fixture, || {
        let text = format!("{secret} {}", "y".repeat(500));
        for payload in [&prompt(FOLDER, &text), &stop(SENTINEL), &end.to_string()] {
            assert_eq!(fixture.hook(payload), Outcome::Spooled);
        }
    });
    let events = r#"events = ["prompt", "stop"]"#;
    let narrow = format!("{events}\nassistant = false\nmax_body_bytes = 256\n");
    fixture.set_policy(&format!("{ISOLATION}{QUICK}{narrow}"));
    assert_eq!(fixture.hook(&prompt(FOLDER, "next")), Outcome::Stored);

    let stored = fixture.stored();
    let of = |kind| stored.iter().filter(move |record| record.kind == kind);
    assert_eq!(of(CaptureEvent::End).count(), 0);
    assert_eq!(lost(&fixture.folder(), Reason::KindNotCaptured), 1);
    let answers: Vec<_> = of(CaptureEvent::Stop).map(|record| &record.body).collect();
    assert_eq!(answers, [""]);
    let long = of(CaptureEvent::Prompt).find(|record| record.body.contains("yyy"));
    let body = &long.unwrap().body;
    assert!(
        body.starts_with("[redacted] y") && body.len() <= 256,
        "{body}"
    );
    assert!(fixture.spooled().is_empty());
}

#[test]
fn an_empty_file_takes_a_block_of_the_spool() {
    let fixture = fixture("spool_max_mib = 1\n");
    let spool = fixture.home.join(SPOOL);
    let folder = ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    // 1 MiB has 256 blocks: 255 are taken, and one is left.
    for index in 0..255 {
        folder.publish(&format!("empty-{index}"), b"").unwrap();
    }
    while_busy(&fixture, || {
        assert_eq!(fixture.hook(&prompt(FOLDER, "fits")), Outcome::Spooled);
        let full = Outcome::Dropped(Reason::SpoolFull);
        assert_eq!(fixture.hook(&prompt(FOLDER, SENTINEL)), full);
    });
}

#[test]
fn a_refused_event_leaves_in_the_same_drain_as_an_invalid_one() {
    let fixture = fixture("");
    let other = Connection::open(fixture.database()).unwrap();
    let exclusive = "PRAGMA locking_mode = EXCLUSIVE; BEGIN IMMEDIATE; COMMIT; BEGIN EXCLUSIVE";
    other.execute_batch(exclusive).unwrap();
    let invalid = prompt("C:/dev/other", "x").replace("session-1", "free text");
    for payload in [&prompt(FOLDER, SENTINEL), &invalid] {
        assert_eq!(fixture.hook(payload), Outcome::Spooled);
    }
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    let excluded = ISOLATION.replace(r#"["C:/corp"]"#, r#"["C:/corp", "C:/dev/app"]"#);
    fixture.set_policy(&format!("{excluded}{QUICK}"));
    let next = prompt("C:/dev/other", "next");
    assert_eq!(fixture.hook(&next), Outcome::Stored);
    assert!(fixture.spooled().is_empty());
    assert_eq!(lost(&fixture.folder(), Reason::WorkFolder), 1);
    assert_eq!(lost(&fixture.folder(), Reason::SpoolUnreadable), 1);
    assert_eq!(bodies(&fixture, SENTINEL), 0);
}

/// As an event, the store would be removed.
#[test]
fn a_store_inside_the_folder_of_the_waiting_events_is_refused() {
    let fixture = Fixture::empty();
    let store = fixture
        .home
        .join(SPOOL)
        .join("0123456789abcdef0123456789abcdef");
    let path = path_line("path", &store);
    fixture.set_policy(&format!("{ISOLATION}[store]\n{path}\n"));
    for _ in 0..2 {
        let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
        assert_eq!(outcome, Outcome::Dropped(Reason::StoreFailed));
    }
    assert!(!fixture.home.join(SPOOL).exists());
    assert!(fixture.vault.key.lock().unwrap().is_none());
}

/// The place is good when its path is looked at, and leads to the waiting events when it is opened.
#[cfg(unix)]
#[test]
fn a_store_folder_that_becomes_the_one_of_the_waiting_events_is_refused() {
    use ads_private_dir::ControlDir;
    use std::os::unix::fs::symlink;
    let fixture = Fixture::empty();
    let (outside, link) = (fixture.root.join("outside"), fixture.root.join("link"));
    fs::create_dir(&outside).unwrap();
    for folder in [&outside, &fixture.home] {
        ControlDir::open_user_owned(&folder.join(SPOOL), true).unwrap();
    }
    symlink(&outside, &link).unwrap();
    let store = link.join(SPOOL).join("0123456789abcdef0123456789abcdef");
    let path = path_line("path", &store);
    fixture.set_policy(&format!("{ISOLATION}[store]\n{path}\n"));
    let home = fixture.home.clone();
    ads_private_dir::AFTER_REAL_PATH.with(|next| {
        *next.borrow_mut() = Some(Box::new(move || {
            fs::remove_file(&link).unwrap();
            symlink(&home, &link).unwrap();
        }));
    });
    let outcome = fixture.hook(&prompt(FOLDER, SENTINEL));
    let expected = Outcome::Dropped(Reason::StoreFailed);
    assert_eq!((outcome, fixture.spooled()), (expected, Vec::new()));
}
