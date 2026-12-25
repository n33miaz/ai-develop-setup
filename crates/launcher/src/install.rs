//! Per-user install layout and a safe uninstall.
//!
//! The product root holds one folder per version plus a pointer file naming the current one.
//! Uninstall never deletes recursively: it lists every entry first, then removes files and empty
//! folders one literal path at a time, each checked to lie under the product root.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::Instant,
};

use ads_contracts::RecordUpdateManifestV1;
use ads_private_dir::{ControlDir, Identity, create_dir, is_held};
use serde::Deserialize;

mod copy;
mod entry;
mod receipt;
#[cfg(windows)]
mod removal;
pub(crate) use copy::copy_package;
use entry::{CheckedEntry, EntryKind};
use receipt::digest;

const INSTALLER_TOML: &str = include_str!("../../../defaults/installer.toml");
const MAX_VERSION_LEN: usize = 64;
/// The launcher in a package and, under the same name, the stable copy in the product root.
pub(crate) const LAUNCHER_FILE: &str = "ads-launcher.exe";

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layout {
    product_dir_name: String,
    versions_dir_name: String,
    current_file_name: String,
    uninstall_max_depth: usize,
}

impl Layout {
    pub(crate) fn load() -> io::Result<Self> {
        let defaults: toml::Table = toml::from_str(INSTALLER_TOML)
            .map_err(|_| io::Error::other("invalid installer defaults"))?;
        let layout_defaults = toml::Table::from_iter([
            (
                "product_dir_name".into(),
                defaults["product_dir_name"].clone(),
            ),
            (
                "versions_dir_name".into(),
                defaults["versions_dir_name"].clone(),
            ),
            (
                "current_file_name".into(),
                defaults["current_file_name"].clone(),
            ),
            (
                "uninstall_max_depth".into(),
                defaults["uninstall_max_depth"].clone(),
            ),
        ]);
        let layout: Self = layout_defaults
            .try_into()
            .map_err(|_| io::Error::other("invalid installer defaults"))?;
        layout.validate()?;
        Ok(layout)
    }

    /// Checks the four layout settings of a parsed config with the same rules `load` applies.
    pub(crate) fn from_settings(
        product_dir_name: &str,
        versions_dir_name: &str,
        current_file_name: &str,
        uninstall_max_depth: usize,
    ) -> io::Result<Self> {
        let layout = Self {
            product_dir_name: product_dir_name.to_owned(),
            versions_dir_name: versions_dir_name.to_owned(),
            current_file_name: current_file_name.to_owned(),
            uninstall_max_depth,
        };
        layout.validate()?;
        Ok(layout)
    }

    fn validate(&self) -> io::Result<()> {
        let invalid = |key: &str, other: Option<&str>| {
            Err(io::Error::other(match other {
                Some(other) => format!("{key} repeats {other}"),
                None => format!("{key} is not a safe name"),
            }))
        };
        let names = [
            ("product_dir_name", &self.product_dir_name),
            ("versions_dir_name", &self.versions_dir_name),
            ("current_file_name", &self.current_file_name),
        ];
        for (i, (key, name)) in names.iter().enumerate() {
            if !safe_name(name, 64) {
                return invalid(key, None);
            }
            if let Some((other, _)) = names[..i].iter().find(|(_, other)| same_name(other, name)) {
                return invalid(key, Some(other));
            }
        }
        // The pointer's temporary file is a sibling too; it must not take another entry's name.
        let temp = self.pointer_temp_name();
        if let Some((other, _)) = names.iter().find(|(_, name)| same_name(name, &temp)) {
            return invalid("current_file_name", Some(other));
        }
        if !(1..=256).contains(&self.uninstall_max_depth) {
            return Err(io::Error::other(
                "uninstall_max_depth must be between 1 and 256",
            ));
        }
        Ok(())
    }

    fn pointer_temp_name(&self) -> String {
        format!("{}.tmp", self.current_file_name)
    }

    /// The product root for `data_dir`, validated against the protected folders.
    pub(crate) fn root_in(
        &self,
        data_dir: &Path,
        protected: &[PathBuf],
    ) -> io::Result<ProductRoot> {
        self.root(&data_dir.join(&self.product_dir_name), protected)
    }

    /// Accepts only an absolute, normalized path that ends in the product folder name and is
    /// neither a drive root, nor a protected folder (such as the user profile), nor an ancestor of one.
    pub(crate) fn root(&self, path: &Path, protected: &[PathBuf]) -> io::Result<ProductRoot> {
        let refuse = |why: &str| Err(io::Error::other(format!("refused product root: {why}")));
        if path.as_os_str().is_empty() {
            return refuse("empty");
        }
        if !path.is_absolute() {
            return refuse("not absolute");
        }
        let mut normals = 0;
        for component in path.components() {
            match component {
                Component::Normal(_) => normals += 1,
                Component::ParentDir | Component::CurDir => return refuse("not normalized"),
                _ => {}
            }
        }
        // A drive or filesystem root has no normal component; the product folder plus its parent make two.
        if normals < 2 || path.parent().is_none() {
            return refuse("too close to the filesystem root");
        }
        let last = path.file_name().and_then(|name| name.to_str());
        if !last.is_some_and(|name| same_name(name, &self.product_dir_name)) {
            return refuse("not the product folder name");
        }
        if protected.iter().any(|guard| starts_with(guard, path)) {
            return refuse("is or contains a protected folder");
        }
        Ok(ProductRoot {
            path: path.components().collect(),
            layout: self.clone(),
        })
    }
}

/// The content of the current pointer, read by `ProductRoot::pointer_target`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PointerTarget {
    Missing,
    Named(String),
    Invalid,
}

/// The folders of a start that belongs to an installation.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InstalledStart {
    /// The product root, which also holds the control folder.
    pub(crate) root: PathBuf,
    /// The version folder the programs come from.
    pub(crate) programs: PathBuf,
}

/// The digest of `file` as a manifest writes it.
pub(crate) fn digest_of(file: fs::File) -> io::Result<String> {
    digest(file).map(|digest| crate::verify::digest_text(&digest))
}

/// What `place_launcher` left in the product root, with the digest of the file there.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Placed {
    Written(String),
    Unchanged(String),
    /// An earlier launcher could not be replaced, for example because it is running.
    Kept(String),
}

/// The installation a launcher in `dir` belongs to: `dir` is the product root, or one of its
/// version folders. `None` for a loose or development folder. An installation without a usable
/// current version is an error, so that nothing is created for it.
pub(crate) fn installed_start(
    dir: &Path,
    protected: &[PathBuf],
) -> io::Result<Option<InstalledStart>> {
    let layout = Layout::load()?;
    let product = |path: &Path| -> io::Result<Option<ProductRoot>> {
        let Ok(product) = layout.root(path, protected) else {
            return Ok(None);
        };
        let holds = |path: &Path, plain: fn(&fs::Metadata) -> bool| match fs::symlink_metadata(path)
        {
            Ok(meta) => Ok(plain(&meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        };
        // Versions without a pointer are a damaged installation, not a loose folder.
        let installed = holds(&product.versions_dir(), is_plain_dir)?;
        Ok(installed.then_some(product))
    };
    if let Some(product) = product(dir)? {
        let version = product.current_version()?.ok_or_else(|| {
            io::Error::other("the current version is not installed; run --doctor for details")
        })?;
        return Ok(Some(InstalledStart {
            programs: product.version_dir(&version),
            root: product.path,
        }));
    }
    let (Some(name), Some(versions)) = (dir.file_name().and_then(|n| n.to_str()), dir.parent())
    else {
        return Ok(None);
    };
    let Some(product) = versions.parent().map(product).transpose()?.flatten() else {
        return Ok(None);
    };
    let in_versions = versions
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| same_name(name, &layout.versions_dir_name));
    if !in_versions || !product.has_receipt(name)? {
        return Ok(None);
    }
    Ok(Some(InstalledStart {
        programs: dir.to_owned(),
        root: product.path,
    }))
}

/// The user's local data folder.
pub(crate) fn local_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    } else {
        xdg_data_dir(env::var_os("XDG_DATA_HOME"), env::var_os("HOME"))
    }
}

/// `XDG_DATA_HOME` counts only when absolute (the XDG spec ignores empty or relative values);
/// otherwise `$HOME/.local/share`.
fn xdg_data_dir(xdg_data_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    xdg_data_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| Path::new(&home).join(".local/share")))
        .filter(|dir| dir.is_absolute())
}

/// Folders no product root may equal or contain.
pub(crate) fn protected_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for name in ["USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA"] {
        if let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) {
            folders.push(PathBuf::from(value));
        }
    }
    folders.extend(local_data_dir());
    folders
}

/// Whether a failed check of an installed version may still succeed by asking again: the deadline
/// ran out, or another process (an antivirus scan, an indexer) briefly holds a file or folder it
/// needs.
pub(crate) fn is_transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    ) || is_held(error)
}

#[derive(Debug)]
pub(crate) struct ProductRoot {
    path: PathBuf,
    layout: Layout,
}

impl ProductRoot {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The folder of an installed `version`, which the caller has already checked.
    pub(crate) fn version_dir(&self, version: &str) -> PathBuf {
        self.versions_dir().join(version)
    }

    fn versions_dir(&self) -> PathBuf {
        self.path.join(&self.layout.versions_dir_name)
    }

    fn pointer(&self) -> PathBuf {
        self.path.join(&self.layout.current_file_name)
    }

    fn pointer_temp(&self) -> PathBuf {
        self.path.join(self.layout.pointer_temp_name())
    }

    /// Unpacks a version into its own folder through `populate`, then makes it current.
    /// The folder appears only complete (staged, then renamed) and the pointer changes last, atomically.
    pub(crate) fn install_version(
        &self,
        version: &str,
        populate: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.install_with(version, populate, Unlink::PLATFORM, fs::File::sync_all)
    }

    fn install_with(
        &self,
        version: &str,
        populate: impl FnOnce(&Path) -> io::Result<()>,
        unlink: Unlink,
        sync_pointer: impl FnMut(&fs::File) -> io::Result<()>,
    ) -> io::Result<()> {
        if !safe_name(version, MAX_VERSION_LEN) {
            return Err(io::Error::other("invalid version name"));
        }
        fs::create_dir_all(self.path.parent().expect("validated product root"))?;
        let _root = ControlDir::open_user_owned(&self.path, true)?;
        let versions = self.versions_dir();
        let _versions = ControlDir::open_user_owned(&versions, true)?;
        let target = versions.join(version);
        let pending = versions.join(format!(".{version}.pending"));
        let installed = versions.join(format!(".{version}.receipt"));
        let published = exists(&target)?;
        if exists(&installed)? || (published && !exists(&pending)?) {
            return Err(io::Error::other(
                "version already installed without a pending activation",
            ));
        }
        if published && exists(&pending)? && self.pointer_names(version)? {
            // The pointer already switched and only the receipt rename failed: nothing to stage.
            let expected = self.read_receipt(&pending)?;
            let _target = ControlDir::open_user_owned(&target, false)?;
            self.capture_receipt(&target, version, Some(&expected))?;
            return seal_receipt(&pending, &installed, version);
        }

        let _target = if published {
            Some(ControlDir::open_user_owned(&target, false)?)
        } else {
            None
        };
        // A retry checks the package in one fixed folder and removes it before switching, so
        // it never piles up; a volume that cannot remove it is refused before it is created.
        let staging = if published {
            self.check_planned_file(&pending)?;
            unlink.check_volume(&pending)?;
            versions.join(format!(".{version}.verify"))
        } else {
            versions.join(format!(".{version}.partial"))
        };
        match create_dir(&staging, &Identity::current()?) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "staging folder {} is left from an interrupted install; back it up and \
                         move it out of the installation, then install again",
                        staging.display()
                    ),
                ));
            }
            result => result?,
        }
        let staged = self.stage(&staging, version, populate, &pending, published);
        if published {
            let checked = staged.and_then(|expected| {
                self.capture_receipt(&target, version, Some(&expected))
                    .map(drop)
            });
            // Removed even when the check failed; if removal fails too, the folder is kept.
            let removed = self.remove_scratch(&staging, version, unlink);
            checked.and(removed)?;
        } else {
            staged?;
            publish_version(&staging, &target)?;
        }
        self.activate(&_root, version, sync_pointer)?;
        seal_receipt(&pending, &installed, version)
    }

    fn pointer_names(&self, version: &str) -> io::Result<bool> {
        Ok(exists(&self.pointer())? && self.read_pointer()? == version)
    }

    /// Populates `staging` and returns its receipt, checked against the pending one or published.
    fn stage(
        &self,
        staging: &Path,
        version: &str,
        populate: impl FnOnce(&Path) -> io::Result<()>,
        pending: &Path,
        published: bool,
    ) -> io::Result<receipt::Receipt> {
        let _held = ControlDir::open_user_owned(staging, false)?;
        populate(staging)?;
        let expected = self.capture_receipt(staging, version, None)?;
        if published || exists(pending)? {
            if self.read_receipt(pending)? != expected {
                return Err(io::Error::other("package differs from pending activation"));
            }
        } else {
            receipt::publish_pending(staging, pending, |file| {
                Ok(serde_json::to_writer(file, &expected)?)
            })?;
        }
        Ok(expected)
    }

    /// Removes a verification folder this run created, with the same checks as an uninstall.
    fn remove_scratch(&self, staging: &Path, version: &str, unlink: Unlink) -> io::Result<()> {
        let receipt = self.capture_receipt(staging, version, None)?;
        let mut scratch = UninstallPlan {
            root: staging.to_owned(),
            ..Default::default()
        };
        scratch.record_version(staging, receipt);
        #[cfg(windows)]
        scratch.pin()?;
        scratch.remove_with(unlink)
    }

    fn activate(
        &self,
        _root: &ControlDir,
        version: &str,
        sync_pointer: impl FnMut(&fs::File) -> io::Result<()>,
    ) -> io::Result<()> {
        if exists(&self.pointer())? {
            self.recorded_pointer()?;
        }
        self.write_pointer(_root, version, sync_pointer)
    }

    /// Replaces the pointer atomically. The caller has already checked what it named.
    fn write_pointer(
        &self,
        _root: &ControlDir,
        version: &str,
        mut sync_pointer: impl FnMut(&fs::File) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut temp = self.pointer_temp();
        for attempt in 0u64.. {
            #[cfg(windows)]
            {
                let name = temp
                    .file_name()
                    .and_then(|name| name.to_str())
                    .expect("validated temp name");
                if _root.try_publish_with_temp(
                    &self.layout.current_file_name,
                    name,
                    version.as_bytes(),
                    &mut sync_pointer,
                )? {
                    return Ok(());
                }
            }
            #[cfg(not(windows))]
            match fs::File::create_new(&temp) {
                Ok(mut file) => {
                    // Unix cannot unlink an open file by identity. Keep a failed temp in place.
                    io::Write::write_all(&mut file, version.as_bytes())?;
                    sync_pointer(&file)?;
                    drop(file);
                    return fs::rename(&temp, self.pointer());
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            if !is_plain_file(&fs::symlink_metadata(&temp)?) {
                return Err(io::Error::other("unexpected pointer temporary entry"));
            }
            temp = self
                .path
                .join(format!(".{}.{attempt}.tmp", self.layout.current_file_name));
        }
        Err(io::Error::other("no available pointer temporary name"))
    }

    fn read_pointer(&self) -> io::Result<String> {
        let mut version = String::new();
        self.check_planned_file(&self.pointer())?
            .read()?
            .take((MAX_VERSION_LEN + 1) as u64)
            .read_to_string(&mut version)?;
        Ok(version)
    }

    fn recorded_pointer(&self) -> io::Result<String> {
        let version = self.read_pointer()?;
        if safe_name(&version, MAX_VERSION_LEN) {
            for suffix in ["receipt", "pending"] {
                let record = self.versions_dir().join(format!(".{version}.{suffix}"));
                if exists(&record)? && self.read_receipt(&record)?.version == version {
                    return Ok(version);
                }
            }
        }
        Err(io::Error::other(
            "current pointer has no matching install receipt",
        ))
    }

    /// The current version, or `None` when the pointer is missing or names no installed folder.
    /// A folder that cannot be checked, for example while another process holds it, is an error.
    /// The pointer holds exactly the version name; any other byte, a newline included, names none.
    pub(crate) fn current_version(&self) -> io::Result<Option<String>> {
        let _root = match ControlDir::open_user_owned(&self.path, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let text = match self.read_pointer() {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let version = text.as_str();
        let versions = self.versions_dir();
        let _versions = match ControlDir::open_user_owned(&versions, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if !safe_name(version, MAX_VERSION_LEN)
            || !self.is_planned_entry(&versions.join(version), EntryKind::Directory)?
        {
            return Ok(None);
        }
        ControlDir::open_user_owned(&versions.join(version), false)?;
        Ok(Some(version.to_owned()))
    }

    /// What the current pointer names, without checking that the version is installed. A name
    /// that is not a valid version name is reported as invalid and never returned.
    pub(crate) fn pointer_target(&self) -> io::Result<PointerTarget> {
        let _root = match ControlDir::open_user_owned(&self.path, false) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(PointerTarget::Missing);
            }
            result => result?,
        };
        match self.read_pointer() {
            Ok(text) if safe_name(&text, MAX_VERSION_LEN) => Ok(PointerTarget::Named(text)),
            Ok(_) => Ok(PointerTarget::Invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(PointerTarget::Missing),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Ok(PointerTarget::Invalid),
            Err(error) => Err(error),
        }
    }

    /// Whether `version` is current and its receipt is finalized: nothing is left to install.
    pub(crate) fn is_installed_current(&self, version: &str) -> io::Result<bool> {
        Ok(self.current_version()?.as_deref() == Some(version)
            && exists(&self.versions_dir().join(format!(".{version}.receipt")))?)
    }

    /// Whether `version` is a published folder with a finalized receipt that its files still match.
    /// Changes nothing.
    pub(crate) fn check_installed(&self, version: &str) -> io::Result<()> {
        self.check_installed_until(version, None)
    }

    /// Like `check_installed`; with a `deadline` it gives up with `TimedOut` once it has passed,
    /// at any step. The check also could not finish when it returns a Windows sharing or lock
    /// violation (32 or 33): another process holds a file, which says nothing about its integrity.
    pub(crate) fn check_installed_until(
        &self,
        version: &str,
        deadline: Option<Instant>,
    ) -> io::Result<()> {
        if !safe_name(version, MAX_VERSION_LEN) {
            return Err(io::Error::other("invalid version name"));
        }
        receipt::check_deadline(deadline)?;
        let _root = ControlDir::open_user_owned(&self.path, false)?;
        let versions = self.versions_dir();
        let _versions = ControlDir::open_user_owned(&versions, false)?;
        let target = versions.join(version);
        let record = versions.join(format!(".{version}.receipt"));
        if !exists(&record)? {
            return Err(io::Error::other(format!(
                "version {version} has no finalized install receipt"
            )));
        }
        self.check_planned_entry(&target, EntryKind::Directory)?;
        let _target = ControlDir::open_user_owned(&target, false)?;
        let expected = self.read_receipt_until(&record, deadline)?;
        if expected.version != version {
            return Err(io::Error::other("install receipt names another version"));
        }
        self.capture_receipt_until(&target, version, Some(&expected), deadline)
            .map(drop)
    }

    /// Makes an already installed `version` current again by switching only the pointer, after
    /// `check_installed` accepts it. No version folder is created, changed or removed.
    pub(crate) fn switch_current(&self, version: &str) -> io::Result<()> {
        self.check_installed(version)?;
        let root = ControlDir::open_user_owned(&self.path, true)?;
        self.activate(&root, version, fs::File::sync_all)
    }

    /// Recovery switch: leaves `leaving`, which the caller knows was activated, for the installed
    /// version `to`. Only `to` is verified; `leaving` may have lost its folder or its receipt, so
    /// it is enough that the pointer names it.
    pub(crate) fn switch_back(&self, leaving: &str, to: &str) -> io::Result<()> {
        self.check_installed(to)?;
        let root = ControlDir::open_user_owned(&self.path, false)?;
        if self.read_pointer()? != leaving {
            return Err(io::Error::other("the current version changed"));
        }
        self.write_pointer(&root, to, fs::File::sync_all)
    }

    /// Whether `version` has a finalized install receipt, current or not.
    pub(crate) fn is_finalized(&self, version: &str) -> io::Result<bool> {
        Ok(safe_name(version, MAX_VERSION_LEN)
            && exists(&self.versions_dir().join(format!(".{version}.receipt")))?)
    }

    /// Whether the launcher published `version`: its receipt exists, finalized or still pending.
    pub(crate) fn has_receipt(&self, version: &str) -> io::Result<bool> {
        Ok(self.is_finalized(version)?
            || (safe_name(version, MAX_VERSION_LEN)
                && exists(&self.versions_dir().join(format!(".{version}.pending")))?))
    }

    /// The digest the install receipt of `version` records for the launcher; `None` when the
    /// version has no receipt or came without a launcher.
    fn receipt_launcher(&self, version: &str) -> io::Result<Option<[u8; 32]>> {
        for suffix in ["receipt", "pending"] {
            let record = self.versions_dir().join(format!(".{version}.{suffix}"));
            if exists(&record)? {
                let receipt = self.read_receipt(&record)?;
                return Ok(receipt.files.get(Path::new(LAUNCHER_FILE)).copied());
            }
        }
        Ok(None)
    }

    /// Whether `digest` is the launcher of any version installed here.
    fn is_installed_launcher(&self, digest: &[u8; 32]) -> io::Result<bool> {
        for entry in fs::read_dir(self.versions_dir())? {
            let name = entry?.file_name();
            if let Some(version) = name.to_str()
                && safe_name(version, MAX_VERSION_LEN)
                && self.receipt_launcher(version)?.as_ref() == Some(digest)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn stable_launcher(&self, root: &ControlDir) -> io::Result<Option<[u8; 32]>> {
        match root.open_private_file(LAUNCHER_FILE) {
            Ok(file) => digest(file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The digest of the launcher in the product root, as a manifest writes it.
    pub(crate) fn stable_launcher_digest(&self) -> io::Result<Option<String>> {
        let root = ControlDir::open_user_owned(&self.path, false)?;
        let found = self.stable_launcher(&root)?;
        Ok(found.map(|digest| crate::verify::digest_text(&digest)))
    }

    /// Copies the launcher of the installed `version` to the product root, outside the folders a
    /// version switch swaps, after checking it against the install receipt. `None` when the
    /// version has no launcher. An earlier launcher is replaced only with `replace`; a file that
    /// is not the launcher of an installed version is refused and left in place.
    pub(crate) fn place_launcher(
        &self,
        version: &str,
        replace: bool,
    ) -> io::Result<Option<Placed>> {
        let text = |digest: &[u8; 32]| crate::verify::digest_text(digest);
        let root = ControlDir::open_user_owned(&self.path, false)?;
        let Some(wanted) = self.receipt_launcher(version)? else {
            return Ok(None);
        };
        let found = self.stable_launcher(&root)?;
        if let Some(found) = &found {
            if *found == wanted {
                return Ok(Some(Placed::Unchanged(text(found))));
            }
            if !self.is_installed_launcher(found)? {
                return Err(io::Error::other(format!(
                    "{} is not a launcher this installation placed; move it elsewhere and run \
                     the command again",
                    self.path.join(LAUNCHER_FILE).display()
                )));
            }
            if !replace {
                return Ok(Some(Placed::Unchanged(text(found))));
            }
        }
        let mut bytes = Vec::new();
        self.check_planned_file(&self.version_dir(version).join(LAUNCHER_FILE))?
            .read()?
            .read_to_end(&mut bytes)?;
        if digest(bytes.as_slice())? != wanted {
            return Err(io::Error::other(
                "the launcher differs from its install receipt",
            ));
        }
        if let Err(error) = root.publish(LAUNCHER_FILE, &bytes) {
            return match found {
                Some(found) => Ok(Some(Placed::Kept(text(&found)))),
                None => Err(error),
            };
        }
        if self.stable_launcher(&root)? != Some(wanted) {
            return Err(io::Error::other("the copied launcher does not match"));
        }
        Ok(Some(Placed::Written(text(&wanted))))
    }

    /// Makes a finalized version current again without copying the package, which must list exactly
    /// the files and digests that the install receipt records.
    pub(crate) fn reactivate(&self, manifest: &RecordUpdateManifestV1) -> io::Result<()> {
        let version = manifest.build.as_str();
        if !safe_name(version, MAX_VERSION_LEN) {
            return Err(io::Error::other("invalid version name"));
        }
        {
            let _root = ControlDir::open_user_owned(&self.path, false)?;
            let versions = self.versions_dir();
            let _versions = ControlDir::open_user_owned(&versions, false)?;
            let receipt = self.read_receipt(&versions.join(format!(".{version}.receipt")))?;
            if !receipt.records(manifest) {
                return Err(io::Error::other(
                    "package differs from the installed version",
                ));
            }
        }
        self.switch_current(version)
    }

    /// Lists what an uninstall would remove, without removing anything (dry run).
    pub(crate) fn plan_uninstall(&self) -> io::Result<UninstallPlan> {
        self.plan_uninstall_with(Unlink::PLATFORM)
    }

    fn plan_uninstall_with(&self, unlink: Unlink) -> io::Result<UninstallPlan> {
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

    fn inventory(&self) -> io::Result<UninstallPlan> {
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

    fn uninstall_with(&self, plan: &UninstallPlan, unlink: Unlink) -> io::Result<()> {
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

    fn check_planned_file<'a>(&self, path: &'a Path) -> io::Result<CheckedEntry<'a>> {
        self.check_planned_entry(path, EntryKind::File)
    }

    fn check_planned_entry<'a>(
        &self,
        path: &'a Path,
        kind: EntryKind,
    ) -> io::Result<CheckedEntry<'a>> {
        CheckedEntry::open(&self.path, self.relative(path)?, kind)
    }

    /// Like `check_planned_entry`, but a missing entry or one of another kind is `false`.
    fn is_planned_entry(&self, path: &Path, kind: EntryKind) -> io::Result<bool> {
        CheckedEntry::is_present(&self.path, self.relative(path)?, kind)
    }

    fn relative<'a>(&self, path: &'a Path) -> io::Result<&'a Path> {
        self.ensure_inside(path)?;
        path.strip_prefix(&self.path).map_err(io::Error::other)
    }

    /// Collects files and folders under `dir` (the folder itself included in `dirs`, parents before children).
    /// A link or any other special entry is refused rather than followed.
    fn list(
        &self,
        dir: &Path,
        depth: usize,
        deadline: Option<Instant>,
        files: &mut Vec<PathBuf>,
        dirs: &mut Vec<PathBuf>,
    ) -> io::Result<()> {
        if depth > self.layout.uninstall_max_depth {
            return Err(io::Error::other(
                "folder tree deeper than the uninstall limit",
            ));
        }
        let _checked = self.check_planned_entry(dir, EntryKind::Directory)?;
        dirs.push(dir.to_path_buf());
        for entry in fs::read_dir(dir)? {
            receipt::check_deadline(deadline)?;
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_plain_dir(&meta) {
                self.list(&path, depth + 1, deadline, files, dirs)?;
            } else if is_plain_file(&meta) {
                self.ensure_inside(&path)?;
                files.push(path);
            } else {
                return Err(io::Error::other("link or special entry in product folder"));
            }
        }
        Ok(())
    }

    fn ensure_inside(&self, path: &Path) -> io::Result<()> {
        let clean = path
            .components()
            .all(|c| !matches!(c, Component::ParentDir | Component::CurDir));
        if clean && path != self.path && starts_with(path, &self.path) {
            Ok(())
        } else {
            Err(io::Error::other("path outside the product root"))
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UninstallPlan {
    root: PathBuf,
    files: BTreeMap<PathBuf, [u8; 32]>,
    dirs: BTreeSet<PathBuf>,
    #[cfg(windows)]
    identities: BTreeMap<PathBuf, removal::Identity>,
}

impl UninstallPlan {
    fn record_version(&mut self, folder: &Path, receipt: receipt::Receipt) {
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
    fn pin(&mut self) -> io::Result<()> {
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

    fn remove_with(&self, unlink: Unlink) -> io::Result<()> {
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
enum Unlink {
    /// Each entry is removed through the open handle that verified it.
    #[cfg(windows)]
    Verified,
    /// The platform cannot unlink the verified open entry, so nothing is removed.
    #[cfg_attr(windows, allow(dead_code))]
    Unsupported,
}

impl Unlink {
    #[cfg(windows)]
    const PLATFORM: Self = Self::Verified;
    #[cfg(not(windows))]
    const PLATFORM: Self = Self::Unsupported;

    fn check_volume(self, _pending: &Path) -> io::Result<()> {
        match self {
            #[cfg(windows)]
            Self::Verified => removal::check_volume(_pending),
            Self::Unsupported => Err(unlink_unsupported()),
        }
    }
}

/// Renames the finished staging folder to `target` and never replaces an existing entry, so a
/// folder another process created meanwhile survives and the staging data stays recoverable.
fn publish_version(staging: &Path, target: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        Ok(renameat_with(
            CWD,
            staging,
            CWD,
            target,
            RenameFlags::NOREPLACE,
        )?)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        };
        let open = |path: &Path, access: u32| {
            let handle = fs::OpenOptions::new()
                .access_mode(access)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(path)?;
            if is_plain_dir(&handle.metadata()?) {
                Ok(handle)
            } else {
                Err(io::Error::other("version publication needs plain folders"))
            }
        };
        let folder = open(staging, FILE_GENERIC_READ.0 | DELETE.0)?;
        let versions = open(
            target.parent().expect("versions directory"),
            FILE_GENERIC_READ.0,
        )?;
        let name = target.file_name().and_then(|s| s.to_str());
        ads_private_dir::publish_new(&folder, &versions, name.expect("validated version"))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (staging, target);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "exclusive version publication unavailable",
        ))
    }
}

/// The version is already current here, so a failure is reported as a pending finalization that
/// installing the same version again completes without staging the package.
fn seal_receipt(pending: &Path, installed: &Path, version: &str) -> io::Result<()> {
    fs::rename(pending, installed).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "version {version} is now current but its receipt is not finalized ({error}); install the same version again to finish"
            ),
        )
    })
}

fn unlink_unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot unlink the verified open entry on this platform",
    )
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn is_plain_file(meta: &fs::Metadata) -> bool {
    meta.is_file() && !is_reparse(meta)
}

fn is_plain_dir(meta: &fs::Metadata) -> bool {
    meta.is_dir() && !is_reparse(meta)
}

#[cfg(windows)]
fn is_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &fs::Metadata) -> bool {
    false
}

/// One path component: ASCII letters, digits, `.`, `_`, `-`, no leading or trailing dot, no `..`.
fn safe_name(name: &str, max: usize) -> bool {
    !name.is_empty()
        && name.len() <= max
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && !crate::reserved_control_name(&name.to_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Component-wise prefix test, case-insensitive on Windows.
fn starts_with(path: &Path, prefix: &Path) -> bool {
    let mut path = path.components();
    prefix.components().all(|want| {
        path.next().is_some_and(|got| {
            same_name(
                &got.as_os_str().to_string_lossy(),
                &want.as_os_str().to_string_lossy(),
            )
        })
    })
}

#[cfg(test)]
mod transient_tests {
    #[test]
    fn a_file_held_for_a_moment_is_transient() {
        for code in [32, 33, 303] {
            let error = std::io::Error::from_raw_os_error(code);
            assert_eq!(super::is_transient(&error), cfg!(windows), "{code}");
        }
    }
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
