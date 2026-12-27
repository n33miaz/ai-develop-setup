//! Locks of the files in the private folders of the user.

use ads_private_dir::ControlDir;
use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind};
use std::time::Duration;

/// Held by whoever may create, replace or remove the memory key in the vault, and shared by whoever
/// uses the key it has, from before it is read until nothing more is written or removed with it: a
/// key kept without it may be taken back or replaced.
pub const KEY_LOCK: &str = "memory-key.lock";

/// Held by a restore from before its `KEY_LOCK` to its end, and by nobody else: `KEY_LOCK` is free
/// for a moment when it goes from held to shared.
pub(crate) const RESTORE_LOCK: &str = "memory-restore.lock";

/// Held by a backup, in the folder of the copies, from before the copy has its name to the end of
/// the rotation: two at a time could each remove the copy of the other. A restored store has the
/// same copies as the first one, so the folder of the store would not do.
pub(crate) const BACKUP_LOCK: &str = "memory-backup.lock";

const ATTEMPTS: u32 = 40;
const PAUSE: Duration = Duration::from_millis(5);

/// Holds a file of the private folder for its caller alone, until the file is dropped. Gives up
/// after a short wait, with `TimedOut`.
pub fn hold(home: &ControlDir, name: &str) -> io::Result<File> {
    let file = home.lock_file(name)?;
    patiently(|| file.try_lock())?;
    Ok(file)
}

/// Holds a file like `hold`, but together with the others that share it.
pub fn share(home: &ControlDir, name: &str) -> io::Result<File> {
    let file = home.lock_file(name)?;
    patiently(|| file.try_lock_shared())?;
    Ok(file)
}

/// Shares a file that `hold` gave. Another holder may have it for a moment in between.
pub(crate) fn downgrade(file: &File) -> io::Result<()> {
    file.unlock()?;
    #[cfg(test)]
    if let Some(hook) = BETWEEN_LOCKS.with(|hook| hook.borrow_mut().take()) {
        hook();
    }
    patiently(|| file.try_lock_shared())
}

/// Asks for a lock again, for a short time, while another holder has it.
pub fn patiently(attempt: impl Fn() -> Result<(), TryLockError>) -> io::Result<()> {
    for _ in 0..ATTEMPTS {
        match attempt() {
            Err(TryLockError::WouldBlock) => std::thread::sleep(PAUSE),
            result => return result.map_err(io::Error::from),
        }
    }
    Err(ErrorKind::TimedOut.into())
}

#[cfg(test)]
thread_local! {
    /// Runs once in the next `downgrade`, while nobody holds the file.
    pub(crate) static BETWEEN_LOCKS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}
