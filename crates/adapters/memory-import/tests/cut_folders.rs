//! Work folders cited in texts that the source has cut.

mod common;

use ads_adapter_memory_import::rules::{LeftOut, Rules};
use common::{Fixture, MIDDLE, OPEN, left_out, policy, records, rules};
use std::collections::BTreeMap;

#[test]
fn a_work_folder_split_by_a_cut_is_still_cited() {
    let folders = (
        "work_folders = ['/corp']",
        "work_folders = ['/corp/big app', 'C:\\work\\app']",
    );
    let cited = [
        "see /corp/bi…".to_owned(),
        "see /corp/big a…".to_owned(),
        "see /corp…".to_owned(),
        "see C:\\wor…".to_owned(),
        "{\"path\":\"c:\\\\work\\\\a…".to_owned(),
        "line\\n/mnt/c/wo…".to_owned(),
        "see /mn…".to_owned(),
        "see C--work-a…".to_owned(),
        "see /mnt/ho…".to_owned(),
        "see /mnt/host/…".to_owned(),
        "see -mnt-hos…".to_owned(),
        "see /mnt/host/c/wo…".to_owned(),
        format!("see{MIDDLE}st/c/work/app/src and more"),
        format!("see /corp/b{MIDDLE}ig other"),
        format!("see{MIDDLE}rp/big app/src and more"),
        format!("see{MIDDLE}ork\\app\\src and more"),
        format!("see{MIDDLE}rk-app and more"),
        format!("see{MIDDLE}/corp/bi…"),
        "see \\u002fcorp\\u002f…".to_owned(),
        "see \\\\u002fcorp\\\\u002fbig\\\\u0020…".to_owned(),
        format!("see{MIDDLE}\\u002fbig app and more"),
        format!("see{MIDDLE}\\u0070/big app and more"),
    ];
    let kept = [
        "see /corporate…".to_owned(),
        "see src/co…".to_owned(),
        "see /mnt/hosting…".to_owned(),
        "see /dev/alpha…".to_owned(),
        "see /corp/bi… there".to_owned(),
        format!("see /dev{MIDDLE}rp/big apple"),
        format!("one{MIDDLE}two"),
    ];
    let mut fixture = Fixture::new();
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    fixture.event(OPEN, "user-prompt", &cited[0], "");
    let base = policy(&[]).replace(folders.0, folders.1);
    let source = fixture.open(Rules::from_toml(&base).unwrap());
    let records = records(&source);
    let found: Vec<_> = records.iter().map(|record| record.body.as_str()).collect();
    let expected = [
        "see …",
        "see …",
        "see …",
        "see …",
        kept[4].as_str(),
        &format!("see {MIDDLE} apple"),
        MIDDLE,
    ];
    assert_eq!(found, expected);
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64 + 1;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    // The choice of the policy about cited folders still applies.
    let off = base.replace("drop_mentions = true", "drop_mentions = false");
    let source = fixture.open(Rules::from_toml(&off).unwrap());
    assert!(left_out(&source.plan().unwrap()).is_empty());
}

#[test]
fn work_folders_that_share_a_start_leave_out_only_what_touches_them() {
    let marks = ["…".to_owned(), format!("{MIDDLE}and more")];
    for (folders, cited) in [
        (
            ["C:/work/acme", "C:/work/acme-api"],
            ["C:\\work\\ac", "/mnt/c/work/acme-a", "C--work-acme-a"],
        ),
        (["/corp", "/corp/app"], ["/cor", "/corp/a", "-corp-a"]),
    ] {
        let mut fixture = Fixture::new();
        for mark in &marks {
            for text in cited {
                fixture.event(OPEN, "user-prompt", "", &format!("see {text}{mark}"));
            }
            for text in ["a plain text", "see /dev/alpha", "acme and corp."] {
                fixture.event(OPEN, "user-prompt", "", &format!("{text}{mark}"));
            }
        }
        // The end of the longer folder, whose start is the other one.
        let (short, long) = (folders[0], folders[1]);
        let end = &long[short.len()..];
        fixture.event(OPEN, "user-prompt", "", &format!("see{MIDDLE}{end}/src"));
        let list = format!("['{short}', '{long}']");
        let policy = policy(&[]).replace("['/corp']", &list);
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        assert_eq!(records(&source).len(), 6, "{list}");
        let reasons = left_out(&source.plan().unwrap());
        assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 7)]));
    }
}

#[test]
fn an_escape_split_by_a_cut_does_not_hide_a_work_folder() {
    let mut fixture = Fixture::new();
    let cited = [
        "see \\u002fcorp\\u002fbig\\u00…".to_owned(),
        "see /corp/big\\…".to_owned(),
        "see /corp/big\\\\u…".to_owned(),
        format!("see{MIDDLE}u0020app and more"),
        format!("see{MIDDLE}20app and more"),
        format!("see{MIDDLE}fbig\\u0020app and more"),
    ];
    let kept = [
        "see /dev/big\\u00…".to_owned(),
        format!("see{MIDDLE}20 apps and more"),
    ];
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    let policy = policy(&[]).replace("['/corp']", "['/corp/big app']");
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    assert_eq!(records(&source).len(), kept.len());
}

#[test]
fn a_surrogate_pair_split_by_a_cut_does_not_hide_a_work_folder() {
    let mut fixture = Fixture::new();
    let cited = [
        "see /corp/a\\ud83d…".to_owned(),
        "see /corp/a\\\\uD83D…".to_owned(),
        "see /corp/a\\ud83d\\ude…".to_owned(),
        format!("see{MIDDLE}\\ude00b and more"),
        format!("see{MIDDLE}\\\\uDE00b and more"),
        format!("see{MIDDLE}3d\\ude00b and more"),
    ];
    let kept = [
        "see /dev/a\\ud83d…".to_owned(),
        format!("see{MIDDLE}\\ude00x and more"),
    ];
    for text in cited.iter().chain(&kept) {
        fixture.event(OPEN, "user-prompt", "", text);
    }
    let policy = policy(&[]).replace("['/corp']", "['/corp/a\u{1f600}b']");
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    let count = cited.len() as u64;
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, count)]));
    assert_eq!(records(&source).len(), kept.len());
}

#[test]
fn the_text_left_out_near_a_cut_does_not_make_a_citation() {
    let mut fixture = Fixture::new();
    // For some of these lengths, what is read starts or ends in the middle of a word. The letter
    // goes on in the name of the folder, so that the piece is read.
    let lengths = 200..300;
    for length in lengths.clone() {
        let before = format!("see /dev/corp/{}…", "r".repeat(length));
        let after = format!("one{MIDDLE}{} /corporate", "r".repeat(length));
        fixture.event(OPEN, "user-prompt", "", &before);
        fixture.event(OPEN, "user-prompt", "", &after);
    }
    let records = records(&fixture.open(rules(&[])));
    assert_eq!(records.len(), 2 * lengths.len());
}

#[test]
fn a_long_work_folder_split_by_a_cut_is_still_cited() {
    let long = format!("/corp/{}", "long name/".repeat(60));
    let mut fixture = Fixture::new();
    fixture.event(OPEN, "user-prompt", "", &format!("see {}…", &long[..590]));
    let end = &long[10..];
    fixture.event(
        OPEN,
        "user-prompt",
        "",
        &format!("see{MIDDLE}{end} and more"),
    );
    let policy = policy(&[]).replace("'/corp'", &format!("'{long}'"));
    let source = fixture.open(Rules::from_toml(&policy).unwrap());
    let reasons = left_out(&source.plan().unwrap());
    assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 2)]));

    // Letters outside ASCII take six bytes as an escape, and one more inside another text.
    let long = format!("/corp/{}", "\u{43f}".repeat(120));
    let policy = self::policy(&[]).replace("'/corp'", &format!("'{long}'"));
    for escape in ["\\u043f", "\\\\u043f"] {
        let mut fixture = Fixture::new();
        let half = escape.repeat(119);
        fixture.event(OPEN, "user-prompt", "", &format!("see /corp/{half}…"));
        let end = format!("see{MIDDLE}rp/{half}{escape} and more");
        fixture.event(OPEN, "user-prompt", "", &end);
        let source = fixture.open(Rules::from_toml(&policy).unwrap());
        let reasons = left_out(&source.plan().unwrap());
        assert_eq!(reasons, BTreeMap::from([(LeftOut::CitesWorkFolder, 2)]));
    }
}
