//! Wrapping the memory key with a recovery code.

use crate::backup::Contents;
use crate::schema;
use crate::store::{MemoryError, Store};
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_storage::StorageError;
use ads_storage::cipher::{
    AssociatedData, ChainKey, CipherError, Ciphertext, DATA_TAG_BYTES, KeyId, KeyProvider,
    SecretKey, decrypt, encrypt_with, verify_key_check_with,
};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::fmt;
use zeroize::{ZeroizeOnDrop, Zeroizing};

/// Digits and capital letters without I, L, O and U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SECRET_BYTES: usize = 32;
/// Tells a code of another store from a wrong one. It comes from clear data of the store.
const STORE_BYTES: usize = 4;
const CODE_BYTES: usize = SECRET_BYTES + STORE_BYTES;
/// Characters of five bits that hold the bytes above, then two check digits.
const DATA_CHARS: usize = (CODE_BYTES * 8).div_ceil(5);
const CHARS: usize = DATA_CHARS + 2;
const GROUP: usize = 5;
/// The largest prime that fits in two characters: with weights below it, one wrong character or
/// two swapped ones always change the sum.
const CHECK_PRIME: usize = 1021;

/// First byte of a sealed key that was stored after its code was typed back.
const CONFIRMED: u8 = 1;
/// That byte, the nonce, the 32 bytes of the memory key and the tag. A record stored without
/// confirmation has no first byte, so it is one byte shorter.
const CONFIRMED_BYTES: usize = 1 + 24 + 32 + DATA_TAG_BYTES;

const WRAP_LABEL: &[u8] = b"urn:ads:memory:recovery-key:1";
const STORE_LABEL: &[u8] = b"urn:ads:memory:recovery-store:1";

/// Categories only: never a code, a key or a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryError {
    /// The check digits do not match, or the text is not a code.
    Mistyped,
    OtherStore,
    /// A code of this store, but not the one that was current when the copy was made.
    WrongCode,
    /// The copy was made before a code existed.
    NoCode,
    /// The vault has no memory key.
    NoKey,
    /// The vault has another key; it was not replaced.
    OtherKey,
    /// The code typed back is not the new one.
    NotConfirmed,
    /// The new code was already confirmed once.
    AlreadyConfirmed,
    Vault(VaultError),
    Memory(MemoryError),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Mistyped => "the recovery code has a typing error",
            Self::OtherStore => "the recovery code is of another store",
            Self::WrongCode => "the recovery code does not open this copy",
            Self::NoCode => "the copy has no recovery code; use the key of the vault",
            Self::NoKey => "the vault has no memory key",
            Self::OtherKey => "the vault has another memory key; it was not replaced",
            Self::NotConfirmed => "the typed code is not the new one; nothing was changed",
            Self::AlreadyConfirmed => "the new code was already confirmed; nothing was changed",
            Self::Vault(error) => return write!(f, "memory: {error}"),
            Self::Memory(error) => return error.fmt(f),
        };
        write!(f, "memory: {text}")
    }
}

impl std::error::Error for RecoveryError {}

impl<E: Into<MemoryError>> From<E> for RecoveryError {
    fn from(error: E) -> Self {
        Self::Memory(error.into())
    }
}

/// A recovery code: 256 random bits and the mark of its store. Erased from memory when dropped.
pub struct Code(Box<Zeroizing<[u8; CODE_BYTES]>>);

impl ZeroizeOnDrop for Code {}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code { .. }")
    }
}

impl Code {
    fn generate(key_check: &[u8]) -> Result<Self, RecoveryError> {
        let mut bytes = Box::new(Zeroizing::new([0; CODE_BYTES]));
        let (secret, store) = bytes.split_at_mut(SECRET_BYTES);
        getrandom::fill(secret).map_err(|_| CipherError::Random)?;
        store.copy_from_slice(&store_mark(key_check));
        Ok(Self(bytes))
    }

    /// The code as text: groups of characters separated by hyphens.
    pub fn groups(&self) -> Zeroizing<String> {
        // Full size from the start, so that no copy is left behind by growing.
        let mut text = Zeroizing::new(String::with_capacity(CHARS + CHARS / GROUP));
        for (index, value) in self.values().iter().enumerate() {
            if index > 0 && index % GROUP == 0 {
                text.push('-');
            }
            text.push(ALPHABET[usize::from(*value)].into());
        }
        text
    }

    /// Reads a typed code. Case, spaces and hyphens do not matter; O is read as 0, and I and L
    /// as 1. One wrong character, or two swapped ones, is always refused as `Mistyped`.
    pub fn parse(text: &str) -> Result<Self, RecoveryError> {
        let mut bytes = Box::new(Zeroizing::new([0; CODE_BYTES]));
        let mut values = Zeroizing::new([0_u8; CHARS]);
        let mut count = 0;
        for typed in text.bytes() {
            let typed = match typed.to_ascii_uppercase() {
                b'-' | b' ' | b'\t' | b'\r' | b'\n' => continue,
                b'O' => b'0',
                b'I' | b'L' => b'1',
                other => other,
            };
            let value = ALPHABET.iter().position(|known| *known == typed);
            let place = values.get_mut(count).ok_or(RecoveryError::Mistyped)?;
            *place = value.ok_or(RecoveryError::Mistyped)? as u8;
            count += 1;
        }
        for bit in 0..CODE_BYTES * 8 {
            let set = values[bit / 5] >> (4 - bit % 5) & 1;
            bytes[bit / 8] |= set << (7 - bit % 8);
        }
        let code = Self(bytes);
        // Compared whole, which also covers the length and the bits that hold nothing.
        if count != CHARS || *code.values() != *values {
            return Err(RecoveryError::Mistyped);
        }
        Ok(code)
    }

    /// Every character as its place in the alphabet, check digits included.
    fn values(&self) -> Zeroizing<[u8; CHARS]> {
        let mut values = Zeroizing::new([0; CHARS]);
        for bit in 0..CODE_BYTES * 8 {
            let set = self.0[bit / 8] >> (7 - bit % 8) & 1;
            values[bit / 5] |= set << (4 - bit % 5);
        }
        let data = values[..DATA_CHARS].iter().zip(1..);
        let sum: usize = data
            .map(|(value, weight)| usize::from(*value) * weight)
            .sum();
        let check = sum % CHECK_PRIME;
        values[DATA_CHARS] = (check / 32) as u8;
        values[DATA_CHARS + 1] = (check % 32) as u8;
        values
    }

    /// The key that seals the memory key. The code is random, so no slow hash is needed.
    fn wrapping_key(&self) -> SecretKey {
        let secret = self
            .0
            .first_chunk()
            .expect("the code starts with the secret");
        let chain = ChainKey::derive(&SecretKey::new(secret));
        SecretKey::new(&Zeroizing::new(chain.mac(&[Some(WRAP_LABEL)])))
    }
}

/// A code that its owner did not confirm yet. The store does not know it, and cannot show it
/// again. Dropping it leaves everything as it was.
pub struct NewCode {
    code: Code,
    /// The memory key under this code.
    sealed: Vec<u8>,
    /// A second confirmation would bring the code back after another one replaced it.
    confirmed: Cell<bool>,
}

impl fmt::Debug for NewCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NewCode { .. }")
    }
}

impl NewCode {
    /// The text to show to the owner: groups of characters separated by hyphens.
    pub fn groups(&self) -> Zeroizing<String> {
        self.code.groups()
    }
}

/// `key_check` has a random nonce made with the store, and its copies keep it.
fn store_mark(key_check: &[u8]) -> [u8; STORE_BYTES] {
    let hash = Sha256::new()
        .chain_update(STORE_LABEL)
        .chain_update(key_check);
    *hash.finalize().first_chunk().expect("the hash is longer")
}

/// Opens what a code sealed.
struct Wrapping<'a>(&'a Code);

impl KeyProvider for Wrapping<'_> {
    fn current(&self) -> Result<(KeyId, SecretKey), CipherError> {
        Err(CipherError::KeyUnavailable)
    }
    fn by_id(&self, _: &KeyId) -> Result<SecretKey, CipherError> {
        Ok(self.0.wrapping_key())
    }
}

/// A nonce followed by its ciphertext, as the columns of the store keep them.
fn split(key_id: &str, value: &[u8]) -> Result<Ciphertext, MemoryError> {
    let (nonce, bytes) = value.split_first_chunk().ok_or(StorageError::Tampered)?;
    Ok(Ciphertext {
        key_id: KeyId::new(key_id)?,
        nonce: *nonce,
        bytes: bytes.to_vec(),
    })
}

/// The sealed memory key of a store or copy; `None` when no code was created.
pub(crate) fn sealed_key(c: &Connection) -> Result<Option<Vec<u8>>, MemoryError> {
    if !schema::has_recovery(c)? {
        return Ok(None);
    }
    Ok(c.query_row("SELECT sealed FROM recovery", [], |row| row.get(0))?)
}

/// The sealed key without its mark; `None` for a record stored without confirmation.
fn unmarked(sealed: &[u8]) -> Option<&[u8]> {
    let marked = sealed.len() == CONFIRMED_BYTES;
    sealed.strip_prefix(&[CONFIRMED]).filter(|_| marked)
}

/// How a store names its key and recognizes it.
#[derive(PartialEq, Eq)]
pub(crate) struct KeyFields {
    pub(crate) id: String,
    /// Sealed with a random nonce when the store is created, so it also tells stores apart.
    pub(crate) check: Vec<u8>,
}

pub(crate) fn key_fields(c: &Connection) -> Result<KeyFields, MemoryError> {
    Ok(
        c.query_row("SELECT key_id, key_check FROM file", [], |row| {
            Ok(KeyFields {
                id: row.get(0)?,
                check: row.get(1)?,
            })
        })?,
    )
}

/// Refuses a key that is not the one of the store with these fields.
pub(crate) fn check_key(key: &Secret, fields: &KeyFields) -> Result<(), MemoryError> {
    let bytes = key.expose().try_into().map_err(|_| MemoryError::WrongKey)?;
    let check = split(&fields.id, &fields.check)?;
    verify_key_check_with(&SecretKey::new(bytes), &check).map_err(|_| MemoryError::WrongKey)
}

/// The memory key of a copy, opened with the code.
pub(crate) fn open_key(code: &Code, contents: &Contents) -> Result<Secret, RecoveryError> {
    let sealed = contents.sealed_key.as_ref().ok_or(RecoveryError::NoCode)?;
    if code.0[SECRET_BYTES..] != store_mark(&contents.key.check) {
        return Err(RecoveryError::OtherStore);
    }
    // A code from before confirmation still opens its copies.
    let sealed = split(&contents.key.id, unmarked(sealed).unwrap_or(sealed))?;
    let data = AssociatedData(&[Some(WRAP_LABEL), Some(&contents.key.check)]);
    let mut key = decrypt(&Wrapping(code), &data, &sealed).map_err(|error| match error {
        CipherError::Authentication => RecoveryError::WrongCode,
        other => other.into(),
    })?;
    let key = Secret::new(std::mem::take(&mut *key)).map_err(RecoveryError::Vault)?;
    check_key(&key, &contents.key)?;
    Ok(key)
}

impl Store {
    /// Whether a confirmed recovery code exists. With `backup.recovery_code = "required"`, the
    /// recorder writes nothing until it does.
    pub fn has_recovery_code(&self) -> Result<bool, MemoryError> {
        let sealed = sealed_key(&self.connection)?;
        Ok(sealed.is_some_and(|sealed| unmarked(&sealed).is_some()))
    }

    /// Makes a recovery code and stores nothing: the previous code, if any, stays valid until
    /// `confirm_recovery_code`. The memory key is read from the entry `name` of `vault`.
    pub fn create_recovery_code(
        &self,
        vault: &dyn Vault,
        name: SecretName,
    ) -> Result<NewCode, RecoveryError> {
        let key = vault.read(name).map_err(RecoveryError::Vault)?;
        let key = key.ok_or(RecoveryError::NoKey)?;
        let store = key_fields(&self.connection)?;
        check_key(&key, &store)?;
        let code = Code::generate(&store.check)?;
        let data = AssociatedData(&[Some(WRAP_LABEL), Some(&store.check)]);
        let id = KeyId::new(&store.id)?;
        let sealed = encrypt_with(&id, &code.wrapping_key(), &data, key.expose())?;
        let sealed = [&[CONFIRMED][..], &sealed.nonce, &sealed.bytes].concat();
        let confirmed = Cell::new(false);
        Ok(NewCode {
            code,
            sealed,
            confirmed,
        })
    }

    /// Keeps the memory key sealed under `new`, so that each later backup carries it, when its
    /// owner gave the same code back as `typed`. After an error nothing is changed, and the code
    /// can be typed again. A new code is confirmed only once.
    ///
    /// It replaces the previous code for this store and its next copies. Copies made before
    /// still open only with the code that was current then, so the owner keeps that one for as
    /// long as those copies.
    pub fn confirm_recovery_code(
        &mut self,
        new: &NewCode,
        typed: &Code,
    ) -> Result<(), RecoveryError> {
        if new.confirmed.get() {
            return Err(RecoveryError::AlreadyConfirmed);
        }
        if *typed.0 != *new.code.0 {
            return Err(RecoveryError::NotConfirmed);
        }
        let behavior = TransactionBehavior::Immediate;
        let tx = Transaction::new_unchecked(&self.connection, behavior)?;
        if new.code.0[SECRET_BYTES..] != store_mark(&key_fields(&tx)?.check) {
            return Err(RecoveryError::OtherStore);
        }
        schema::put_recovery(&tx, &new.sealed)?;
        tx.commit()?;
        new.confirmed.set(true);
        // The code is good even when another process holds the log.
        let _ = self.truncate_log();
        Ok(())
    }
}
