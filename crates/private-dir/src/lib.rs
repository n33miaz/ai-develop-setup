//! Keeps the control folder and its files reachable only by the current user.
//!
//! The folder is opened once, checked on that open handle, and held: every later operation
//! (the lock, the state, the signals) is relative to the handle, never to the path again. How
//! the path was resolved therefore does not matter: a link or junction anywhere on it only
//! changes which folder was opened, and that folder is the one checked and used. On Windows
//! the handle also keeps the folder, and every folder above it, from being renamed while the
//! launcher runs. Each file is checked on its own handle too, and a signal is removed through
//! the handle it was checked on.

#[cfg(unix)]
#[path = "platform/unix.rs"]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "platform/win.rs"]
mod win;

mod product;
#[cfg(any(test, feature = "test-support"))]
pub use product::data_folder_cases;
pub use product::{plain_path, product_root, protected_folders, same_name, starts_with};

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(all(test, unix))]
mod parents_tests;
#[cfg(all(test, unix))]
mod remove_tests;

#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(any(test, feature = "test-support"))]
mod fixture;
#[cfg(any(test, feature = "test-support"))]
pub use fixture::FixtureDir;

#[cfg(windows)]
pub use win::{RemovalEntry, RemovalTransaction, file_id};

/// Publishes a completed open file under one new name in the open directory.
#[cfg(windows)]
pub fn publish_new(file: &File, directory: &File, name: &str) -> io::Result<()> {
    check_child_name(name)?;
    win::rename(file, directory, name, false)
}

/// Removes the file an open handle points to; the handle needs the right to delete it.
#[cfg(windows)]
pub fn remove_open(file: &File) -> io::Result<()> {
    win::remove(file)
}

/// Identifies a single name relative to a held directory without following a reparse point.
#[cfg(windows)]
pub fn child_file_id(directory: &File, name: &str) -> io::Result<[u64; 3]> {
    check_child_name(name)?;
    win::file_id(&win::open_for_inspection(directory, name)?)
}

/// Accepts one name that reaches the same file through the ordinary path rules of Windows, which
/// drop a final dot or space and take some names, with any extension, as devices.
#[cfg(windows)]
pub fn check_child_name(name: &str) -> io::Result<()> {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end().to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    let device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || numbered.is_some_and(|number| {
            // The superscript digits count as well.
            let mut digits = number.chars();
            matches!(
                digits.next(),
                Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}')
            ) && digits.next().is_none()
        });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '\0'])
        || device
    {
        return Err(io::Error::other("expected one file name"));
    }
    Ok(())
}

/// Whether `name` is one entry of a folder that, on Windows, ordinary programs find under it. No
/// file can have any other name.
pub fn is_plain_name(name: &str) -> bool {
    #[cfg(windows)]
    return check_child_name(name).is_ok();
    #[cfg(unix)]
    return !matches!(name, "" | "." | "..") && !name.contains(['/', '\0']);
}

/// Who runs the launcher. On Windows, security identifiers in text form; on Unix, the
/// effective user id in decimal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub user: String,
    /// The owner this user's new objects get (Administrators in an elevated Windows session).
    pub default_owner: String,
}

impl Identity {
    pub fn current() -> io::Result<Self> {
        #[cfg(windows)]
        {
            win::current_identity()
        }
        #[cfg(unix)]
        {
            let uid = rustix::process::geteuid().as_raw().to_string();
            Ok(Self {
                user: uid.clone(),
                default_owner: uid,
            })
        }
    }

    pub fn owns(&self, owner: &str) -> bool {
        !self.user.is_empty() && (owner == self.user || owner == self.default_owner)
    }

    /// Whether what this session creates without an explicit owner belongs to the user
    /// itself. Not in an elevated Windows session whose default owner is Administrators.
    pub fn creates_as_user(&self) -> bool {
        !self.user.is_empty() && self.default_owner == self.user
    }
}

/// Why a session that does not create as the user is refused, and what to do.
pub const ELEVATED_SESSION: &str = "this program is running as administrator (elevated), so the files it creates would belong to the Administrators group and be refused afterwards; close it and start it again from a normal, non-elevated session";

/// One entry of a Windows access list, reduced to what the decision needs.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) enum Entry {
    Allow(String),
    Deny,
    /// Any other entry type: refused, since its effect is not inspected.
    Other,
}

/// Owner and access list of a Windows object; `dacl: None` is a null list, open to everyone.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Security {
    pub(crate) owner: String,
    pub(crate) dacl: Option<Vec<Entry>>,
}

/// Accounts that can already take over any file of the machine: local system and the
/// Administrators group.
#[cfg_attr(not(windows), allow(dead_code))]
const MACHINE_TRUSTED: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

/// Accepts a Windows folder only if the user owns it and no other account has any access.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_private(local: &Identity, security: &Security) -> Result<(), &'static str> {
    check_windows_private(local, security, false)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn check_windows_private(
    local: &Identity,
    security: &Security,
    strict: bool,
) -> Result<(), &'static str> {
    if (strict && local.user != security.owner) || !local.owns(&security.owner) {
        return Err("is owned by another account");
    }
    let Some(entries) = &security.dacl else {
        return Err("has no access list, so every account can use it");
    };
    for entry in entries {
        match entry {
            Entry::Deny => {}
            Entry::Allow(sid)
                if sid == &local.user
                    || sid == MACHINE_TRUSTED[0]
                    || (!strict && (local.owns(sid) || sid == MACHINE_TRUSTED[1])) => {}
            Entry::Allow(_) => return Err("grants access to another account"),
            Entry::Other => return Err("has an access entry of an unsupported type"),
        }
    }
    Ok(())
}

/// Accepts a Unix folder only if the user owns it and group and others have no access.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn unix_private(local: &Identity, owner: u32, mode: u32) -> Result<(), &'static str> {
    if !local.owns(&owner.to_string()) {
        return Err("is owned by another account");
    }
    if mode & 0o077 != 0 {
        return Err("grants access to another account");
    }
    Ok(())
}

/// Accepts a folder above a private one only if it is root's or the user's and nobody else may
/// write to it. The sticky bit keeps the entries of each account, but not a name that `is_free`. The
/// group with the number of the user is private to that user, unless the folder has an access list:
/// then the bits of the group are the mask of the list.
#[cfg(unix)]
pub(crate) fn unix_parent(
    local: &Identity,
    owner: u32,
    group: u32,
    mode: u32,
    has_list: impl FnOnce() -> bool,
    is_free: bool,
) -> Result<(), &'static str> {
    const STICKY: u32 = 0o1000;
    if owner != 0 && !local.owns(&owner.to_string()) {
        return Err("is owned by another account");
    }
    let by_group = mode & 0o020 != 0 && (group.to_string() != local.user || has_list());
    let is_shared = by_group || mode & 0o002 != 0;
    if is_shared && (is_free || mode & STICKY == 0) {
        return Err("can be written by another account");
    }
    Ok(())
}

/// Checks every folder above the absolute `path`, but not `path` itself. A link is not followed:
/// the folder that holds it is checked, then the ones on the way to where it points. The last
/// folders and `path` may be missing: the nearest one that exists is then checked for that too. On
/// Windows it accepts everything: the access list of the parent folder is not read here.
pub fn check_parents(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
    #[cfg(unix)]
    {
        let ends = path.parent().zip(path.file_name());
        let ends = ends.filter(|_| path.is_absolute());
        let (parent, name) = ends.ok_or(io::ErrorKind::InvalidInput)?;
        unix::check_folders(parent, name, &Identity::current()?)
    }
}

/// Whether this path names a Windows network share or a mapped network drive.
pub fn is_network_path(_path: &Path) -> bool {
    #[cfg(windows)]
    return win::is_network_path(_path);
    #[cfg(not(windows))]
    false
}

/// Whether another process holds the file or folder for a moment, so asking again may succeed:
/// open without sharing, locked, or waiting for its last handle to be deleted.
pub fn is_held(error: &io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    const DELETE_PENDING: i32 = 303;
    let held = [SHARING_VIOLATION, LOCK_VIOLATION, DELETE_PENDING].map(Some);
    cfg!(windows) && held.contains(&error.raw_os_error())
}

/// Whether a hard link failed because the disk has none. Only for the error of making one: for
/// another step the same code has another meaning.
pub fn lacks_hard_links(error: &io::Error) -> bool {
    /// What Linux (EPERM) and Windows (ERROR_INVALID_FUNCTION) say on such a disk.
    const NO_LINKS: i32 = 1;
    error.kind() == io::ErrorKind::Unsupported || error.raw_os_error() == Some(NO_LINKS)
}

/// What an open entry is. A link or reparse point is `Other`, never what it points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Dir,
    File,
    Other,
}

/// What was found under the name of a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Absent,
    /// The user has no permission to run it. Only on Unix.
    NotRunnable,
    Runnable,
}

/// What was found under the name of a signal.
#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Absent,
    Accepted,
    Stale,
    /// A file another account owns or can use: left in place and never honored.
    Foreign,
}

/// Creates the folder `path` (not its parents) readable and writable only by `local`.
pub fn create_dir(path: &Path, local: &Identity) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::create_dir(path, local)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = local;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
}

fn refusal(what: &str, path: &Path, reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "control {what} {} {reason}; remove it so the launcher recreates it, or restrict it \
             to your account only",
            path.display()
        ),
    )
}

#[cfg(unix)]
fn is_loop(error: &io::Error) -> bool {
    error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
}

/// One entry of a held folder, as it was when it was looked at. A link is not followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryInfo {
    /// A plain file, not a folder, a link or anything else.
    pub plain: bool,
    pub len: u64,
    pub modified: SystemTime,
    /// The volume and the file. On Unix, the device, the inode and a zero.
    pub id: [u64; 3],
}

/// The name, in its folder, under which a failed removal left an entry. It is made here, so it
/// tells nothing of the user. Nothing removes such an entry later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeftName {
    process: u32,
    stamp: u128,
    next: u64,
}

impl std::fmt::Display for LeftName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            process,
            stamp,
            next,
        } = self;
        write!(f, ".ads-remove-{process}-{stamp}-{next}.tmp")
    }
}

/// The entry that the removal which gave `error` left, if it left one.
pub fn left_name(error: &io::Error) -> Option<LeftName> {
    let left = error.get_ref()?.downcast_ref::<Left>()?;
    Some(left.name)
}

#[derive(Debug)]
struct Left {
    name: LeftName,
    source: io::Error,
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} was left: {}", self.name, self.source)
    }
}

impl std::error::Error for Left {}

/// `error`, of the kind it had, now naming the entry that stayed. A missing entry did not stay.
#[cfg(unix)]
fn leaving(name: LeftName, source: io::Error) -> io::Error {
    match source.kind() {
        io::ErrorKind::NotFound => source,
        kind => io::Error::new(kind, Left { name, source }),
    }
}

/// An entry as it was checked: open on Windows, only looked at on Unix.
#[cfg(windows)]
type Found = File;
#[cfg(unix)]
type Found = rustix::fs::Stat;

/// The control folder, open and held for as long as the value lives.
pub struct ControlDir {
    #[cfg(windows)]
    dir: File,
    #[cfg(unix)]
    dir: std::os::fd::OwnedFd,
    path: PathBuf,
    local: Identity,
}

impl ControlDir {
    /// Creates the folder privately when missing, opens it and refuses it unless only `local`
    /// can reach it.
    pub fn open(path: &Path, local: &Identity) -> io::Result<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        match create_dir(path, local) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        Self::open_existing(path, local)
    }

    /// Opens the folder under the same rules as `open`, but creates nothing: a missing one is
    /// `NotFound`.
    pub fn open_existing(path: &Path, local: &Identity) -> io::Result<Self> {
        Self::checked(path, local, false)
    }

    /// Holds a directory owned by the current user, permitting only that user and SYSTEM.
    pub fn open_user_owned(path: &Path, create: bool) -> io::Result<Self> {
        let local = Identity::current()?;
        if create {
            match create_dir(path, &local) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
        }
        Self::checked(path, &local, true)
    }

    fn checked(path: &Path, local: &Identity, _strict: bool) -> io::Result<Self> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = BEFORE_OPEN.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
        let refuse = |reason| refusal("folder", path, reason);
        #[cfg(windows)]
        let dir = {
            let dir = win::open_dir(path)?;
            if win::kind(&dir)? != Kind::Dir {
                return Err(refuse("is not a plain folder"));
            }
            check_windows_private(local, &win::security(&dir)?, _strict).map_err(refuse)?;
            dir
        };
        #[cfg(unix)]
        let dir = {
            // With `O_DIRECTORY`, Linux reports a link as `ENOTDIR`, not `ELOOP`.
            let dir = unix::open_dir(path).map_err(|error| {
                if is_loop(&error)
                    || error.raw_os_error() == Some(rustix::io::Errno::NOTDIR.raw_os_error())
                {
                    refuse("is not a plain folder")
                } else {
                    error
                }
            })?;
            let stat = unix::stat(&dir)?;
            if unix::kind(&stat) != Kind::Dir {
                return Err(refuse("is not a plain folder"));
            }
            unix_private(local, stat.st_uid, stat.st_mode).map_err(refuse)?;
            dir
        };
        Ok(Self {
            dir,
            path: path.to_path_buf(),
            local: local.clone(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The real path of the folder that is held, also when a link in the given path leads to
    /// another one by now. It is an error when no path can be shown to lead to the held folder.
    pub fn real_path(&self) -> io::Result<PathBuf> {
        #[cfg(target_os = "linux")]
        let real = unix::path_of(&self.dir)?;
        #[cfg(not(target_os = "linux"))]
        let real = self.path.canonicalize()?;
        self.check_path(&real)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = AFTER_REAL_PATH.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
        Ok(real)
    }

    /// Refuses `path` unless it leads to the folder that is held right now.
    pub fn check_path(&self, path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        let same = unix::same(
            &unix::stat(&unix::open_dir(path)?)?,
            &unix::stat(&self.dir)?,
        );
        #[cfg(windows)]
        let same = win::file_id(&win::open_dir(path)?)? == win::file_id(&self.dir)?;
        if !same {
            return Err(io::Error::other("the path leads to another folder by now"));
        }
        Ok(())
    }

    /// Where the held folder is now: the given path while it still leads there, or the real one.
    pub fn current_path(&self) -> io::Result<PathBuf> {
        match self.check_path(&self.path) {
            Ok(()) => Ok(self.path.clone()),
            Err(_) => self.real_path(),
        }
    }

    /// Requires an existing file to belong to the current user and grant access only to
    /// that user and SYSTEM. An absent entry is allowed. The name is relative to this folder.
    #[cfg(windows)]
    pub fn check_user_owned_file_if_present(&self, name: &str) -> io::Result<()> {
        self.has_private_file(name).map(drop)
    }

    /// Whether the file `name` is there. It is refused unless it is a plain file that only the
    /// user, and SYSTEM, can reach. On Unix it is not opened: closing a second handle would
    /// release the locks this process has on it.
    pub fn has_private_file(&self, name: &str) -> io::Result<bool> {
        Ok(self.private_entry(name)?.is_some())
    }

    /// `has_private_file` for a program, which the user must also be allowed to run.
    pub fn private_program(&self, name: &str) -> io::Result<Program> {
        Ok(match self.private_entry(name)? {
            None => Program::Absent,
            #[cfg(unix)]
            Some(found) if found.st_mode & 0o100 == 0 => Program::NotRunnable,
            Some(_) => Program::Runnable,
        })
    }

    fn private_entry(&self, name: &str) -> io::Result<Option<Found>> {
        let refuse = |reason| refusal("file", &self.path.join(name), reason);
        self.check_name(name)?;
        #[cfg(windows)]
        let found = win::open_for_inspection(&self.dir, name);
        #[cfg(unix)]
        let found = unix::stat_at(&self.dir, name);
        let found = match found {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            found => found?,
        };
        #[cfg(windows)]
        let kind = win::kind(&found)?;
        #[cfg(unix)]
        let kind = unix::kind(&found);
        self.check_plain(name, kind)?;
        #[cfg(windows)]
        let private = check_windows_private(&self.local, &win::security(&found)?, true);
        #[cfg(unix)]
        let private = unix_private(&self.local, found.st_uid, found.st_mode);
        private.map(|()| Some(found)).map_err(refuse)
    }

    /// What `name` is right now. Like `has_private_file`, it opens nothing on Unix.
    pub fn entry_info(&self, name: &str) -> io::Result<EntryInfo> {
        self.check_name(name)?;
        #[cfg(windows)]
        {
            let entry = win::open_for_inspection(&self.dir, name)?;
            let meta = entry.metadata()?;
            Ok(EntryInfo {
                plain: win::kind(&entry)? == Kind::File,
                len: meta.len(),
                modified: meta.modified()?,
                id: win::file_id(&entry)?,
            })
        }
        #[cfg(unix)]
        unix::info(&unix::stat_at(&self.dir, name)?)
    }

    /// `entry_info` and, on Unix, the entry held open: while it is, no other file gets its
    /// identity, so it can be given to `remove_file` later. Outside Linux, what is not a plain
    /// file, or may be neither read nor written, is not held. Windows does not use an identity
    /// again, and an open file there would refuse the removal.
    pub fn hold_entry(&self, name: &str) -> io::Result<(EntryInfo, Option<File>)> {
        self.check_name(name)?;
        #[cfg(windows)]
        return Ok((self.entry_info(name)?, None));
        #[cfg(unix)]
        {
            let (entry, held) = unix::pin_if_allowed(&self.dir, name)?;
            Ok((unix::info(&entry)?, held.map(File::from)))
        }
    }

    /// The names in the folder that is held, wherever its path leads by now.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        let real = self.real_path()?;
        let names = fs::read_dir(&real)?.map(|entry| Ok(entry?.file_name()));
        let names = names.collect::<io::Result<_>>()?;
        self.check_path(&real)?;
        Ok(names)
    }

    /// Opens a plain, user-owned file relative to this private folder. On Windows nobody can
    /// rename or remove it while it is open.
    pub fn open_private_file(&self, name: &str) -> io::Result<File> {
        self.open_checked(name, false)
    }

    /// `open_private_file` for a file that another program may rename or remove meanwhile.
    pub fn open_shared_file(&self, name: &str) -> io::Result<File> {
        self.open_checked(name, true)
    }

    fn open_checked(&self, name: &str, _shared: bool) -> io::Result<File> {
        let refuse = |reason| refusal("file", &self.path.join(name), reason);
        self.check_name(name)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some((_, hook)) = BEFORE_READ.with(|hook| {
            hook.borrow_mut()
                .take_if(|(of, _)| *of == self.path.join(name))
        }) {
            hook();
        }
        #[cfg(unix)]
        if name.contains(['\\', ':']) {
            return Err(refuse("does not have a plain file name"));
        }
        #[cfg(windows)]
        {
            let file = win::open_for_read(&self.dir, name, _shared)?;
            if win::kind(&file)? != Kind::File {
                return Err(refuse("is not a plain file"));
            }
            check_windows_private(&self.local, &win::security(&file)?, true).map_err(refuse)?;
            Ok(file)
        }
        #[cfg(unix)]
        {
            let entry = unix::open_entry(&self.dir, name)?;
            let stat = unix::stat(&entry)?;
            if unix::kind(&stat) != Kind::File {
                return Err(refuse("is not a plain file"));
            }
            unix_private(&self.local, stat.st_uid, stat.st_mode).map_err(refuse)?;
            Ok(File::from(entry))
        }
    }

    /// The same folder, with its files judged as `local`'s.
    #[cfg(feature = "test-support")]
    pub fn judged_as(self, local: Identity) -> Self {
        Self { local, ..self }
    }

    /// Opens the lock file `name`, created private when missing; an existing one is refused
    /// unless it is a plain file that only the user can reach.
    pub fn lock_file(&self, name: &str) -> io::Result<File> {
        let refuse = |reason| refusal("file", &self.path.join(name), reason);
        self.check_name(name)?;
        #[cfg(windows)]
        {
            let file = win::open_or_create(&self.dir, name, &self.local)?;
            if win::kind(&file)? != Kind::File {
                return Err(refuse("is not a plain file"));
            }
            windows_private(&self.local, &win::security(&file)?).map_err(refuse)?;
            Ok(file)
        }
        #[cfg(unix)]
        {
            let file = unix::open_or_create(&self.dir, name).map_err(|error| {
                if is_loop(&error) {
                    refuse("is not a plain file")
                } else {
                    error
                }
            })?;
            let stat = unix::stat_file(&file)?;
            if unix::kind(&stat) != Kind::File {
                return Err(refuse("is not a plain file"));
            }
            unix_private(&self.local, stat.st_uid, stat.st_mode).map_err(refuse)?;
            Ok(file)
        }
    }

    /// Refuses a name that is not one entry of this folder or, on Windows, that ordinary programs
    /// would not find under it.
    fn check_name(&self, name: &str) -> io::Result<()> {
        is_plain_name(name).then_some(()).ok_or_else(|| {
            let path = self.path.join(name);
            refusal("file", &path, "does not have a plain file name")
        })
    }

    /// Whether something has this name in the folder, a link included.
    pub fn has_entry(&self, name: &str) -> io::Result<bool> {
        self.check_name(name)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = HAS_ENTRY_FAILURE.with(|failure| failure.borrow_mut().take()) {
            return Err(error);
        }
        #[cfg(windows)]
        let found = win::open_for_inspection(&self.dir, name).map(drop);
        #[cfg(unix)]
        let found = unix::stat_at(&self.dir, name).map(drop);
        match found {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            // Windows asks to read its access list, and the entry may refuse that. On Unix the
            // refusal is of the folder and says nothing about the entry.
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied => {
                Ok(true)
            }
            found => found.map(|()| true),
        }
    }

    /// Creates the new private file `name`, open for writing. On Windows no other program can
    /// rename or remove it while it is open.
    pub fn create_new_file(&self, name: &str) -> io::Result<File> {
        self.check_name(name)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = BEFORE_CREATE.with(|hook| hook.borrow_mut().take()) {
            hook(&self.path.join(name));
        }
        #[cfg(windows)]
        return win::create_new(&self.dir, name, &self.local);
        #[cfg(unix)]
        unix::create_new(&self.dir, name)
    }

    /// Opens the private file `name`, created here, again for `name_new_file`. On Windows another
    /// program can write to it by its path only while no such handle is open.
    pub fn reopen_new_file(&self, name: &str) -> io::Result<File> {
        #[cfg(windows)]
        {
            let refuse = |reason| refusal("file", &self.path.join(name), reason);
            self.check_name(name)?;
            let file = win::open_to_remove(&self.dir, name)?;
            self.check_plain(name, win::kind(&file)?)?;
            check_windows_private(&self.local, &win::security(&file)?, true).map_err(refuse)?;
            Ok(file)
        }
        #[cfg(unix)]
        self.open_private_file(name)
    }

    /// Removes the plain file `name`, whoever created it, if it is still the file `id`, as
    /// `created_id` and `EntryInfo` give it; `false` when the name is already gone. Known limit: what
    /// is written into that same file after it was read goes with it.
    pub fn remove_file(&self, name: &str, id: [u64; 3]) -> io::Result<bool> {
        self.check_name(name)?;
        before_remove();
        #[cfg(windows)]
        let removed = win::open_to_remove(&self.dir, name).and_then(|entry| {
            self.check_plain(name, win::kind(&entry)?)?;
            check_same(win::file_id(&entry)? == id)?;
            win::remove(&entry)
        });
        // Held open until it is gone, so that no other file gets its identity meanwhile.
        #[cfg(unix)]
        let removed = unix::pin_if_allowed(&self.dir, name).and_then(|(entry, _held)| {
            self.check_plain(name, unix::kind(&entry))?;
            check_same(unix::info(&entry)?.id == id)?;
            self.remove_checked(name, &entry)
        });
        match removed {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            removed => removed.map(|()| true),
        }
    }

    fn check_plain(&self, name: &str, kind: Kind) -> io::Result<()> {
        let plain = (kind == Kind::File).then_some(());
        plain.ok_or_else(|| refusal("file", &self.path.join(name), "is not a plain file"))
    }

    /// Gives `file`, created here as `from`, its final name, never over another file. On Unix it
    /// keeps the first name as well, until `remove_new_file`.
    pub fn name_new_file(&self, file: &File, from: &str, to: &str) -> io::Result<()> {
        self.check_name(from)?;
        self.check_name(to)?;
        #[cfg(windows)]
        {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(error) = LINK_FAILURE.with(|failure| failure.borrow_mut().take()) {
                return Err(error);
            }
            win::rename(file, &self.dir, to, false)
        }
        #[cfg(unix)]
        {
            self.check_is(file, from)?;
            #[cfg(any(test, feature = "test-support"))]
            if let Some(error) = LINK_FAILURE.with(|failure| failure.borrow_mut().take()) {
                return Err(error);
            }
            unix::link(&self.dir, from, to)
        }
    }

    /// Removes `file`, created here, from under `name`.
    pub fn remove_new_file(&self, file: &File, name: &str) -> io::Result<()> {
        self.check_name(name)?;
        #[cfg(windows)]
        return win::remove(file);
        #[cfg(unix)]
        {
            self.check_is(file, name)?;
            self.remove_checked(name, &unix::stat_file(file)?)
        }
    }

    /// Removes the entry `name`, which was just seen to be `file`. Unix cannot remove by handle, and
    /// the name may be taken meanwhile: the entry is first moved to a name that only this call
    /// uses, and checked there. Another one is put back. A full disk skips the move. Known limit: no
    /// call removes a file by its identity, so a process of the user that finds that name in this
    /// private folder can still replace the entry.
    #[cfg(unix)]
    fn remove_checked(&self, name: &str, file: &rustix::fs::Stat) -> io::Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = AFTER_CHECK.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let left = LeftName {
            process: std::process::id(),
            stamp,
            next: NEXT.fetch_add(1, Ordering::Relaxed),
        };
        let aside = left.to_string();
        #[cfg(any(test, feature = "test-support"))]
        let renamed = match RENAME_FAILURE.with(|failure| failure.borrow_mut().take()) {
            Some(error) => Err(error),
            None => unix::rename(&self.dir, name, &aside),
        };
        #[cfg(not(any(test, feature = "test-support")))]
        let renamed = unix::rename(&self.dir, name, &aside);
        match renamed {
            // A full disk may have no room for the new name. An unlink needs none, so the name
            // is checked again and removed as it is.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
                ) =>
            {
                check_same(unix::same(file, &unix::stat_at(&self.dir, name)?))?;
                return unix::remove(&self.dir, name);
            }
            renamed => renamed?,
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = ASIDE_FAILURE.with(|failure| failure.borrow_mut().take()) {
            return Err(leaving(left, error));
        }
        let moved = unix::stat_at(&self.dir, &aside).map_err(|error| leaving(left, error))?;
        if unix::same(file, &moved) {
            return unix::remove(&self.dir, &aside).map_err(|error| leaving(left, error));
        }
        let back = self.put_back(&aside, name, unix::kind(&moved));
        back.map_err(|error| leaving(left, error))?;
        check_same(false)
    }

    /// Gives the entry `aside` its `name` again, never over another file. When it cannot, the
    /// entry stays as `aside`, and the error says so.
    #[cfg(unix)]
    fn put_back(&self, aside: &str, name: &str, kind: Kind) -> io::Result<()> {
        let back = match kind {
            // A folder has no second name, and its rename replaces nothing but an empty folder.
            Kind::Dir => unix::rename(&self.dir, aside, name),
            _ => unix::link(&self.dir, aside, name).and_then(|()| unix::remove(&self.dir, aside)),
        };
        back.map_err(|error| {
            let kept = self.path.join(aside);
            io::Error::other(format!(
                "another file had this name and is now {}: {error}",
                kept.display()
            ))
        })
    }

    /// Unix names and removes by name, so another file under that name is left alone.
    #[cfg(unix)]
    fn check_is(&self, file: &File, name: &str) -> io::Result<()> {
        check_same(unix::same(
            &unix::stat_file(file)?,
            &unix::stat_at(&self.dir, name)?,
        ))
    }

    /// Flushes directory entries created in this folder.
    pub fn sync_directory(&self) -> io::Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = SYNC_DIRECTORY_FAILURE.with(|failure| failure.borrow_mut().take()) {
            return Err(error);
        }
        #[cfg(windows)]
        {
            Ok(())
        }
        #[cfg(unix)]
        {
            rustix::fs::fsync(&self.dir).map_err(io::Error::from)
        }
    }

    /// Replaces the file `name` with `bytes` at once: a new private file is written, then
    /// moved over it.
    pub fn publish(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.check_name(name)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = format!("{name}.{}-{stamp}.tmp", std::process::id());
        #[cfg(windows)]
        {
            if self.try_publish_with_temp(name, &temp, bytes, File::sync_all)? {
                Ok(())
            } else {
                Err(io::ErrorKind::AlreadyExists.into())
            }
        }
        #[cfg(unix)]
        {
            let mut file = unix::create_new(&self.dir, &temp)?;
            let result = file.write_all(bytes).and_then(|()| file.sync_all());
            let result = result.and_then(|()| unix::rename(&self.dir, &temp, name));
            if result.is_err() {
                before_remove();
                let _ = self.remove_new_file(&file, &temp);
            }
            result
        }
    }

    /// Publishes through a newly created temporary file. Returns false if its name is taken.
    /// A failed write or rename can remove only the file opened by this attempt.
    #[cfg(windows)]
    pub fn try_publish_with_temp(
        &self,
        name: &str,
        temp: &str,
        bytes: &[u8],
        sync: impl FnOnce(&File) -> io::Result<()>,
    ) -> io::Result<bool> {
        check_child_name(name)?;
        check_child_name(temp)?;
        let mut file = match win::create_new(&self.dir, temp, &self.local) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            result => result?,
        };
        let result = file
            .write_all(bytes)
            .and_then(|()| sync(&file))
            .and_then(|()| win::rename(&file, &self.dir, name, true));
        if result.is_err() {
            let _ = win::remove(&file);
        }
        result.map(|()| true)
    }

    /// Looks at the signal `name` and, when it is the user's own and `consume` is set,
    /// removes it: the entry removed is the one checked.
    pub fn signal(&self, name: &str, consume: bool) -> io::Result<Signal> {
        self.signal_with(name, consume, |_| Ok(Signal::Accepted))
    }

    /// Looks at the signal `name` against a point in time: a request dated (created or last
    /// changed) before `stale_before` is `Stale` and removed; a newer one is `Accepted` and
    /// removed, or left in place as `Absent` while `keep_recent` is set.
    pub fn dated_signal(
        &self,
        name: &str,
        stale_before: SystemTime,
        keep_recent: bool,
    ) -> io::Result<Signal> {
        self.signal_with(name, true, |file| {
            let metadata = file.metadata()?;
            let modified = metadata.modified()?;
            let last_request = modified.max(metadata.created().unwrap_or(modified));
            Ok(if last_request < stale_before {
                Signal::Stale
            } else if keep_recent {
                Signal::Absent
            } else {
                Signal::Accepted
            })
        })
    }

    fn signal_with(
        &self,
        name: &str,
        consume: bool,
        classify: impl FnOnce(&File) -> io::Result<Signal>,
    ) -> io::Result<Signal> {
        self.check_name(name)?;
        #[cfg(windows)]
        {
            let file = match win::open_to_remove(&self.dir, name) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Signal::Absent);
                }
                // The user cannot even read who owns it: another account's.
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    return Ok(Signal::Foreign);
                }
                Err(error) => return Err(error),
            };
            if win::kind(&file)? != Kind::File {
                return Ok(Signal::Absent);
            }
            if windows_private(&self.local, &win::security(&file)?).is_err() {
                return Ok(Signal::Foreign);
            }
            let signal = classify(&file)?;
            if consume && matches!(signal, Signal::Accepted | Signal::Stale) {
                before_remove();
                win::remove(&file)?;
            }
            Ok(signal)
        }
        #[cfg(unix)]
        {
            let owns = |stat: &rustix::fs::Stat| self.local.owns(&stat.st_uid.to_string());
            let entry = match unix::open_entry(&self.dir, name) {
                Ok(entry) => entry,
                Err(error) if error.kind() == io::ErrorKind::NotFound || is_loop(&error) => {
                    return Ok(Signal::Absent);
                }
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    let stat = unix::stat_at(&self.dir, name)?;
                    return if owns(&stat) {
                        Err(error)
                    } else {
                        Ok(Signal::Foreign)
                    };
                }
                Err(error) => return Err(error),
            };
            let checked = unix::stat(&entry)?;
            if unix::kind(&checked) != Kind::File {
                return Ok(Signal::Absent);
            }
            if !owns(&checked) {
                return Ok(Signal::Foreign);
            }
            let file = File::from(entry);
            let signal = classify(&file)?;
            if consume && matches!(signal, Signal::Accepted | Signal::Stale) {
                before_remove();
                // Only the user can change the entries of the private folder held open; the
                // comparison still makes sure the name removed is the file checked.
                if !unix::same(&checked, &unix::stat_at(&self.dir, name)?) {
                    return Err(io::Error::other(
                        "the signal changed while it was checked; left in place",
                    ));
                }
                self.remove_checked(name, &checked)?;
            }
            Ok(signal)
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
type PathHook = Box<dyn FnOnce(&Path)>;
#[cfg(any(test, feature = "test-support"))]
type ReadHook = (PathBuf, Box<dyn FnOnce()>);

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Runs once between the check of a signal and its removal, before the next `remove_file` or,
    /// on Unix, before a failed `publish` removes its temporary file, to stand in for a race.
    pub static BEFORE_REMOVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once on Unix after the next file to be removed was checked under its name, to stand
    /// in for a race.
    pub static AFTER_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once before the next folder is opened, to stand in for a race.
    pub static BEFORE_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once before the file with this path is opened for reading, to stand in for a race.
    pub static BEFORE_READ: std::cell::RefCell<Option<ReadHook>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once after the next `real_path` found its answer, to stand in for a race.
    pub static AFTER_REAL_PATH: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs once before the next `create_new_file`, with the path of the file.
    pub static BEFORE_CREATE: std::cell::RefCell<Option<PathHook>> =
        const { std::cell::RefCell::new(None) };
    /// Returned once by the next `name_new_file` (on Windows, also `reopen_new_file`), to stand in
    /// for a failure of naming the file.
    pub static LINK_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
    /// Returned once by the next rename that moves a file aside on Unix, to stand in for a full
    /// disk.
    pub static RENAME_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
    /// Returned once on Unix after the next file to be removed was set aside, to stand in for a
    /// failure that leaves it there.
    pub static ASIDE_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
    /// While set on Linux, an entry is held by opening it for reading, as other Unix systems do.
    pub static PIN_BY_OPENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Returned once by the next `has_entry`, to stand in for a failed look.
    pub static HAS_ENTRY_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
    /// Returned once by the next `sync_directory`, to stand in for a failed flush.
    pub static SYNC_DIRECTORY_FAILURE: std::cell::RefCell<Option<io::Error>> =
        const { std::cell::RefCell::new(None) };
}

fn check_same(same: bool) -> io::Result<()> {
    let changed = || io::Error::other("another file has this name by now");
    same.then_some(()).ok_or_else(changed)
}

/// The volume and the file of an open file, as in `EntryInfo::id`. For `remove_file` it comes from the
/// file that was read, locked or created, which stays open until then; on Windows, from one opened
/// with `open_shared_file`, `lock_file` or for inspection, since another would refuse the removal.
pub fn created_id(file: &File) -> io::Result<[u64; 3]> {
    #[cfg(windows)]
    return win::file_id(file);
    #[cfg(unix)]
    Ok(unix::info(&unix::stat_file(file)?)?.id)
}

fn before_remove() {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = BEFORE_REMOVE.with(|hook| hook.borrow_mut().take()) {
        hook();
    }
}

/// The access list of `path` in text form, protection and inheritance flags included.
#[cfg(all(windows, any(test, feature = "test-support")))]
pub fn access_list_text(path: &Path) -> io::Result<String> {
    win::access_list_text(path)
}

/// `text` in the form `access_list_text` returns, with the SIDs Windows abbreviates replaced.
#[cfg(all(windows, any(test, feature = "test-support")))]
pub fn canonical_access_list(text: &str) -> io::Result<String> {
    win::canonical_access_list(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(user: &str, default_owner: &str) -> Identity {
        Identity {
            user: user.into(),
            default_owner: default_owner.into(),
        }
    }

    const USER: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    fn security(owner: &str, entries: &[Entry]) -> Security {
        Security {
            owner: owner.into(),
            dacl: Some(entries.to_vec()),
        }
    }

    /// Windows writes some SIDs back as aliases (the built-in administrator as `LA`), so the
    /// expected lists are compared in the form it writes.
    #[cfg(windows)]
    #[test]
    fn canonical_access_list_uses_the_aliases_windows_writes() {
        let text = |sid: &str| canonical_access_list(&format!("D:P(A;;FA;;;{sid})")).unwrap();
        assert_eq!(text("S-1-5-18"), "D:P(A;;FA;;;SY)");
        assert_eq!(text("S-1-5-32-544"), "D:P(A;;FA;;;BA)");
        assert_eq!(text(USER), format!("D:P(A;;FA;;;{USER})"));
    }

    #[test]
    fn windows_decision_accepts_only_the_user_and_machine_accounts() {
        let user = local(USER, USER);
        let private = [
            Entry::Allow(USER.into()),
            Entry::Allow("S-1-5-18".into()),
            Entry::Allow("S-1-5-32-544".into()),
            Entry::Deny,
        ];
        assert!(windows_private(&user, &security(USER, &private)).is_ok());
        for open in ["S-1-1-0", "S-1-5-11", "S-1-5-32-545", OTHER] {
            let entries = [Entry::Allow(USER.into()), Entry::Allow(open.into())];
            assert!(
                windows_private(&user, &security(USER, &entries)).is_err(),
                "{open}"
            );
        }
        let unsupported = [Entry::Allow(USER.into()), Entry::Other];
        assert!(windows_private(&user, &security(USER, &unsupported)).is_err());
        let null = Security {
            owner: USER.into(),
            dacl: None,
        };
        assert!(windows_private(&user, &null).is_err());
    }

    #[test]
    fn windows_decision_checks_the_owner() {
        let entries = [Entry::Allow(USER.into())];
        assert!(windows_private(&local(USER, USER), &security(OTHER, &entries)).is_err());
        // An elevated session gives its new objects the Administrators group as owner.
        let elevated = local(USER, "S-1-5-32-544");
        assert!(windows_private(&elevated, &security("S-1-5-32-544", &entries)).is_ok());
        assert!(windows_private(&local("", ""), &security("", &entries)).is_err());
    }

    #[test]
    fn only_a_session_whose_default_owner_is_the_user_creates_as_the_user() {
        assert!(local(USER, USER).creates_as_user());
        assert!(!local(USER, "S-1-5-32-544").creates_as_user());
        assert!(!local("", "").creates_as_user());
    }

    #[test]
    fn strict_windows_decision_rejects_administrators_access_and_ownership() {
        let admins = "S-1-5-32-544";
        let elevated = local(USER, admins);
        for security in [
            security(
                USER,
                &[Entry::Allow(USER.into()), Entry::Allow(admins.into())],
            ),
            security(admins, &[Entry::Allow(USER.into())]),
        ] {
            assert!(windows_private(&elevated, &security).is_ok());
            assert!(check_windows_private(&elevated, &security, true).is_err());
        }
    }

    #[test]
    fn unix_decision_requires_owner_and_mode_0700() {
        let user = local("1000", "1000");
        assert!(unix_private(&user, 1000, 0o40700).is_ok());
        assert!(unix_private(&user, 1001, 0o40700).is_err());
        for mode in [0o40777, 0o40755, 0o40720, 0o40702] {
            assert!(unix_private(&user, 1000, mode).is_err(), "{mode:o}");
        }
    }
}
