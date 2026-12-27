//! Which files are accepted as a source, and that reading leaves them alone.

mod common;

use ads_adapter_memory_import::source::{ImportError, Settings, Source};
#[cfg(unix)]
use common::error;
use common::{Fixture, OPEN, records, rules};
use std::fs;

#[test]
fn a_file_without_a_column_of_any_query_is_refused_when_it_opens() {
    for (table, column) in [
        ("workspaces", "id"),
        ("workspaces", "name"),
        ("projects", "id"),
        ("projects", "workspace_id"),
        ("projects", "name"),
        ("projects", "repo_path"),
        ("observations", "project_id"),
    ] {
        let fixture = Fixture::new();
        fixture.run(&format!(
            "ALTER TABLE {table} RENAME COLUMN {column} TO gone"
        ));
        assert_eq!(
            fixture.refusal(),
            ImportError::NotASource,
            "{table}.{column}"
        );
    }
}

#[test]
fn an_unknown_version_is_refused_and_the_accepted_ones_are_a_parameter() {
    let fixture = Fixture::new();
    fixture.run("INSERT INTO refinery_schema_history VALUES (130, 'next')");
    assert_eq!(fixture.refusal(), ImportError::UnknownVersion(130));
    let settings = Settings {
        versions: 130..=130,
        ..Settings::default()
    };
    assert!(Source::open(&fixture.path, rules(&[]), &settings).is_ok());
}

#[test]
fn a_file_with_a_log_beside_it_is_refused() {
    let fixture = Fixture::new();
    let live = fixture.connect();
    let mode: String = live
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    live.execute("INSERT INTO workspaces VALUES (x'02', 'other')", [])
        .unwrap();
    assert_eq!(fixture.refusal(), ImportError::LiveLog);
    // Closed, the log goes into the file, which still says it uses one.
    drop(live);
    fixture.open(rules(&[])).plan().unwrap();
    fs::write(fixture.folder.join("source.db-journal"), "").unwrap();
    assert_eq!(fixture.refusal(), ImportError::LiveLog);
}

#[cfg(unix)]
#[test]
fn a_link_does_not_hide_the_log() {
    let fixture = Fixture::new();
    let link = fixture.folder.join("link.db");
    std::os::unix::fs::symlink(&fixture.path, &link).unwrap();
    fs::write(fixture.folder.join("source.db-wal"), "").unwrap();
    let refused = Source::open(&link, rules(&[]), &Settings::default());
    assert_eq!(error(refused), ImportError::LiveLog);
}

#[test]
fn a_damaged_or_foreign_file_is_refused() {
    let mut fixture = Fixture::new();
    for _ in 0..50 {
        fixture.event(OPEN, "user-prompt", "", &"text ".repeat(400));
    }
    let whole = fs::read(&fixture.path).unwrap();
    let half = whole.len() / 2;
    fs::write(&fixture.path, &whole[..half]).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Damaged);

    let mut altered = whole.clone();
    altered[half..half + 8192].fill(0xff);
    fs::write(&fixture.path, altered).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Damaged);

    fs::write(&fixture.path, "text ".repeat(1000)).unwrap();
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::write(&fixture.path, "").unwrap();
    assert_eq!(fixture.refusal(), ImportError::NotASource);

    fs::write(&fixture.path, &whole).unwrap();
    fixture.run("ALTER TABLE sessions RENAME TO kept");
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::write(&fixture.path, &whole).unwrap();
    fixture.run("ALTER TABLE observations RENAME COLUMN body TO content");
    assert_eq!(fixture.refusal(), ImportError::NotASource);
    fs::remove_file(&fixture.path).unwrap();
    assert_eq!(fixture.refusal(), ImportError::Unavailable);
}

#[test]
fn the_source_stays_as_it_was() {
    let mut fixture = Fixture::new();
    fixture.run("PRAGMA journal_mode = WAL");
    fixture.event(OPEN, "user-prompt", "", "text");
    let (digest, files) = (fixture.digest(), fixture.files());
    let source = fixture.open(rules(&[]));
    source.plan().unwrap();
    assert_eq!(records(&source).len(), 1);
    assert_eq!(fixture.files(), files);
    drop(source);
    assert!(fixture.digest() == digest);
    assert_eq!(fixture.files(), files);
}
