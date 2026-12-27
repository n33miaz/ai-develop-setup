//! Makes a backup copy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ads_core::memory_layers::BackupError;
use ads_memory::backup::CopyError;
use ads_memory::store::MemoryError;
use ads_storage::StorageError;
use serde_json::json;

use super::{Args, CODE_ADVICE, Create, FAILED, REFUSED, Report, failure, open_with};
use crate::hook::Setup;

const USAGE: &str = "backup [--json]";
const REMOVE_IT: &str = "no later backup removes it, so remove it yourself";

pub fn answer(setup: &Setup<'_>, args: &[OsString], now_ms: i64) -> Result<Report, Report> {
    let profile = profile(|name| std::env::var_os(name));
    make(setup, profile.as_deref(), args, now_ms)
}

/// The profile folder of the user, as the environment names it.
fn profile(variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let folder = variable(name).map(PathBuf::from);
    folder.filter(|folder| folder.is_absolute())
}

/// The command, for a caller that knows the profile folder, which the copies must be outside of.
pub fn make(
    setup: &Setup<'_>,
    profile: Option<&Path>,
    args: &[OsString],
    now_ms: i64,
) -> Result<Report, Report> {
    let args = Args::parse(USAGE, args)?;
    let profile = profile.and_then(Path::to_str).ok_or_else(|| {
        let reason = "the environment names no profile folder, so the place of the copies cannot \
            be checked";
        failure(FAILED, reason)
    })?;
    let memory = open_with(setup, Create::Never)?;
    // The store is a file of this system, not one in the volume of a container.
    let made = memory.store.backup(&memory.policy, profile, None, now_ms);
    let made = made.map_err(report)?;
    let path = made.path.display().to_string();
    let mut text = format!(
        "Backup copy: {path}\n{} events in it, {} older copies removed by the rotation.",
        made.events, made.removed
    );
    if !made.rotated {
        text += "\nThe rotation did not finish: the folder could not be listed, or an older copy \
            or an unfinished one could not be removed. The new copy is good, and the next backup \
            tries again.";
    }
    let left: Vec<_> = made.left.iter().map(ToString::to_string).collect();
    for name in &left {
        text += &format!("\nThe file {name} was left in that folder: {REMOVE_IT}.");
    }
    let fields = json!({
        "path": path,
        "events": made.events,
        "removed": made.removed,
        "rotated": made.rotated,
        "left": left,
    });
    Ok(args.done(text, fields, memory.waiting))
}

fn report(error: CopyError) -> Report {
    match error {
        CopyError::Memory(MemoryError::Storage(StorageError::Io | StorageError::CantOpen)) => {
            let advice = "check the disk, and that the folder above backup.directory exists";
            failure(FAILED, format!("{error}; {advice}"))
        }
        CopyError::WithLeft(error, left) => {
            let Report { code, mut text } = report(*error);
            for name in left {
                text += &format!(
                    "\nThe file {name} was left in the folder of backup.directory: {REMOVE_IT}."
                );
            }
            failure(code, text)
        }
        CopyError::Memory(error) => error.into(),
        CopyError::CodeRequired => failure(REFUSED, format!("{error}; {CODE_ADVICE}")),
        // As without a profile folder in the environment.
        CopyError::Location(BackupError::ProfileUnknown) => failure(FAILED, error),
        CopyError::Location(_) | CopyError::Exists | CopyError::NoHardLink => {
            failure(REFUSED, error)
        }
        // The text of the library also tells of a restore.
        CopyError::NotUndone(None) => failure(
            FAILED,
            "the backup failed and left a new file in the folder of backup.directory",
        ),
        CopyError::NotUndone(Some(_)) | CopyError::BothLeft(..) => {
            let place = "in the folder of backup.directory";
            failure(FAILED, format!("{error} {place}: {REMOVE_IT}"))
        }
        CopyError::Damaged | CopyError::Recovery(_) => failure(FAILED, error),
    }
}

#[cfg(test)]
mod tests {
    use ads_memory::recovery::RecoveryError;

    use super::*;
    use crate::commands::BAD_ARGUMENT;

    #[test]
    fn every_error_of_the_library_has_a_text_and_the_code_of_its_kind() {
        let memory = CopyError::Memory;
        for (error, code, part) in [
            (
                CopyError::Location(BackupError::NotAbsolute),
                REFUSED,
                "set backup.directory",
            ),
            (
                CopyError::Location(BackupError::InsideStoreVolume),
                REFUSED,
                "outside the volume",
            ),
            (
                CopyError::Location(BackupError::ProfileUnknown),
                FAILED,
                "user profile",
            ),
            (CopyError::CodeRequired, REFUSED, "ads-memory recovery-code"),
            (CopyError::Damaged, FAILED, "damaged"),
            (CopyError::Exists, REFUSED, "not replaced"),
            (CopyError::NotUndone(None), FAILED, "left a new file"),
            (CopyError::NoHardLink, REFUSED, "hard links"),
            (
                memory(MemoryError::NotPrivate),
                REFUSED,
                "only your account",
            ),
            (memory(MemoryError::WrongKey), FAILED, "does not open"),
            (
                memory(MemoryError::InvalidField("time")),
                BAD_ARGUMENT,
                "time",
            ),
            (memory(StorageError::Busy.into()), FAILED, "Busy"),
            (memory(StorageError::Io.into()), FAILED, "backup.directory"),
            (
                memory(StorageError::CantOpen.into()),
                FAILED,
                "backup.directory",
            ),
            (
                CopyError::Recovery(RecoveryError::NoKey),
                FAILED,
                "no memory key",
            ),
        ] {
            let Report { code: found, text } = report(error);
            assert_eq!(found, code, "{text}");
            assert!(text.contains(part), "{text}");
        }
    }

    #[test]
    fn the_profile_is_the_folder_the_system_names() {
        let own = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let folder = env!("CARGO_MANIFEST_DIR");
        let named = |name: &str| Some(if name == own { folder } else { "other" }.into());
        assert_eq!(profile(named), Some(folder.into()));
        for unknown in ["", "relative"] {
            assert_eq!(profile(|_| Some(unknown.into())), None);
        }
        assert_eq!(profile(|_| None), None);
    }
}
