use super::{BTreeMap, BTreeSet, Instant, Path, PathBuf, ProductRoot, Read, fs, io};
use crate::verify;
use ads_contracts::RecordUpdateManifestV1;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A local record of a completed population, kept outside the package directory.
#[derive(Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) version: String,
    pub(super) files: BTreeMap<PathBuf, [u8; 32]>,
    pub(super) directories: BTreeSet<PathBuf>,
}

impl Receipt {
    /// Whether `manifest` names this version and lists exactly its files, with the same digests.
    pub(super) fn records(&self, manifest: &RecordUpdateManifestV1) -> bool {
        let listed = manifest.files.as_slice();
        self.version == manifest.build.as_str()
            && self.files.len() == listed.len()
            && listed.iter().all(|item| {
                self.files
                    .get(Path::new(item.path.as_str()))
                    .is_some_and(|digest| verify::digest_text(digest) == item.sha256.as_str())
            })
    }
}

/// Keep interrupted writes inside the unpublished staging folder. Publish the
/// complete receipt under a new name so a competing pending receipt survives.
pub(super) fn publish_pending(
    staging: &Path,
    pending: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_WRITE, FILE_SHARE_READ};
        options
            .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
            .share_mode(FILE_SHARE_READ.0);
    }
    for index in 0u64.. {
        let temp = staging.join(format!(".receipt.{index}.tmp"));
        let mut file = match options.open(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        write(&mut file)?;
        file.sync_all()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            let directory = fs::OpenOptions::new()
                .read(true)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(pending.parent().expect("versions directory"))?;
            if !super::is_plain_dir(&directory.metadata()?) {
                return Err(io::Error::other("invalid receipt directory"));
            }
            return ads_private_dir::publish_new(
                &file,
                &directory,
                pending
                    .file_name()
                    .and_then(|s| s.to_str())
                    .expect("validated version"),
            );
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::fs::{CWD, RenameFlags, renameat_with};
            return Ok(renameat_with(
                CWD,
                &temp,
                CWD,
                pending,
                RenameFlags::NOREPLACE,
            )?);
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "exclusive receipt publication unavailable",
        ));
    }
    Err(io::Error::other("no available receipt temporary name"))
}

pub(super) fn digest(file: impl Read) -> io::Result<[u8; 32]> {
    digest_until(file, None)
}

/// Fails with `TimedOut` once `deadline` has passed; `None` never expires.
pub(super) fn check_deadline(deadline: Option<Instant>) -> io::Result<()> {
    if deadline.is_some_and(|limit| Instant::now() >= limit) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "deadline passed while reading the installed version",
        ));
    }
    Ok(())
}

/// Reads through `inner`, checking `deadline` before every read.
struct UntilReader<R> {
    inner: R,
    deadline: Option<Instant>,
}

impl<R: Read> Read for UntilReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        check_deadline(self.deadline)?;
        self.inner.read(buffer)
    }
}

pub(super) fn digest_until(file: impl Read, deadline: Option<Instant>) -> io::Result<[u8; 32]> {
    let mut file = UntilReader {
        inner: file,
        deadline,
    };
    let mut hash = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buffer[..count]);
    }
}

impl ProductRoot {
    pub(super) fn read_receipt(&self, path: &Path) -> io::Result<Receipt> {
        self.read_receipt_until(path, None)
    }

    pub(super) fn read_receipt_until(
        &self,
        path: &Path,
        deadline: Option<Instant>,
    ) -> io::Result<Receipt> {
        check_deadline(deadline)?;
        let inner = self.check_planned_file(path)?.read()?;
        Ok(serde_json::from_reader(UntilReader { inner, deadline })?)
    }

    pub(super) fn capture_receipt(
        &self,
        folder: &Path,
        version: &str,
        expected: Option<&Receipt>,
    ) -> io::Result<Receipt> {
        self.capture_receipt_until(folder, version, expected, None)
    }

    /// With a `deadline`, stops with `TimedOut` once it has passed: while listing, between reads
    /// and before accepting the result, so an empty version cannot pass a spent deadline.
    pub(super) fn capture_receipt_until(
        &self,
        folder: &Path,
        version: &str,
        expected: Option<&Receipt>,
        deadline: Option<Instant>,
    ) -> io::Result<Receipt> {
        check_deadline(deadline)?;
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        self.list(folder, 1, deadline, &mut files, &mut dirs)?;
        let relative = |path: &Path| -> io::Result<PathBuf> {
            Ok(path
                .strip_prefix(folder)
                .map_err(io::Error::other)?
                .to_owned())
        };
        let directories = dirs
            .iter()
            .skip(1)
            .map(|path| relative(path))
            .collect::<io::Result<_>>()?;
        let mut receipt = Receipt {
            version: version.to_owned(),
            directories,
            files: BTreeMap::new(),
        };
        for path in files {
            check_deadline(deadline)?;
            let name = relative(&path)?;
            if expected.is_some_and(|record| !record.files.contains_key(&name)) {
                return Err(io::Error::other("unrecorded file in installed version"));
            }
            receipt.files.insert(
                name,
                digest_until(self.check_planned_file(&path)?.read()?, deadline)?,
            );
        }
        check_deadline(deadline)?;
        if expected.is_some_and(|record| record != &receipt) {
            return Err(io::Error::other("version differs from its install receipt"));
        }
        Ok(receipt)
    }
}
