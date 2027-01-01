use ads_core::organization_drift::{
    AcceptError, Change, ChangeKind, DriftError, Rule, accept, detect, last_sync,
};
use ads_core::organize::OrganizePolicy;
use ads_core::organize::rules::{RulesError, render};

/// A policy with the given `other_folder`, `skip_hidden` and category lines.
fn policy(other: &str, skip_hidden: bool, categories: &str) -> OrganizePolicy {
    OrganizePolicy::parse(&format!(
        "dry_run = true\nbackup_dir = \"backup\"\nother_folder = \"{other}\"\n\
         skip_hidden = {skip_hidden}\nportable_match_case = false\nmax_entries = 100\n\
         [categories]\n{categories}\n"
    ))
    .unwrap()
}

fn with(categories: &str) -> OrganizePolicy {
    policy("other", true, categories)
}

fn file(policy: &OrganizePolicy) -> Vec<u8> {
    render(policy).unwrap().into_bytes()
}

fn change(rule: Rule, kind: ChangeKind, local: Option<&str>, incoming: Option<&str>) -> Change {
    Change {
        rule,
        kind,
        local: local.map(str::to_owned),
        incoming: incoming.map(str::to_owned),
    }
}

fn extension(name: &str) -> Rule {
    Rule::Extension(name.to_owned())
}

fn folder(name: &str) -> Rule {
    Rule::Folder(name.to_owned())
}

#[test]
fn equal_rules_offer_nothing() {
    let local = with("docs = [\"pdf\", \"txt\"]");
    let incoming = file(&with("docs = [\"TXT\", \"pdf\"]"));
    assert_eq!(detect(&local, &incoming, None), Ok(vec![]));
}

#[test]
fn lists_added_removed_and_changed_rules() {
    let local = with("docs = [\"pdf\", \"txt\"]\nold = []");
    let incoming = file(&policy(
        "misc",
        true,
        "docs = [\"pdf\", \"md\"]\nnotes = [\"txt\"]",
    ));
    use ChangeKind::{Added, Changed, Removed};
    assert_eq!(
        detect(&local, &incoming, None).unwrap(),
        [
            change(folder("notes"), Added, None, Some("notes")),
            change(folder("old"), Removed, Some("old"), None),
            change(extension("md"), Added, None, Some("docs")),
            change(extension("txt"), Changed, Some("docs"), Some("notes")),
            change(Rule::OtherFolder, Changed, Some("other"), Some("misc")),
        ]
    );
}

#[test]
fn a_change_of_this_machine_alone_is_not_offered() {
    let base = file(&with("docs = [\"pdf\"]"));
    let local = with("docs = [\"md\"]\nmine = []");
    assert_eq!(detect(&local, &base, Some(&base)), Ok(vec![]));
}

#[test]
fn a_change_of_the_file_alone_is_not_a_conflict() {
    let local = with("docs = [\"pdf\"]");
    let base = file(&local);
    let incoming = file(&with("docs = [\"md\"]"));
    assert_eq!(
        detect(&local, &incoming, Some(&base)).unwrap(),
        [
            change(extension("md"), ChangeKind::Added, None, Some("docs")),
            change(extension("pdf"), ChangeKind::Removed, Some("docs"), None),
        ]
    );
}

#[test]
fn a_rule_changed_on_both_sides_is_a_conflict() {
    let base = file(&with(
        "a = [\"one\", \"two\"]\nb = []\nc = []\nd = [\"same\"]",
    ));
    // `one` moved apart, `two` dropped here and moved there, `new` added apart,
    // `same` moved alike.
    let local = with("a = []\nb = [\"one\", \"new\", \"same\"]\nc = []\nd = []");
    let incoming = file(&with(
        "a = []\nb = [\"same\"]\nc = [\"one\", \"two\", \"new\"]\nd = []",
    ));
    use ChangeKind::Conflict;
    assert_eq!(
        detect(&local, &incoming, Some(&base)).unwrap(),
        [
            change(extension("new"), Conflict, Some("b"), Some("c")),
            change(extension("one"), Conflict, Some("b"), Some("c")),
            change(extension("two"), Conflict, None, Some("c")),
        ]
    );
}

#[test]
fn skip_hidden_is_offered_only_to_turn_it_on() {
    let on = with("docs = []");
    let off = policy("other", false, "docs = []");
    assert_eq!(detect(&on, &file(&off), None), Ok(vec![]));
    assert_eq!(
        detect(&off, &file(&on), None).unwrap(),
        [change(
            Rule::SkipHidden,
            ChangeKind::Changed,
            Some("false"),
            Some("true")
        )]
    );
}

#[test]
fn an_unreadable_side_is_named() {
    let local = with("docs = []");
    let good = file(&local);
    assert_eq!(
        detect(&local, b"version = 9", None),
        Err(DriftError::Incoming(RulesError::Version))
    );
    assert_eq!(
        detect(&local, &good, Some(b"version = 1")),
        Err(DriftError::LastSync(RulesError::Syntax))
    );
    let unsafe_local = with("\"someone@example.com\" = []");
    assert_eq!(
        detect(&unsafe_local, &good, None),
        Err(DriftError::Local(RulesError::Unsafe))
    );
}

#[test]
fn only_the_accepted_changes_enter_the_policy() {
    let local = with("docs = [\"pdf\", \"txt\"]");
    let incoming = file(&policy(
        "rest",
        true,
        "docs = [\"pdf\"]\nnotes = [\"txt\", \"md\"]",
    ));
    let offered = detect(&local, &incoming, None).unwrap();
    let accepted: Vec<Change> = offered
        .into_iter()
        .filter(|c| c.rule == folder("notes") || c.rule == extension("txt"))
        .collect();

    let result = accept(&local, &incoming, None, &accepted).unwrap();

    assert_eq!(result, with("docs = [\"pdf\"]\nnotes = [\"txt\"]"));
}

#[test]
fn accepted_removals_leave_the_policy() {
    let local = with("docs = [\"pdf\"]\nold = [\"bak\"]");
    let incoming = file(&with("docs = [\"pdf\"]"));
    let offered = detect(&local, &incoming, None).unwrap();

    let result = accept(&local, &incoming, None, &offered);

    assert_eq!(result, Ok(with("docs = [\"pdf\"]")));
}

#[test]
fn a_change_that_needs_a_refused_one_is_invalid() {
    let local = with("docs = [\"pdf\"]\nold = [\"bak\"]");
    let incoming = file(&with("docs = [\"pdf\"]\nnotes = [\"md\"]"));
    let offered = detect(&local, &incoming, None).unwrap();
    for alone in [extension("md"), folder("old")] {
        let accepted: Vec<Change> = offered
            .iter()
            .filter(|c| c.rule == alone)
            .cloned()
            .collect();
        assert_eq!(accepted.len(), 1);
        assert_eq!(
            accept(&local, &incoming, None, &accepted),
            Err(AcceptError::Invalid)
        );
    }
}

#[test]
fn a_change_whose_value_moved_on_is_not_accepted() {
    let local = with("docs = [\"pdf\"]");
    let seen = file(&policy("rest", true, "docs = [\"pdf\"]"));
    let now = file(&policy("misc", true, "docs = [\"pdf\"]"));
    let accepted = detect(&local, &seen, None).unwrap();

    assert_eq!(
        accept(&local, &now, None, &accepted),
        Err(AcceptError::NotOffered(Rule::OtherFolder))
    );
}

#[test]
fn a_declined_change_is_offered_again_after_the_sync() {
    let local = with("docs = [\"pdf\"]");
    let incoming = file(&with("docs = [\"pdf\", \"md\", \"txt\"]"));
    let previous = file(&local);
    let offered = detect(&local, &incoming, Some(&previous)).unwrap();
    let synced = accept(&local, &incoming, Some(&previous), &offered[..1]).unwrap();

    for base in [Some(previous.as_slice()), None] {
        let next = last_sync(&synced, &incoming, base).unwrap().unwrap();
        assert_eq!(
            detect(&synced, &incoming, Some(next.as_bytes())).unwrap(),
            offered[1..]
        );
    }
}

#[test]
fn an_accepted_change_later_undone_here_stays_local() {
    let local = with("docs = [\"pdf\"]");
    let incoming = file(&with("docs = [\"pdf\", \"md\"]"));
    let offered = detect(&local, &incoming, None).unwrap();
    let synced = accept(&local, &incoming, None, &offered).unwrap();
    let next = last_sync(&synced, &incoming, None).unwrap().unwrap();

    assert_eq!(detect(&local, &incoming, Some(next.as_bytes())), Ok(vec![]));
}

#[test]
fn a_change_of_this_machine_alone_stays_out_of_the_next_sync() {
    let before = with("docs = [\"pdf\"]");
    let local = with("docs = [\"pdf\", \"md\"]");
    let next = last_sync(&local, &file(&before), Some(&file(&before)))
        .unwrap()
        .unwrap();

    assert_eq!(next.into_bytes(), file(&before));
}

#[test]
fn a_mix_that_makes_no_rules_keeps_no_last_sync() {
    let previous = file(&with("docs = [\"pdf\"]"));
    let local = with("text = [\"pdf\"]");
    let incoming = file(&with("other_docs = [\"pdf\"]"));

    assert_eq!(last_sync(&local, &incoming, Some(&previous)), Ok(None));
    assert_eq!(
        last_sync(&local, b"version = 9", None),
        Err(DriftError::Incoming(RulesError::Version))
    );
}
