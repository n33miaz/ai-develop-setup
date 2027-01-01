use super::{CREATING, Shortcut, ShortcutLocation, destination_of};
use crate::{
    installer_apply::journal_error_message,
    journal::{self, Outcome},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistStream,
        },
        UI::Shell::{
            IShellLinkW, IStream_Read, IStream_Reset, IStream_Size, SHCreateMemStream, ShellLink,
        },
    },
    core::{HSTRING, Interface},
};

#[derive(Debug)]
pub(crate) enum StepError {
    Journal(io::Error),
    JournalAfterDone(io::Error),
    Step {
        reason: io::Error,
        journal: Option<io::Error>,
    },
}

/// The system error with the whole `HRESULT` as its code. The conversion `windows` offers keeps
/// only the Win32 part, which changes the number and the kind callers see.
fn hresult_error(error: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(error.code().0)
}

struct Apartment;

impl Apartment {
    fn enter() -> io::Result<Self> {
        // SAFETY: initializes COM on the current thread; balanced by `CoUninitialize` in `Drop`.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(hresult_error)?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` call on the same thread.
        unsafe { CoUninitialize() };
    }
}

fn link_bytes(target: &Path) -> io::Result<Vec<u8>> {
    let normalized: PathBuf = target.components().collect();
    let _apartment = Apartment::enter()?;
    // SAFETY: COM is initialized on this thread; creates an in-process `ShellLink` instance.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(hresult_error)?;
    // SAFETY: `HSTRING` owns a valid NUL-terminated wide string for the duration of the call.
    unsafe { link.SetPath(&HSTRING::from(normalized.as_os_str())) }.map_err(hresult_error)?;
    // SAFETY: `None` allocates an empty in-memory `IStream` owned by the returned smart pointer.
    let stream =
        unsafe { SHCreateMemStream(None) }.ok_or_else(|| io::Error::other("no link stream"))?;
    let persist = link.cast::<IPersistStream>().map_err(hresult_error)?;
    // SAFETY: `stream` is a valid in-memory `IStream` on this apartment thread.
    unsafe { persist.Save(&stream, true) }.map_err(hresult_error)?;
    // SAFETY: queries the byte size of the valid in-memory stream.
    let size = u32::try_from(unsafe { IStream_Size(&stream) }.map_err(hresult_error)?)
        .map_err(io::Error::other)?;
    // SAFETY: rewinds the valid in-memory stream to offset zero before reading.
    unsafe { IStream_Reset(&stream) }.map_err(hresult_error)?;
    let mut bytes = vec![0; size as usize];
    // SAFETY: `bytes` is writable for `size` bytes and `stream` holds `size` bytes from offset 0.
    unsafe { IStream_Read(&stream, bytes.as_mut_ptr().cast(), size) }.map_err(hresult_error)?;
    Ok(bytes)
}

fn split_shortcut_path(shortcut: &Shortcut) -> io::Result<(&Path, Vec<&OsStr>, &OsStr)> {
    let Some(Component::Normal(file_name)) = shortcut.path.components().next_back() else {
        return Err(io::Error::other("invalid shortcut file name"));
    };
    let mut cursor = shortcut
        .path
        .parent()
        .ok_or_else(|| io::Error::other("missing shortcut folder"))?;
    let depth = match shortcut.location {
        ShortcutLocation::StartMenu => 4,
        ShortcutLocation::Desktop => 1,
    };
    let mut subdirs = Vec::with_capacity(depth);
    for _ in 0..depth {
        let Some(Component::Normal(name)) = cursor.components().next_back() else {
            return Err(io::Error::other("invalid shortcut folder component"));
        };
        subdirs.push(name);
        cursor = cursor
            .parent()
            .ok_or_else(|| io::Error::other("missing shortcut base folder"))?;
    }
    if !cursor.is_absolute() {
        return Err(io::Error::other(
            "expected an absolute shortcut base folder",
        ));
    }
    subdirs.reverse();
    Ok((cursor, subdirs, file_name))
}

fn is_plain_dir(meta: &fs::Metadata) -> bool {
    meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

// Holds the resolved base folder and every subfolder open without delete sharing, so neither they
// nor their ancestors can be renamed or replaced by a junction while the `.lnk` is inspected or created.
fn open_shortcut_folder(shortcut: &Shortcut, create: bool) -> io::Result<(Vec<File>, PathBuf)> {
    let (base, subdirs, file_name) = split_shortcut_path(shortcut)?;
    if ads_private_dir::is_network_path(base) {
        return Err(io::Error::other("expected a local shortcut folder"));
    }
    let mut current = fs::canonicalize(base)?;
    if ads_private_dir::is_network_path(&current) {
        return Err(io::Error::other("expected a local shortcut folder"));
    }
    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_READ_ATTRIBUTES.0 | FILE_LIST_DIRECTORY.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0);
    let root = options.open(&current)?;
    if !is_plain_dir(&root.metadata()?) {
        return Err(io::Error::other("unsafe shortcut folder"));
    }
    let mut parents = vec![root];
    for name in subdirs {
        current.push(name);
        let dir = match options.open(&current) {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    result => result?,
                }
                options.open(&current)?
            }
            result => result?,
        };
        if !is_plain_dir(&dir.metadata()?) {
            return Err(io::Error::other("unsafe shortcut folder"));
        }
        parents.push(dir);
    }
    Ok((parents, current.join(file_name)))
}

/// The path `open_shortcut_folder` resolves to, also while the folders below the base are absent.
fn destination(shortcut: &Shortcut) -> io::Result<String> {
    let (base, subdirs, file_name) = split_shortcut_path(shortcut)?;
    if ads_private_dir::is_network_path(base) {
        return Err(io::Error::other("expected a local shortcut folder"));
    }
    let mut path = fs::canonicalize(base)?;
    path.extend(subdirs);
    path.push(file_name);
    path.into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("shortcut destination is not valid Unicode"))
}

/// The journal detail of a shortcut about to be removed and created again.
pub(crate) fn replacement_marker(shortcut: &Shortcut) -> io::Result<String> {
    destination(shortcut).map(|path| super::replacing_detail(&path))
}

/// Whether a replacement of the shortcut at this destination is under way. One whose destination
/// is unknown may belong to another profile, so it does not count.
pub(crate) fn replacing_here(shortcut: &Shortcut, journal: &journal::Locked) -> io::Result<bool> {
    let here = match destination(shortcut) {
        Ok(here) => here,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let under_way = super::replacement(journal, &shortcut.step_id(), Some(&here));
    Ok(matches!(under_way, Some(Some(_))))
}

/// The journal detail of a replacement that could not remove the shortcut.
pub(crate) fn removal_failure(shortcut: &Shortcut, reason: &str) -> String {
    destination(shortcut).map_or_else(|_| reason.to_owned(), |here| super::ended(&here, reason))
}

/// A destination other than this one where the file of a receipt of this shortcut may still be.
pub(crate) fn left_elsewhere(
    shortcut: &Shortcut,
    folder: &ads_private_dir::ControlDir,
    file: &str,
) -> io::Result<Option<PathBuf>> {
    let journal = journal::Locked::open(folder, file)?;
    let here = match destination(shortcut) {
        Ok(here) => Some(here),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    for (completed, detail) in journal.results(&shortcut.step_id()) {
        let receipt = detail.and_then(|detail| {
            if completed {
                Some(detail)
            } else {
                super::announcement(detail)
            }
        });
        let Some((receipt, there)) = receipt.and_then(|r| Some((r, destination_of(r)?))) else {
            continue;
        };
        if here.as_deref() == Some(there) {
            continue;
        }
        let may_be_there = match inspect(Path::new(there)) {
            Ok(found) => {
                found.is_some_and(|(identity, hash)| receipt == format!("{identity}{hash}:{there}"))
            }
            Err(_) => true,
        };
        if may_be_there {
            return Ok(Some(there.into()));
        }
    }
    Ok(None)
}

fn identity(file: &File) -> io::Result<String> {
    let [volume, low, high] = ads_private_dir::file_id(file)?;
    Ok(format!(
        "{volume:x}:{low:x}:{high:x}:{}:",
        file.metadata()?.len()
    ))
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
thread_local! {
    pub(crate) static WRITE_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn write_link(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if WRITE_FAILURE.take() {
        file.write_all(&bytes[..bytes.len() / 2])?;
        return Err(io::ErrorKind::StorageFull.into());
    }
    file.write_all(bytes)?;
    file.sync_all()
}

enum Ensured {
    /// The journal already records the file in place.
    Unchanged,
    /// A recorded file is in place, but it is not the latest result of the step.
    Confirmed(String),
    Created(String),
}

/// The receipts that can vouch for the file at `destination`: the latest one made there, or
/// else those that name no destination.
fn receipts_for<'a>(
    journal: &'a journal::Locked,
    step: &'a str,
    destination: &str,
) -> Vec<&'a str> {
    if let Some(latest) = journal
        .receipts(step)
        .find(|receipt| destination_of(receipt) == Some(destination))
    {
        return vec![latest];
    }
    journal
        .receipts(step)
        .filter(|receipt| destination_of(receipt).is_none())
        .collect()
}

/// The `identity` and `sha256` of the plain file at `path`; `None` when nothing is there.
fn inspect(path: &Path) -> io::Result<Option<(String, String)>> {
    let opened = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path);
    match opened {
        Ok(mut file) => describe(&mut file).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn describe(file: &mut File) -> io::Result<(String, String)> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other("recorded shortcut has changed"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((identity(file)?, digest(&bytes)))
}

// The link is complete under a temporary name before it takes its own, so a failed write leaves
// nothing at the destination. `announce` runs in between, when the file already has the identity it
// keeps. The rename never replaces an existing file.
fn publish(
    folder: &File,
    path: &Path,
    bytes: &[u8],
    announce: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| io::Error::other("invalid shortcut file name"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temporary = path.with_file_name(format!("~shortcut-{}-{stamp}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
        .create_new(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(temporary)?;
    let published = write_link(&mut file, bytes)
        .and_then(|()| announce(&file))
        .and_then(|()| ads_private_dir::publish_new(&file, folder, name));
    if let Err(error) = published {
        // Removes the file this attempt created, through its own handle.
        let _ = ads_private_dir::remove_open(&file);
        return Err(error);
    }
    Ok(())
}

/// The receipts announced for `destination` that no completion ended. A completion ends the
/// announcements before it, unless it names another destination.
fn announced<'a>(step: &str, journal: &'a journal::Locked, destination: &str) -> Vec<&'a str> {
    journal
        .results(step)
        .take_while(|(completed, detail)| {
            let elsewhere = detail.and_then(destination_of);
            !completed || elsewhere.is_some_and(|other| other != destination)
        })
        .filter_map(|(completed, detail)| detail.filter(|_| !completed))
        .filter_map(super::announcement)
        .filter(|receipt| destination_of(receipt) == Some(destination))
        .collect()
}

/// The receipt of the shortcut on disk when its creation was announced but not recorded as done:
/// the process stopped in between. Only the exact file that was announced has that receipt.
fn announced_receipt(
    step: &str,
    journal: &journal::Locked,
    resolved_path: &Path,
) -> io::Result<Option<String>> {
    let Some(destination) = resolved_path.to_str() else {
        return Ok(None);
    };
    let announced = announced(step, journal, destination);
    if announced.is_empty() {
        return Ok(None);
    }
    let Some((identity, hash)) = inspect(resolved_path)? else {
        return Ok(None);
    };
    let receipt = format!("{identity}{hash}:{destination}");
    Ok(announced.contains(&&*receipt).then_some(receipt))
}

/// Whether the shortcut exists and only the record of its creation is missing. A shortcut that
/// cannot be read while its creation is unconfirmed is an error, not a no.
pub(crate) fn awaits_receipt(shortcut: &Shortcut, journal: &journal::Locked) -> io::Result<bool> {
    let step = shortcut.step_id();
    let check = || {
        let destination = destination(shortcut)?;
        if announced(&step, journal, &destination).is_empty() {
            return Ok(false);
        }
        let (_parents, path) = open_shortcut_folder(shortcut, false)?;
        announced_receipt(&step, journal, &path).map(|receipt| receipt.is_some())
    };
    match check() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        result => result,
    }
}

fn ensure(shortcut: &Shortcut, journal: &mut journal::Locked) -> io::Result<Ensured> {
    let (parents, resolved_path) = open_shortcut_folder(shortcut, true)?;
    let destination = resolved_path
        .to_str()
        .ok_or_else(|| io::Error::other("shortcut destination is not valid Unicode"))?;
    let step = shortcut.step_id();
    if let Some(receipt) = announced_receipt(&step, journal, &resolved_path)? {
        return Ok(Ensured::Confirmed(receipt));
    }
    let latest = journal.completed_detail(&step);
    let recorded = receipts_for(journal, &step, destination);
    if latest == Some(None) {
        if inspect(&resolved_path)?.is_some() {
            return Err(io::Error::other("recorded shortcut has no receipt"));
        }
    } else if !recorded.is_empty()
        && let Some((identity, hash)) = inspect(&resolved_path)?
    {
        let found = format!("{identity}{hash}");
        let receipt = format!("{found}:{destination}");
        return match recorded
            .into_iter()
            .find(|record| *record == receipt || *record == found)
        {
            Some(record) if latest == Some(Some(record)) => Ok(Ensured::Unchanged),
            Some(_) => Ok(Ensured::Confirmed(receipt)),
            None => Err(io::Error::other("recorded shortcut has changed")),
        };
    }
    if fs::symlink_metadata(&resolved_path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a file without a receipt already has the name of the shortcut",
        ));
    }
    let bytes = link_bytes(&shortcut.target)?;
    let folder = parents.last().expect("held shortcut folder");
    let mut receipt = String::new();
    publish(folder, &resolved_path, &bytes, |file| {
        receipt = format!("{}{}:{destination}", identity(file)?, digest(&bytes));
        let text = format!("{CREATING}{receipt}");
        let detail = super::unfinished(journal, &step, Some(destination), &text);
        journal
            .append_entry(&step, Outcome::Failed, Some(&detail))
            .map_err(|error| io::Error::new(error.kind(), journal_error_message(&error)))
    })?;
    Ok(Ensured::Created(receipt))
}

pub(crate) fn apply(
    shortcut: &Shortcut,
    folder: &ads_private_dir::ControlDir,
    file: &str,
) -> Result<Outcome, StepError> {
    let step = shortcut.step_id();
    let mut journal = journal::Locked::open(folder, file).map_err(StepError::Journal)?;
    match ensure(shortcut, &mut journal) {
        Ok(Ensured::Unchanged) => Ok(Outcome::AlreadyDone),
        Ok(Ensured::Confirmed(receipt)) => journal
            .append(&step, Outcome::AlreadyDone, Some(&receipt))
            .map(|()| Outcome::AlreadyDone)
            .map_err(StepError::Journal),
        Ok(Ensured::Created(receipt)) => journal
            .append(&step, Outcome::Done, Some(&receipt))
            .map(|()| Outcome::Done)
            .map_err(StepError::JournalAfterDone),
        Err(reason) => {
            let here = destination(shortcut).ok();
            let reason_text = reason.to_string();
            let detail = super::creation_failure(&journal, shortcut, here.as_deref(), &reason_text);
            let journal_error = journal.append(&step, Outcome::Failed, Some(&detail)).err();
            Err(StepError::Step {
                reason,
                journal: journal_error,
            })
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::{ShortcutSettings, UserFolders, plan_shortcuts};
    use crate::supervisor::tests::TestDir;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, process::Command};
    use windows::Win32::{
        System::Com::{IPersistFile, STGM_READ},
        UI::Shell::SLGP_RAWPATH,
    };

    const DEFAULTS: &str = include_str!("../../../../defaults/installer.toml");

    fn read_target(path: &Path) -> io::Result<PathBuf> {
        let _apartment = Apartment::enter()?;
        // SAFETY: COM is initialized on this thread; creates an in-process `ShellLink` instance.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
        let persist = link.cast::<IPersistFile>()?;
        // SAFETY: loads the fixture `.lnk` file for read-only inspection without executing it.
        unsafe { persist.Load(&HSTRING::from(path.as_os_str()), STGM_READ) }?;
        let mut raw = [0u16; 32768];
        // SAFETY: `raw` is writable for `raw.len()` wide characters and `pfd` is optional (`null_mut`).
        unsafe { link.GetPath(&mut raw, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }?;
        let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        Ok(OsString::from_wide(&raw[..len]).into())
    }

    fn settings(start_menu: bool, desktop: bool) -> ShortcutSettings {
        let mut table: toml::Table = toml::from_str(DEFAULTS).unwrap();
        table.insert("create_start_menu_shortcut".into(), start_menu.into());
        table.insert("create_desktop_shortcut".into(), desktop.into());
        ShortcutSettings::from_installer_toml(&table.to_string()).unwrap()
    }

    #[test]
    fn creates_both_shortcuts_resolves_targets_and_refuses_receiptless_files() {
        let dir = TestDir::new();
        let roaming = dir.0.join("roaming");
        let profile = dir.0.join("profile");
        let root = dir.0.join("local").join("ai-develop-setup");
        fs::create_dir_all(&roaming).unwrap();
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        let control = ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
        let folders = UserFolders {
            start_menu_programs: roaming.join("Microsoft/Windows/Start Menu/Programs"),
            desktop: profile.join("Desktop"),
            install_root: root.clone(),
        };
        let planned =
            plan_shortcuts(&settings(true, true), &folders, "current/ads-launcher.exe").unwrap();
        assert_eq!(planned.shortcuts.len(), 2);

        for link in &planned.shortcuts {
            assert_eq!(
                apply(link, &control, "journal.jsonl").unwrap(),
                Outcome::Done
            );
            assert_eq!(
                read_target(&link.path).unwrap(),
                root.join("current").join("ads-launcher.exe")
            );
            assert_eq!(
                apply(link, &control, "journal.jsonl").unwrap(),
                Outcome::AlreadyDone
            );
        }
        // Each shortcut is announced and then recorded.
        let text = fs::read_to_string(root.join("journal.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 4);

        // A completion line without a receipt never trusts or overwrites a file on disk.
        journal::append(
            &control,
            "journal.jsonl",
            &planned.shortcuts[0].step_id(),
            Outcome::Done,
            None,
        )
        .unwrap();
        let before = fs::read(&planned.shortcuts[0].path).unwrap();
        let error = apply(&planned.shortcuts[0], &control, "journal.jsonl").unwrap_err();
        assert!(matches!(error, StepError::Step { .. }), "{error:?}");
        assert_eq!(fs::read(&planned.shortcuts[0].path).unwrap(), before);
    }

    struct Fixture {
        _dir: TestDir,
        control: ads_private_dir::ControlDir,
        link: Shortcut,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TestDir::new();
            let roaming = dir.0.join("roaming");
            let root = dir.0.join("local").join("ai-develop-setup");
            fs::create_dir_all(&roaming).unwrap();
            fs::create_dir_all(root.parent().unwrap()).unwrap();
            let control = ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
            let folders = UserFolders {
                start_menu_programs: roaming.join("Microsoft/Windows/Start Menu/Programs"),
                desktop: dir.0.join("profile").join("Desktop"),
                install_root: root,
            };
            let mut planned =
                plan_shortcuts(&settings(true, false), &folders, "current/ads-launcher.exe")
                    .unwrap();
            Self {
                _dir: dir,
                control,
                link: planned.shortcuts.remove(0),
            }
        }

        fn apply(&self) -> Result<Outcome, StepError> {
            apply(&self.link, &self.control, "journal.jsonl")
        }

        fn journal(&self) -> String {
            fs::read_to_string(self.control.path().join("journal.jsonl")).unwrap()
        }
    }

    #[test]
    fn a_transient_read_error_keeps_the_receipt() {
        let fixture = Fixture::new();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        let bytes = fs::read(&fixture.link.path).unwrap();

        let holder = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&fixture.link.path)
            .unwrap();
        for _ in 0..2 {
            let error = fixture.apply().unwrap_err();
            assert!(matches!(error, StepError::Step { .. }), "{error:?}");
        }
        drop(holder);

        assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone);
        assert_eq!(fs::read(&fixture.link.path).unwrap(), bytes);
        let journal = fixture.journal();
        assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone);
        assert_eq!(fixture.journal(), journal);
        assert!(
            journal::completed(&fixture.control, "journal.jsonl")
                .unwrap()
                .contains(&fixture.link.step_id())
        );
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind_and_can_be_retried() {
        let fixture = Fixture::new();
        let folder = fixture.link.path.parent().unwrap();

        WRITE_FAILURE.set(true);
        let error = fixture.apply().unwrap_err();
        assert!(matches!(error, StepError::Step { .. }), "{error:?}");
        assert!(!fixture.link.path.exists());
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);

        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        assert_eq!(
            read_target(&fixture.link.path).unwrap(),
            fixture.link.target
        );
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }

    /// Cuts the last record of the journal to its first `length` bytes, or to all but its line
    /// break when it is shorter.
    fn cut_last_record(fixture: &Fixture, length: usize) {
        let text = fixture.journal();
        let start = text[..text.len() - 1].rfind('\n').map_or(0, |end| end + 1);
        let end = start.saturating_add(length).min(text.len() - 1);
        fs::write(
            fixture.control.path().join("journal.jsonl"),
            &text.as_bytes()[..end],
        )
        .unwrap();
    }

    #[test]
    fn a_shortcut_whose_record_was_cut_gets_its_receipt() {
        // Before the step, inside the receipt, and right before the line break.
        for length in [1, 40, 120, usize::MAX] {
            let fixture = Fixture::new();
            assert_eq!(fixture.apply().unwrap(), Outcome::Done);
            let bytes = fs::read(&fixture.link.path).unwrap();
            cut_last_record(&fixture, length);

            assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone, "{length}");

            assert_eq!(fs::read(&fixture.link.path).unwrap(), bytes);
            let journal = fixture.journal();
            assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone);
            assert_eq!(fixture.journal(), journal);
            let removed = remove(&fixture.link, &fixture.control, "journal.jsonl").unwrap();
            assert_eq!(removed, Removal::Removed);
        }
    }

    #[test]
    fn a_cut_record_does_not_vouch_for_another_file() {
        let fixture = Fixture::new();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        cut_last_record(&fixture, 1);
        // Another link of the user, under the same name.
        let other = link_bytes(&fixture.link.target.with_file_name("other.exe")).unwrap();
        fs::write(&fixture.link.path, &other).unwrap();
        assert!(fixture.apply().is_err());
        assert_eq!(fs::read(&fixture.link.path).unwrap(), other);

        let fixture = Fixture::new();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        cut_last_record(&fixture, usize::MAX);
        // The planned link, but not the file whose receipt was being written.
        let mut changed = fs::read(&fixture.link.path).unwrap();
        changed.extend([0; 4]);
        fs::write(&fixture.link.path, &changed).unwrap();
        assert!(fixture.apply().is_err());
        assert_eq!(fs::read(&fixture.link.path).unwrap(), changed);
    }

    #[test]
    fn a_link_of_the_user_to_the_same_target_is_never_claimed_or_removed() {
        let fixture = Fixture::new();
        let mut own = link_bytes(&fixture.link.target).unwrap();
        own.extend([0; 4]);
        fs::create_dir_all(fixture.link.path.parent().unwrap()).unwrap();
        fs::write(&fixture.link.path, &own).unwrap();
        // A record of an earlier step, cut after its first byte.
        fs::write(fixture.control.path().join("journal.jsonl"), "{").unwrap();

        assert!(fixture.apply().is_err());

        assert!(remove(&fixture.link, &fixture.control, "journal.jsonl").is_err());
        assert_eq!(fs::read(&fixture.link.path).unwrap(), own);
    }

    #[test]
    fn a_shortcut_in_use_during_the_resume_gets_its_receipt_later() {
        let fixture = Fixture::new();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        cut_last_record(&fixture, usize::MAX);
        let holder = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&fixture.link.path)
            .unwrap();
        for _ in 0..2 {
            assert!(fixture.apply().is_err());
        }
        drop(holder);

        assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone);

        let removed = remove(&fixture.link, &fixture.control, "journal.jsonl").unwrap();
        assert_eq!(removed, Removal::Removed);
    }

    #[test]
    fn a_shortcut_gets_its_receipt_after_the_cut_record_was_partly_overwritten() {
        let fixture = Fixture::new();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        cut_last_record(&fixture, 100);
        // A resume that stopped while it was setting the cut record aside.
        let path = fixture.control.path().join("journal.jsonl");
        let mut bytes = fs::read(&path).unwrap();
        let start = bytes.iter().rposition(|byte| *byte == b'\n');
        let start = start.map_or(0, |end| end + 1);
        let aside = br#"{"schema_version":1,"step":"cut_record","#;
        bytes[start..start + aside.len()].copy_from_slice(aside);
        fs::write(&path, bytes).unwrap();

        assert_eq!(fixture.apply().unwrap(), Outcome::AlreadyDone);

        let removed = remove(&fixture.link, &fixture.control, "journal.jsonl").unwrap();
        assert_eq!(removed, Removal::Removed);
    }

    #[test]
    fn receipts_without_a_destination_still_vouch_for_their_file() {
        let fixture = Fixture::new();
        let step = fixture.link.step_id();
        assert_eq!(fixture.apply().unwrap(), Outcome::Done);
        let file = File::open(&fixture.link.path).unwrap();
        let legacy = identity(&file).unwrap() + &digest(&fs::read(&fixture.link.path).unwrap());
        drop(file);
        // A journal written before receipts named their destination.
        let old = "legacy.jsonl";
        let record = |outcome, detail: &str| {
            journal::append(&fixture.control, old, &step, outcome, Some(detail)).unwrap();
        };
        let apply_old = || apply(&fixture.link, &fixture.control, old).unwrap();
        let text = || fs::read_to_string(fixture.control.path().join(old)).unwrap();

        record(Outcome::Done, &legacy);
        let before = text();
        assert_eq!(apply_old(), Outcome::AlreadyDone);
        assert_eq!(text(), before);

        // A later receipt of another destination under the same id, then a recorded failure.
        record(Outcome::Done, &format!("1:2:3:4:{}", digest(b"elsewhere")));
        record(Outcome::Failed, "recorded shortcut has changed");
        assert_eq!(apply_old(), Outcome::AlreadyDone);
        let upgraded = text();
        assert!(
            upgraded
                .lines()
                .last()
                .unwrap()
                .contains(&format!("{legacy}:"))
        );
        assert_eq!(apply_old(), Outcome::AlreadyDone);
        assert_eq!(text(), upgraded);
    }
    #[test]
    fn refuses_a_junction_in_the_shortcut_folder_tree() {
        let dir = TestDir::new();
        let roaming = dir.0.join("roaming");
        let outside = dir.0.join("outside");
        let root = dir.0.join("local").join("ai-develop-setup");
        let start_menu = roaming.join("Microsoft").join("Windows").join("Start Menu");
        fs::create_dir_all(&start_menu).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        let control = ads_private_dir::ControlDir::open_user_owned(&root, true).unwrap();
        let programs = start_menu.join("Programs");
        let status = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&programs)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success());

        let folders = UserFolders {
            start_menu_programs: programs,
            desktop: dir.0.join("profile").join("Desktop"),
            install_root: root,
        };
        let planned =
            plan_shortcuts(&settings(true, false), &folders, "current/ads-launcher.exe").unwrap();
        let error = apply(&planned.shortcuts[0], &control, "journal.jsonl").unwrap_err();
        match error {
            StepError::Step { reason, journal } => {
                assert!(
                    reason.to_string().contains("unsafe shortcut folder"),
                    "{reason}"
                );
                assert!(journal.is_none());
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Removal {
    Removed,
    Absent,
}

/// Removes the shortcut at the literal `shortcut.path`, but only when the file there is the one a
/// journal receipt for that destination describes (same identity, length and SHA-256). A file the
/// installer did not create, or one that changed since, is left alone and reported as an error.
pub(crate) fn remove(
    shortcut: &Shortcut,
    folder: &ads_private_dir::ControlDir,
    file: &str,
) -> io::Result<Removal> {
    let journal = journal::Locked::open(folder, file)?;
    let (_parents, resolved_path) = match open_shortcut_folder(shortcut, false) {
        Ok(opened) => opened,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Removal::Absent),
        Err(error) => return Err(error),
    };
    let destination = resolved_path
        .to_str()
        .ok_or_else(|| io::Error::other("shortcut destination is not valid Unicode"))?;
    let step = shortcut.step_id();
    let opened = OpenOptions::new()
        .access_mode(FILE_GENERIC_READ.0 | DELETE.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&resolved_path);
    let mut found_file = match opened {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Removal::Absent),
        Err(error) => return Err(error),
    };
    let recorded = receipts_for(&journal, &step, destination);
    // An announced creation that was never confirmed is the installer's file too.
    let announced = announced(&step, &journal, destination);
    if journal.completed_detail(&step) == Some(None)
        || (recorded.is_empty() && announced.is_empty())
    {
        return Err(io::Error::other("recorded shortcut has no receipt"));
    }
    let (identity, hash) = describe(&mut found_file)?;
    let found = format!("{identity}{hash}");
    let receipt = format!("{found}:{destination}");
    if !recorded
        .into_iter()
        .chain(announced)
        .any(|record| record == receipt || record == found)
    {
        return Err(io::Error::other("recorded shortcut has changed"));
    }
    ads_private_dir::remove_open(&found_file)?;
    Ok(Removal::Removed)
}
