//! Secrets in texts that the source has cut.

mod common;

use ads_adapter_memory_import::rules::Rules;
use ads_core::memory_event::MARK;
use common::{Fixture, MIDDLE, OPEN, policy, records, rules};

#[test]
fn a_cut_title_loses_its_last_word_whatever_the_body_says() {
    let mut fixture = Fixture::new();
    // Made of parts, so that no scanner takes it for a token.
    let token = ["gh", "p_", &"Ab1".repeat(12)].concat();
    let start = format!("the key {}", &token[..17]);
    let cut = format!("{start}…");
    let events = [
        (
            cut.clone(),
            format!("the key {token} signs in"),
            "the key …",
        ),
        // The line does not go on after the cut.
        (cut, format!("{start}\nmore"), "the key …"),
        ("the key".to_owned(), format!("the key {token}"), "the key"),
    ];
    for (title, body, _) in &events {
        fixture.event(OPEN, "user-prompt", title, body);
    }
    let records = records(&fixture.open(rules(&[])));
    let titles: Vec<_> = records.iter().map(|record| record.title.as_str()).collect();
    assert_eq!(titles, events.map(|(_, _, expected)| expected));
}

#[test]
fn a_cut_body_loses_the_word_at_each_cut() {
    let mut fixture = Fixture::new();
    let token = ["gh", "p_", &"Ab1".repeat(12)].concat();
    let (start, end) = token.split_at(17);
    let bodies = [
        (format!("the key {start}…"), "the key …".to_owned()),
        (
            format!("the key {start}{MIDDLE}{end} signs in"),
            format!("the key {MIDDLE} signs in"),
        ),
        (
            format!("a b{MIDDLE}c{MIDDLE}d e…"),
            format!("a {MIDDLE}{MIDDLE} …"),
        ),
        (
            format!("the key {token} signs in"),
            format!("the key {MARK} signs in"),
        ),
        ("wait… then go".to_owned(), "wait… then go".to_owned()),
        // One word between two cuts.
        (format!("a b{MIDDLE}{start}…"), format!("a {MIDDLE}…")),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    let records = records(&fixture.open(rules(&[])));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_private_key_does_not_pass_when_a_cut_hides_part_of_it() {
    // Made of parts, so that no scanner takes them for a key.
    let line =
        |side: &str, label: &str| ["-----", side, " ", label, "PRIVATE ", "KEY-----"].concat();
    let (begin, end) = (line("BEGIN", "RSA "), line("END", "RSA "));
    let lines = "keyline1\nkeyline2\nkeyline3";
    let mut bodies = vec![
        format!("hello x{MIDDLE}{lines}\n{end}\ngood bye"),
        format!("hello x{MIDDLE}{}\n{lines}\n{end}\ngood bye", &begin[9..]),
        format!("hello x{MIDDLE}{begin}\n{lines}\n{end}\ngood bye"),
        format!("hello\n{begin}\n{lines}{MIDDLE}x good bye"),
        format!("hello x{MIDDLE}{lines}\n{}\ngood bye", line("END", "")),
        format!(
            "hello x{MIDDLE}{}\\n{end}\ngood bye",
            lines.replace('\n', "\\n")
        ),
        format!("hello x{MIDDLE}good bye\n{begin}\n{lines}…"),
    ];
    // The end line, cut at every place from its first hyphen to its last: alone, indented, in a
    // diff, quoted and inside a JSON text.
    let whole = bodies.len();
    for before in [
        "\n", "\n    ", "\n\t", "\n+", "\n-  ", "\n> ", "\n> > ", "\\n  ", "\\n\\t",
    ] {
        let lines = lines.replace('\n', before);
        let cuts = (1..=end.len()).map(|at| &end[..at]);
        bodies.extend(cuts.map(|end| format!("hello x{MIDDLE}{lines}{before}{end}…")));
    }
    let mut fixture = Fixture::new();
    for body in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    // The end line of something else is only text.
    let other = format!("hello x{MIDDLE}a plain word\n-----END CERTIFICATE-----\ngood bye");
    fixture.event(OPEN, "user-prompt", "", &other);
    // With no work folder, whose form with hyphens could start at the ones of the key.
    let policy = policy(&[]).replace("['/corp']", "[]");
    let records = records(&fixture.open(Rules::from_toml(&policy).unwrap()));
    assert_eq!(records.len(), bodies.len() + 1);
    for record in &records {
        let body = &record.body;
        assert!(
            body.contains("hello") && !body.contains("keyline"),
            "{body}"
        );
    }
    let kept = records.iter().filter(|record| record.body.contains("bye"));
    // Neither has the body whose key is still open at the cut: its next line goes too.
    assert_eq!(kept.count(), whole);
    assert!(records.last().unwrap().body.contains("plain word"));
}

#[test]
fn text_with_dashes_goes_only_between_two_cuts_and_leaves_a_mark() {
    let mut fixture = Fixture::new();
    let text = "useful text\nname | age\n-----";
    let bodies = [
        // Before the text, after it and on both sides.
        (
            format!("hi x{MIDDLE}q {text}"),
            format!("hi {MIDDLE} {text}"),
        ),
        (
            format!("hi x{MIDDLE}q {text} 10 ROWS"),
            format!("hi {MIDDLE} {text} 10 ROWS"),
        ),
        (
            format!("{text}{MIDDLE}q end"),
            format!("useful text\nname | age\n{MIDDLE} end"),
        ),
        (
            format!("hi x{MIDDLE}q {text}…"),
            format!("hi {MIDDLE}{MARK}…"),
        ),
        // Fewer hyphens are the start of an end line only when they are the whole line.
        (
            format!("hi x{MIDDLE}q useful text\n--…"),
            format!("hi {MIDDLE}{MARK}…"),
        ),
        (
            format!("hi x{MIDDLE}q useful text\n- one --…"),
            format!("hi {MIDDLE} useful text\n- one …"),
        ),
        // A list and a table are not a prefix.
        (
            format!("hi x{MIDDLE}q useful text\n  - one\n  - two --…"),
            format!("hi {MIDDLE} useful text\n  - one\n  - two …"),
        ),
        (
            format!("hi x{MIDDLE}q name | age\n| --- | --…"),
            format!("hi {MIDDLE} name | age\n| --- | …"),
        ),
        (
            format!("hi x{MIDDLE}q name | age\n|--…"),
            format!("hi {MIDDLE} name | age\n…"),
        ),
        (
            format!("useful text\n--{MIDDLE}q end"),
            format!("useful text\n{MIDDLE} end"),
        ),
        // A secret that touches a cut leaves its mark too.
        (
            format!("password=hunter2{MIDDLE}password=hunter2 end"),
            format!("{MARK}{MIDDLE}{MARK} end"),
        ),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    // With no work folder, whose form with hyphens could start at the dashes.
    let policy = policy(&[]).replace("['/corp']", "[]");
    let records = records(&fixture.open(Rules::from_toml(&policy).unwrap()));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_secret_of_many_words_split_by_a_cut_takes_the_rest_of_its_line() {
    let mut fixture = Fixture::new();
    let bodies = [
        (
            format!("password=\"alpha1 bravo2{MIDDLE}harlie3 delta4 echo5\" bye"),
            format!("{MARK}{MIDDLE}"),
        ),
        (
            format!("Cookie: a=alpha1; b=bra{MIDDLE}vo2; sid=delta4; t=echo5"),
            format!("Cookie: {MARK}{MIDDLE}"),
        ),
        // Only the first line, and the line may have another cut.
        (
            format!("password=\"alpha1 bravo2{MIDDLE}harlie3 delta4\"\nnext line"),
            format!("{MARK}{MIDDLE}\nnext line"),
        ),
        (
            format!("password=\"alpha1 b{MIDDLE}c delta4 e{MIDDLE}f golf7\"\nnext line"),
            format!("{MARK}{MIDDLE}{MIDDLE}\nnext line"),
        ),
        // The value ended before the cut, or has one word.
        (
            format!("password=\"alpha1 bravo2\" and{MIDDLE}so on it goes"),
            format!("password=\"{MARK}\" {MIDDLE} on it goes"),
        ),
        (
            format!("password=alpha1{MIDDLE}bravo2 stays"),
            format!("{MARK}{MIDDLE} stays"),
        ),
    ];
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", body);
    }
    let records = records(&fixture.open(rules(&[])));
    let found: Vec<_> = records.iter().map(|record| &record.body).collect();
    let expected: Vec<_> = bodies.iter().map(|(_, expected)| expected).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_cut_before_the_value_starts_takes_the_rest_of_its_line() {
    // `|` is the cut.
    let bodies = [
        // Right after the separator, and inside or right after the opening quote.
        ("password=|\"alpha1 bravo2 charlie3 delta4\"", "|"),
        ("password=|alpha1 bravo2\nnext line", "|\nnext line"),
        ("password:| alpha1 bravo2", "|"),
        ("password=\"\"|\"alpha1 bravo2\"\"\"", "|"),
        ("password=\\|\"alpha1 bravo2\\\"", "[redacted]|"),
        ("password=r#|\"alpha1 bravo2\"#", "[redacted]|"),
        ("password=\"|alpha1 bravo2\"", "|"),
        ("run --password| alpha1 bravo2", "run |"),
        // Inside the name and right after it.
        ("passw|ord=\"alpha1 bravo2 charlie3\"", "|"),
        ("\"passw|ord\": \"alpha1 bravo2 charlie3\"", "|"),
        ("password|=\"alpha1 bravo2 charlie3\"", "|"),
        // Inside the word of a scheme and right after it.
        (
            "Authorization: D|igest username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: Dig|est username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: Dig| username=\"u1\", response=\"feedbeef99\"",
            "Authorization: |",
        ),
        (
            "Authorization: AWS4-HM|AC-SHA256 Credential=a1, Signature=b2",
            "Authorization: [redacted]|[redacted]",
        ),
        (
            "Authorization: Digest| username=\"u1\", response=\"feedbeef99\"",
            "Authorization: [redacted]|",
        ),
        (
            "Authorization: Bearer| abcdefgh12345678ijkl",
            "Authorization: |",
        ),
        (
            "Authorization: Bea|rer abcdefgh12345678ijkl",
            "Authorization: |",
        ),
        ("Authorization:| Bearer abcdefgh12345678ijkl", "|[redacted]"),
        ("sent Bearer| abcdefgh12345678ijkl", "sent |"),
        ("sent Bea|rer abcdefgh12345678ijkl", "sent |"),
        // A field that is whole after the cut takes only itself.
        (
            "Done. |password=\"demo blue\" build passed",
            "Done. |[redacted] build passed",
        ),
        (
            "Done. |password: \"demo blue\" build passed",
            "Done. | \"[redacted]\" build passed",
        ),
        (
            "Done. |run password=\"demo blue\" build passed",
            "Done. | password=\"[redacted]\" build passed",
        ),
        (
            "Done. |password=\"demo blue build passed",
            "Done. |[redacted]",
        ),
        // One that goes on from the text before the cut still takes the line.
        (
            "pass|word: \"password='demo blue' build\" passed",
            "|[redacted]",
        ),
        (
            "password=|password=\"demo blue\" build passed",
            "|[redacted]",
        ),
        // Text that is no secret stays.
        (
            "the steps are the following:| build the crate",
            "the steps are the | build the crate",
        ),
        ("the steps are:|build the crate", "the steps | the crate"),
        ("let total =| first + second", "let total | first + second"),
        ("let total=|first + second", "let | + second"),
        (
            "the title: \"|some long text\" here",
            "the title: | long text\" here",
        ),
        (
            "the ti|tle: \"some long text\" here",
            "the | \"some long text\" here",
        ),
        (
            "this is what is to be| carried on",
            "this is what is to | carried on",
        ),
        ("it was a basic| course on it", "it was a | course on it"),
        ("the digest| of the file", "the | of the file"),
        (
            "the password is ask|ed at the start",
            "the password is | at the start",
        ),
        // So does what follows the name of a secret alone, which may be the end of a sentence.
        (
            "I forgot my password| and asked for help",
            "I forgot my | and asked for help",
        ),
        (
            "the page sets no cookie| on the first visit",
            "the page sets no | on the first visit",
        ),
        (
            "each call spends one token| of the budget",
            "each call spends one | of the budget",
        ),
        (
            "it is an open secret| in the team",
            "it is an open | in the team",
        ),
        (
            "Password| rules are in the guide",
            "| rules are in the guide",
        ),
        // So does what follows a value that ended or that has one word.
        ("password=\"alpha1\"| and so on", "[redacted]| and so on"),
        ("password=d|elta4 stays", "[redacted]| stays"),
    ];
    let mut fixture = Fixture::new();
    for (body, _) in &bodies {
        fixture.event(OPEN, "user-prompt", "", &body.replace('|', MIDDLE));
    }
    let records = records(&fixture.open(rules(&[])));
    assert_eq!(records.len(), bodies.len());
    let mut wrong = Vec::new();
    for ((body, expected), record) in bodies.iter().zip(&records) {
        let found = record.body.replace(MIDDLE, "|");
        if found != *expected {
            wrong.push((body, expected, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
