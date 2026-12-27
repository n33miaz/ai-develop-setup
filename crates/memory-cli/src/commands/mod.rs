//! The commands the owner runs.

pub mod backup;
pub mod delete;
pub mod export;
pub mod health;
pub mod import;
pub mod prune;
pub mod recovery_code;
pub mod restore;
pub mod search;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ads_core::memory_layers::{BackupError, CaptureEvent, MemoryLayersPolicy};
use ads_memory::backup::CopyError;
use ads_memory::lock::{self, KEY_LOCK};
use ads_memory::recovery::{Code, RecoveryError};
use ads_memory::store::{Filter, MemoryError, Store};
use ads_private_dir::{ControlDir, LeftName};
use serde::Deserialize;
use serde::de::value::{Error, StrDeserializer};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::hook::{
    FOLDER_REFUSED, MemoryKey, NoKey, Recorder, Setup, folder_rule, policy, recorder, store_path,
    user_home,
};
use crate::spool;

/// Version of the `--json` output. It changes when a field is removed or changes its meaning.
pub const JSON_VERSION: u32 = 1;

pub const DONE: u8 = 0;
pub const REFUSED: u8 = 1;
pub const BAD_ARGUMENT: u8 = 2;
/// The store, the vault or the policy cannot be used.
pub const FAILED: u8 = 3;

/// The exit code and the text: on the standard output, or on the standard error for an `Err`,
/// which never repeats what was typed or stored.
#[derive(Debug)]
pub struct Report {
    pub code: u8,
    pub text: String,
}

pub(crate) fn failure(code: u8, text: impl ToString) -> Report {
    let text = text.to_string();
    Report { code, text }
}

impl From<MemoryError> for Report {
    fn from(error: MemoryError) -> Self {
        let code = match error {
            MemoryError::InvalidPath | MemoryError::InvalidField(_) => BAD_ARGUMENT,
            MemoryError::CodeRefused
            | MemoryError::NotPrivate
            | MemoryError::NetworkPath
            | MemoryError::Reserved
            | MemoryError::NoHardLink => REFUSED,
            _ => FAILED,
        };
        failure(code, error)
    }
}

/// A command with its arguments and the time, in milliseconds since 1970.
type Command = fn(&Setup<'_>, &[OsString], i64) -> Result<Report, Report>;

/// Runs a command for the current user and prints its report.
pub fn run(command: Command, args: &[OsString]) -> ExitCode {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let now_ms = since.unwrap_or_default().as_millis() as i64;
    let vault = &ads_adapter_vault::OsVault;
    let report = user_home()
        .ok_or_else(|| failure(FAILED, "the environment names no data folder"))
        .and_then(|home| command(&Setup { home: &home, vault }, args, now_ms));
    let (printed, code) = match report {
        Ok(Report { code, text }) => (writeln!(io::stdout(), "{text}"), code),
        Err(Report { code, text }) => (writeln!(io::stderr(), "ads-memory: {text}"), code),
    };
    // Whoever reads the output may close it early.
    ExitCode::from(if printed.is_ok() { code } else { FAILED })
}

struct Args {
    /// The name of the command and every argument it takes.
    usage: &'static str,
    words: Vec<String>,
    values: BTreeMap<String, String>,
    json: bool,
    /// `--code`: the recovery code is asked for.
    code: bool,
}

impl Args {
    /// Accepts what `usage` names: options with a value, `--json`, `--code` and
    /// words: any number for `<word>...`, one for `<copy>`.
    fn parse(usage: &'static str, args: &[OsString]) -> Result<Self, Report> {
        let mut parsed = Self {
            usage,
            words: Vec::new(),
            values: BTreeMap::new(),
            json: false,
            code: false,
        };
        let mut args = args.iter().map(|arg| arg.to_str().unwrap_or("--"));
        let named = |arg| {
            usage
                .split([' ', '[', ']', '(', ')'])
                .any(|name| name == arg)
        };
        while let Some(arg) = args.next() {
            let takes_word = named("<word>...") || named("<copy>") && parsed.words.is_empty();
            match arg {
                "--json" => parsed.json = true,
                "--code" if named(arg) => parsed.code = true,
                _ if !arg.starts_with("--") && takes_word => parsed.words.push(arg.into()),
                _ if !arg.starts_with("--") || !named(arg) => {
                    return Err(parsed.bad("unknown argument"));
                }
                _ => {
                    let value = args.next().filter(|value| !value.starts_with("--"));
                    let value = value.ok_or_else(|| parsed.bad("an option has no value"))?;
                    if parsed.values.insert(arg.into(), value.into()).is_some() {
                        return Err(parsed.bad("an option is repeated"));
                    }
                }
            }
        }
        Ok(parsed)
    }

    fn bad(&self, reason: &str) -> Report {
        let usage = self.usage;
        failure(BAD_ARGUMENT, format!("{reason}\nusage: ads-memory {usage}"))
    }

    fn get(&self, name: &str) -> Option<String> {
        self.values.get(name).cloned()
    }

    /// The value of an option after `read`, which gives `None` for one it does not accept.
    fn read<T>(&self, name: &str, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>, Report> {
        let invalid = || self.bad(&format!("invalid {name}"));
        let value = self.values.get(name);
        value.map(|text| read(text).ok_or_else(invalid)).transpose()
    }

    fn absolute_path(&self, name: &str) -> Result<Option<PathBuf>, Report> {
        self.read(name, |path| {
            Some(PathBuf::from(path)).filter(|path| path.is_absolute())
        })
    }

    /// The filter of the options, but the folder: only the store knows its project.
    fn filter(&self) -> Result<Filter, Report> {
        let kind = |text: &str| CaptureEvent::deserialize(StrDeserializer::<Error>::new(text)).ok();
        Ok(Filter {
            session: self.get("--session"),
            tool: self.get("--tool"),
            kind: self.read("--kind", kind)?,
            from_ms: self.read("--from", parse_time)?,
            until_ms: self.read("--until", parse_time)?,
            ..Filter::default()
        })
    }

    /// The text or, with `--json`, the fields; both with the events that still wait.
    fn done(&self, mut text: String, mut fields: Value, waiting: Option<usize>) -> Report {
        text += &waiting_note(waiting);
        fields["waiting"] = waiting.into();
        fields["version"] = JSON_VERSION.into();
        fields["command"] = self.usage.split(' ').next().into();
        let text = if self.json { fields.to_string() } else { text };
        Report { code: DONE, text }
    }
}

/// What to say of events that the answer may not have. `None`: their folder cannot be read.
fn waiting_note(waiting: Option<usize>) -> String {
    match waiting {
        Some(0) => String::new(),
        // A hook may store them before the records are read.
        Some(events) => format!(
            "\n{events} events were waiting to be stored before the records were read and may \
             not be included."
        ),
        None => "\nEvents may wait to be stored; they may not be included.".to_owned(),
    }
}

/// Where to look when an entry of the waiting folder can never be stored, which no count tells.
fn blocked_note(home: &ControlDir) -> Option<String> {
    spool::blocked(home).map(|folder| {
        format!(
            "the folder {} or something in it is not a private file of your account and can never \
             be opened: look at it, correct or remove it",
            folder.display()
        )
    })
}

/// The first whole millisecond that is not before a date, which starts at midnight UTC, or an
/// RFC 3339 time. Events have whole milliseconds, so as a bound it selects the same ones.
fn parse_time(text: &str) -> Option<i64> {
    // The parser would cut the digits after the ninth in silence.
    let fraction = text.split_once('.').map_or("", |(_, rest)| rest);
    if fraction.bytes().take_while(u8::is_ascii_digit).count() > 9 {
        return None;
    }
    let parse = |text: &str| OffsetDateTime::parse(text, &Rfc3339).ok();
    let time = parse(text).or_else(|| parse(&format!("{text}T00:00:00Z")))?;
    let nanos = time.unix_timestamp_nanos();
    i64::try_from((nanos + 999_999).div_euclid(1_000_000)).ok()
}

/// The open store with what else a command needs.
struct Memory {
    home: ControlDir,
    key: MemoryKey,
    policy: Arc<MemoryLayersPolicy>,
    store: Store,
    /// Counted before the store was read.
    waiting: Option<usize>,
}

/// What is known of the backup copies now, for a removal: how many valid ones this store has,
/// `None` when that is not known, and what it means for the removed records.
fn copies(memory: &Memory) -> (Option<usize>, String) {
    let count = memory.store.count_copies(&memory.policy).ok().flatten();
    let notice = match count {
        Some(0) => "The backup folder has no backup copy of this store, so the removal cannot be \
            undone."
            .to_owned(),
        Some(count) => format!(
            "{count} backup copies of this store exist and may still have these records until \
             they rotate out."
        ),
        None => "The backup copies of this store could not be counted, so the removal may be \
            impossible to undo."
            .to_owned(),
    };
    (count, notice)
}

/// What to do when the recorder waits for a recovery code.
const CODE_ADVICE: &str = "the recorder waits for a recovery code, which \
    `ads-memory recovery-code` makes";

/// What to do when events wait that a key for the empty vault would not open.
const QUEUE_ADVICE: &str = "the recorder would remove them, so the key was not put into the vault \
    and nothing was made: restore a copy of the store they belong to or, to give them up, move \
    what is in the folder memory-spool of the data folder away, and repeat the command";

/// More than a code with any usual spacing. A longer line is a wrong text.
const MAX_TYPED_BYTES: usize = 256;

/// Asks once for a recovery code. `None` when nothing was typed; a line over the limit is
/// `Mistyped`, as any other text that is no code.
fn ask_code(
    question: &str,
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> io::Result<Option<Result<Code, RecoveryError>>> {
    output.write_all(question.as_bytes())?;
    output.flush()?;
    let typed = typed_line(input)?;
    if typed
        .as_ref()
        .is_some_and(|line| line.trim_ascii().is_empty())
    {
        return Ok(None);
    }
    let text = typed.as_ref().and_then(|line| str::from_utf8(line).ok());
    Ok(Some(
        text.ok_or(RecoveryError::Mistyped).and_then(Code::parse),
    ))
}

/// The standard input without the buffer of `io::stdin`, which would keep what was typed.
fn unbuffered_input() -> io::Result<File> {
    #[cfg(unix)]
    let owned = std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned();
    #[cfg(windows)]
    let owned = std::os::windows::io::AsHandle::as_handle(&io::stdin()).try_clone_to_owned();
    owned.map(File::from)
}

/// One line without its ending, or what comes before the end of the input; `None` when it is over
/// the limit, so that what is left of it is taken neither for a code nor for no text. Read byte by
/// byte into a buffer of full size, so that no copy is left behind.
fn typed_line(input: &mut dyn Read) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let mut line = Zeroizing::new(Vec::with_capacity(MAX_TYPED_BYTES + 1));
    let mut byte = Zeroizing::new([0]);
    let mut whole = true;
    loop {
        match input.read(&mut *byte) {
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' => {
                line.pop_if(|last| *last == b'\r');
                break;
            }
            Ok(_) if line.len() <= MAX_TYPED_BYTES => line.push(byte[0]),
            Ok(_) => whole = false,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    whole &= line.len() <= MAX_TYPED_BYTES;
    Ok(whole.then_some(line))
}

/// The answer to an error of a backup or a restore, whose new file is in `folder`. `own` gives the
/// texts that only fit one of the two commands.
fn copy_failure(
    error: CopyError,
    folder: &str,
    own: &dyn Fn(&CopyError) -> Option<Report>,
) -> Report {
    if let Some(report) = own(&error) {
        return report;
    }
    match error {
        CopyError::Memory(error) => error.into(),
        CopyError::CodeRequired => failure(REFUSED, format!("{error}; {CODE_ADVICE}")),
        // As without a profile folder in the environment.
        CopyError::Location(BackupError::ProfileUnknown) => failure(FAILED, error),
        CopyError::Location(_) | CopyError::Exists | CopyError::NoHardLink => {
            failure(REFUSED, error)
        }
        CopyError::KeyNotAdmitted => failure(REFUSED, format!("{error}; {QUEUE_ADVICE}")),
        CopyError::NotUndone(None) => failure(FAILED, error),
        CopyError::NotUndone(Some(_)) | CopyError::BothLeft(..) => {
            failure(FAILED, format!("{error} in {folder}: {REMOVE_IT}"))
        }
        // The code that was typed is not the one that is needed.
        CopyError::Recovery(
            RecoveryError::Mistyped
            | RecoveryError::OtherStore
            | RecoveryError::WrongCode
            | RecoveryError::NoCode,
        ) => failure(REFUSED, error),
        CopyError::Damaged | CopyError::Recovery(_) => failure(FAILED, error),
    }
}

const REMOVE_IT: &str = "nothing removes it later, so remove it yourself";

/// A line on a file that a failed removal left in `folder` under a new name.
fn left_note(name: &LeftName, folder: &str) -> String {
    format!("\nThe file {name} was left in {folder}: {REMOVE_IT}.")
}

/// When a command makes a store that is missing or empty.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Create {
    Never,
    /// When events wait for it and the recorder may write them. The key has to exist.
    ForWaiting,
    /// When the recorder is on, with a key if there is none, as the first hook does.
    WhenOn,
}

/// Opens the store and creates no key. Creates a store only when events wait for it and the
/// recorder may write.
fn open(setup: &Setup<'_>) -> Result<Memory, Report> {
    open_with(setup, Create::ForWaiting)
}

/// Shares the lock of the memory key, to read the key from the vault.
fn share_key(home: &ControlDir) -> Result<File, Report> {
    Ok(lock::share(home, KEY_LOCK).map_err(NoKey::of_lock)?)
}

impl From<NoKey> for Report {
    fn from(reason: NoKey) -> Self {
        let text = match reason {
            NoKey::InUse => "the memory key is in use, try again",
            NoKey::LockFailed => "the lock of the memory key cannot be opened",
            NoKey::Vault => "the vault of the system is not available",
            NoKey::Missing => "the vault has no memory key",
            NoKey::Waiting => {
                let reason = "events wait that a new memory key would not open";
                return failure(FAILED, format!("{reason}; {QUEUE_ADVICE}"));
            }
        };
        failure(FAILED, text)
    }
}

/// The place of the store. One that the policy may not name is an error of the policy.
fn store_place(policy: &MemoryLayersPolicy, home: &ControlDir) -> Result<PathBuf, Report> {
    let refused = |error| failure(FAILED, format!("store.path is not accepted: {error}"));
    store_path(policy, home).map_err(refused)
}

/// The only place where a command opens the store, with the folder rule of the hook. A missing or
/// empty store that `create` does not cover is refused and stays as it is.
fn open_with(setup: &Setup<'_>, create: Create) -> Result<Memory, Report> {
    let fail = |text| move || failure(FAILED, text);
    let nothing = fail("nothing is recorded yet");
    let home = ControlDir::open_user_owned(setup.home, false);
    let home = home.map_err(|error| match error.kind() {
        ErrorKind::NotFound => nothing(),
        _ => failure(FAILED, FOLDER_REFUSED),
    })?;
    let policy = policy(&home, toml::Table::new()).map_err(|text| failure(FAILED, text))?;
    let policy = Arc::new(policy);
    let path = store_place(&policy, &home)?;
    let exists = path.try_exists().ok();
    let exists = exists.ok_or_else(fail("the store cannot be reached"))?;
    let waiting = spool::pending(&home);
    let without_store = recorder(&policy, None)?;
    let creates = match create {
        Create::Never => false,
        Create::ForWaiting => {
            without_store == Recorder::On && waiting.is_some_and(|events| events > 0)
        }
        Create::WhenOn => without_store != Recorder::Off,
    };
    let code_note = match without_store {
        Recorder::NeedsCode => format!("; {CODE_ADVICE}"),
        _ => String::new(),
    };
    if !exists && !creates {
        let Report { code, text } = nothing();
        return Err(failure(code, text + &code_note + &waiting_note(waiting)));
    }
    let lock = share_key(&home)?;
    let key = MemoryKey::entry(setup.vault)?;
    drop(lock);
    let key = match key {
        Some(key) => key,
        None if create == Create::WhenOn && creates => MemoryKey::load(setup.vault, &home, &path)?,
        None => return Err(NoKey::Missing.into()),
    };
    let wait = Duration::from_millis(policy.capture.busy_timeout_ms.into());
    let open = if creates {
        Store::open
    } else {
        Store::open_existing
    };
    let store = open(
        &path,
        Box::new(key.clone()),
        folder_rule(policy.clone()),
        wait,
    );
    let store = store.map_err(|error| match error {
        MemoryError::NoStore => failure(FAILED, format!("{error}{code_note}")),
        _ => failure(FAILED, error),
    })?;
    Ok(Memory {
        home,
        key,
        policy,
        store,
        waiting,
    })
}
