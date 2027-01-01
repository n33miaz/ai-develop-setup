//! `recovery-code` with a reader and a writer in place of the terminal. Every code is made here.

mod support;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};

use ads_core::vault::{Secret, SecretName, Vault, VaultError};
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory_cli::commands::recovery_code::{answer, create};
use ads_memory_cli::commands::{BAD_ARGUMENT, DONE, FAILED, REFUSED, Report};
use ads_memory_cli::hook::{Outcome, POLICY_FILE, Setup};
use support::*;

const QUICK: &str = "[capture]\nbusy_timeout_ms = 20\n";

/// What the terminal shows.
#[derive(Default)]
struct Screen(RefCell<Vec<u8>>);

impl Screen {
    fn text(&self) -> String {
        String::from_utf8(self.0.borrow().clone()).unwrap()
    }
}

impl Write for &Screen {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Types what `reply` gives for the number of the question and the text on the screen.
struct Person<'a, F> {
    screen: &'a Screen,
    reply: F,
    asked: usize,
    typing: VecDeque<u8>,
}

impl<F: FnMut(usize, &str) -> String> Read for Person<'_, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.typing.is_empty() {
            self.typing = (self.reply)(self.asked, &self.screen.text())
                .into_bytes()
                .into();
            self.asked += 1;
        }
        self.typing.read(buffer)
    }
}

/// The answer, everything the terminal showed, and how many times something was asked.
fn talk(
    fixture: &Fixture,
    vault: &dyn Vault,
    reply: impl FnMut(usize, &str) -> String,
) -> (Result<Report, Report>, String, usize) {
    let screen = Screen::default();
    let mut person = Person {
        screen: &screen,
        reply,
        asked: 0,
        typing: VecDeque::new(),
    };
    let setup = Setup {
        home: &fixture.home,
        vault,
    };
    let answer = create(&setup, &mut person, &mut &screen);
    (answer, screen.text(), person.asked)
}

/// The code on the terminal: the only line of groups.
fn code(shown: &str) -> String {
    let is_code = |line: &&str| line.len() > 60 && line.split('-').all(|group| group.len() == 5);
    let codes: Vec<_> = shown.lines().filter(is_code).collect();
    assert_eq!(codes.len(), 1, "{shown}");
    codes[0].to_owned()
}

/// The code with its first character changed, which the check digits find.
fn mistyped(code: &str) -> String {
    let first = if code.starts_with('0') { "1" } else { "0" };
    format!("{first}{}", &code[1..])
}

fn has_code(fixture: &Fixture) -> bool {
    fixture.store().has_recovery_code().unwrap()
}

/// The recorder on and the code required, before any event.
fn new_fixture() -> Fixture {
    let fixture = Fixture::empty();
    fixture.set_policy_with_code("required", &format!("{ISOLATION}{QUICK}"));
    fixture
}

fn sealed(fixture: &Fixture) -> Vec<u8> {
    let store = rusqlite::Connection::open(fixture.database()).unwrap();
    let sql = "SELECT sealed FROM recovery";
    store.query_row(sql, [], |row| row.get(0)).unwrap()
}

#[test]
fn the_first_code_is_shown_once_and_lets_the_recorder_write() {
    let fixture = new_fixture();
    assert_eq!(fixture.hook(&prompt(FOLDER, "early")), Outcome::Ignored);
    let (answer, shown, asked) = talk(&fixture, &fixture.vault, |_, shown| {
        assert!(!has_code(&fixture), "stored before it was typed");
        format!("{}\r\n", code(shown).to_lowercase())
    });
    let answer = answer.unwrap();
    assert_eq!((answer.code, asked), (DONE, 1));
    let code = code(&shown);
    assert_eq!(shown.matches(&code).count(), 1);
    assert!(!answer.text.contains(&code));
    assert!(!shown.contains("already has a recovery code"), "{shown}");
    assert!(has_code(&fixture));
    assert!(holding(&fixture.root, &code).is_empty());
    assert_eq!(fixture.hook(&prompt(FOLDER, "later")), Outcome::Stored);
    assert_eq!(fixture.stored().len(), 1);
}

#[test]
fn a_wrong_text_changes_nothing_and_can_be_typed_again() {
    let fixture = new_fixture();
    let other = Fixture::new(ISOLATION);
    assert_eq!(other.hook(&prompt(FOLDER, "x")), Outcome::Stored);
    let mut another = String::new();
    let (left, ..) = talk(&other, &other.vault, |_, shown| {
        another = code(shown);
        "\n".into()
    });
    assert_eq!(left.unwrap_err().code, REFUSED);

    let (answer, shown, asked) = talk(&fixture, &fixture.vault, |question, shown| {
        assert!(!has_code(&fixture), "question {question}");
        let right = code(shown);
        let line = match question {
            0 => mistyped(&right),
            1 => another.clone(),
            2 => SENTINEL.into(),
            3 => "x".repeat(5000),
            _ => right,
        };
        line + "\n"
    });
    assert_eq!((answer.unwrap().code, asked), (DONE, 5));
    assert!(shown.contains("typing error"), "{shown}");
    assert!(shown.contains("not the new one"), "{shown}");
    // What was typed is not repeated.
    assert!(!shown.contains(&another) && !shown.contains(SENTINEL));
    assert!(has_code(&fixture));
}

#[test]
fn leaving_keeps_the_code_that_was_valid() {
    let fixture = new_fixture();
    for reply in ["", "\n", " \r\n"] {
        let (left, shown, _) = talk(&fixture, &fixture.vault, |_, _| reply.into());
        let left = left.unwrap_err();
        assert_eq!(left.code, REFUSED);
        assert!(!left.text.contains(&code(&shown)));
        assert!(!has_code(&fixture));
    }
    fixture.confirm_code();
    let before = sealed(&fixture);
    for reply in ["", "\n"] {
        let wrong_first = |question, shown: &str| match question {
            0 => mistyped(&code(shown)) + "\n",
            _ => reply.into(),
        };
        let (left, ..) = talk(&fixture, &fixture.vault, wrong_first);
        assert_eq!(left.unwrap_err().code, REFUSED);
        assert_eq!(sealed(&fixture), before);
    }
}

#[test]
fn a_new_code_that_replaces_another_says_so_before_it_is_shown() {
    let fixture = new_fixture();
    let right = |_, shown: &str| code(shown) + "\n";
    talk(&fixture, &fixture.vault, right).0.unwrap();
    let before = sealed(&fixture);
    let (answer, shown, _) = talk(&fixture, &fixture.vault, right);
    assert_eq!(answer.unwrap().code, DONE);
    let told = shown.find("The new one replaces it").unwrap();
    assert!(told < shown.find(&code(&shown)).unwrap());
    assert_ne!(sealed(&fixture), before);

    // One that was never confirmed was not valid.
    fixture.take_the_confirmation_back();
    let (_, shown, _) = talk(&fixture, &fixture.vault, right);
    assert!(!shown.contains("replaces"), "{shown}");
    assert!(has_code(&fixture));
}

/// The code would be lost if a hook that writes for a moment ended the dialog.
#[test]
fn a_busy_store_lets_the_code_be_typed_again() {
    let fixture = new_fixture();
    talk(&fixture, &fixture.vault, |_, _| String::new())
        .0
        .unwrap_err();
    let other = rusqlite::Connection::open(fixture.database()).unwrap();
    let (answer, _, asked) = talk(&fixture, &fixture.vault, |question, shown| {
        let sql = ["BEGIN IMMEDIATE", "ROLLBACK"][question];
        other.execute_batch(sql).unwrap();
        code(shown) + "\n"
    });
    assert_eq!((answer.unwrap().code, asked), (DONE, 2));
}

#[test]
fn a_store_is_made_only_with_the_recorder_on() {
    let fixture = Fixture::empty();
    let off = format!("{ISOLATION}[backup]\nrecovery_code = \"required\"\n");
    fixture.write(POLICY_FILE, off.as_bytes());
    let refused = |fixture: &Fixture| {
        let (answer, shown, asked) = talk(fixture, &fixture.vault, |_, _| unreachable!());
        assert_eq!((answer.unwrap_err().code, asked), (FAILED, 0));
        assert_eq!(shown, "");
        assert!(!fixture.database().exists());
        assert!(fixture.vault.key.lock().unwrap().is_none());
    };
    refused(&fixture);

    // With a store, a code can be made for its copies.
    fixture.set_policy(ISOLATION);
    assert_eq!(fixture.hook(&prompt(FOLDER, "x")), Outcome::Stored);
    fixture.write(POLICY_FILE, off.as_bytes());
    let right = |_, shown: &str| code(shown) + "\n";
    talk(&fixture, &fixture.vault, right).0.unwrap();
    assert!(has_code(&fixture));
}

/// Tells whether the key was read with its lock shared.
struct Locked<'a>(&'a Fixture);

impl Vault for Locked<'_> {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        assert!(lock::share(&self.0.folder(), KEY_LOCK).is_err());
        self.0.vault.store(name, secret)
    }
    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        assert!(lock::hold(&self.0.folder(), KEY_LOCK).is_err());
        self.0.vault.read(name)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("no command removes a key")
    }
}

#[test]
fn the_key_is_locked_while_it_is_used_and_free_while_the_person_types() {
    let fixture = new_fixture();
    let (answer, ..) = talk(&fixture, &Locked(&fixture), |_, shown| {
        lock::hold(&fixture.folder(), KEY_LOCK).unwrap();
        code(shown) + "\n"
    });
    assert_eq!(answer.unwrap().code, DONE);

    let _restoring = lock::hold(&fixture.folder(), KEY_LOCK).unwrap();
    let (answer, shown, _) = talk(&fixture, &fixture.vault, |_, _| unreachable!());
    let refused = answer.unwrap_err();
    assert_eq!((refused.code, &shown[..]), (FAILED, ""));
    assert!(refused.text.contains("in use, try again"));
}

/// A new key would leave what the lost one encrypted out of reach.
#[test]
fn a_lost_key_is_not_replaced() {
    let fixture = new_fixture();
    talk(&fixture, &fixture.vault, |_, _| String::new())
        .0
        .unwrap_err();
    *fixture.vault.key.lock().unwrap() = None;
    let (answer, shown, _) = talk(&fixture, &fixture.vault, |_, _| unreachable!());
    assert_eq!((answer.unwrap_err().code, &shown[..]), (FAILED, ""));
    assert!(fixture.vault.key.lock().unwrap().is_none());
}

/// A longer line loses its end, so what is left of it proves nothing.
#[test]
fn a_line_over_the_limit_is_a_wrong_text() {
    let fixture = new_fixture();
    let spaces = " ".repeat(300);
    let (answer, shown, asked) = talk(&fixture, &fixture.vault, |question, shown| {
        assert!(!has_code(&fixture), "question {question}");
        let right = code(shown);
        let line = match question {
            0 => format!("{spaces}{right}"),
            1 => format!("{right}{spaces}{SENTINEL}"),
            _ => right,
        };
        line + "\n"
    });
    assert_eq!((answer.unwrap().code, asked), (DONE, 3));
    assert_eq!(shown.matches("typing error").count(), 2, "{shown}");
    assert!(has_code(&fixture));
}

/// A vault that has no key and cannot keep one.
struct Full;

impl Vault for Full {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        Ok(None)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("no command removes a key")
    }
}

/// A vault without a key; from the first look at it on, another program shares the lock.
struct Shared<'a>(&'a Fixture, RefCell<Option<File>>);

impl Vault for Shared<'_> {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        unreachable!("the lock is not free")
    }
    fn read(&self, _: SecretName) -> Result<Option<Secret>, VaultError> {
        let lock = lock::share(&self.0.folder(), KEY_LOCK).unwrap();
        self.1.borrow_mut().get_or_insert(lock);
        Ok(None)
    }
    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        unreachable!("no command removes a key")
    }
}

#[test]
fn the_reason_why_a_key_was_not_made_is_told() {
    let fixture = new_fixture();
    let shared = Shared(&fixture, RefCell::default());
    for (vault, reason) in [
        (&Full as &dyn Vault, "vault of the system is not available"),
        (&shared, "memory key is in use, try again"),
    ] {
        let (answer, shown, _) = talk(&fixture, vault, |_, _| unreachable!());
        let refused = answer.unwrap_err();
        assert_eq!((refused.code, &shown[..]), (FAILED, ""));
        assert!(refused.text.contains(reason), "{}", refused.text);
        assert!(!fixture.database().exists());
    }
}

/// Neither a code nor `--json` is an argument.
#[test]
fn it_takes_no_argument_and_does_not_repeat_it() {
    let fixture = new_fixture();
    let setup = Setup {
        home: &fixture.home,
        vault: &fixture.vault,
    };
    for args in [&["--json"][..], &[SENTINEL], &["--code", SENTINEL]] {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let refused = answer(&setup, &args, 0).unwrap_err();
        assert_eq!(refused.code, BAD_ARGUMENT);
        assert!(refused.text.contains("usage: ads-memory recovery-code"));
        assert!(!refused.text.contains(SENTINEL));
    }
    assert!(!fixture.database().exists());
}

/// The limit is of the text: neither ending of the line counts.
#[test]
fn a_line_of_the_limit_is_read_with_both_endings() {
    for ending in ["\n", "\r\n"] {
        let fixture = new_fixture();
        let (answer, _, asked) = talk(&fixture, &fixture.vault, |question, shown| {
            match question {
                0 => format!("{:257}{ending}", code(shown)),
                1 => format!("{:256}{ending}", code(shown)),
                // Leaves.
                _ => ending.into(),
            }
        });
        let code = answer.unwrap_or_else(|refused| refused).code;
        assert_eq!((code, asked), (DONE, 2), "{ending:?}");
    }
}

#[test]
fn a_new_key_is_not_made_while_events_of_another_wait() {
    let fixture = new_fixture();
    let spool = fixture.home.join(ads_memory_cli::spool::FOLDER);
    let spool = ads_private_dir::ControlDir::open_user_owned(&spool, true).unwrap();
    spool.publish(&"a".repeat(32), b"of a lost key").unwrap();
    let (answer, shown, _) = talk(&fixture, &fixture.vault, |_, _| unreachable!());
    let refused = answer.unwrap_err();
    assert_eq!((refused.code, &shown[..]), (FAILED, ""));
    assert!(refused.text.contains("memory-spool"), "{}", refused.text);
    assert!(fixture.vault.key.lock().unwrap().is_none());
    assert!(!fixture.database().exists() && fixture.spooled().len() == 1);
}
