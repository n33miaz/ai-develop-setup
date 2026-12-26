//! Unix: every entry is opened, renamed and removed relative to the folder held open
//! (`openat`, `renameat`, `unlinkat`), never following a link. No `unsafe`: the calls come
//! from `rustix`.

use std::fs::File;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::os::fd::OwnedFd;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, Stat, fstat, linkat, open, openat, renameat, statat, unlinkat,
};

use super::{EntryInfo, Kind};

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

/// Opens whatever `name` of the folder is, only so that its identity is not used again while the
/// handle lives. Linux needs no permission for that and takes a link itself; elsewhere a link or
/// an unreadable file is an error. Closing it releases no lock on Linux.
pub(super) fn pin(dir: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    let flags = ENTRY | OFlags::PATH;
    #[cfg(not(target_os = "linux"))]
    let flags = ENTRY | OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY;
    Ok(openat(dir, name, flags, Mode::empty())?)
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
