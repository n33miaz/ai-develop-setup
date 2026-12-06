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
