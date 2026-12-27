//! Retention: only what is past its limit goes, and only with the code. Everything is synthetic.

mod common;

use ads_memory::delete::Selection;
use ads_memory::store::{Filter, MemoryError, Store};
use common::*;

fn ids(store: &Store) -> Vec<String> {
    let page = store.page(&Filter::default(), None, 1000).unwrap();
    page.into_iter().map(|record| record.id).collect()
}

#[test]
fn each_kind_of_event_follows_its_own_limit() {
    let mut store = open(&private_folder().join("memory.db"));
    let policy = policy(&[("imported_days = 3650", "imported_days = 200")]);
    let events = [
        record("own-at-limit", NOW - 90 * DAY, false),
        record("own-past", NOW - 90 * DAY - 1, false),
        record("imported-past-own-limit", NOW - 100 * DAY, true),
        record("imported-at-limit", NOW - 200 * DAY, true),
        record("imported-past", NOW - 200 * DAY - 1, true),
    ];
    store.write(&events).unwrap();

    let preview = store.preview_prune(&policy, NOW).unwrap();
    assert_eq!((preview.observations, preview.imported), (1, 1));
    assert_eq!(preview.tombstones, 0);
    assert_eq!(ids(&store).len(), 5, "a count must not delete");

    assert!(store.prune(&policy, &preview.code, NOW).unwrap());
    let left = [
        "own-at-limit",
        "imported-past-own-limit",
        "imported-at-limit",
    ];
    assert_eq!(ids(&store), left);
}

#[test]
fn only_imported_events_leave_a_mark() {
    let mut store = open(&private_folder().join("memory.db"));
    let policy = policy(&[]);
    let events = [record("own", 0, false), record("imported", 0, true)];
    store.write(&events).unwrap();
    let code = store.preview_prune(&policy, NOW).unwrap().code;
    store.prune(&policy, &code, NOW).unwrap();

    let written = store.write(&events).unwrap();
    assert_eq!((written.added, written.deleted_before), (1, 1));
    assert_eq!(ids(&store), ["own"]);
}

#[test]
fn marks_go_after_their_own_time() {
    let mut store = open(&private_folder().join("memory.db"));
    let policy = policy(&[("keep_tombstones_days = 3650", "keep_tombstones_days = 10")]);
    store.write(&[record("event", NOW, false)]).unwrap();
    let selection = Selection::Session("session-1".into());
    let code = store.preview(&selection).unwrap().code;
    store.delete(&selection, &code, NOW).unwrap();

    let at_limit = store.preview_prune(&policy, NOW + 10 * DAY).unwrap();
    assert_eq!(at_limit.tombstones, 0);
    let later = NOW + 10 * DAY + 1;
    let past = store.preview_prune(&policy, later).unwrap();
    assert_eq!(past.tombstones, 1);
    store.prune(&policy, &past.code, later).unwrap();
    assert_eq!(store.preview_prune(&policy, later).unwrap().tombstones, 0);
    let written = store.write(&[record("event", later, false)]).unwrap();
    assert_eq!(written.added, 1);
}

#[test]
fn a_code_from_an_older_count_is_refused() {
    let mut store = open(&private_folder().join("memory.db"));
    let policy = policy(&[]);
    store.write(&[record("first", 0, false)]).unwrap();
    let old = store.preview_prune(&policy, NOW).unwrap().code;
    store.write(&[record("second", 0, false)]).unwrap();

    for code in [old.as_str(), ""] {
        let refused = store.prune(&policy, code, NOW);
        assert_eq!(refused.unwrap_err(), MemoryError::CodeRefused);
    }
    assert_eq!(ids(&store).len(), 2);
}

#[test]
fn the_code_covers_which_events_go_and_not_only_how_many() {
    let policy = policy(&[]);
    let code = |id, imported| {
        let mut store = open(&private_folder().join("memory.db"));
        store.write(&[record(id, 0, imported)]).unwrap();
        store.preview_prune(&policy, NOW).unwrap().code
    };
    assert_eq!(code("a", true), code("a", true));
    assert_ne!(code("a", true), code("a", false));
    assert_ne!(code("a", true), code("b", true));
}

#[test]
fn the_code_covers_the_marks_that_go() {
    let mut store = open(&private_folder().join("memory.db"));
    let policy = policy(&[("keep_tombstones_days = 3650", "keep_tombstones_days = 10")]);
    let selection = Selection::Session("session-1".into());
    for (id, time) in [("first", NOW), ("second", NOW + 1)] {
        store.write(&[record(id, time, false)]).unwrap();
        let code = store.preview(&selection).unwrap().code;
        store.delete(&selection, &code, time).unwrap();
    }
    let past_first = NOW + 10 * DAY + 1;
    let old = store.preview_prune(&policy, past_first).unwrap();
    assert_eq!(old.tombstones, 1);

    // One more mark is past its limit, and the code is of the count without it.
    let past_both = past_first + 1;
    let refused = store.prune(&policy, &old.code, past_both);
    assert_eq!(refused.unwrap_err(), MemoryError::CodeRefused);
    let both = store.preview_prune(&policy, past_both).unwrap();
    assert_eq!(both.tombstones, 2);

    store.prune(&policy, &old.code, past_first).unwrap();
    let left = store.preview_prune(&policy, past_both).unwrap();
    assert_eq!(left.tombstones, 1);
}

#[test]
fn reclaiming_space_shrinks_the_file_and_keeps_the_rest() {
    let path = private_folder().join("memory.db");
    let mut store = open(&path);
    let policy = policy(&[]);
    let old: Vec<_> = (0..500)
        .map(|n| record(&format!("old-{n}"), 0, false))
        .collect();
    store.write(&old).unwrap();
    store.write(&[record("new", NOW, false)]).unwrap();
    let code = store.preview_prune(&policy, NOW).unwrap().code;
    store.prune(&policy, &code, NOW).unwrap();
    let before = path.metadata().unwrap().len();

    let done = store.reclaim_space();
    assert_eq!((done.rewritten, done.log_emptied), (Ok(()), true));
    assert!(path.metadata().unwrap().len() < before / 2);
    assert_eq!(
        store.session("session-1").unwrap(),
        [record("new", NOW, false)]
    );
}
