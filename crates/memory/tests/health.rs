//! The health check over the counts of a real store. Everything is synthetic.

mod common;

use ads_core::memory_layers::Breach;
use common::*;
use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

#[test]
fn a_store_within_its_limits_is_healthy() {
    let path = private_folder().join("memory.db");
    let mut store = open(&path);
    store.write(&[record("new", NOW, false)]).unwrap();
    let absent = path.with_file_name("absent");
    let policy = policy(&[("directory = \"\"", &directory(&absent))]);

    let (counts, breaches) = store.health(&policy, Some(&absent), NOW).unwrap();
    assert!(breaches.is_empty(), "{breaches:?}");
    let on_disk = |name: &str| fs::metadata(path.with_file_name(name)).unwrap().len();
    assert_eq!(
        counts.store_bytes,
        on_disk("memory.db") + on_disk("memory.db-wal")
    );
}

#[test]
fn every_count_comes_from_the_store_and_its_folders() {
    let mut store = open(&private_folder().join("memory.db"));
    let (copies, logs) = (private_folder(), private_folder());
    let policy = policy(&[
        ("directory = \"\"", &directory(&copies)),
        ("recovery_code = \"required\"", "recovery_code = \"off\""),
        ("backups_kept = 4", "backups_kept = 1"),
    ]);
    let events = [
        record("own", 0, false),
        record("imported-past", NOW - 3651 * DAY, true),
        record("imported", NOW - 100 * DAY, true),
    ];
    store.write(&events).unwrap();
    for (name, age) in [("old.log", 31), ("at-limit.log", 30), ("new.log", 0)] {
        let time = UNIX_EPOCH + Duration::from_millis((NOW - age * DAY) as u64);
        File::create(logs.join(name))
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let first = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    // A second copy that the rotation has not seen.
    fs::copy(&first, copies.join("memory-backup-20250101T000000000Z.db")).unwrap();
    fs::write(copies.join("memory-backup-20250102T000000000Z.db"), "other").unwrap();

    let (counts, breaches) = store.health(&policy, Some(&logs), NOW).unwrap();
    assert_eq!(counts.observations_older_than_limit, 2);
    assert_eq!(counts.log_files_older_than_limit, 1);
    assert_eq!(counts.backups, 2);
    let expected = [
        Breach::StaleObservations,
        Breach::StaleLogs,
        Breach::TooManyBackups,
    ];
    assert_eq!(breaches, expected);
}
