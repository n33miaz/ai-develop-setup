use super::{Shortcut, ShortcutLocation};
use crate::journal::{self, Outcome};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use windows::{
    Win32::{
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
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

struct Apartment;

impl Apartment {
    fn enter() -> io::Result<Self> {
        // SAFETY: initializes COM on the current thread; balanced by `CoUninitialize` in `Drop`.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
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
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: `HSTRING` owns a valid NUL-terminated wide string for the duration of the call.
    unsafe { link.SetPath(&HSTRING::from(normalized.as_os_str())) }?;
    // SAFETY: `None` allocates an empty in-memory `IStream` owned by the returned smart pointer.
    let stream =
        unsafe { SHCreateMemStream(None) }.ok_or_else(|| io::Error::other("no link stream"))?;
    let persist = link.cast::<IPersistStream>()?;
    // SAFETY: `stream` is a valid in-memory `IStream` on this apartment thread.
    unsafe { persist.Save(&stream, true) }?;
    // SAFETY: queries the byte size of the valid in-memory stream.
    let size = u32::try_from(unsafe { IStream_Size(&stream) }?).map_err(io::Error::other)?;
    // SAFETY: rewinds the valid in-memory stream to offset zero before reading.
    unsafe { IStream_Reset(&stream) }?;
    let mut bytes = vec![0; size as usize];
    // SAFETY: `bytes` is writable for `size` bytes and `stream` holds `size` bytes from offset 0.
    unsafe { IStream_Read(&stream, bytes.as_mut_ptr().cast(), size) }?;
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
fn open_shortcut_folder(shortcut: &Shortcut) -> io::Result<(Vec<File>, PathBuf)> {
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
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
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

fn ensure(shortcut: &Shortcut, recorded: Option<Option<&str>>) -> io::Result<Option<String>> {
    let (_parents, resolved_path) = open_shortcut_folder(shortcut)?;
    match recorded {
        Some(Some(record)) => {
            let opened = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&resolved_path);
            match opened {
                Ok(mut file) => {
                    let meta = file.metadata()?;
                    if meta.is_file()
                        && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
                        && let Some(hash) = record.strip_prefix(&identity(&file)?)
                    {
                        let mut bytes = Vec::new();
                        file.read_to_end(&mut bytes)?;
                        if digest(&bytes) == hash {
                            return Ok(None);
                        }
                    }
                    return Err(io::Error::other("recorded shortcut has changed"));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Some(None) => {
            let opened = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&resolved_path);
            match opened {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Ok(_) => return Err(io::Error::other("recorded shortcut has no receipt")),
                Err(error) => return Err(error),
            }
        }
        None => {}
    }
    let bytes = link_bytes(&shortcut.target)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&resolved_path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(Some(identity(&file)? + &digest(&bytes)))
}

pub(crate) fn apply(
    shortcut: &Shortcut,
    folder: &ads_private_dir::ControlDir,
    file: &str,
) -> Result<Outcome, StepError> {
    let step = shortcut.step_id();
    let journal = journal::Locked::open(folder, file).map_err(StepError::Journal)?;
    match ensure(shortcut, journal.completed_detail(&step)) {
        Ok(None) => Ok(Outcome::AlreadyDone),
        Ok(Some(receipt)) => journal
            .append(&step, Outcome::Done, Some(&receipt))
            .map(|()| Outcome::Done)
            .map_err(StepError::JournalAfterDone),
        Err(reason) => {
            let detail = reason.to_string();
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
        let text = fs::read_to_string(root.join("journal.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 2);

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
