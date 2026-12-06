//! Checks that the operating system vault can be reached by the current user. Nothing is stored,
//! read or removed: the probe only asks the backend whether it answers.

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
/// open an entry that belongs to another program.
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

#[cfg(windows)]
mod platform {
    #![allow(unsafe_code)]

    use super::VaultReadiness;
    use windows::{
        Win32::{
            Foundation::{ERROR_ACCESS_DENIED, ERROR_NOT_FOUND},
            Security::Credentials::{CredEnumerateW, CredFree},
        },
        core::{HRESULT, PCWSTR, w},
    };

    /// A filter that no entry matches: an answer of "not found" proves the backend responds
    /// without returning or opening any credential.
    const FILTER: PCWSTR = w!("urn:ads:vault:readiness-probe:*");

    pub(super) fn probe() -> VaultReadiness {
        let mut count = 0u32;
        let mut raw = std::ptr::null_mut();
        // SAFETY: the filter is a static NUL-terminated string and both out pointers are writable.
        match unsafe { CredEnumerateW(FILTER, None, &mut count, &mut raw) } {
            Ok(()) => {
                // SAFETY: the buffer came from CredEnumerateW and is freed once.
                unsafe { CredFree(raw.cast()) };
                VaultReadiness::Ready
            }
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0) => {
                VaultReadiness::Ready
            }
            Err(error) if error.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => {
                VaultReadiness::PermissionDenied {
                    reason: "the credential store denied access to the current user".into(),
                }
            }
            Err(error) => VaultReadiness::Unavailable {
                reason: format!(
                    "the credential store did not answer (code {:#010x})",
                    error.code().0
                ),
            },
        }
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
