use std::io::{Error, ErrorKind};
use std::path::Path;

use super::{date, save};
use crate::compaction::Receipt;

#[test]
fn a_receipt_that_is_not_saved_says_how_to_recover() {
    let receipt = Receipt {
        file: "settings.json".into(),
        backup: "settings.json.antes-copy".into(),
        before: [0; 32],
        after: [1; 32],
        undo: false,
    };
    let full = |_: &[u8]| Err(Error::from(ErrorKind::StorageFull));
    let error = save(&receipt, Path::new("receipt.json"), full).unwrap_err();
    for part in [
        "copy settings.json.antes-copy over settings.json",
        "receipt.json may be incomplete",
        "if intact, it can still be used with undo",
    ] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn names_the_day_across_leap_years() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(11_016), "2000-02-29");
    assert_eq!(date(20_819), "2027-01-01");
}
