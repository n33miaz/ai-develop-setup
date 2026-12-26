use super::*;

#[path = "gate_license_tests.rs"]
mod license;

/// A log whose `effects/*` streams hold a fixed number of rows of a fixed size.
struct Sized(Vec<usize>);

impl EffectsSource for Sized {
    fn read(
        &self,
        _stream: &EventEnvelopeV1Stream,
        _from_seq: u64,
        _limit: u32,
    ) -> Result<Vec<StoredEvent>, StorageError> {
        Ok(Vec::new())
    }
    fn sizes(
        &self,
        _stream: &EventEnvelopeV1Stream,
        _from_seq: u64,
        _limit: u32,
    ) -> Result<Vec<usize>, StorageError> {
        Ok(self.0.clone())
    }
}

fn plan() -> ActionPlanRecord {
    serde_json::from_str(include_str!(
        "../../../contracts/golden/record.action-plan.v2/valid/01-base.json"
    ))
    .unwrap()
}

#[test]
fn no_record_of_effects_has_no_size() {
    assert_eq!(effects_size(&Sized(vec![]), &plan()), Ok(None));
}

#[test]
fn one_record_of_effects_reports_its_size() {
    assert_eq!(effects_size(&Sized(vec![42]), &plan()), Ok(Some(42)));
}

#[test]
fn two_records_of_effects_are_an_integrity_error() {
    assert_eq!(
        effects_size(&Sized(vec![1, 2]), &plan()),
        Err(JournalError::Integrity)
    );
}

#[test]
fn no_record_of_effects_reads_as_nothing() {
    assert!(matches!(
        recorded_effects(&Sized(vec![]), &plan()),
        Ok(Recorded::Nothing)
    ));
}
