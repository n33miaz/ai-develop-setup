//! The uninstall plan: what a confirmed uninstall removes, and how each entry is unlinked.

#[cfg(windows)]
use super::removal;
use super::{
    BTreeMap, BTreeSet, ControlDir, MAX_VERSION_LEN, Path, PathBuf, ProductRoot, Read, digest,
    exists, fs, io, receipt, safe_name,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UninstallPlan {
    pub(super) root: PathBuf,
    pub(super) files: BTreeMap<PathBuf, [u8; 32]>,
    pub(super) dirs: BTreeSet<PathBuf>,
    #[cfg(windows)]
    pub(super) identities: BTreeMap<PathBuf, removal::Identity>,
}

impl UninstallPlan {
    pub(super) fn record_version(&mut self, folder: &Path, receipt: receipt::Receipt) {
        self.dirs.insert(folder.to_owned());
        self.dirs
            .extend(receipt.directories.into_iter().map(|p| folder.join(p)));
        self.files.extend(
            receipt
                .files
                .into_iter()
                .map(|(p, hash)| (folder.join(p), hash)),
        );
    }

    #[cfg(windows)]
    pub(super) fn pin(&mut self) -> io::Result<()> {
        if self.entries().next().is_some() {
            self.identities = self
                .entries()
                .filter(|path| *path != self.root)
                .chain(std::iter::once(self.root.as_path()))
                .map(|path| Ok((path.to_owned(), removal::Identity::open(path)?)))
                .collect::<io::Result<_>>()?;
        }
        Ok(())
    }

    pub(super) fn remove_with(&self, unlink: Unlink) -> io::Result<()> {
        if self.entries().next().is_none() {
            return Ok(());
        }
        match unlink {
            #[cfg(windows)]
            Unlink::Verified => removal::Removal::prepare(self)?.execute(),
            Unlink::Unsupported => Err(unlink_unsupported()),
        }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().chain(&self.dirs).map(PathBuf::as_path)
    }
}

/// How removal unlinks an entry it has verified. Tests inject `Unsupported` on any platform.
#[derive(Clone, Copy, Debug)]
pub(super) enum Unlink {
    /// Each entry is removed through the open handle that verified it.
    #[cfg(windows)]
    Verified,
    /// The platform cannot unlink the verified open entry, so nothing is removed.
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
}

impl Unlink {
    #[cfg(windows)]
    pub(super) const PLATFORM: Self = Self::Verified;
    #[cfg(not(windows))]
    pub(super) const PLATFORM: Self = Self::Unsupported;

    pub(super) fn check_volume(self, _pending: &Path) -> io::Result<()> {
        match self {
            #[cfg(windows)]
            Self::Verified => removal::check_volume(_pending),
            Self::Unsupported => Err(unlink_unsupported()),
        }
    }
}

impl ProductRoot {
    /// Lists what an uninstall would remove, without removing anything (dry run).
    pub(crate) fn plan_uninstall(&self) -> io::Result<UninstallPlan> {
        self.plan_uninstall_with(Unlink::PLATFORM)
    }

    pub(super) fn plan_uninstall_with(&self, unlink: Unlink) -> io::Result<UninstallPlan> {
        let plan = self.inventory()?;
        if plan.entries().next().is_some() {
            match unlink {
                #[cfg(windows)]
                Unlink::Verified => {
                    removal::Removal::prepare(&plan)?;
                }
                Unlink::Unsupported => return Err(unlink_unsupported()),
            }
        }
        Ok(plan)
    }

    pub(super) fn inventory(&self) -> io::Result<UninstallPlan> {
        let mut plan = UninstallPlan {
            root: self.path.clone(),
            ..UninstallPlan::default()
        };
        let _root = match ControlDir::open_user_owned(&self.path, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(plan),
            result => result?,
        };
        let versions = self.versions_dir();
        if exists(&versions)? {
            let _versions = ControlDir::open_user_owned(&versions, false)?;
            let mut members = BTreeSet::new();
            let mut accounted = BTreeSet::new();
            for entry in fs::read_dir(&versions)? {
                let path = entry?.path();
                members.insert(path.clone());
                let version = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| io::Error::other("unrecognized version entry"))?;
                if version.starts_with('.') {
                    continue;
                }
                if !safe_name(version, MAX_VERSION_LEN) {
                    return Err(io::Error::other("unrecognized version entry"));
                }
                let _version = ControlDir::open_user_owned(&path, false)?;
                let installed = versions.join(format!(".{version}.receipt"));
                let record = if exists(&installed)? {
                    installed
                } else {
                    versions.join(format!(".{version}.pending"))
                };
                let mut bytes = Vec::new();
                self.check_planned_file(&record)?
                    .read()?
                    .read_to_end(&mut bytes)?;
                let expected = serde_json::from_slice(&bytes)?;
                let receipt = self.capture_receipt(&path, version, Some(&expected))?;
                plan.record_version(&path, receipt);
                plan.files.insert(record.clone(), digest(bytes.as_slice())?);
                accounted.extend([path, record]);
            }
            if members != accounted {
                return Err(io::Error::other("unrecorded entry in versions directory"));
            }
            if !accounted.is_empty() {
                plan.dirs.insert(versions);
            }
        }
        if exists(&self.pointer())? {
            let version = self.read_pointer()?;
            if !safe_name(&version, MAX_VERSION_LEN)
                || !plan.dirs.contains(&self.versions_dir().join(&version))
            {
                return Err(io::Error::other("current version is missing"));
            }
            plan.files
                .insert(self.pointer(), digest(version.as_bytes())?);
        }
        if !plan.dirs.is_empty() {
            let mut remove_root = true;
            for entry in fs::read_dir(&self.path)? {
                let path = entry?.path();
                if !plan.files.contains_key(&path) && !plan.dirs.contains(&path) {
                    remove_root = false;
                    break;
                }
            }
            if remove_root {
                plan.dirs.insert(self.path.clone());
            }
        }
        #[cfg(windows)]
        plan.pin()?;
        Ok(plan)
    }

    /// The caller backs up the installation and confirms the dry run before passing it here.
    pub(crate) fn uninstall(&self, plan: &UninstallPlan) -> io::Result<()> {
        self.uninstall_with(plan, Unlink::PLATFORM)
    }

    pub(super) fn uninstall_with(&self, plan: &UninstallPlan, unlink: Unlink) -> io::Result<()> {
        if plan.root != self.path || &self.inventory()? != plan {
            return Err(io::Error::other(
                "installation changed since the confirmed plan",
            ));
        }
        plan.remove_with(unlink)?;
        for path in plan.entries() {
            if exists(path)? {
                return Err(io::Error::other(
                    "planned entry still present after uninstall",
                ));
            }
        }
        Ok(())
    }
}

fn unlink_unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot unlink the verified open entry on this platform",
    )
}
