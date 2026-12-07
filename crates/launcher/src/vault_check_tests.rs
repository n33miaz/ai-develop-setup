use super::*;

struct Stub(VaultReadiness);

impl VaultProbe for Stub {
    fn probe(&self) -> VaultReadiness {
        self.0.clone()
    }
}

#[test]
fn reports_ready() {
    let result = check(&Stub(VaultReadiness::Ready));
    assert_eq!(result, VaultReadiness::Ready);
    assert!(result.is_ready());
}

#[test]
fn reports_unavailable_with_the_reason() {
    let result = check(&Stub(VaultReadiness::Unavailable {
        reason: "no backend".into(),
    }));
    assert!(!result.is_ready());
    assert_eq!(
        result,
        VaultReadiness::Unavailable {
            reason: "no backend".into()
        }
    );
}

#[test]
fn reports_permission_denied_with_the_reason() {
    let result = check(&Stub(VaultReadiness::PermissionDenied {
        reason: "denied".into(),
    }));
    assert!(!result.is_ready());
}

#[test]
fn first_run_plan_carries_the_vault_result() {
    use crate::first_run;
    let ready = first_run::plan_with_vault(&[], &[], &Stub(VaultReadiness::Ready));
    assert_eq!(ready.vault, Some(VaultReadiness::Ready));
    assert!(ready.is_complete());
    assert!(ready.vault_to_attend().is_none());

    let denied = VaultReadiness::PermissionDenied {
        reason: "denied".into(),
    };
    let plan = first_run::plan_with_vault(&[], &[], &Stub(denied.clone()));
    assert!(!plan.is_complete());
    assert_eq!(plan.vault_to_attend(), Some(&denied));
}

#[test]
fn plan_without_a_probe_ignores_the_vault() {
    let plan = crate::first_run::plan(&[], &[]);
    assert_eq!(plan.vault, None);
    assert!(plan.is_complete());
}

#[test]
fn readiness_probe_never_calls_an_api_that_returns_credentials() {
    let source = include_str!("vault_check.rs");
    for api in [
        "CredEnumerate",
        "CredRead",
        "CredFindBest",
        "CredWrite",
        "CredDelete",
    ] {
        assert!(
            !source.contains(api),
            "the readiness probe must not reference {api}"
        );
    }
}

struct FakeSession {
    answer: Result<[u32; PERSISTENCE_SLOTS], i32>,
    calls: std::cell::Cell<u32>,
    slots_offered: std::cell::Cell<usize>,
}

impl FakeSession {
    fn answering(answer: Result<[u32; PERSISTENCE_SLOTS], i32>) -> Self {
        Self {
            answer,
            calls: std::cell::Cell::new(0),
            slots_offered: std::cell::Cell::new(0),
        }
    }
}

impl SessionPersistence for FakeSession {
    fn max_persistence(&self, out: &mut [u32]) -> Result<(), i32> {
        self.calls.set(self.calls.get() + 1);
        self.slots_offered.set(out.len());
        let levels = self.answer?;
        out.copy_from_slice(&levels);
        Ok(())
    }
}

fn levels_with_generic(level: u32) -> [u32; PERSISTENCE_SLOTS] {
    let mut levels = [0; PERSISTENCE_SLOTS];
    levels[GENERIC_SLOT] = level;
    levels
}

fn reason_of(result: &VaultReadiness) -> &str {
    match result {
        VaultReadiness::Ready => "",
        VaultReadiness::Unavailable { reason } | VaultReadiness::PermissionDenied { reason } => {
            reason
        }
    }
}

#[test]
fn session_that_keeps_generic_entries_on_the_machine_is_ready() {
    for level in [PERSIST_LOCAL_MACHINE, PERSIST_LOCAL_MACHINE + 1] {
        let session = FakeSession::answering(Ok(levels_with_generic(level)));
        assert_eq!(probe_session(&session), VaultReadiness::Ready);
        assert_eq!(session.calls.get(), 1);
        assert_eq!(session.slots_offered.get(), PERSISTENCE_SLOTS);
    }
}

#[test]
fn session_that_cannot_keep_generic_entries_is_unavailable() {
    for level in [0, 1] {
        let session = FakeSession::answering(Ok(levels_with_generic(level)));
        let result = probe_session(&session);
        assert!(
            matches!(result, VaultReadiness::Unavailable { .. }),
            "{result:?}"
        );
    }
}

#[test]
fn os_errors_map_to_a_result_with_a_short_reason() {
    let denied = probe_session(&FakeSession::answering(Err(ACCESS_DENIED)));
    assert!(matches!(denied, VaultReadiness::PermissionDenied { .. }));

    let no_session = probe_session(&FakeSession::answering(Err(NO_SUCH_LOGON_SESSION)));
    assert!(matches!(no_session, VaultReadiness::Unavailable { .. }));

    let other = probe_session(&FakeSession::answering(Err(hresult_from_win32(1168))));
    assert_eq!(
        other,
        VaultReadiness::Unavailable {
            reason: "the credential store did not answer (code 0x80070490)".into()
        }
    );
}

#[test]
fn repeated_probes_give_the_same_result_with_one_query_each() {
    let answers = [
        Ok(levels_with_generic(PERSIST_LOCAL_MACHINE)),
        Ok(levels_with_generic(0)),
        Err(ACCESS_DENIED),
        Err(NO_SUCH_LOGON_SESSION),
    ];
    for answer in answers {
        let session = FakeSession::answering(answer);
        let first = probe_session(&session);
        let second = probe_session(&session);
        assert_eq!(first, second);
        assert_eq!(session.calls.get(), 2);
    }
}

#[test]
fn reasons_never_name_a_product_entry() {
    let answers = [
        Ok(levels_with_generic(0)),
        Err(ACCESS_DENIED),
        Err(NO_SUCH_LOGON_SESSION),
        Err(-1),
    ];
    for answer in answers {
        let result = probe_session(&FakeSession::answering(answer));
        let reason = reason_of(&result);
        assert!(!reason.is_empty());
        for name in ["storage-key", "audit-database", "audit-anchor", "urn:"] {
            assert!(!reason.contains(name), "{reason}");
        }
    }
}

#[test]
fn incomplete_session_makes_the_first_run_plan_incomplete() {
    struct SessionProbe(FakeSession);
    impl VaultProbe for SessionProbe {
        fn probe(&self) -> VaultReadiness {
            probe_session(&self.0)
        }
    }
    let probe = SessionProbe(FakeSession::answering(Err(ACCESS_DENIED)));
    let plan = crate::first_run::plan_with_vault(&[], &[], &probe);
    assert!(!plan.is_complete());
    assert_eq!(probe.0.calls.get(), 1);
}

#[test]
fn rejects_a_slot_slice_of_the_wrong_length_without_querying() {
    for len in [0, PERSISTENCE_SLOTS - 1, PERSISTENCE_SLOTS + 1] {
        let mut slots = vec![0u32; len];
        let mut called = false;
        let result = query_exact_slots(&mut slots, |_| {
            called = true;
            Ok(())
        });
        assert_eq!(result, Err(INVALID_ARGUMENT));
        assert!(!called);
    }
    let mut slots = [0u32; PERSISTENCE_SLOTS];
    assert_eq!(query_exact_slots(&mut slots, |_| Ok(())), Ok(()));
}
