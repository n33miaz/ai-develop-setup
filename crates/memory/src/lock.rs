//! Locks of the files in the private folder of the user.

use ads_private_dir::ControlDir;
use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind};
use std::time::Duration;

/// Held by whoever may create, replace or remove the memory key in the vault.
pub const KEY_LOCK: &str = "memory-key.lock";

const ATTEMPTS: u32 = 40;
const PAUSE: Duration = Duration::from_millis(5);

/// Holds a file of the private folder for its caller alone, until the file is dropped. Gives up
/// after a short wait, with `TimedOut`.
pub fn hold(home: &ControlDir, name: &str) -> io::Result<File> {
    let file = home.lock_file(name)?;
    patiently(|| file.try_lock())?;
    Ok(file)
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
