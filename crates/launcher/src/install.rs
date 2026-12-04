//! Per-user install layout and a safe uninstall.
//!
//! The product root holds one folder per version plus a pointer file naming the current one.
//! Uninstall never deletes recursively: it lists every entry first, then removes files and empty
//! folders one literal path at a time, each checked to lie under the product root.
// The installer program that calls this module is a later slice; only the tests call it for now.
#![allow(dead_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::Deserialize;

mod entry;
mod receipt;
#[cfg(windows)]
mod removal;
use entry::{CheckedEntry, EntryKind};
use receipt::digest;

const INSTALLER_TOML: &str = include_str!("../../../defaults/installer.toml");
const MAX_VERSION_LEN: usize = 64;

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layout {
    product_dir_name: String,
    versions_dir_name: String,
    current_file_name: String,
    uninstall_max_depth: usize,
}

/// The installer defaults file; only its `[layout]` table belongs to this module.
#[derive(Deserialize)]
struct InstallerDefaults {
    layout: Layout,
}

impl Layout {
    pub(crate) fn load() -> io::Result<Self> {
        let defaults: InstallerDefaults = toml::from_str(INSTALLER_TOML)
            .map_err(|_| io::Error::other("invalid installer defaults"))?;
        defaults.layout.validate()?;
        Ok(defaults.layout)
    }

    fn validate(&self) -> io::Result<()> {
        let names = [
            &self.product_dir_name,
            &self.versions_dir_name,
            &self.current_file_name,
        ];
        for (i, name) in names.iter().enumerate() {
            if !safe_name(name, 64) || names[..i].iter().any(|other| same_name(other, name)) {
                return Err(io::Error::other("invalid or repeated installer name"));
            }
        }
        // The pointer's temporary file is a sibling too; it must not take another entry's name.
        let temp = self.pointer_temp_name();
        if names.iter().any(|name| same_name(name, &temp)) {
            return Err(io::Error::other("invalid or repeated installer name"));
        }
        if !(1..=256).contains(&self.uninstall_max_depth) {
            return Err(io::Error::other("invalid uninstall depth limit"));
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

#[derive(Debug)]
pub(crate) struct ProductRoot {
    path: PathBuf,
    layout: Layout,
}

impl ProductRoot {
    pub(crate) fn path(&self) -> &Path {
        &self.path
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
        if !safe_name(version, MAX_VERSION_LEN) {
            return Err(io::Error::other("invalid version name"));
        }
        self.root_is_plain_dir()?;
        let versions = self.versions_dir();
        fs::create_dir_all(&versions)?;
        self.check_planned_entry(&versions, EntryKind::Directory)?;
        let target = versions.join(version);
        let pending = versions.join(format!(".{version}.pending"));
        let installed = versions.join(format!(".{version}.receipt"));
        let published = exists(&target)?;
        if exists(&installed)? || (published && !exists(&pending)?) {
            return Err(io::Error::other(
                "version already installed without a pending activation",
            ));
        }

        let mut staging = versions.join(format!(".{version}.partial"));
        // A killed retry can leave its own staging. Never reuse it.
        for attempt in 0u64.. {
            match fs::create_dir(&staging) {
                Ok(()) => break,
                Err(error) if published && error.kind() == io::ErrorKind::AlreadyExists => {
                    staging = versions.join(format!(".{version}.partial.{attempt}"));
                }
                Err(error) => return Err(error),
            }
        }
        populate(&staging)?;
        let expected = self.capture_receipt(&staging, version, None)?;
        if published || exists(&pending)? {
            if self.read_receipt(&pending)? != expected {
                return Err(io::Error::other("package differs from pending activation"));
            }
        } else {
            receipt::publish_pending(&staging, &pending, |file| {
                Ok(serde_json::to_writer(file, &expected)?)
            })?;
        }
        if published {
            self.capture_receipt(&target, version, Some(&expected))?;
            #[cfg(windows)]
            {
                let mut scratch = UninstallPlan {
                    root: staging.clone(),
                    ..Default::default()
                };
                scratch.record_version(&staging, expected);
                scratch.pin()?;
                scratch.remove()?;
            }
        } else {
            fs::rename(&staging, &target)?;
        }
        self.activate(version)?;
        fs::rename(pending, installed)
    }

    fn activate(&self, version: &str) -> io::Result<()> {
        if exists(&self.pointer())? {
            self.recorded_pointer()?;
        }
        let mut temp = self.pointer_temp();
        for attempt in 0u64.. {
            match fs::File::create_new(&temp) {
                Ok(mut file) => {
                    file.write_all(version.as_bytes())?;
                    drop(file);
                    return fs::rename(&temp, self.pointer());
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if !is_plain_file(&fs::symlink_metadata(&temp)?) {
                        return Err(io::Error::other("unexpected pointer temporary entry"));
                    }
                    temp = self
                        .path
                        .join(format!(".{}.{attempt}.tmp", self.layout.current_file_name));
                }
                Err(error) => return Err(error),
            }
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
    pub(crate) fn current_version(&self) -> io::Result<Option<String>> {
        let text = match self.read_pointer() {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let version = text.trim();
        if !safe_name(version, MAX_VERSION_LEN)
            || self
                .check_planned_entry(&self.versions_dir().join(version), EntryKind::Directory)
                .is_err()
        {
            return Ok(None);
        }
        Ok(Some(version.to_owned()))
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
        if !self.root_is_plain_dir()? {
            return Ok(plan);
        }
        let versions = self.versions_dir();
        if exists(&versions)? {
            self.check_planned_entry(&versions, EntryKind::Directory)?;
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
        self.ensure_inside(path)?;
        let relative = path.strip_prefix(&self.path).map_err(io::Error::other)?;
        CheckedEntry::open(&self.path, relative, kind)
    }

    /// `false` when the root is missing; an error when it is a link, a junction or not a folder,
    /// so nothing is ever removed through it.
    fn root_is_plain_dir(&self) -> io::Result<bool> {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) if is_plain_dir(&meta) => Ok(true),
            Ok(_) => Err(io::Error::other(
                "product root is a link or not a plain folder",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Collects files and folders under `dir` (the folder itself included in `dirs`, parents before children).
    /// A link or any other special entry is refused rather than followed.
    fn list(
        &self,
        dir: &Path,
        depth: usize,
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
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_plain_dir(&meta) {
                self.list(&path, depth + 1, files, dirs)?;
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

    fn remove(&self) -> io::Result<()> {
        self.remove_with(Unlink::PLATFORM)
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
    Unsupported,
}

impl Unlink {
    #[cfg(windows)]
    const PLATFORM: Self = Self::Verified;
    #[cfg(not(windows))]
    const PLATFORM: Self = Self::Unsupported;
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
#[path = "install_tests.rs"]
mod tests;
