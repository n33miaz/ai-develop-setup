//! Contract for secrets owned by the product.

use std::fmt;

use zeroize::Zeroizing;

/// Stable names reserved for the product. Add new slots explicitly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretName {
    StorageKey,
    AuditAnchor,
    AuditDatabase,
    MemoryKey,
    PairingKey,
    AuditAnchorFor([u8; 32]),
    ApiKey(ApiKeyName),
}

impl SecretName {
    pub fn as_str(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::StorageKey => "storage-key".into(),
            Self::AuditAnchor => "audit-anchor".into(),
            Self::AuditDatabase => "audit-database".into(),
            Self::MemoryKey => "memory-key".into(),
            Self::PairingKey => "pairing-key".into(),
            Self::AuditAnchorFor(id) => {
                use fmt::Write;
                let mut name = String::with_capacity("audit-anchor-".len() + 64);
                name.push_str("audit-anchor-");
                for byte in id {
                    write!(name, "{byte:02x}").expect("writing to String cannot fail");
                }
                name.into()
            }
            Self::ApiKey(key) => format!("{API_KEY_PREFIX}{}", key.as_str()).into(),
        }
    }
}

const API_KEY_PREFIX: &str = "api-key/";

/// `<provider>/<key alias>` of a provider API key: a provider id of 1 to 64 letters, digits and
/// `._:-`, starting with a letter or digit, and a key alias of 1 to 32 lowercase letters, digits,
/// `-` and `_`, starting with a letter.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ApiKeyName {
    bytes: [u8; Self::MAX_BYTES],
    len: u8,
}

impl ApiKeyName {
    pub const MAX_BYTES: usize = 64 + 1 + 32;

    pub fn new(reference: &str) -> Result<Self, VaultError> {
        let (provider, alias) = reference.split_once('/').ok_or(VaultError::InvalidName)?;
        let provider_ok = matches!(provider.as_bytes(), [first, rest @ ..]
            if first.is_ascii_alphanumeric() && rest.len() < 64
                && rest.iter().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(b)));
        let alias_ok = matches!(alias.as_bytes(), [first, rest @ ..]
            if first.is_ascii_lowercase() && rest.len() < 32
                && rest.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(b)));
        if !provider_ok || !alias_ok {
            return Err(VaultError::InvalidName);
        }
        let mut bytes = [0; Self::MAX_BYTES];
        bytes[..reference.len()].copy_from_slice(reference.as_bytes());
        Ok(Self {
            bytes,
            len: reference.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("validated as ASCII")
    }
}

// Redacted on purpose: key references must not reach a log through `{:?}`.
impl fmt::Debug for ApiKeyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKeyName(<redacted>)")
    }
}

impl TryFrom<&str> for SecretName {
    type Error = VaultError;

    fn try_from(name: &str) -> Result<Self, Self::Error> {
        match name {
            "storage-key" => Ok(Self::StorageKey),
            "audit-anchor" => Ok(Self::AuditAnchor),
            "audit-database" => Ok(Self::AuditDatabase),
            "memory-key" => Ok(Self::MemoryKey),
            "pairing-key" => Ok(Self::PairingKey),
            _ if name.starts_with(API_KEY_PREFIX) => {
                ApiKeyName::new(&name[API_KEY_PREFIX.len()..]).map(Self::ApiKey)
            }
            _ => {
                let id = name
                    .strip_prefix("audit-anchor-")
                    .ok_or(VaultError::InvalidName)?;
                if id.len() != 64
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                {
                    return Err(VaultError::InvalidName);
                }
                let mut bytes = [0; 32];
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&id[index * 2..][..2], 16)
                        .map_err(|_| VaultError::InvalidName)?;
                }
                Ok(Self::AuditAnchorFor(bytes))
            }
        }
    }
}

/// Owned binary secret. The supplied allocation is cleared on drop.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    /// Maximum size supported by the vault contract, in bytes.
    pub const MAX_BYTES: usize = 2560;

    pub fn new(bytes: Vec<u8>) -> Result<Self, VaultError> {
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty() || bytes.len() > Self::MAX_BYTES {
            return Err(VaultError::InvalidSecretSize);
        }
        Ok(Self(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VaultError {
    InvalidName,
    InvalidSecretSize,
    Unsupported,
    Unavailable,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "unrecognized product secret name",
            Self::InvalidSecretSize => "invalid product secret size",
            Self::Unsupported => "the operating system vault is not supported on this platform",
            Self::Unavailable => "the operating system vault could not complete the operation",
        })
    }
}

impl std::error::Error for VaultError {}

pub trait Vault {
    /// Create or replace the named secret.
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError>;
    /// Return None for an absent entry.
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError>;
    /// Remove the entry, succeeding even if already absent.
    fn remove(&self, name: SecretName) -> Result<(), VaultError>;
}

impl<V: Vault> Vault for std::sync::Arc<V> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        (**self).store(name, secret)
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        (**self).read(name)
    }

    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        (**self).remove(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_exact_product_names() {
        for name in [
            SecretName::StorageKey,
            SecretName::AuditAnchor,
            SecretName::AuditDatabase,
            SecretName::MemoryKey,
            SecretName::PairingKey,
            SecretName::AuditAnchorFor([0xab; 32]),
            SecretName::ApiKey(ApiKeyName::new("provider-a/personal").unwrap()),
            SecretName::ApiKey(
                ApiKeyName::new(&format!("{}/{}", "P".repeat(64), "k".repeat(32))).unwrap(),
            ),
        ] {
            assert_eq!(SecretName::try_from(name.as_str().as_ref()), Ok(name));
        }
        assert_eq!(SecretName::MemoryKey.as_str(), "memory-key");
        for invalid in [
            "",
            "Storage-Key",
            "storage-key ",
            "storage-key\0",
            "../storage-key",
            "urn:ads:vault:storage-key:1",
            "ads-test-storage-key",
            "Memory-Key",
            "memory-key ",
            "memory-key-1",
            "other",
            "api-key/",
            "api-key/provider-a",
            "api-key/provider-a/",
            "api-key//personal",
            "api-key/provider-a/Personal",
            "api-key/provider-a/1st",
            "api-key/provider-a/personal/x",
            "api-key/provider a/personal",
            "api-key/-provider/personal",
            "Api-key/provider-a/personal",
            "audit-anchor-a",
            concat!(
                "audit-anchor-",
                "000000000000000000000000000000000000000000000000000000000000000"
            ),
            concat!(
                "audit-anchor-",
                "00000000000000000000000000000000000000000000000000000000000000000"
            ),
            concat!(
                "audit-anchor-",
                "gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg"
            ),
            concat!(
                "audit-anchor-",
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
            ),
        ] {
            assert_eq!(SecretName::try_from(invalid), Err(VaultError::InvalidName));
        }
    }

    #[test]
    fn api_key_names_respect_both_length_limits_and_redact_debug() {
        let longest = format!("{}/{}", "p".repeat(64), "k".repeat(32));
        assert_eq!(longest.len(), ApiKeyName::MAX_BYTES);
        let name = ApiKeyName::new(&longest).unwrap();
        assert_eq!(name.as_str(), longest);
        assert_eq!(
            SecretName::ApiKey(name).as_str(),
            format!("api-key/{longest}")
        );
        for too_long in [
            format!("{}/{}", "p".repeat(65), "k"),
            format!("{}/{}", "p", "k".repeat(33)),
        ] {
            assert_eq!(ApiKeyName::new(&too_long), Err(VaultError::InvalidName));
        }
        let debug = format!("{:?}", SecretName::ApiKey(name));
        assert!(!debug.contains("ppp") && !debug.contains("kkk"), "{debug}");
    }

    #[test]
    fn secret_validates_size_and_redacts_debug() {
        let secret = Secret::new(vec![42; Secret::MAX_BYTES]).unwrap();
        assert_eq!(secret.expose().len(), Secret::MAX_BYTES);
        assert_eq!(format!("{secret:?}"), "Secret([redacted])");
        for size in [0, Secret::MAX_BYTES + 1] {
            assert_eq!(
                Secret::new(vec![42; size]).unwrap_err(),
                VaultError::InvalidSecretSize
            );
        }
    }
}
