//! The preview pins identities without locking out changes. Execution opens every
//! candidate again, then retains the verified handles until their individual unlink.
use super::{BTreeMap, Path, UninstallPlan, digest, fs, io, is_plain_dir, is_plain_file};
use ads_private_dir::{RemovalEntry, RemovalTransaction};
use std::os::windows::fs::OpenOptionsExt;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
};

#[derive(Debug)]
pub(super) struct Identity {
    _pin: fs::File,
    id: [u64; 3],
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Identity {}

/// Fails unless the volume holding `pending` supplies file identities and transacted
/// removal. The receipt is opened in a transaction that is rolled back; nothing is staged.
pub(super) fn check_volume(pending: &Path) -> io::Result<()> {
    let path = fs::canonicalize(pending.parent().expect("versions directory"))?
        .join(pending.file_name().expect("pending receipt"));
    let identity = Identity::open(&path)?;
    let transaction = RemovalTransaction::begin()?;
    let entry = transaction.open(&path, true)?;
    if ads_private_dir::file_id(entry.file())? != identity.id {
        return Err(io::Error::other("pending receipt was replaced"));
    }
    Ok(())
}

impl Identity {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
            .open(path)?;
        let id = ads_private_dir::file_id(&file)?;
        if id[1..] == [0, 0] {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "filesystem did not supply a file identity",
            ));
        }
        Ok(Self { _pin: file, id })
    }
}

pub(super) struct Removal<'a> {
    files: Vec<RemovalEntry>,
    directories: BTreeMap<&'a Path, RemovalEntry>,
    retained_root: Option<RemovalEntry>,
    transaction: RemovalTransaction,
}

impl<'a> Removal<'a> {
    pub(super) fn prepare(plan: &'a UninstallPlan) -> io::Result<Self> {
        let remove_root = plan.dirs.contains(&plan.root);
        let transaction = RemovalTransaction::begin()?;
        let root_path = fs::canonicalize(plan.root.parent().expect("validated root"))?
            .join(plan.root.file_name().expect("validated root"));
        let root = transaction.open(&root_path, remove_root)?;
        let verify = |path: &Path, file: &fs::File, directory: bool| -> io::Result<()> {
            let meta = file.metadata()?;
            let kind_matches = if directory {
                is_plain_dir(&meta)
            } else {
                is_plain_file(&meta)
            };
            if !kind_matches || ads_private_dir::file_id(file)? != plan.identities[path].id {
                return Err(io::Error::other("planned entry was replaced"));
            }
            Ok(())
        };
        verify(&plan.root, root.file(), true)?;
        let mut directories = BTreeMap::from([(plan.root.as_path(), root)]);
        let child =
            |parents: &BTreeMap<&Path, RemovalEntry>, path: &Path| -> io::Result<RemovalEntry> {
                let parent = path
                    .parent()
                    .and_then(|p| parents.get(p))
                    .ok_or_else(|| io::Error::other("no verified parent directory"))?;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| io::Error::other("invalid entry name"))?;
                let relative = path.strip_prefix(&plan.root).map_err(io::Error::other)?;
                let opened = transaction.open(&root_path.join(relative), true)?;
                // A transacted open takes a path. Check its sole link against the held parent.
                if ads_private_dir::child_file_id(parent.file(), name)?
                    != ads_private_dir::file_id(opened.file())?
                {
                    return Err(io::Error::other("entry is outside the verified parent"));
                }
                Ok(opened)
            };
        // Path order puts ancestors first. Every child is opened relative to its parent.
        for path in plan.dirs.iter().filter(|p| **p != plan.root) {
            let file = child(&directories, path)?;
            verify(path, file.file(), true)?;
            directories.insert(path, file);
        }
        let mut files = Vec::new();
        for (path, hash) in &plan.files {
            let file = child(&directories, path)?;
            verify(path, file.file(), false)?;
            if digest(file.file())? != *hash {
                return Err(io::Error::other("file changed during uninstall"));
            }
            files.push(file);
        }
        let retained = if remove_root {
            None
        } else {
            directories.remove(plan.root.as_path())
        };
        Ok(Self {
            files,
            directories,
            retained_root: retained,
            transaction,
        })
    }

    pub(super) fn execute(self) -> io::Result<()> {
        for file in self
            .files
            .into_iter()
            .chain(self.directories.into_values().rev())
        {
            file.stage()?;
        }
        drop(self.retained_root);
        self.transaction.commit()
    }
}
