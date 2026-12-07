//! Checks that the operating system vault can be reached by the current user. Nothing is stored,
//! read or removed: the probe only asks which persistence the logon session supports and never
//! receives an entry.

/// Outcome of a readiness probe. `reason` never carries secret material.
// Only the Windows probe constructs `Ready` and `PermissionDenied`.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VaultReadiness {
    Ready,
    Unavailable { reason: String },
    PermissionDenied { reason: String },
}

impl VaultReadiness {
    pub(crate) fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// Asks whether the vault backend is usable. Implementations never write a secret and never
/// receive, list or open an entry, the product's or another program's.
pub(crate) trait VaultProbe {
    fn probe(&self) -> VaultReadiness;
}

/// Probe for the vault of the running operating system.
pub(crate) struct OsVaultProbe;

impl VaultProbe for OsVaultProbe {
    fn probe(&self) -> VaultReadiness {
        platform::probe()
    }
}

pub(crate) fn check(probe: &dyn VaultProbe) -> VaultReadiness {
    probe.probe()
}

/// Slots in the per-type persistence answer; the documented size for the Windows query.
pub(crate) const PERSISTENCE_SLOTS: usize = 7;
/// Slot of generic credentials, the type the product's vault adapter writes.
pub(crate) const GENERIC_SLOT: usize = 1;
/// Persistence the vault adapter writes with: entries survive logoff on this machine.
pub(crate) const PERSIST_LOCAL_MACHINE: u32 = 2;

pub(crate) const fn hresult_from_win32(code: u32) -> i32 {
    (0x8007_0000 | (code & 0xFFFF)) as i32
}

pub(crate) const ACCESS_DENIED: i32 = hresult_from_win32(5);
pub(crate) const NO_SUCH_LOGON_SESSION: i32 = hresult_from_win32(1312);

/// The only operating system call the readiness probe makes: the maximum persistence the current
/// logon session supports per credential type. The answer holds numbers only, never an entry.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) trait SessionPersistence {
    /// Fills `out` with one persistence level per credential type, or returns the HRESULT.
    fn max_persistence(&self, out: &mut [u32]) -> Result<(), i32>;
}

pub(crate) const INVALID_ARGUMENT: i32 = hresult_from_win32(87);

/// Runs `query` only when `out` has exactly `PERSISTENCE_SLOTS` slots, so the operating system
/// call never sees a buffer of another size.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn query_exact_slots(
    out: &mut [u32],
    query: impl FnOnce(&mut [u32]) -> Result<(), i32>,
) -> Result<(), i32> {
    if out.len() != PERSISTENCE_SLOTS {
        return Err(INVALID_ARGUMENT);
    }
    query(out)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn probe_session(api: &dyn SessionPersistence) -> VaultReadiness {
    let mut persistence = [0u32; PERSISTENCE_SLOTS];
    match api.max_persistence(&mut persistence) {
        Ok(()) if persistence[GENERIC_SLOT] >= PERSIST_LOCAL_MACHINE => VaultReadiness::Ready,
        Ok(()) => VaultReadiness::Unavailable {
            reason: format!(
                "the credential store cannot keep entries on this machine (level {})",
                persistence[GENERIC_SLOT]
            ),
        },
        Err(code) if code == ACCESS_DENIED => VaultReadiness::PermissionDenied {
            reason: "the credential store denied access to the current user".into(),
        },
        Err(code) if code == NO_SUCH_LOGON_SESSION => VaultReadiness::Unavailable {
            reason: "the current logon session has no credential store".into(),
        },
        Err(code) => VaultReadiness::Unavailable {
            reason: format!(
                "the credential store did not answer (code {:#010x})",
                code.cast_unsigned()
            ),
        },
    }
}

#[cfg(windows)]
mod platform {
    #![allow(unsafe_code)]

    use super::{SessionPersistence, VaultReadiness};
    use windows::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_SUCH_LOGON_SESSION},
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CRED_TYPE_MAXIMUM, CredGetSessionTypes,
        },
    };

    const _: () = {
        assert!(super::PERSISTENCE_SLOTS == CRED_TYPE_MAXIMUM.0 as usize);
        assert!(super::GENERIC_SLOT == CRED_TYPE_GENERIC.0 as usize);
        assert!(super::PERSIST_LOCAL_MACHINE == CRED_PERSIST_LOCAL_MACHINE.0);
        assert!(super::ACCESS_DENIED == super::hresult_from_win32(ERROR_ACCESS_DENIED.0));
        assert!(
            super::NO_SUCH_LOGON_SESSION
                == super::hresult_from_win32(ERROR_NO_SUCH_LOGON_SESSION.0)
        );
    };

    struct WindowsSession;

    impl SessionPersistence for WindowsSession {
        fn max_persistence(&self, out: &mut [u32]) -> Result<(), i32> {
            // SAFETY: the slice length is checked to equal the documented slot count, and the
            // binding passes that exact length.
            super::query_exact_slots(out, |slots| {
                unsafe { CredGetSessionTypes(slots) }.map_err(|error| error.code().0)
            })
        }
    }

    pub(super) fn probe() -> VaultReadiness {
        super::probe_session(&WindowsSession)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::VaultReadiness;

    pub(super) fn probe() -> VaultReadiness {
        VaultReadiness::Unavailable {
            reason: "the operating system vault is not supported on this platform".into(),
        }
    }
}

#[cfg(test)]
#[path = "vault_check_tests.rs"]
mod tests;
