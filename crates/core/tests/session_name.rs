use ads_contracts::{CommonIdV1, CommonTimestampV1};
use ads_core::handoff_chain::next_session_name;
use ads_core::session_name::{DEFAULT_POLICY, NameError, PolicyError, SessionNaming};

const DATE: &str = "2030-01-02";

fn default_naming() -> SessionNaming {
    SessionNaming::from_toml(DEFAULT_POLICY).unwrap()
}

fn policy(pattern: &str, max_project_chars: usize) -> Result<SessionNaming, PolicyError> {
    SessionNaming::from_toml(&format!(
        "pattern = '{pattern}'\nmax_project_chars = {max_project_chars}\n"
    ))
}

#[test]
fn default_pattern_starts_at_one_and_increments() {
    let naming = default_naming();
    let first = naming.next_name("project-a", None, DATE).unwrap();
    assert_eq!(first, "project-a n1 · 2030-01-02");
    let second = naming
        .next_name("project-a", Some(&first), "2030-02-03")
        .unwrap();
    assert_eq!(second, "project-a n2 · 2030-02-03");
    assert_eq!(
        naming.next_name("project-a", Some("project-a n9 · 2030-01-02"), DATE),
        Ok("project-a n10 · 2030-01-02".to_owned())
    );
}

#[test]
fn default_pattern_matches_the_handoff_chain_name() {
    let lineage: CommonIdV1 = serde_json::from_value("project-a".into()).unwrap();
    let timestamp: CommonTimestampV1 =
        serde_json::from_value("2030-01-02T03:04:05Z".into()).unwrap();
    assert_eq!(
        default_naming().next_name("project-a", Some("project-a n1 · 2030-01-01"), DATE),
        Ok(next_session_name(&lineage, 1, &timestamp).unwrap())
    );
}

#[test]
fn custom_pattern_reads_its_own_names() {
    let naming = policy("{date}/{project}#{number}", 64).unwrap();
    let first = naming.next_name("App 2 {x}", None, DATE).unwrap();
    assert_eq!(first, "2030-01-02/App 2 {x}#1");
    assert_eq!(
        naming.next_name("App 2 {x}", Some(&first), DATE),
        Ok("2030-01-02/App 2 {x}#2".to_owned())
    );
}

#[test]
fn invalid_project_names_are_refused() {
    let naming = policy("{project} n{number} {date}", 3).unwrap();
    let error = |project| naming.next_name(project, None, DATE).unwrap_err();
    assert_eq!(error(""), NameError::EmptyProject);
    assert_eq!(error("  "), NameError::EmptyProject);
    assert_eq!(error("abcd"), NameError::ProjectTooLong);
    assert_eq!(error("a\nb"), NameError::ProjectControlCharacter);
    assert_eq!(error("a\u{7f}"), NameError::ProjectControlCharacter);
    assert!(naming.next_name("ééé", None, DATE).is_ok());
}

#[test]
fn invalid_dates_are_refused() {
    for date in [
        "",
        "2030-1-2",
        "2030-02-29",
        "2030-01-02T00:00:00Z",
        "é030-01-02",
    ] {
        assert_eq!(
            default_naming().next_name("a", None, date),
            Err(NameError::Date),
            "{date}"
        );
    }
}

#[test]
fn unparsable_previous_names_are_refused() {
    for previous in [
        "",
        "other n1 · 2030-01-02",
        "a n · 2030-01-02",
        "a n0 · 2030-01-02",
        "a n01 · 2030-01-02",
        "a n-1 · 2030-01-02",
        "a n1 · 2030-13-01",
        "a n1 · 2030-01-0é",
        "a n1 · 2030-01-02 ",
        "a n1",
    ] {
        assert_eq!(
            default_naming().next_name("a", Some(previous), DATE),
            Err(NameError::PreviousName),
            "{previous:?}"
        );
    }
}

#[test]
fn number_stops_at_the_record_contract_limit() {
    let naming = default_naming();
    let next = |number: &str| {
        let previous = format!("a n{number} · {DATE}");
        naming.next_name("a", Some(&previous), DATE)
    };
    assert_eq!(
        next("9007199254740990"),
        Ok("a n9007199254740991 · 2030-01-02".to_owned())
    );
    for number in [
        "9007199254740991",
        "18446744073709551615",
        "99999999999999999999",
    ] {
        assert_eq!(next(number), Err(NameError::NumberOverflow), "{number}");
    }
}

#[test]
fn invalid_policies_are_refused() {
    let long = format!("{{project}}{{date}} {{number}}{}", "x".repeat(128));
    for (pattern, expected) in [
        (long.as_str(), PolicyError::PatternTooLong),
        (
            "{project}\t{number} {date}",
            PolicyError::PatternControlCharacter,
        ),
        ("{project} {number} {day}", PolicyError::Placeholder),
        ("{project} {number} {date}}", PolicyError::Placeholder),
        ("{project} {number}", PolicyError::FieldCount),
        ("{project} {number} {date} {date}", PolicyError::FieldCount),
        ("{project} {number}{date}", PolicyError::AmbiguousNumber),
        ("{date} {number}0 {project}", PolicyError::AmbiguousNumber),
    ] {
        assert_eq!(policy(pattern, 64).unwrap_err(), expected, "{pattern:?}");
    }
    for limit in [0, 257] {
        assert_eq!(
            policy("{project} {number} {date}", limit).unwrap_err(),
            PolicyError::MaxProjectChars(limit)
        );
    }
    assert!(matches!(
        SessionNaming::from_toml("pattern = 'x'"),
        Err(PolicyError::Parse(_))
    ));
}
