use ads_contracts::RecordUsageEventV1Role as Role;
use ads_core::output_measurement::{Comparison, LaunchProfile, Sample, session_bytes};

fn sample(sessions: usize, median_bytes: u64) -> Sample {
    Sample {
        sessions,
        median_bytes,
    }
}

#[test]
fn a_session_total_adds_its_outputs_and_saturates() {
    assert_eq!(session_bytes([316, 3_721, 891]), 4_928);
    assert_eq!(session_bytes([]), 0);
    assert_eq!(session_bytes([u64::MAX, 1]), u64::MAX);
}

#[test]
fn a_sample_takes_the_median_of_the_sessions() {
    let of = Sample::from_session_totals;
    assert_eq!(of(&[900, 100, 200]), Some(sample(3, 200)));
    assert_eq!(of(&[900, 100, 201, 300]), Some(sample(4, 250)));
    assert_eq!(of(&[u64::MAX, u64::MAX]), Some(sample(2, u64::MAX)));
    assert_eq!(of(&[]), None);
}

#[test]
fn the_comparison_is_recorded_with_the_profile_of_the_role() {
    let profile = LaunchProfile::new(Role::Executor).with_measurement(&[800, 1_200], &[600]);
    let comparison = Comparison {
        before: sample(2, 1_000),
        after: sample(1, 600),
    };
    assert_eq!(profile.role, Role::Executor);
    assert_eq!(profile.tool_output, Some(comparison));
    assert_eq!(comparison.saved_bytes(), 400);
    assert_eq!(comparison.saved_percent(), Some(40.0));
}

#[test]
fn growth_is_negative_and_an_empty_baseline_has_no_percent() {
    let grew = Comparison {
        before: sample(1, 100),
        after: sample(1, 150),
    };
    assert_eq!(grew.saved_bytes(), -50);
    assert_eq!(grew.saved_percent(), Some(-50.0));
    let silent = Comparison {
        before: sample(1, 0),
        after: sample(1, 0),
    };
    assert_eq!(silent.saved_percent(), None);
}

#[test]
fn a_missing_side_records_no_comparison() {
    let profile = LaunchProfile::new(Role::Reviewer);
    assert_eq!(profile.tool_output, None);
    let measured = profile.with_measurement(&[10], &[5]);
    for (before, after) in [(&[][..], &[5][..]), (&[10][..], &[][..])] {
        assert_eq!(measured.with_measurement(before, after), profile);
    }
}
