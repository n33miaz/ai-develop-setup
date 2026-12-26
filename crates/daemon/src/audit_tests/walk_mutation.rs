//! An entry the system cannot read is not the same as a missing one.

use super::*;
use crate::gate::{spellings, unreachable_workdir_spellings, workdir_spellings};

/// Longer than any file system accepts, so reading it fails with something other than "missing".
fn unreadable_name() -> String {
    "a".repeat(300)
}

fn plain(path: &Path) -> PathBuf {
    let text = path.to_str().unwrap();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))
}

#[test]
fn an_entry_that_cannot_be_read_is_not_taken_as_missing() {
    let fixture = Fixture::new("walk-unreadable", &[]);
    let path = plain(&fixture).join(unreadable_name());

    assert!(spellings(&path).is_err());
    assert!(workdir_spellings(&path).is_err());
    assert_eq!(unreachable_workdir_spellings(&path).unwrap().len(), 1);
}

#[test]
fn a_link_to_a_target_that_cannot_be_read_is_unreachable_not_invalid() {
    let fixture = Fixture::new("walk-link", &[]);
    let root = plain(&fixture);
    let link = root.join("link");
    link_folder(&link, &root.join(unreadable_name()));

    let reached = unreachable_workdir_spellings(&link);
    let error = spellings(&link);
    unlink_folder(&link);

    assert!(!reached.unwrap().is_empty());
    assert!(!error.unwrap_err().contains("link target is missing"));
}
