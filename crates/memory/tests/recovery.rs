//! The recovery code and the restore of a copy. Everything is synthetic.

mod common;

use ads_core::memory_layers::MemoryLayersPolicy;
use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::backup::{CopyError, KeyEntry, Restored};
use ads_memory::recovery::{Code, NewCode, RecoveryError};
use ads_memory::store::{MemoryError, Store};
use ads_private_dir::{AFTER_REAL_PATH, ControlDir, HAS_ENTRY_FAILURE};
use ads_storage::StorageError;
use common::*;
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use zeroize::ZeroizeOnDrop;

const NAME: SecretName = SecretName::MemoryKey;
const KEY: [u8; 32] = [7; 32];
const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// One entry, and what the vault does when it is asked to store.
#[derive(Default)]
struct TestVault {
    entry: Rc<RefCell<Option<Vec<u8>>>>,
    on_store: Option<Box<dyn Fn() -> Result<(), VaultError>>>,
    stores: Cell<u32>,
    /// Refuses to remove.
    stuck: bool,
}

impl TestVault {
    fn with(key: &[u8]) -> Self {
        let vault = Self::default();
        *vault.entry.borrow_mut() = Some(key.to_vec());
        vault
    }
    fn acting(on_store: impl Fn() -> Result<(), VaultError> + 'static) -> Self {
        Self {
            on_store: Some(Box::new(on_store)),
            ..Self::default()
        }
    }
    fn key(&self) -> Option<Vec<u8>> {
        self.entry.borrow().clone()
    }
}

impl Vault for TestVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        assert_eq!(name, NAME);
        self.stores.set(self.stores.get() + 1);
        *self.entry.borrow_mut() = Some(secret.expose().to_vec());
        self.on_store.as_ref().map_or(Ok(()), |act| act())
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        assert_eq!(name, NAME);
        self.key().map(Secret::new).transpose()
    }
    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        assert_eq!(name, NAME);
        if self.stuck {
            return Err(VaultError::Unavailable);
        }
        *self.entry.borrow_mut() = None;
        Ok(())
    }
}

/// A restore with a private folder of the user that nobody else uses.
fn restore(
    copy: &Path,
    target: &Path,
    vault: &dyn Vault,
    name: SecretName,
    code: Option<&Code>,
) -> Result<Restored, CopyError> {
    restore_in(&private_folder(), copy, target, vault, name, code)
}

fn restore_in(
    home: &Path,
    copy: &Path,
    target: &Path,
    vault: &dyn Vault,
    name: SecretName,
    code: Option<&Code>,
) -> Result<Restored, CopyError> {
    let home = ControlDir::open_user_owned(home, false).unwrap();
    let entry = KeyEntry {
        vault,
        name,
        key_id: "memory-key",
        admits: &|_| true,
    };
    ads_memory::backup::restore(&home, copy, target, &entry, code)
}

fn required(folder: &Path) -> MemoryLayersPolicy {
    policy(&[("directory = \"\"", &directory(folder))])
}

fn new_store() -> (Store, PathBuf) {
    let path = private_folder().join("memory.db");
    let mut store = open(&path);
    let events = [record("a", 1, false), record("b", 2, true)];
    store.write(&events).unwrap();
    (store, path)
}

/// The first of the two steps: nothing is stored yet.
fn made(store: &Store) -> NewCode {
    let vault = TestVault::with(&KEY);
    store.create_recovery_code(&vault, NAME).unwrap()
}

/// Both steps: the code is made, and typed back by its owner.
fn new_code(store: &mut Store) -> Code {
    let new = made(store);
    let typed = Code::parse(&new.groups()).unwrap();
    store.confirm_recovery_code(&new, &typed).unwrap();
    typed
}

/// The random bytes of a code, read back from its text without the crate.
fn secret(text: &str) -> [u8; 32] {
    let symbols: Vec<u8> = text.bytes().filter(|b| *b != b'-').collect();
    let mut raw = [0; 32];
    for bit in 0..256 {
        let value = ALPHABET
            .iter()
            .position(|b| *b == symbols[bit / 5])
            .unwrap();
        raw[bit / 8] |= ((value >> (4 - bit % 5) & 1) as u8) << (7 - bit % 8);
    }
    raw
}

/// A store with a code, one copy of it, and the code.
fn copied() -> (Store, PathBuf, Code) {
    let (mut store, _) = new_store();
    let code = new_code(&mut store);
    let policy = required(&private_folder());
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    (store, copy, code)
}

/// The restore is refused with `expected` and leaves no file and no key.
#[track_caller]
fn refused(copy: &Path, code: &Code, expected: RecoveryError) {
    let (vault, folder) = (TestVault::default(), private_folder());
    let result = restore(copy, &folder.join("memory.db"), &vault, NAME, Some(code));
    assert_eq!(result.unwrap_err(), CopyError::Recovery(expected));
    assert!(names(&folder).is_empty());
    assert_eq!((vault.key(), vault.stores.get()), (None, 0));
}

#[test]
fn an_empty_vault_and_the_code_open_a_copy() {
    let (store, copy, code) = copied();
    // Typed again, as the owner would.
    let typed = code.groups().to_lowercase().replace('-', " ");
    let code = Code::parse(&typed).unwrap();
    let (vault, target) = (TestVault::default(), private_folder().join("memory.db"));
    let restored = restore(&copy, &target, &vault, NAME, Some(&code)).unwrap();
    assert_eq!((restored.events, restored.key_stored), (2, true));
    assert_eq!(vault.key().as_deref(), Some(&KEY[..]));
    let events = store.session("session-1").unwrap();
    assert_eq!(open(&target).session("session-1").unwrap(), events);
    assert_eq!(names(target.parent().unwrap()), ["memory.db"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn the_key_of_the_vault_opens_a_copy_without_the_code() {
    let (_, copy, code) = copied();
    let vault = TestVault::with(&KEY);
    let target = || private_folder().join("memory.db");
    let restored = restore(&copy, &target(), &vault, NAME, None).unwrap();
    assert_eq!((restored.events, restored.key_stored), (2, false));
    // The code works too when the vault already holds the same key.
    let restored = restore(&copy, &target(), &vault, NAME, Some(&code)).unwrap();
    assert!(!restored.key_stored);
    assert_eq!(vault.stores.get(), 0);

    let folder = private_folder();
    let missing = restore(
        &copy,
        &folder.join("a.db"),
        &TestVault::default(),
        NAME,
        None,
    );
    let expected = CopyError::Recovery(RecoveryError::NoKey);
    assert_eq!(missing.unwrap_err(), expected);
    let wrong = TestVault::with(&[8; 32]);
    let wrong = restore(&copy, &folder.join("a.db"), &wrong, NAME, None);
    assert_eq!(wrong.unwrap_err(), CopyError::Memory(MemoryError::WrongKey));
    assert!(names(&folder).is_empty());
}

#[test]
fn each_refused_code_has_its_own_category() {
    let (mut store, copy, _) = copied();
    refused(&copy, &new_code(&mut store), RecoveryError::WrongCode);
    refused(&copy, &copied().2, RecoveryError::OtherStore);

    let text = new_code(&mut store).groups().to_string();
    let other = if text.starts_with('7') { "8" } else { "7" };
    let mistyped = Code::parse(&format!("{other}{}", &text[1..]));
    assert_eq!(mistyped.unwrap_err(), RecoveryError::Mistyped);

    let (without, folder) = (new_store().0, private_folder());
    let off = policy(&[
        ("directory = \"\"", &directory(&folder)),
        ("recovery_code = \"required\"", "recovery_code = \"off\""),
    ]);
    let copy = without.backup(&off, PROFILE, None, NOW).unwrap().path;
    refused(&copy, &new_code(&mut store), RecoveryError::NoCode);
}

#[test]
fn one_wrong_or_two_swapped_characters_are_always_found() {
    let code = new_code(&mut new_store().0);
    let text: Vec<u8> = code.groups().bytes().filter(|b| *b != b'-').collect();
    assert_eq!(text.len(), 60);
    assert!(text.iter().all(|byte| ALPHABET.contains(byte)));
    let parse = |bytes: &[u8]| Code::parse(std::str::from_utf8(bytes).unwrap());
    assert!(parse(&text).is_ok());
    for i in 0..text.len() {
        let mut typed = text.clone();
        for byte in ALPHABET.iter().filter(|byte| **byte != text[i]) {
            typed[i] = *byte;
            assert_eq!(parse(&typed).unwrap_err(), RecoveryError::Mistyped);
        }
        for j in (0..i).filter(|j| text[*j] != text[i]) {
            let mut typed = text.clone();
            typed.swap(i, j);
            assert_eq!(parse(&typed).unwrap_err(), RecoveryError::Mistyped);
        }
    }
    for text in [
        "",
        "-",
        "é",
        &"0".repeat(59),
        &"0".repeat(61),
        &"U".repeat(60),
    ] {
        assert_eq!(Code::parse(text).unwrap_err(), RecoveryError::Mistyped);
    }
}

#[test]
fn each_of_the_256_bits_of_the_secret_changes_between_codes() {
    let store = new_store().0;
    let (mut set, mut clear) = ([0_u8; 32], [0_u8; 32]);
    // A random bit has the same value in all of them once in 2^63 times.
    for _ in 0..64 {
        for (index, byte) in secret(&made(&store).groups()).into_iter().enumerate() {
            set[index] |= byte;
            clear[index] |= !byte;
        }
    }
    assert_eq!((set, clear), ([0xff; 32], [0xff; 32]));
}

#[test]
fn letters_that_look_like_zero_and_one_are_read_as_digits() {
    // A random code lacks one of the two digits about once in four times.
    let mut store = new_store().0;
    let text = std::iter::repeat_with(|| new_code(&mut store).groups().to_string())
        .take(100)
        .find(|text| text.contains('0') && text.contains('1'))
        .unwrap();
    for one in ["I", "l"] {
        let typed = text.replace('0', "o").replace('1', one);
        assert_eq!(*Code::parse(&typed).unwrap().groups(), text);
    }
}

#[test]
fn the_code_is_in_no_file_and_no_message() {
    let (store, copy, code) = copied();
    let text = code.groups();
    let symbols: Vec<u8> = text.bytes().filter(|b| *b != b'-').collect();
    let raw = secret(&text);
    assert!(raw != [0; 32]);

    let (vault, target) = (TestVault::default(), private_folder().join("memory.db"));
    restore(&copy, &target, &vault, NAME, Some(&code)).unwrap();
    let source = private_folder();
    store
        .backup(&required(&source), PROFILE, None, NOW)
        .unwrap();
    drop(store);
    let mut files = 0;
    let store_folder = copy.parent().unwrap();
    for folder in [store_folder, target.parent().unwrap(), &source] {
        for name in names(folder) {
            let bytes = fs::read(folder.join(name)).unwrap();
            let holds = |part: &[u8]| bytes.windows(part.len()).any(|found| found == part);
            assert!(!holds(text.as_bytes()) && !holds(&symbols) && !holds(&raw));
            assert!(!holds(&raw[..16]) && !holds(&raw[16..]) && !holds(&KEY));
            files += 1;
        }
    }
    assert_eq!(files, 3);

    assert_eq!(format!("{code:?}"), "Code { .. }");
    let errors = [
        RecoveryError::Mistyped,
        RecoveryError::OtherStore,
        RecoveryError::WrongCode,
        RecoveryError::NoCode,
        RecoveryError::NoKey,
        RecoveryError::OtherKey,
        RecoveryError::Vault(VaultError::Unavailable),
    ];
    for error in errors {
        let shown = format!("{error:?} {}", CopyError::Recovery(error));
        assert!(text.split('-').all(|group| !shown.contains(group)));
    }
    fn wiped_on_drop<T: ZeroizeOnDrop>(_: &T) {}
    wiped_on_drop(&code);
}

#[test]
fn the_live_store_does_not_hold_the_code() {
    let (mut store, path) = new_store();
    let text = new_code(&mut store).groups().to_string();
    let folder = path.parent().unwrap();
    // The log is still there, because the store is open.
    assert!(names(folder).len() > 1);
    for name in names(folder) {
        let bytes = fs::read(folder.join(name)).unwrap();
        for group in text.split('-').collect::<Vec<_>>().windows(2) {
            let part = group.concat();
            assert!(!bytes.windows(part.len()).any(|w| w == part.as_bytes()));
        }
    }
}

#[test]
fn a_new_code_opens_only_the_copies_made_after_it() {
    let (mut store, path) = new_store();
    let policy = required(&private_folder());
    let old = new_code(&mut store);
    let before = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let new = new_code(&mut store);
    // The sealed key is in the file, so another opening of the store copies it too.
    drop(store);
    let store = open(&path);
    assert!(store.has_recovery_code().unwrap());
    let after = store.backup(&policy, PROFILE, None, NOW + 1).unwrap().path;
    refused(&after, &old, RecoveryError::WrongCode);
    refused(&before, &new, RecoveryError::WrongCode);
    for (copy, code) in [(&before, &old), (&after, &new)] {
        let target = private_folder().join("memory.db");
        restore(copy, &target, &TestVault::default(), NAME, Some(code)).unwrap();
        // A restored store keeps its code.
        assert!(open(&target).has_recovery_code().unwrap());
    }
}

#[test]
fn a_code_is_made_only_with_the_key_of_the_store() {
    let store = new_store().0;
    assert!(!store.has_recovery_code().unwrap());
    let cases = [
        (TestVault::default(), RecoveryError::NoKey),
        (
            TestVault::with(&[8; 32]),
            RecoveryError::Memory(MemoryError::WrongKey),
        ),
        (
            TestVault::with(&[7; 31]),
            RecoveryError::Memory(MemoryError::WrongKey),
        ),
    ];
    for (vault, expected) in cases {
        let refused = store.create_recovery_code(&vault, NAME).unwrap_err();
        assert_eq!(refused, expected);
        assert!(!store.has_recovery_code().unwrap());
    }
}

#[test]
fn an_existing_file_is_never_replaced() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    let target = folder.join("memory.db");
    for name in ["memory.db", "memory.db-wal"] {
        fs::write(folder.join(name), "mine").unwrap();
        let vault = TestVault::default();
        let result = restore(&copy, &target, &vault, NAME, Some(&code));
        assert_eq!(result.unwrap_err(), CopyError::Exists);
        assert_eq!(names(&folder), [name]);
        assert_eq!(fs::read(folder.join(name)).unwrap(), b"mine");
        assert_eq!((vault.key(), vault.stores.get()), (None, 0));
        // The key of the vault gives no more than the code.
        let result = restore(&copy, &target, &TestVault::with(&KEY), NAME, None);
        assert_eq!(result.unwrap_err(), CopyError::Exists);
        assert_eq!(names(&folder), [name]);
        assert_eq!(fs::read(folder.join(name)).unwrap(), b"mine");
        fs::remove_file(folder.join(name)).unwrap();
    }
}

#[test]
fn a_vault_with_another_key_is_refused_and_kept() {
    let (_, copy, code) = copied();
    for other in [vec![8; 32], vec![7; 31]] {
        let (vault, folder) = (TestVault::with(&other), private_folder());
        let result = restore(
            &copy,
            &folder.join("new/memory.db"),
            &vault,
            NAME,
            Some(&code),
        );
        let expected = CopyError::Recovery(RecoveryError::OtherKey);
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!((vault.key(), vault.stores.get()), (Some(other), 0));
        assert!(names(&folder).is_empty());
    }
}

#[test]
fn a_failure_between_the_steps_leaves_no_new_file() {
    let (_, copy, code) = copied();

    // The vault fails after it kept the key.
    let (vault, folder) = (
        TestVault::acting(|| Err(VaultError::Unavailable)),
        private_folder(),
    );
    let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
    let expected = RecoveryError::Vault(VaultError::Unavailable);
    assert_eq!(result.unwrap_err(), CopyError::Recovery(expected));
    assert!(names(&folder).is_empty() && vault.key().is_none());

    // The name is taken after the key was stored.
    let folder = private_folder();
    let target = folder.join("memory.db");
    let taken = target.clone();
    let vault = TestVault::acting(move || {
        fs::write(&taken, "mine").unwrap();
        Ok(())
    });
    let result = restore(&copy, &target, &vault, NAME, Some(&code));
    assert_eq!(result.unwrap_err(), CopyError::Exists);
    assert_eq!(names(&folder), ["memory.db"]);
    assert_eq!(fs::read(&target).unwrap(), b"mine");
    // Whoever took it may depend on the key.
    assert_eq!(vault.key().as_deref(), Some(&KEY[..]));

    // The final name cannot be given.
    let (vault, folder) = (TestVault::default(), private_folder());
    let failure = std::io::Error::other("synthetic");
    ads_private_dir::LINK_FAILURE.with(|next| *next.borrow_mut() = Some(failure));
    let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
    assert!(matches!(result.unwrap_err(), CopyError::Memory(_)));
    assert!(names(&folder).is_empty() && vault.key().is_none());
}

/// Cuts every file of `folder` in the `at`th look at a folder from now.
fn cut_at(at: u32, folder: PathBuf) {
    let act = move || match at {
        1 => names(&folder)
            .iter()
            .for_each(|name| fs::write(folder.join(name), "").unwrap()),
        _ => cut_at(at - 1, folder),
    };
    AFTER_REAL_PATH.with(|next| *next.borrow_mut() = Some(Box::new(act)));
}

/// The new file is damaged at each point where the restore looks at its folder.
#[test]
fn a_file_that_is_damaged_before_its_final_name_leaves_nothing() {
    let (_, copy, code) = copied();
    let mut damaged = 0;
    for at in 1.. {
        let (vault, folder) = (TestVault::default(), private_folder());
        cut_at(at, folder.clone());
        let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
        if AFTER_REAL_PATH
            .with(|next| next.borrow_mut().take())
            .is_some()
        {
            break;
        }
        match result {
            // It was still empty.
            Ok(restored) => assert_eq!(restored.events, 2, "{at}"),
            Err(_) => {
                assert!(names(&folder).is_empty() && vault.key().is_none(), "{at}");
                damaged += 1;
            }
        }
    }
    assert!(damaged > 0);
}

/// Only a file that has the name of the store keeps the key without a word.
#[test]
fn a_name_that_cannot_be_looked_at_is_reported_as_not_undone() {
    let (_, copy, code) = copied();
    for failure in [ErrorKind::PermissionDenied, ErrorKind::Other] {
        let folder = private_folder();
        let vault = TestVault::acting(move || {
            HAS_ENTRY_FAILURE.with(|next| *next.borrow_mut() = Some(failure.into()));
            Err(VaultError::Unavailable)
        });
        let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
        assert_eq!(
            result.unwrap_err(),
            CopyError::NotUndone(None),
            "{failure:?}"
        );
        assert!(names(&folder).is_empty() && vault.key().is_some());
    }
}

/// Only the database may depend on the key, not a file that SQLite keeps beside it.
#[test]
fn a_file_beside_the_database_does_not_keep_the_key() {
    let (_, copy, code) = copied();
    for suffix in ["-wal", "-shm", "-journal"] {
        let folder = private_folder();
        let beside = folder.join(format!("memory.db{suffix}"));
        let made = beside.clone();
        let vault = TestVault::acting(move || {
            fs::write(&made, "mine").unwrap();
            Ok(())
        });
        let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
        assert_eq!(result.unwrap_err(), CopyError::Exists, "{suffix}");
        assert!(vault.key().is_none(), "{suffix}");
        assert_eq!(fs::read(&beside).unwrap(), b"mine");
    }
}

#[test]
fn a_restore_that_was_interrupted_can_run_again() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    let target = folder.join("memory.db");
    let vault = TestVault::acting(|| panic!("interrupted"));
    let run = || restore(&copy, &target, &vault, NAME, Some(&code));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
    assert!(names(&folder).is_empty());
    // Only the key can be left, and the next run accepts it.
    let vault = TestVault::with(&vault.key().unwrap());
    let restored = restore(&copy, &target, &vault, NAME, Some(&code)).unwrap();
    assert_eq!((restored.events, restored.key_stored), (2, false));
}

#[test]
fn a_damaged_copy_is_refused_before_anything_is_written() {
    let (_, copy, code) = copied();
    let whole = fs::read(&copy).unwrap();
    let mut scribbled = whole.clone();
    scribbled[4096..].fill(0xa5);
    for bytes in [&scribbled[..], &whole[..whole.len() / 2], b"", b"other"] {
        fs::write(&copy, bytes).unwrap();
        let (vault, folder) = (TestVault::default(), private_folder());
        // The folder of the target does not exist and is not created either.
        let target = folder.join("new").join("memory.db");
        let result = restore(&copy, &target, &vault, NAME, Some(&code));
        assert_eq!(result.unwrap_err(), CopyError::Damaged);
        assert!(names(&folder).is_empty() && vault.stores.get() == 0);
    }
}

/// A vault that must not be used.
struct Untouched;

impl Vault for Untouched {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        panic!("stored")
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        panic!("read")
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        panic!("removed")
    }
}

#[test]
fn a_target_is_refused_like_the_file_of_a_store_and_before_the_copy_is_read() {
    let no_copy = private_folder().join("absent.db");
    let run = |target: &str| {
        let target = Path::new(target);
        let refused = restore(&no_copy, target, &Untouched, NAME, None).unwrap_err();
        assert_eq!(refused, try_open(target).unwrap_err().into(), "{target:?}");
        refused
    };
    for target in ["memory.db", "folder/memory.db", ""] {
        assert_eq!(run(target), MemoryError::InvalidPath.into());
    }
    for target in ["//server/share/memory.db", r"\\server\share\memory.db"] {
        assert_eq!(run(target), MemoryError::NetworkPath.into());
    }
}

/// Changes to the objects of a file, or an empty table that must have one row.
const FOREIGN: [&str; 6] = [
    "CREATE TRIGGER extra AFTER INSERT ON event BEGIN DELETE FROM tombstone; END",
    "CREATE VIEW extra AS SELECT id FROM event",
    "CREATE TABLE extra (text)",
    "DROP INDEX event_time",
    "DELETE FROM file",
    "DELETE FROM recovery",
];

fn change(path: &Path, sql: &str) {
    let raw = rusqlite::Connection::open(path).unwrap();
    raw.execute_batch(sql).unwrap();
}

#[test]
fn a_copy_with_other_objects_is_damaged() {
    let (_, copy, code) = copied();
    let whole = fs::read(&copy).unwrap();
    for sql in FOREIGN {
        fs::write(&copy, &whole).unwrap();
        change(&copy, sql);
        let folder = private_folder();
        let target = folder.join("new").join("memory.db");
        let refused = restore(&copy, &target, &Untouched, NAME, Some(&code));
        assert_eq!(refused.unwrap_err(), CopyError::Damaged, "{sql}");
        assert!(names(&folder).is_empty());
    }
}

#[test]
fn a_store_with_other_objects_is_not_opened() {
    for sql in FOREIGN {
        let (mut store, path) = new_store();
        new_code(&mut store);
        drop(store);
        change(&path, sql);
        let before = fs::read(&path).unwrap();
        let expected = MemoryError::Storage(StorageError::UnsupportedSchema);
        assert_eq!(try_open(&path).unwrap_err(), expected, "{sql}");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn a_target_that_cannot_be_looked_at_is_not_called_existing() {
    let (_, copy, code) = copied();
    let (vault, folder) = (TestVault::default(), private_folder());
    let target = folder.join("n".repeat(300));
    let refused = restore(&copy, &target, &vault, NAME, Some(&code)).unwrap_err();
    assert!(
        matches!(refused, CopyError::Memory(MemoryError::Storage(_))),
        "{refused:?}"
    );
    assert!(names(&folder).is_empty() && vault.key().is_none());
}

#[test]
fn a_key_that_could_not_be_removed_is_reported() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    let vault = TestVault {
        stuck: true,
        ..TestVault::acting(|| Err(VaultError::Unavailable))
    };
    let result = restore(&copy, &folder.join("memory.db"), &vault, NAME, Some(&code));
    assert_eq!(result.unwrap_err(), CopyError::NotUndone(None));
    assert!(names(&folder).is_empty() && vault.key().is_some());
}

#[test]
fn without_the_code_in_the_policy_a_copy_opens_only_with_the_vault() {
    let (mut store, _) = new_store();
    let code = new_code(&mut store);
    let folder = private_folder();
    let off = policy(&[
        ("directory = \"\"", &directory(&folder)),
        ("recovery_code = \"required\"", "recovery_code = \"off\""),
    ]);
    let copy = store.backup(&off, PROFILE, None, NOW).unwrap().path;
    assert_eq!(names(&folder).len(), 1);
    refused(&copy, &code, RecoveryError::NoCode);
    // The sealed key is not in the free space of the copy either.
    let with = store.backup(&required(&private_folder()), PROFILE, None, NOW);
    let with = rusqlite::Connection::open(with.unwrap().path).unwrap();
    let sealed: Vec<u8> = with
        .query_row("SELECT sealed FROM recovery", [], |row| row.get(0))
        .unwrap();
    let bytes = fs::read(&copy).unwrap();
    assert!(!bytes.windows(16).any(|part| part == &sealed[..16]));
    // The store keeps its code, and the vault still opens the copy.
    assert!(store.has_recovery_code().unwrap());
    let (vault, target) = (TestVault::with(&KEY), private_folder().join("memory.db"));
    assert_eq!(
        restore(&copy, &target, &vault, NAME, None).unwrap().events,
        2
    );
}

/// Without the lock, the second one finds the key, does not store it, and loses it when the first
/// one takes it back.
#[test]
fn two_restores_together_do_not_take_the_key_of_each_other() {
    let (_, copy, code) = copied();
    let home = private_folder();
    let entry = Rc::<RefCell<Option<Vec<u8>>>>::default();
    let second_target = private_folder().join("memory.db");
    let second = {
        let (home, copy, target) = (home.clone(), copy.clone(), second_target.clone());
        let (entry, code) = (entry.clone(), Code::parse(&code.groups()).unwrap());
        move || {
            let vault = TestVault {
                entry: entry.clone(),
                ..TestVault::default()
            };
            restore_in(&home, &copy, &target, &vault, NAME, Some(&code))
        }
    };
    let answer = Rc::new(RefCell::new(None));
    let vault = {
        let answer = answer.clone();
        TestVault {
            entry,
            ..TestVault::acting(move || {
                *answer.borrow_mut() = Some(second());
                Err(VaultError::Unavailable)
            })
        }
    };
    let first_target = private_folder().join("memory.db");
    let first = restore_in(&home, &copy, &first_target, &vault, NAME, Some(&code));
    let expected = RecoveryError::Vault(VaultError::Unavailable);
    assert_eq!(first.unwrap_err(), CopyError::Recovery(expected));
    let busy = CopyError::Memory(MemoryError::Storage(StorageError::Busy));
    assert_eq!(answer.take().unwrap().unwrap_err(), busy);
    assert!(!first_target.exists() && !second_target.exists() && vault.key().is_none());

    // The first one is over, so the second one has the entry.
    let vault = TestVault::default();
    let restored = restore_in(&home, &copy, &second_target, &vault, NAME, Some(&code));
    assert!(restored.unwrap().key_stored);
}

/// Has the key only the first time it is asked.
#[derive(Default)]
struct Forgets(Cell<bool>);

impl Vault for Forgets {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        panic!("stored")
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        let key = (!self.0.replace(true)).then(|| Secret::new(KEY.to_vec()));
        key.transpose()
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        panic!("removed")
    }
}

/// The lock is shared by then, so another restore could store it at the same time.
#[test]
fn a_key_that_left_the_vault_during_the_restore_is_not_stored_again() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    let target = folder.join("memory.db");
    let result = restore(&copy, &target, &Forgets::default(), NAME, Some(&code));
    let expected = CopyError::Recovery(RecoveryError::NoKey);
    assert_eq!(result.unwrap_err(), expected);
    assert!(names(&folder).is_empty());
}

const HELPER: &str = "ADS_MEMORY_TEST_NEW_CODE";

#[test]
#[ignore = "runs as a child of a_process_that_ends_between_the_steps_changes_nothing"]
fn process_that_makes_a_code() {
    let Ok(path) = std::env::var(HELPER) else {
        return;
    };
    let store = open(Path::new(&path));
    let _new = made(&store);
    // Without closing the store.
    std::process::exit(0);
}

fn make_in_a_process_that_ends(path: &Path) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "process_that_makes_a_code", "--ignored"])
        .env(HELPER, path)
        .status();
    assert!(status.unwrap().success());
}

#[test]
fn a_process_that_ends_between_the_steps_changes_nothing() {
    let (store, path) = new_store();
    drop(store);
    let policy = required(&private_folder());
    make_in_a_process_that_ends(&path);
    let mut store = open(&path);
    assert!(!store.has_recovery_code().unwrap());
    let refused = store.backup(&policy, PROFILE, None, NOW).unwrap_err();
    assert_eq!(refused, CopyError::CodeRequired);

    let previous = new_code(&mut store);
    drop(store);
    make_in_a_process_that_ends(&path);
    let store = open(&path);
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let target = private_folder().join("memory.db");
    let vault = TestVault::default();
    restore(&copy, &target, &vault, NAME, Some(&previous)).unwrap();
}

#[test]
fn a_wrong_code_typed_back_changes_nothing() {
    let mut store = new_store().0;
    let policy = required(&private_folder());
    let new = made(&store);
    let other = Code::parse(&made(&store).groups()).unwrap();
    let foreign = new_code(&mut new_store().0);
    for typed in [&other, &foreign] {
        let refused = store.confirm_recovery_code(&new, typed).unwrap_err();
        assert_eq!(refused, RecoveryError::NotConfirmed);
        assert!(!store.has_recovery_code().unwrap());
        let refused = store.backup(&policy, PROFILE, None, NOW).unwrap_err();
        assert_eq!(refused, CopyError::CodeRequired);
    }
    // The owner may type it again.
    let first = Code::parse(&new.groups()).unwrap();
    store.confirm_recovery_code(&new, &first).unwrap();

    let next = made(&store);
    let refused = store.confirm_recovery_code(&next, &first).unwrap_err();
    assert_eq!(refused, RecoveryError::NotConfirmed);
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let target = private_folder().join("memory.db");
    restore(&copy, &target, &TestVault::default(), NAME, Some(&first)).unwrap();
    self::refused(
        &copy,
        &Code::parse(&next.groups()).unwrap(),
        RecoveryError::WrongCode,
    );
}

#[test]
fn a_confirmation_cannot_be_repeated_to_bring_back_a_replaced_code() {
    let mut store = new_store().0;
    let new = made(&store);
    let replaced = Code::parse(&new.groups()).unwrap();
    store.confirm_recovery_code(&new, &replaced).unwrap();
    let current = new_code(&mut store);

    let repeated = store.confirm_recovery_code(&new, &replaced);
    assert_eq!(repeated, Err(RecoveryError::AlreadyConfirmed));
    let policy = required(&private_folder());
    let copy = store.backup(&policy, PROFILE, None, NOW).unwrap().path;
    let target = private_folder().join("memory.db");
    restore(&copy, &target, &TestVault::default(), NAME, Some(&current)).unwrap();
    refused(&copy, &replaced, RecoveryError::WrongCode);
}

/// Before the two steps, a code was stored as soon as it was made, in a record without the mark.
#[test]
fn a_code_stored_without_confirmation_does_not_count_as_one() {
    const UNMARK: &str = "UPDATE recovery SET sealed = substr(sealed, 2)";
    let (store, copy, code) = copied();
    let path = private_folder().join("memory.db");
    restore(&copy, &path, &TestVault::with(&KEY), NAME, None).unwrap();
    drop(store);
    change(&path, UNMARK);
    change(&copy, UNMARK);

    let mut store = open(&path);
    assert!(!store.has_recovery_code().unwrap());
    let policy = required(&private_folder());
    let refused = store.backup(&policy, PROFILE, None, NOW).unwrap_err();
    assert_eq!(refused, CopyError::CodeRequired);
    // An old copy still opens with the code it was made with.
    let target = private_folder().join("memory.db");
    restore(&copy, &target, &TestVault::default(), NAME, Some(&code)).unwrap();

    new_code(&mut store);
    store.backup(&policy, PROFILE, None, NOW).unwrap();
}

#[test]
fn a_new_code_is_confirmed_only_in_its_own_store() {
    let new = made(&new_store().0);
    let typed = Code::parse(&new.groups()).unwrap();
    let mut other = new_store().0;
    let refused = other.confirm_recovery_code(&new, &typed).unwrap_err();
    assert_eq!(refused, RecoveryError::OtherStore);
    assert!(!other.has_recovery_code().unwrap());
    assert_eq!(format!("{new:?}"), "NewCode { .. }");
}

#[cfg(unix)]
#[test]
fn a_target_folder_that_is_not_text_is_refused_and_not_created() {
    use std::os::unix::ffi::OsStrExt;
    let folder = private_folder();
    let target = folder.join(std::ffi::OsStr::from_bytes(b"new-\xff"));
    let target = target.join("memory.db");
    let no_copy = folder.join("absent.db");
    let refused = restore(&no_copy, &target, &Untouched, NAME, None);
    assert_eq!(refused.unwrap_err(), MemoryError::InvalidPath.into());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

    let (_, copy, code) = copied();
    let vault = TestVault::default();
    let refused = restore(&copy, &target, &vault, NAME, Some(&code));
    assert_eq!(refused.unwrap_err(), MemoryError::InvalidPath.into());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
}

/// Its name proves nothing: only the temporary file of the run itself is removed.
#[test]
fn a_neighbor_with_a_temporary_name_stays_after_a_restore() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    let target = folder.join("memory.db");
    let neighbor = old_neighbor(&folder, "memory.db");
    for expected in [Ok(()), Err(CopyError::Exists)] {
        let vault = TestVault::default();
        let done = restore(&copy, &target, &vault, NAME, Some(&code));
        assert_eq!(done.map(drop), expected);
        assert_eq!(fs::read(&neighbor).ok().as_deref(), Some(&b"mine"[..]));
        assert_eq!(names(&folder).len(), 2);
    }
}

/// The structure of each copy is sound; only reading the event finds the change.
#[test]
fn a_copy_with_an_event_that_cannot_be_read_is_damaged() {
    let (_, copy, code) = copied();
    let whole = fs::read(&copy).unwrap();
    for sql in [
        "UPDATE event SET size = size + 1 WHERE id = 'a'",
        "UPDATE event SET time_ms = time_ms + 1 WHERE id = 'a'",
        "UPDATE event SET body = title WHERE id = 'a'",
    ] {
        fs::write(&copy, &whole).unwrap();
        change(&copy, sql);
        let (vault, folder) = (TestVault::default(), private_folder());
        let target = folder.join("memory.db");
        let done = restore(&copy, &target, &vault, NAME, Some(&code));
        assert_eq!(done.map(drop), Err(CopyError::Damaged), "{sql}");
        assert!(names(&folder).is_empty(), "{sql}");
        assert_eq!((vault.key(), vault.stores.get()), (None, 0), "{sql}");
    }
}

/// `file_name` drops the end, so the file would not have the name that was given.
#[test]
fn a_target_written_as_a_folder_is_refused_for_a_restore_and_a_store() {
    let (_, copy, code) = copied();
    let folder = private_folder();
    for end in ["/", "//", "/."] {
        let mut target = folder.join("memory.db").into_os_string();
        target.push(end);
        let target = Path::new(&target);
        let vault = TestVault::default();
        let done = restore(&copy, target, &vault, NAME, Some(&code));
        assert_eq!(done.map(drop), Err(MemoryError::InvalidPath.into()));
        let opened = try_open(target).map(drop);
        assert_eq!(opened, Err(MemoryError::InvalidPath), "{end}");
        assert!(names(&folder).is_empty() && vault.key().is_none());
    }
}
