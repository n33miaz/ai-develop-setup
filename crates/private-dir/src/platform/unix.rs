//! Unix: every entry is opened, renamed and removed relative to the folder held open
//! (`openat`, `renameat`, `unlinkat`), never following a link. No `unsafe`: the calls come
//! from `rustix`.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, Stat, fstat, linkat, lstat, open, openat, renameat, statat,
    unlinkat,
};
use rustix::io::Errno;

use super::{EntryInfo, Identity, Kind, unix_parent};

const ENTRY: OFlags = OFlags::NOFOLLOW.union(OFlags::CLOEXEC);

pub(super) fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    let flags = ENTRY | OFlags::RDONLY | OFlags::DIRECTORY;
    Ok(open(path, flags, Mode::empty())?)
}

/// Where the open folder is now, as the kernel tells.
#[cfg(target_os = "linux")]
pub(super) fn path_of(dir: &OwnedFd) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn open_child_dir(dir: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    let flags = ENTRY | OFlags::RDONLY | OFlags::DIRECTORY;
    Ok(openat(dir, name, flags, Mode::empty())?)
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn remove_child_dir(dir: &OwnedFd, name: &str, child: &OwnedFd) -> io::Result<()> {
    // Unix removes an empty directory by name. Check that the opened directory was unlinked.
    unlinkat(dir, name, AtFlags::REMOVEDIR)?;
    if stat(child)?.st_nlink != 0 {
        return Err(io::Error::other("scratch folder identity changed"));
    }
    Ok(())
}

/// Checks `path` and every folder above it, from the root down: once a folder is accepted, only
/// root and the user can change what the next name in it is. `name` is what `path` will hold. If it
/// or the last folders of `path` are missing, the nearest folder that exists must keep others from
/// taking the free name. What a link points to may not be missing.
pub(super) fn check_folders(path: &Path, name: &OsStr, local: &Identity) -> io::Result<()> {
    /// As many links as Linux follows in one path.
    const MAX_LINKS: usize = 40;
    let mut links = 0;
    let mut current = PathBuf::from("/");
    let mut left = path.to_path_buf();
    // How many names of `path` itself are left; the other ones in `left` come from a link.
    let mut own = left.components().count();
    let mut is_own = true;
    let mut above = lstat("/")?;
    loop {
        let found = match lstat(&current) {
            Err(Errno::NOENT) if is_own && !has_parent_dir(&left) => {
                current.pop();
                return check_folder(&current, &above, local, true);
            }
            found => found?,
        };
        if FileType::from_raw_mode(found.st_mode) == FileType::Symlink {
            // The mode of a link means nothing, but its owner can change where it points.
            unix_parent(local, found.st_uid, found.st_gid, 0, || false, false)
                .map_err(|reason| refusal(&current, reason))?;
            links += 1;
            if links > MAX_LINKS {
                return Err(refusal(&current, "has too many links"));
            }
            left = std::fs::read_link(&current)?.join(&left);
            current.pop();
        } else {
            check_folder(&current, &found, local, false)?;
            above = found;
        }
        let mut rest = left.components();
        let Some(next) = rest.next() else {
            return match lstat(current.join(name)) {
                Err(Errno::NOENT) => check_folder(&current, &above, local, true),
                found => Ok(found.map(drop)?),
            };
        };
        let rest = rest.as_path().to_path_buf();
        match next {
            Component::RootDir => current = PathBuf::from("/"),
            // No link is left in `current`, so its text tells what is above it.
            Component::ParentDir => drop(current.pop()),
            Component::Normal(name) => current.push(name),
            Component::CurDir | Component::Prefix(_) => {}
        }
        left = rest;
        let count = left.components().count();
        is_own = count < own;
        own = own.min(count);
    }
}

fn check_folder(path: &Path, found: &Stat, local: &Identity, is_free: bool) -> io::Result<()> {
    let (owner, group, mode) = (found.st_uid, found.st_gid, mode_of(found));
    let has_list = || has_access_list(path, found);
    unix_parent(local, owner, group, mode, has_list, is_free)
        .map_err(|reason| refusal(path, reason))
}

fn refusal(folder: &Path, reason: &str) -> io::Error {
    let text = format!("the folder {} {reason}", folder.display());
    io::Error::new(io::ErrorKind::PermissionDenied, text)
}

fn has_parent_dir(path: &Path) -> bool {
    path.components().any(|part| part == Component::ParentDir)
}

/// Whether the folder has an extended access list. What cannot be read counts as one.
#[cfg(target_os = "linux")]
fn has_access_list(path: &Path, found: &Stat) -> bool {
    let look = || -> io::Result<bool> {
        let dir = open_dir(path)?;
        if !same(&stat(&dir)?, found) {
            return Err(io::Error::other("the folder is another one by now"));
        }
        match rustix::fs::fgetxattr(&dir, "system.posix_acl_access", &mut [0u8; 0]) {
            Err(Errno::NODATA | Errno::OPNOTSUPP) => Ok(false),
            found => Ok(found.map(|_| true)?),
        }
    };
    look().unwrap_or(true)
}

/// Outside Linux no list is looked for: the bits of the group are taken as its permission.
#[cfg(not(target_os = "linux"))]
fn has_access_list(_: &Path, _: &Stat) -> bool {
    false
}

// The type of this field differs between systems.
#[allow(clippy::unnecessary_cast)]
fn mode_of(stat: &Stat) -> u32 {
    stat.st_mode as u32
}

pub(super) fn stat(fd: &OwnedFd) -> io::Result<Stat> {
    Ok(fstat(fd)?)
}

pub(super) fn stat_file(file: &File) -> io::Result<Stat> {
    Ok(fstat(file)?)
}

pub(super) fn kind(stat: &Stat) -> Kind {
    match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => Kind::Dir,
        FileType::RegularFile => Kind::File,
        _ => Kind::Other,
    }
}

/// Opens the file `name` of the folder for reading and writing, created with mode 0600 when
/// missing. An existing file keeps its own owner and mode: the caller checks them.
pub(super) fn open_or_create(dir: &OwnedFd, name: &str) -> io::Result<File> {
    let flags = ENTRY | OFlags::RDWR | OFlags::CREATE;
    Ok(openat(dir, name, flags, Mode::from_raw_mode(0o600))?.into())
}

/// Creates the new file `name` of the folder with mode 0600, open for writing.
pub(super) fn create_new(dir: &OwnedFd, name: &str) -> io::Result<File> {
    let flags = ENTRY | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL;
    Ok(openat(dir, name, flags, Mode::from_raw_mode(0o600))?.into())
}

/// Opens the entry `name` of the folder itself to read what it is; a link is not followed
/// (`ELOOP`) and a FIFO does not block.
pub(super) fn open_entry(dir: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    let flags = ENTRY | OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY;
    Ok(openat(dir, name, flags, Mode::empty())?)
}

/// What `name` of the folder is and, when it can be opened, a handle that keeps its identity from
/// being used again. Without one: what is not a plain file, or a file that may not be opened.
pub(super) fn pin_if_allowed(dir: &OwnedFd, name: &str) -> io::Result<(Stat, Option<OwnedFd>)> {
    let error = match pin(dir, name) {
        Ok(held) => return Ok((stat(&held)?, Some(held))),
        Err(error) => error,
    };
    let found = stat_at(dir, name)?;
    let denied = error.kind() == io::ErrorKind::PermissionDenied;
    match denied || kind(&found) != Kind::File {
        true => Ok((found, None)),
        false => Err(error),
    }
}

/// Opens whatever `name` of the folder is. Linux needs no permission for that and takes a link
/// itself. Elsewhere it takes reading or, when that is refused, writing; neither changes the file.
/// Closing it releases no lock on Linux.
fn pin(dir: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    let reading = ENTRY | OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY;
    #[cfg(target_os = "linux")]
    if !by_opening() {
        let flags = ENTRY | OFlags::PATH;
        return Ok(openat(dir, name, flags, Mode::empty())?);
    }
    let open = |flags| openat(dir, name, flags, Mode::empty());
    match open(reading) {
        Err(rustix::io::Errno::ACCESS) => Ok(open(
            ENTRY | OFlags::WRONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
        )?),
        opened => Ok(opened?),
    }
}

/// Whether an entry is held by opening it: always outside Linux, and on Linux when a test asks.
fn by_opening() -> bool {
    #[cfg(all(target_os = "linux", any(test, feature = "test-support")))]
    return crate::PIN_BY_OPENING.get();
    #[cfg(not(all(target_os = "linux", any(test, feature = "test-support"))))]
    cfg!(not(target_os = "linux"))
}

/// What `name` of the folder is right now, without following a link.
pub(super) fn stat_at(dir: &OwnedFd, name: &str) -> io::Result<Stat> {
    Ok(statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?)
}

// The types of these fields differ between systems.
#[allow(clippy::unnecessary_cast)]
pub(super) fn info(stat: &Stat) -> io::Result<EntryInfo> {
    let seconds = stat.st_mtime as i64;
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let modified = match seconds < 0 {
        true => UNIX_EPOCH.checked_sub(whole),
        false => UNIX_EPOCH.checked_add(whole),
    };
    let part = Duration::from_nanos(stat.st_mtime_nsec as u64);
    let modified = modified.and_then(|time| time.checked_add(part));
    Ok(EntryInfo {
        plain: kind(stat) == Kind::File,
        len: stat.st_size as u64,
        modified: modified.ok_or(io::ErrorKind::InvalidData)?,
        id: [stat.st_dev as u64, stat.st_ino as u64, 0],
    })
}

pub(super) fn same(left: &Stat, right: &Stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

pub(super) fn remove(dir: &OwnedFd, name: &str) -> io::Result<()> {
    Ok(unlinkat(dir, name, AtFlags::empty())?)
}

/// Gives the file `from` the second name `to`; unlike a rename, never over another file.
pub(super) fn link(dir: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
    Ok(linkat(dir, from, dir, to, AtFlags::empty())?)
}

pub(super) fn rename(dir: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
    Ok(renameat(dir, from, dir, to)?)
}
