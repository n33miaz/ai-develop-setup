//! Restores a backup copy.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;

use ads_core::vault::SecretName;
use ads_memory::backup::{self, CopyError, KeyEntry};
use ads_memory::recovery::{Code, RecoveryError};
use ads_memory::store::MemoryError;
use ads_private_dir::{ControlDir, Identity};
use ads_storage::StorageError;
use serde_json::json;

use super::{
    Args, FAILED, REFUSED, Report, ask_code, copy_failure, failure, left_note, store_place,
    unbuffered_input,
};
use crate::hook::{FOLDER_REFUSED, MemoryKey, NoKey, Setup, policy};
use crate::spool;

const USAGE: &str = "restore <copy> [--to <new file>] [--code] [--json]";
const FOLDER: &str = "the folder of the new store";

pub fn answer(setup: &Setup<'_>, args: &[OsString], _: i64) -> Result<Report, Report> {
    restore(setup, args, || {
        // The question goes to the standard error, so that `--json` can be redirected.
        if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
            let reason = "the recovery code is typed only in a terminal, without redirecting the \
                input or the error output; nothing was restored";
            return Err(failure(REFUSED, reason));
        }
        let mut input = unbuffered_input().map_err(terminal)?;
        type_code(&mut input, &mut io::stderr().lock())
    })
}

fn terminal(_: io::Error) -> Report {
    failure(
        FAILED,
        "the terminal cannot be used, so nothing was restored",
    )
}

/// Asks until the text is a code, or nothing is typed. Whether it opens the copy is not known yet.
pub fn type_code(input: &mut dyn Read, output: &mut dyn Write) -> Result<Code, Report> {
    let ask = "Type the recovery code of the copy, or only Enter to leave: ";
    loop {
        match ask_code(ask, input, output).map_err(terminal)? {
            Some(Ok(code)) => return Ok(code),
            Some(Err(error)) => writeln!(output, "{error}. Try again.").map_err(terminal)?,
            None => {
                let reason = "no code was typed; nothing was restored";
                return Err(failure(REFUSED, reason));
            }
        }
    }
}

/// The command, for a caller that says how the code is typed when it is needed.
pub fn restore(
    setup: &Setup<'_>,
    args: &[OsString],
    code: impl FnOnce() -> Result<Code, Report>,
) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    let [copy] = args.words.as_slice() else {
        return Err(args.bad("the copy is missing"));
    };
    let target = args.absolute_path("--to")?;
    let home = private_folder(setup.home)?;
    let policy = policy(&home, toml::Table::new()).map_err(|text| failure(FAILED, text))?;
    let target = target.map_or_else(|| store_place(&policy, &home), Ok)?;
    let name = SecretName::MemoryKey;
    // Only to know whether to ask: the library reads the key again and judges it.
    let has_key = || setup.vault.read(name).map(|key| key.is_some());
    let asks = args.code || !has_key().map_err(|_| NoKey::Vault)?;
    let code = asks.then(code).transpose()?;
    let entry = KeyEntry {
        vault: setup.vault,
        name,
        key_id: &name.as_str(),
        admits: &|key| MemoryKey::of(key).is_some_and(|key| spool::admits(&home, &key)),
    };
    let waiting = spool::pending(&home);
    let restored = backup::restore(&home, Path::new(copy), &target, &entry, code.as_ref());
    let restored = restored.map_err(report)?;
    let path = restored.path.display().to_string();
    let key = if restored.key_stored {
        "The memory key was put into the vault."
    } else {
        "The vault already had the memory key."
    };
    let mut text = format!(
        "Restored store: {path}\n{} events in it. {key}\n\
         Events that were deleted after the copy was made are there again.",
        restored.events
    );
    if restored.flush_failed {
        text += "\nThe store can be used, but the system did not confirm yet that it is on the disk: \
            keep the copy, and look for the store again after the next start of the computer.";
    }
    if let Some(name) = &restored.left {
        text += &left_note(name, FOLDER);
    }
    let fields = json!({
        "path": path,
        "events": restored.events,
        "key_stored": restored.key_stored,
        "deleted_after_copy_restored": true,
        "flush_failed": restored.flush_failed,
        "left": restored.left.as_slice(),
    });
    Ok(args.done(text, fields, waiting))
}

/// The private folder of the user, created when it is missing, as on a new computer.
fn private_folder(home: &Path) -> Result<ControlDir, Report> {
    let refused = |_| failure(FAILED, FOLDER_REFUSED);
    // Otherwise the folder would belong to another account and be refused from then on.
    if !Identity::current().map_err(refused)?.creates_as_user() {
        return Err(MemoryError::ElevatedSession.into());
    }
    ControlDir::open_user_owned(home, true).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => failure(FAILED, "the folder above the data folder is missing"),
        _ => refused(error),
    })
}

fn report(error: CopyError) -> Report {
    copy_failure(error, FOLDER, &|error| {
        let (code, advice) = match error {
            CopyError::Memory(MemoryError::Storage(StorageError::Io | StorageError::CantOpen)) => (
                FAILED,
                "check the disk, that the copy exists, and that the folder above the one of the \
                 new store exists",
            ),
            CopyError::Memory(MemoryError::WrongKey) => (
                FAILED,
                "the copy is of a store with another memory key; the one in the vault was not \
                 replaced",
            ),
            CopyError::Exists => (
                REFUSED,
                "move it away, with any -wal, -shm or -journal file beside it, or restore to \
                 another file with --to",
            ),
            CopyError::Recovery(RecoveryError::NoKey) => (
                FAILED,
                "repeat the command, which then asks for the recovery code",
            ),
            CopyError::NotUndone(None) => {
                let text = format!(
                    "the restore failed, and a new file in {FOLDER} or the memory key in the \
                     vault could not be removed: move the new file away, if there is one, and \
                     repeat the command, which accepts that key"
                );
                return Some(failure(FAILED, text));
            }
            _ => return None,
        };
        Some(failure(code, format!("{error}; {advice}")))
    })
}

#[cfg(test)]
mod tests {
    use ads_core::memory_layers::BackupError;
    use ads_core::vault::VaultError;

    use super::*;
    use crate::commands::BAD_ARGUMENT;

    #[test]
    fn every_error_of_the_library_has_a_text_and_the_code_of_its_kind() {
        let memory = CopyError::Memory;
        let recovery = CopyError::Recovery;
        for (error, code, part) in [
            (CopyError::Damaged, FAILED, "damaged"),
            (CopyError::OtherKeyName, FAILED, "another name"),
            (CopyError::Exists, REFUSED, "--to"),
            (CopyError::NoHardLink, REFUSED, "hard links"),
            (CopyError::KeyNotAdmitted, REFUSED, "memory-spool"),
            (memory(MemoryError::Reserved), REFUSED, "private folder"),
            (CopyError::NotUndone(None), FAILED, "could not be removed"),
            (CopyError::CodeRequired, REFUSED, "recovery code"),
            (
                CopyError::Location(BackupError::NotAbsolute),
                REFUSED,
                "backup.directory",
            ),
            (memory(MemoryError::WrongKey), FAILED, "another memory key"),
            (memory(MemoryError::InvalidPath), BAD_ARGUMENT, "absolute"),
            (memory(MemoryError::NetworkPath), REFUSED, "local drive"),
            (memory(MemoryError::NotPrivate), REFUSED, "only your"),
            (memory(MemoryError::ElevatedSession), FAILED, "elevated"),
            (memory(StorageError::Busy.into()), FAILED, "Busy"),
            (memory(StorageError::Io.into()), FAILED, "check the disk"),
            (memory(StorageError::CantOpen.into()), FAILED, "copy exists"),
            (recovery(RecoveryError::Mistyped), REFUSED, "typing error"),
            (recovery(RecoveryError::OtherStore), REFUSED, "another"),
            (recovery(RecoveryError::WrongCode), REFUSED, "not open"),
            (recovery(RecoveryError::NoCode), REFUSED, "no recovery code"),
            (recovery(RecoveryError::NoKey), FAILED, "repeat the command"),
            (recovery(RecoveryError::OtherKey), FAILED, "not replaced"),
            (
                recovery(RecoveryError::Vault(VaultError::Unavailable)),
                FAILED,
                "memory: ",
            ),
        ] {
            let Report { code: found, text } = report(error);
            assert_eq!(found, code, "{text}");
            assert!(text.contains(part), "{text}");
        }
    }
}
