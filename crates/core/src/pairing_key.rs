//! Static key of this machine for the remote session, kept only in the system vault.

use std::fmt;

use zeroize::Zeroizing;

use crate::vault::{Secret, SecretName, Vault, VaultError};

/// Size of an X25519 private key (ADR 0023).
pub const PAIRING_KEY_BYTES: usize = 32;

/// Private half of the static key. Cleared on drop.
pub struct PairingKey(Zeroizing<[u8; PAIRING_KEY_BYTES]>);

impl PairingKey {
    pub fn expose(&self) -> &[u8; PAIRING_KEY_BYTES] {
        &self.0
    }
}

impl fmt::Debug for PairingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingKey([redacted])")
    }
}

/// Why the key is not available. Carries no key material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingKeyError {
    Vault(VaultError),
    /// The entry exists with another size. It is left as found: a new key would
    /// silently unpair every device.
    Corrupt,
    /// The operating system gave no random bytes.
    Random,
}

impl fmt::Display for PairingKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vault(error) => error.fmt(f),
            Self::Corrupt => f.write_str("the stored pairing key has an invalid size"),
            Self::Random => f.write_str("no random bytes for the pairing key"),
        }
    }
}

impl std::error::Error for PairingKeyError {}

/// Returns the stored key, creating it on first use. It never falls back to a key
/// outside the vault. The vault cannot create atomically, so use a single caller.
pub fn load_or_create_pairing_key(vault: &impl Vault) -> Result<PairingKey, PairingKeyError> {
    if let Some(key) = load(vault)? {
        return Ok(key);
    }
    let mut bytes = Zeroizing::new([0; PAIRING_KEY_BYTES]);
    getrandom::fill(bytes.as_mut_slice()).map_err(|_| PairingKeyError::Random)?;
    let secret = Secret::new(bytes.to_vec()).map_err(PairingKeyError::Vault)?;
    vault
        .store(SecretName::PairingKey, &secret)
        .map_err(PairingKeyError::Vault)?;
    // What the vault kept is the key; a write it did not keep is a failure.
    load(vault)?.ok_or(PairingKeyError::Vault(VaultError::Unavailable))
}

fn load(vault: &impl Vault) -> Result<Option<PairingKey>, PairingKeyError> {
    let Some(secret) = vault
        .read(SecretName::PairingKey)
        .map_err(PairingKeyError::Vault)?
    else {
        return Ok(None);
    };
    if secret.expose().len() != PAIRING_KEY_BYTES {
        return Err(PairingKeyError::Corrupt);
    }
    let mut bytes = Zeroizing::new([0; PAIRING_KEY_BYTES]);
    bytes.copy_from_slice(secret.expose());
    Ok(Some(PairingKey(bytes)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[derive(Default)]
    struct FakeVault {
        entry: RefCell<Option<Vec<u8>>>,
        read_error: Option<VaultError>,
        store_error: Option<VaultError>,
        drop_writes: bool,
    }

    impl Vault for FakeVault {
        fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
            assert_eq!(name, SecretName::PairingKey);
            if let Some(error) = self.store_error {
                return Err(error);
            }
            if !self.drop_writes {
                *self.entry.borrow_mut() = Some(secret.expose().to_vec());
            }
            Ok(())
        }

        fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
            assert_eq!(name, SecretName::PairingKey);
            if let Some(error) = self.read_error {
                return Err(error);
            }
            self.entry.borrow().clone().map(Secret::new).transpose()
        }

        fn remove(&self, _: SecretName) -> Result<(), VaultError> {
            *self.entry.borrow_mut() = None;
            Ok(())
        }
    }

    #[test]
    fn creates_once_and_returns_the_same_key_afterwards() {
        let vault = FakeVault::default();
        let first = load_or_create_pairing_key(&vault).unwrap();
        assert_eq!(vault.entry.borrow().as_deref(), Some(&first.expose()[..]));
        let second = load_or_create_pairing_key(&vault).unwrap();
        assert_eq!(first.expose(), second.expose());

        vault.remove(SecretName::PairingKey).unwrap();
        let replaced = load_or_create_pairing_key(&vault).unwrap();
        assert_ne!(first.expose(), replaced.expose());
        assert_eq!(format!("{replaced:?}"), "PairingKey([redacted])");
    }

    #[test]
    fn an_entry_of_another_size_is_refused_and_kept() {
        for size in [PAIRING_KEY_BYTES - 1, PAIRING_KEY_BYTES + 1] {
            let vault = FakeVault::default();
            *vault.entry.borrow_mut() = Some(vec![7; size]);
            assert_eq!(
                load_or_create_pairing_key(&vault).unwrap_err(),
                PairingKeyError::Corrupt
            );
            assert_eq!(vault.entry.borrow().as_deref(), Some(&vec![7; size][..]));
        }
    }

    #[test]
    fn vault_failures_give_no_key() {
        let failures = [
            FakeVault {
                read_error: Some(VaultError::Unsupported),
                ..FakeVault::default()
            },
            FakeVault {
                store_error: Some(VaultError::Unavailable),
                ..FakeVault::default()
            },
            FakeVault {
                drop_writes: true,
                ..FakeVault::default()
            },
        ];
        let expected = [
            VaultError::Unsupported,
            VaultError::Unavailable,
            VaultError::Unavailable,
        ];
        for (vault, error) in failures.iter().zip(expected) {
            assert_eq!(
                load_or_create_pairing_key(vault).unwrap_err(),
                PairingKeyError::Vault(error)
            );
            assert!(vault.entry.borrow().is_none());
        }
    }
}
