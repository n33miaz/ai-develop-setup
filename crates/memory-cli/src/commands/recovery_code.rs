//! Makes a recovery code, shows it once and confirms it when it is typed back.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind, IsTerminal, Read, Write};

use ads_core::vault::SecretName;
use ads_memory::recovery::{Code, NewCode, RecoveryError};
use ads_memory::store::{MemoryError, Store};
use ads_storage::StorageError;
use zeroize::Zeroizing;

use super::{Args, Create, DONE, FAILED, REFUSED, Report, failure, open_with, share_key};
use crate::hook::Setup;

const USAGE: &str = "recovery-code";
/// More than a code with any usual spacing. A longer line is a wrong text.
const MAX_TYPED_BYTES: usize = 256;

pub fn answer(setup: &Setup<'_>, args: &[OsString], _: i64) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    if args.json {
        return Err(args.bad("unknown argument"));
    }
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        let reason = "the recovery code is shown and read only in a terminal, without redirecting \
            the input or the output; nothing was created";
        return Err(failure(REFUSED, reason));
    }
    let mut input = unbuffered_input().map_err(terminal)?;
    create(setup, &mut input, &mut io::stdout().lock())
}

/// The standard input without the buffer of `io::stdin`, which would keep what was typed.
fn unbuffered_input() -> io::Result<File> {
    #[cfg(unix)]
    let owned = std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned();
    #[cfg(windows)]
    let owned = std::os::windows::io::AsHandle::as_handle(&io::stdin()).try_clone_to_owned();
    owned.map(File::from)
}

fn terminal(_: io::Error) -> Report {
    failure(
        FAILED,
        "the terminal cannot be used, so no new recovery code was confirmed",
    )
}

/// The dialog, for a caller that knows that both ends are a terminal.
pub fn create(
    setup: &Setup<'_>,
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> Result<Report, Report> {
    let mut memory = open_with(setup, Create::WhenOn)?;
    let new = {
        let _lock = share_key(&memory.home)?;
        let name = SecretName::MemoryKey;
        memory.store.create_recovery_code(setup.vault, name)
    };
    let new = new.map_err(|error| failure(FAILED, error))?;
    let replaces = memory.store.has_recovery_code()?;
    show(&new, replaces, output).map_err(terminal)?;
    confirm(&mut memory.store, &new, input, output)
}

fn show(new: &NewCode, replaces: bool, output: &mut dyn Write) -> io::Result<()> {
    if replaces {
        output.write_all(
            b"This store already has a recovery code. The new one replaces it once you confirm \
              it.\nKeep the old one for as long as the backup copies made with it.\n\n",
        )?;
    }
    output.write_all(b"The recovery code, shown only now:\n\n")?;
    // The whole line at once, so that it does not stay in the buffer of the output.
    let groups = new.groups();
    let mut line = Zeroizing::new(String::with_capacity(groups.len() + 1));
    line.push_str(&groups);
    line.push('\n');
    output.write_all(line.as_bytes())?;
    output.write_all(b"\nWrite it down and keep it away from this computer.\n")
}

/// Asks until the right code is typed, or nothing is.
fn confirm(
    store: &mut Store,
    new: &NewCode,
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> Result<Report, Report> {
    loop {
        let ask = output.write_all(b"\nType it to confirm, or only Enter to leave: ");
        ask.and_then(|()| output.flush()).map_err(terminal)?;
        let typed = typed_line(input).map_err(terminal)?;
        if typed
            .as_ref()
            .is_some_and(|line| line.trim_ascii().is_empty())
        {
            let reason = "no code was typed, so the new one was not confirmed; nothing was changed";
            return Err(failure(REFUSED, reason));
        }
        let text = typed.as_ref().and_then(|line| str::from_utf8(line).ok());
        let confirmed = text
            .ok_or(RecoveryError::Mistyped)
            .and_then(Code::parse)
            .and_then(|typed| store.confirm_recovery_code(new, &typed));
        let again = match confirmed {
            Ok(()) => break,
            Err(error @ (RecoveryError::Mistyped | RecoveryError::NotConfirmed)) => error,
            // A hook has it for a moment, and the code would be lost.
            Err(error @ RecoveryError::Memory(MemoryError::Storage(StorageError::Busy))) => error,
            Err(error) => return Err(failure(FAILED, error)),
        };
        writeln!(output, "{again}. Try again.").map_err(terminal)?;
    }
    let text = "The recovery code is confirmed. The next backup copies open with it.".to_owned();
    Ok(Report { code: DONE, text })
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
