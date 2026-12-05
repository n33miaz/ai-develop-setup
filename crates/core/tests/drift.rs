//! The four drift cases (equal, absent, edited, stale phrase), settings and the schedule.

use ads_core::drift::{
    BlockState, Config, ConfigError, DEFAULT_CONFIG, Report, Sweep, Target, check,
};
use ads_core::instructions::{Config as RenderConfig, Sources, Tool, render};

fn rendered() -> String {
    let mut c = RenderConfig::new(3, 4096);
    c.values.insert("owner".into(), "dono".into());
    let sources = Sources {
        common: "Autor: {{owner}}.\n",
        personal: None,
    };
    render(Tool::Claude, &sources, &c).unwrap()
}

fn config() -> Config {
    Config::from_toml(DEFAULT_CONFIG).unwrap()
}

fn state_of(content: Option<&str>) -> (Report, BlockState) {
    let report = check(&rendered(), &[Target { id: "t", content }], &[], &config());
    let state = report.targets[0].state;
    (report, state)
}

#[test]
fn equal_block_is_current_even_around_other_text_and_crlf() {
    let installed = format!("# Mine\n\n{}\nafter\n", rendered()).replace('\n', "\r\n");
    let (report, state) = state_of(Some(&installed));
    assert_eq!(state, BlockState::Current);
    assert_eq!(
        report.targets[0].installed_hash.as_deref(),
        Some(report.targets[0].expected_hash.as_str())
    );
    assert!(report.summary().is_clean());
    assert_eq!(report.summary().to_string(), "instructions: no drift");
}

#[test]
fn absent_file_or_block_is_missing() {
    assert_eq!(state_of(None).1, BlockState::Missing);
    assert_eq!(state_of(Some("# no block here\n")).1, BlockState::Missing);
    let (report, _) = state_of(None);
    assert_eq!(report.targets[0].installed_hash, None);
    assert_eq!(report.summary().missing, 1);
}

#[test]
fn hand_edited_block_is_reported_with_both_hashes() {
    let edited = rendered().replace("Autor: dono.", "Autor: outro.");
    let (report, state) = state_of(Some(&edited));
    assert_eq!(state, BlockState::Edited);
    assert_ne!(
        report.targets[0].installed_hash.as_deref(),
        Some(report.targets[0].expected_hash.as_str())
    );
    assert_eq!(report.summary().edited, 1);
}

#[test]
fn lost_end_marker_counts_as_edited() {
    let cut = rendered().replace("<!-- ads:end -->", "");
    assert_eq!(state_of(Some(&cut)).1, BlockState::Edited);
}

#[test]
fn duplicate_end_marker_counts_as_edited() {
    let installed = format!("{}<!-- ads:end -->\n", rendered());
    assert_eq!(state_of(Some(&installed)).1, BlockState::Edited);
}

#[test]
fn malformed_opening_marker_counts_as_edited() {
    let installed = rendered().replace("instructions v3", "instructions 3");
    assert_eq!(state_of(Some(&installed)).1, BlockState::Edited);
}

#[test]
fn repeated_block_counts_as_edited() {
    let installed = rendered().repeat(2);
    assert_eq!(state_of(Some(&installed)).1, BlockState::Edited);
}

#[test]
fn end_marker_before_opening_counts_as_edited() {
    let installed = format!("<!-- ads:end -->\n{}", rendered());
    assert_eq!(state_of(Some(&installed)).1, BlockState::Edited);
}

#[test]
fn trailing_whitespace_and_absent_final_newline_are_current() {
    let installed = rendered().lines().collect::<Vec<_>>().join(" \t\r\n") + " \t";
    let (report, state) = state_of(Some(&installed));
    assert_eq!(state, BlockState::Current);
    let target = &report.targets[0];
    assert_eq!(
        target.installed_hash.as_deref(),
        Some(target.expected_hash.as_str())
    );
}

#[test]
fn stale_phrase_is_found_by_source_line_and_phrase_only() {
    let sweeps = [
        Sweep {
            id: "handoff",
            content: "ok\nuse COMMIT-AS-AGENT.SH agora\n",
        },
        Sweep {
            id: "clean",
            content: "nothing\n",
        },
    ];
    let report = check(&rendered(), &[], &sweeps, &config());
    assert_eq!(report.stale.len(), 1);
    let hit = &report.stale[0];
    assert_eq!((hit.source.as_str(), hit.line), ("handoff", 2));
    assert_eq!(hit.phrase, "commit-as-agent.sh");
    assert_eq!(
        report.summary().to_string(),
        "instructions drift: 0 missing, 0 edited, 1 stale"
    );
}

#[test]
fn report_round_trips_as_json() {
    let report = check(
        &rendered(),
        &[Target {
            id: "t",
            content: None,
        }],
        &[Sweep {
            id: "s",
            content: "Co-authored-by: x",
        }],
        &config(),
    );
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains("\"missing\""));
    assert_eq!(serde_json::from_str::<Report>(&json).unwrap(), report);
}

#[test]
fn settings_reject_empty_phrase_bad_interval_and_unknown_keys() {
    let phrase = |p: &str| format!("stale_phrases = [\"{p}\"]\ninterval_hours = 24\n");
    assert_eq!(
        Config::from_toml(&phrase(" ")),
        Err(ConfigError::EmptyPhrase)
    );
    for hours in [0, 721] {
        let toml = format!("stale_phrases = []\ninterval_hours = {hours}\n");
        assert_eq!(Config::from_toml(&toml), Err(ConfigError::Interval(hours)));
    }
    assert!(matches!(
        Config::from_toml("stale_phrases = []\ninterval_hours = 1\nextra = 1\n"),
        Err(ConfigError::Parse(_))
    ));
    assert!(Config::from_toml("stale_phrases = []\ninterval_hours = 1\n").is_ok());
}

#[test]
fn schedule_is_due_on_first_run_after_the_interval_and_on_clock_going_back() {
    let c = config();
    assert_eq!(c.interval_hours, 24);
    assert!(c.is_due(None, 0));
    assert!(!c.is_due(Some(1000), 1000 + 24 * 3600 - 1));
    assert!(c.is_due(Some(1000), 1000 + 24 * 3600));
    assert!(c.is_due(Some(5000), 4000));
}
