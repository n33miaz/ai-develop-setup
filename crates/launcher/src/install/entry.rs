use std::{ffi::OsStr, io, path::Path};

#[derive(Clone, Copy)]
pub(super) enum EntryKind {
    File,
    Directory,
}

pub(super) struct CheckedEntry<'a> {
    parent: platform::Parent,
    name: &'a OsStr,
    kind: EntryKind,
}

impl<'a> CheckedEntry<'a> {
    pub(super) fn open(root: &Path, relative: &'a Path, kind: EntryKind) -> io::Result<Self> {
        let mut components = relative.iter();
        let name = components
            .next_back()
            .ok_or_else(|| io::Error::other("missing planned entry name"))?;
        let parent = platform::Parent::open(root, components.as_path())?;
        if !parent.matches(name, kind)? {
            return Err(io::Error::other("entry changed since the plan"));
        }
        Ok(Self { parent, name, kind })
    }

    pub(super) fn read(&self) -> io::Result<std::fs::File> {
        let file = self.parent.read(self.name)?;
        if !super::is_plain_file(&file.metadata()?) {
            return Err(io::Error::other("expected a regular install file"));
        }
        Ok(file)
    }

    pub(super) fn remove(self) -> io::Result<()> {
        self.parent.remove(self.name, self.kind)
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat, unlinkat};
    use std::os::fd::OwnedFd;

    pub(super) struct Parent(OwnedFd);

    impl Parent {
        pub(super) fn open(root: &Path, relative: &Path) -> io::Result<Self> {
            let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
            let mut dir = open(root, flags, Mode::empty())?;
            for name in relative {
                dir = openat(&dir, name, flags, Mode::empty())?;
            }
            Ok(Self(dir))
        }

        pub(super) fn matches(&self, name: &OsStr, kind: EntryKind) -> io::Result<bool> {
            let stat = statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let expected = match kind {
                EntryKind::Directory => FileType::Directory,
                EntryKind::File => FileType::RegularFile,
            };
            Ok(FileType::from_raw_mode(stat.st_mode) == expected)
        }

        pub(super) fn read(&self, name: &OsStr) -> io::Result<std::fs::File> {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
            Ok(openat(&self.0, name, flags, Mode::empty())?.into())
        }

        pub(super) fn remove(&self, name: &OsStr, kind: EntryKind) -> io::Result<()> {
            let flags = match kind {
                EntryKind::Directory => AtFlags::REMOVEDIR,
                EntryKind::File => AtFlags::empty(),
            };
            Ok(unlinkat(&self.0, name, flags)?)
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::install::{is_plain_dir, is_plain_file};
    use std::{fs, os::windows::fs::OpenOptionsExt, path::PathBuf};
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    };

    pub(super) struct Parent {
        path: PathBuf,
        _directories: Vec<fs::File>,
    }

    impl Parent {
        pub(super) fn open(root: &Path, relative: &Path) -> io::Result<Self> {
            let mut path = fs::canonicalize(root.parent().expect("validated product root"))?;
            let mut directories = Vec::new();
            for name in root.file_name().into_iter().chain(relative.iter()) {
                path.push(name);
                // An attributes-only handle does not enforce the requested sharing restrictions.
                let dir = fs::OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES.0 | FILE_LIST_DIRECTORY.0)
                    .share_mode(FILE_SHARE_READ.0)
                    .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
                    .open(&path)?;
                if !is_plain_dir(&dir.metadata()?) {
                    return Err(io::Error::other("link or special entry in product folder"));
                }
                directories.push(dir);
            }
            Ok(Self {
                path,
                _directories: directories,
            })
        }

        pub(super) fn matches(&self, name: &OsStr, kind: EntryKind) -> io::Result<bool> {
            let meta = fs::symlink_metadata(self.path.join(name))?;
            Ok(match kind {
                EntryKind::Directory => is_plain_dir(&meta),
                EntryKind::File => is_plain_file(&meta),
            })
        }

        pub(super) fn read(&self, name: &OsStr) -> io::Result<fs::File> {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(self.path.join(name))
        }

        pub(super) fn remove(&self, name: &OsStr, kind: EntryKind) -> io::Result<()> {
            let path = self.path.join(name);
            match kind {
                EntryKind::Directory => fs::remove_dir(path),
                EntryKind::File => fs::remove_file(path),
            }
        }
    }
}
