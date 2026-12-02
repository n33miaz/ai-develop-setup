use super::{BTreeMap, BTreeSet, Path, PathBuf, ProductRoot, Read, io};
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

pub(super) fn digest(mut file: impl Read) -> io::Result<[u8; 32]> {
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
        Ok(serde_json::from_reader(
            self.check_planned_file(path)?.read()?,
        )?)
    }

    pub(super) fn capture_receipt(
        &self,
        folder: &Path,
        version: &str,
        expected: Option<&Receipt>,
    ) -> io::Result<Receipt> {
        let (mut files, mut dirs) = (Vec::new(), Vec::new());
        self.list(folder, 1, &mut files, &mut dirs)?;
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
            let name = relative(&path)?;
            if expected.is_some_and(|record| !record.files.contains_key(&name)) {
                return Err(io::Error::other("unrecorded file in installed version"));
            }
            receipt
                .files
                .insert(name, digest(self.check_planned_file(&path)?.read()?)?);
        }
        if expected.is_some_and(|record| record != &receipt) {
            return Err(io::Error::other("version differs from its install receipt"));
        }
        Ok(receipt)
    }
}
