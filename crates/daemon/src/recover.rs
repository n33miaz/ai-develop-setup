//! The command that recovers the audit record after an interrupted write: it shows the plan,
//! and applies it only with the confirmation of that exact plan.

use ads_core::vault::Vault;
use ads_daemon::audit::{RECOVERY_COMMAND, Recovery, RecoveryError};
use ads_daemon::tool_launcher::Workdir;
use ads_private_dir::{ControlDir, Identity, create_dir};
use ads_storage::StorageConfig;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::iter::Peekable;
use std::path::{Path, PathBuf};

const CONFIRM: &str = "--confirm";

pub(crate) struct Request {
    pub(crate) confirm: Option<String>,
}

impl Request {
    /// Takes `recover-audit [--confirm <plan>]` from the front of the arguments.
    pub(crate) fn take(
        args: &mut Peekable<impl Iterator<Item = OsString>>,
    ) -> Result<Option<Self>, &'static str> {
        if args.next_if(|arg| arg == RECOVERY_COMMAND).is_none() {
            return Ok(None);
        }
        let confirm = match args.next_if(|arg| arg == CONFIRM) {
            Some(_) => Some(
                args.next()
                    .and_then(|plan| plan.into_string().ok())
                    .ok_or("missing plan after --confirm")?,
            ),
            None => None,
        };
        Ok(Some(Self { confirm }))
    }
}

pub(crate) fn run(
    request: &Request,
    directory: &Path,
    config: &StorageConfig,
    vault: impl Vault + Send + Sync + 'static,
    workdirs: &[Workdir],
    out: &mut impl Write,
) -> Result<(), RecoveryError> {
    let recovery = Recovery::prepare(directory, config, vault, workdirs)?;
    let plan = describe(
        recovery.database(),
        recovery.anchor_position(),
        recovery.database_position(),
        recovery.id(),
    );
    let shown = match &request.confirm {
        None => format!(
            "{plan}Nothing was changed. To copy the database and apply this plan, run the same \
             command with:\n  {RECOVERY_COMMAND} {CONFIRM} {}\n",
            recovery.id()
        ),
        Some(confirmed) if confirmed != recovery.id() => return Err(RecoveryError::StalePlan),
        Some(confirmed) => {
            let backup =
                back_up(&recovery, &plan).map_err(|error| RecoveryError::Backup(error.kind()))?;
            let name = backup.file_name().unwrap_or_default().to_string_lossy();
            recovery.apply(confirmed, &name)?;
            format!(
                "{plan}The anchor was recovered and the recovery was recorded.\n\
                 Copy of the previous database: {}\n",
                backup.display()
            )
        }
    };
    out.write_all(shown.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|_| RecoveryError::Output)
}

fn describe(database: &Path, anchor: i64, stored: i64, id: &str) -> String {
    let records = |count: u64| format!("{count} record{}", if count == 1 { "" } else { "s" });
    let affected = records(anchor.abs_diff(stored));
    let effect = if anchor == stored {
        "in the log itself; only the stored handoff documents or the key registered with them \
         differ. An interrupted write loses the documents of one handoff, which cannot be brought \
         back; for more than that, look for a newer copy of the database first"
    } else if anchor > stored {
        "announced by the anchor but absent from the database. They cannot be brought back. An \
         interrupted write loses the records of one write; for more than that, look for a newer \
         copy of the database first"
    } else {
        "in the database but not covered by the anchor. They will be accepted"
    };
    format!(
        "Recovery plan {id}\n  file: {}\n  anchor: {}\n  database: {}, all links verified\n  \
         affected: {affected} {effect}.\n",
        database.display(),
        records(anchor.unsigned_abs()),
        records(stored.unsigned_abs()),
    )
}

/// Copies the database files and the plan to a new private folder next to the database.
fn back_up<V: Vault + Send + Sync + 'static>(
    recovery: &Recovery<V>,
    plan: &str,
) -> io::Result<PathBuf> {
    let database = recovery.database();
    let (Some(parent), Some(name)) = (database.parent(), database.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let stamp = ads_daemon::events::new_id().map_err(|_| io::ErrorKind::Other)?;
    let folder = parent.join(format!("audit-recovery-{stamp}"));
    create_dir(&folder, &Identity::current()?)?;
    let private = ControlDir::open_user_owned(&folder, false)?;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = name.to_owned();
        file.push(suffix);
        let (from, to) = (parent.join(&file), folder.join(&file));
        match fs::copy(&from, &to) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound && !suffix.is_empty() => continue,
            Err(error) => return Err(error),
        }
        OpenOptions::new().write(true).open(&to)?.sync_all()?;
        if digest(&from)? != digest(&to)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    private.publish("plan.txt", plan.as_bytes())?;
    private.sync_directory()?;
    ControlDir::open_user_owned(parent, false)?.sync_directory()?;
    Ok(folder)
}

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hash.finalize().into()),
            read => hash.update(&buffer[..read]),
        }
    }
}
