//! Windows: every entry is opened relative to an open folder (`NtCreateFile` with a root
//! handle), as itself and never through a reparse point, and is moved or removed by its own
//! handle (`NtSetInformationFile`).
//! Every `unsafe` block of the crate lives here and is listed in `docs/unsafe.md`.
#![allow(unsafe_code)]

// The structures handed to the system below are laid out by hand for 64-bit Windows.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("ads-adapter-fs supports Windows on 64-bit targets only");

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_INFORMATION_CLASS, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
    FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
    FILE_SYNCHRONOUS_IO_NONALERT, FS_INFORMATION_CLASS, FileDispositionInformationEx,
    FileFsAttributeInformation, FileFsDeviceInformation, FileRenameInformation,
    NTCREATEFILE_CREATE_DISPOSITION, NTCREATEFILE_CREATE_OPTIONS, NtCreateFile,
    NtQueryVolumeInformationFile, NtSetInformationFile,
};
use windows::Win32::Foundation::{
    HANDLE, HLOCAL, LocalFree, NTSTATUS, OBJECT_ATTRIBUTE_FLAGS, STATUS_DIRECTORY_NOT_EMPTY,
    STATUS_NOT_A_DIRECTORY, STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_NAME_NOT_FOUND,
    STATUS_OBJECT_PATH_NOT_FOUND, UNICODE_STRING,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, TokenUser};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ACCESS_RIGHTS, FILE_ADD_FILE, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    FileAttributeTagInfo, FileFullDirectoryInfo, FileFullDirectoryRestartInfo, FileIdInfo,
    FileStandardInfo, GetFileInformationByHandleEx, SYNCHRONIZE,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::core::{PCWSTR, PWSTR};

use super::{Error, Identity, Kind, Meta, Mount, VolumeFacts, plain};

const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const ERROR_NO_MORE_FILES: i32 = 18;
const SUPPORTS_OPEN_BY_FILE_ID: u32 = 0x0100_0000;
const REMOTE_DEVICE: u32 = 0x10;
const DEVICE_NETWORK: u32 = 0x12;
const DEVICE_NETWORK_FILE_SYSTEM: u32 = 0x14;

/// Delete now (not when the last handle closes), read-only or not.
const DISPOSITION_DELETE: u32 = 0x1 | 0x2 | 0x10;

const LOOK: FILE_ACCESS_RIGHTS = FILE_ACCESS_RIGHTS(FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0);
const BROWSE: FILE_ACCESS_RIGHTS =
    FILE_ACCESS_RIGHTS(LOOK.0 | FILE_LIST_DIRECTORY.0 | FILE_TRAVERSE.0);
/// Always the entry itself (a reparse point is opened, not followed), with blocking calls.
const ITSELF: NTCREATEFILE_CREATE_OPTIONS = NTCREATEFILE_CREATE_OPTIONS(
    FILE_OPEN_REPARSE_POINT.0 | FILE_SYNCHRONOUS_IO_NONALERT.0 | FILE_OPEN_FOR_BACKUP_INTENT.0,
);

/// Others may read, write, rename and delete what is open.
const SHARED: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
/// Nobody may rename or delete what is open: both ask for the right to delete, which this
/// way of sharing denies for as long as the handle lives.
const HELD: FILE_SHARE_MODE = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);

/// A folder that is held ([`Node::hold`]) stays where it is: the system refuses to rename or
/// delete it, and to rename any folder above it, while the handle is open.
pub const HOLDS: bool = true;

// The layout `move_to` writes by hand, against the structure of the system.
const _: () = {
    assert!(size_of::<HANDLE>() == 8);
    assert!(std::mem::offset_of!(FILE_RENAME_INFORMATION, RootDirectory) == RENAME_ROOT);
    assert!(std::mem::offset_of!(FILE_RENAME_INFORMATION, FileNameLength) == RENAME_LENGTH);
    assert!(std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName) == RENAME_NAME);
    assert!(size_of::<FILE_RENAME_INFORMATION>() == RENAME_SIZE);
};
const RENAME_ROOT: usize = 8;
const RENAME_LENGTH: usize = 16;
const RENAME_NAME: usize = 20;
const RENAME_SIZE: usize = 24;

/// An open entry: a folder, a file or a reparse point itself.
#[derive(Debug)]
pub struct Node {
    file: File,
}

fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

#[derive(Debug)]
enum Refusal {
    Missing(io::Error),
    Exists(io::Error),
    NotADirectory(io::Error),
    Other(io::Error),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(_) => f.write_str("it does not exist"),
            Self::Exists(_) => f.write_str("the name is taken"),
            Self::NotADirectory(_) => f.write_str("not a folder"),
            Self::Other(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Refusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Missing(error)
            | Self::Exists(error)
            | Self::NotADirectory(error)
            | Self::Other(error) => Some(error),
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Missing(error) => Self::Missing(error),
            Refusal::Exists(error) => Self::Exists(error),
            refusal @ Refusal::NotADirectory(_) => {
                Self::Io(io::Error::new(io::ErrorKind::NotADirectory, refusal))
            }
            Refusal::Other(error) => Self::Io(error),
        }
    }
}

/// Memory the system allocated for the caller, released with `LocalFree` when dropped.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a call documented to be released with `LocalFree`
        // and is released only here.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// The user of this process, in text form (`S-1-...`).
fn user_sid() -> io::Result<String> {
    // The pseudo handle of the token of this process (`GetCurrentProcessToken`).
    let token = HANDLE(-4_isize as *mut c_void);
    // `TOKEN_USER` followed by the identifier it points to; `u64` keeps the alignment.
    let mut buffer = [0_u64; 32];
    let mut written = 0_u32;
    // SAFETY: the buffer is writable for the size passed and `written` outlives the call.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &raw mut written,
        )
    }
    .map_err(system_error)?;
    // SAFETY: the call succeeded, so the buffer starts with an aligned, initialized
    // `TOKEN_USER`, whose first field points to the identifier, inside `buffer`.
    let sid = unsafe { *buffer.as_ptr().cast::<PSID>() };
    let mut text = PWSTR::null();
    // SAFETY: `sid` points into `buffer`, alive during the call; `text` receives a new string.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }.map_err(system_error)?;
    let _memory = LocalMemory(text.0.cast());
    // SAFETY: the call succeeded, so `text` is a valid, terminated wide string, released only
    // after this copy.
    unsafe { text.to_string() }.map_err(io::Error::other)
}

/// A descriptor owned by the user of this process, with a protected access list whose only
/// entry is that user's: nothing is inherited from the folder.
fn private_descriptor() -> io::Result<LocalMemory> {
    let rule: Vec<u16> = format!("O:{0}D:P(A;;FA;;;{0})", user_sid()?)
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `rule` is a terminated wide string alive during the call; `descriptor` receives
    // a new allocation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(rule.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }
    .map_err(system_error)?;
    Ok(LocalMemory(descriptor.0))
}

/// Opens or creates `name` relative to the open folder `root`. An empty name opens `root`
/// itself again, with another access.
fn open_at(
    root: &File,
    name: &str,
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
) -> Result<File, Refusal> {
    open_with(root, name, access, share, disposition, options, None)
}

/// Like [`open_at`]; an entry it creates gets `descriptor` instead of what the folder passes
/// on.
fn open_with(
    root: &File,
    name: &str,
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
    descriptor: Option<&LocalMemory>,
) -> Result<File, Refusal> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let Ok(bytes) = u16::try_from(wide.len() * 2) else {
        return Err(Refusal::Other(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the name is too long",
        )));
    };
    let text = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(wide.as_mut_ptr()),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: raw(root),
        ObjectName: &text,
        Attributes: OBJECT_ATTRIBUTE_FLAGS(0),
        SecurityDescriptor: descriptor
            .map_or(std::ptr::null(), |memory| memory.0.cast_const().cast()),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = HANDLE::default();
    let mut block = IO_STATUS_BLOCK::default();
    // SAFETY: `attributes` points to `text`, which points to `wide`, and to the descriptor;
    // all live until the call returns, and `handle` and `block` are valid places to write to.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut block,
            None,
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options,
            None,
            0,
        )
    };
    if status.is_ok() {
        // SAFETY: the call succeeded, so `handle` is a new handle nobody else owns.
        return Ok(File::from(unsafe {
            OwnedHandle::from_raw_handle(handle.0)
        }));
    }
    Err(match status {
        status @ (STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND) => {
            Refusal::Missing(refused(status))
        }
        status @ STATUS_OBJECT_NAME_COLLISION => Refusal::Exists(refused(status)),
        status @ STATUS_NOT_A_DIRECTORY => Refusal::NotADirectory(refused(status)),
        other => Refusal::Other(refused(other)),
    })
}

/// The error of a Win32 call with its system code, so that its kind can be told.
fn system_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0;
    if (code as u32) >> 16 == 0x8007 {
        io::Error::from_raw_os_error(code & 0xFFFF)
    } else {
        io::Error::from(error)
    }
}

/// Fills `words` with the answer of the system about the open `file`.
fn query(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, words: &mut [u64]) -> io::Result<()> {
    let size = u32::try_from(size_of_val(words)).map_err(io::Error::other)?;
    // SAFETY: the buffer is `size` writable bytes, aligned for every structure asked for here.
    unsafe { GetFileInformationByHandleEx(raw(file), class, words.as_mut_ptr().cast(), size) }
        .map_err(system_error)
}

/// Fills `words` with the answer of the system about the volume of the open `file`.
fn query_volume(file: &File, class: FS_INFORMATION_CLASS, words: &mut [u64]) -> io::Result<()> {
    let size = u32::try_from(size_of_val(words)).map_err(io::Error::other)?;
    let mut block = IO_STATUS_BLOCK::default();
    // SAFETY: the buffer is `size` writable bytes, aligned for every structure asked for here,
    // and `block` is a valid place to write to.
    let status = unsafe {
        NtQueryVolumeInformationFile(
            raw(file),
            &mut block,
            words.as_mut_ptr().cast::<c_void>(),
            size,
            class,
        )
    };
    match status.is_ok() {
        true => Ok(()),
        false => Err(refused(status)),
    }
}

/// Applies `words` (the first `size` bytes) to the open `file`.
fn apply(
    file: &File,
    class: FILE_INFORMATION_CLASS,
    words: &[u64],
    size: usize,
) -> Result<(), Error> {
    let size = u32::try_from(size.min(size_of_val(words))).map_err(io::Error::other)?;
    let mut block = IO_STATUS_BLOCK::default();
    // SAFETY: the buffer is at least `size` readable bytes, aligned for the structures used,
    // and `block` is a valid place to write to.
    let status = unsafe {
        NtSetInformationFile(
            raw(file),
            &mut block,
            words.as_ptr().cast::<c_void>(),
            size,
            class,
        )
    };
    match status {
        status if status.is_ok() => Ok(()),
        status @ STATUS_OBJECT_NAME_COLLISION => Err(Error::Exists(refused(status))),
        STATUS_DIRECTORY_NOT_EMPTY => Err(Error::Io(io::Error::new(
            io::ErrorKind::DirectoryNotEmpty,
            "the folder is not empty",
        ))),
        other => Err(Error::Io(refused(other))),
    }
}

/// A native Windows operation failed with this NTSTATUS.
#[derive(Debug)]
pub struct NtStatusError(pub i32);

impl std::fmt::Display for NtStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the system answered {:#010x}", self.0)
    }
}

impl std::error::Error for NtStatusError {}

fn refused(status: NTSTATUS) -> io::Error {
    io::Error::other(NtStatusError(status.0))
}

// The answers are little-endian structures read out of 64-bit words.
fn u32_at(words: &[u64], offset: usize) -> Option<u32> {
    let word = words.get(offset / 8)?;
    Some((word >> ((offset % 8) * 8)) as u32)
}

fn u16_at(words: &[u64], offset: usize) -> Option<u16> {
    let word = words.get(offset / 8)?;
    Some((word >> ((offset % 8) * 8)) as u16)
}

fn file_of(low: u64, high: u64) -> u128 {
    (u128::from(high) << 64) | u128::from(low)
}

#[cfg(test)]
mod tests {
    use super::{NTSTATUS, NtStatusError, file_of, refused};

    #[test]
    fn native_error_preserves_the_status() {
        for status in [-1, -2] {
            let error = refused(NTSTATUS(status));
            let native = error
                .get_ref()
                .unwrap()
                .downcast_ref::<NtStatusError>()
                .unwrap();
            assert_eq!(native.0, status);
        }
    }

    #[test]
    fn ntfs_sequence_distinguishes_objects_with_the_same_record_number() {
        let record = 42;
        assert_ne!(
            file_of((1 << 48) | record, 0),
            file_of((2 << 48) | record, 0)
        );
    }

    #[test]
    fn the_high_word_is_part_of_the_file_id() {
        assert_eq!(file_of(42, 1), (1 << 64) | 42);
        assert_ne!(file_of(42, 1), file_of(42, 2));
    }
}

fn meta_of(file: &File) -> io::Result<Meta> {
    // FILE_ATTRIBUTE_TAG_INFO: attributes, reparse tag.
    let mut tag = [0u64; 1];
    query(file, FileAttributeTagInfo, &mut tag)?;
    let attributes = tag[0] as u32;
    // FILE_ID_INFO: volume serial number, 128-bit file id.
    let mut id = [0u64; 3];
    query(file, FileIdInfo, &mut id)?;
    // FILE_STANDARD_INFO: allocation size, end of file, ...
    let mut standard = [0u64; 3];
    query(file, FileStandardInfo, &mut standard)?;
    let kind = if attributes & ATTRIBUTE_REPARSE_POINT != 0 {
        Kind::Link
    } else if attributes & ATTRIBUTE_DIRECTORY != 0 {
        Kind::Dir
    } else {
        Kind::File
    };
    Ok(Meta {
        kind: Some(kind),
        id: Identity {
            volume: id[0],
            file: file_of(id[1], id[2]),
        },
        size: standard[1],
        // FILE_STANDARD_INFO: number of links at offset 16.
        links: standard[2] as u32,
        // A volume mounted in a folder is a reparse point here: seen as a link, never entered.
        mount: Mount {
            id: Some(id[0]),
            root: Some(false),
        },
    })
}

impl Node {
    /// Opens the root of a volume by its path (`C:\`): where the walk to the fence starts.
    /// The only path this crate gives to the system.
    pub fn anchor(path: &Path) -> io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .access_mode(BROWSE.0)
            .share_mode(SHARED.0)
            .custom_flags(FLAG_BACKUP_SEMANTICS | FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(Self { file })
    }

    pub fn again(&self) -> io::Result<Self> {
        Ok(Self {
            file: self.file.try_clone()?,
        })
    }

    pub fn meta(&self) -> io::Result<Meta> {
        meta_of(&self.file)
    }

    /// What the file system of this entry says about itself.
    pub fn volume(&self) -> io::Result<VolumeFacts> {
        let broken = || io::Error::new(io::ErrorKind::InvalidData, "an answer that does not fit");
        // FILE_FS_DEVICE_INFORMATION: device type, characteristics.
        let mut device = [0u64; 1];
        query_volume(&self.file, FileFsDeviceInformation, &mut device)?;
        let device_type = device[0] as u32;
        let characteristics = (device[0] >> 32) as u32;
        // FILE_FS_ATTRIBUTE_INFORMATION: attributes at 0, name length at 8, name from 12.
        let mut attribute = [0u64; 64];
        query_volume(&self.file, FileFsAttributeInformation, &mut attribute)?;
        let attributes = u32_at(&attribute, 0).ok_or_else(broken)?;
        let length = u32_at(&attribute, 8).ok_or_else(broken)? as usize;
        let units = (0..length / 2)
            .map(|unit| u16_at(&attribute, 12 + unit * 2))
            .collect::<Option<Vec<u16>>>()
            .ok_or_else(broken)?;
        Ok(VolumeFacts::Windows {
            file_system: String::from_utf16(&units).map_err(|_| broken())?,
            remote: characteristics & REMOTE_DEVICE != 0
                || matches!(device_type, DEVICE_NETWORK | DEVICE_NETWORK_FILE_SYSTEM),
            open_by_id: attributes & SUPPORTS_OPEN_BY_FILE_ID != 0,
        })
    }

    /// Opens this folder again in a way that keeps it where it is: until the handle that
    /// comes back is dropped, the system refuses to rename or delete the folder, and to
    /// rename any folder above it. Refused when someone already has it open to do that.
    pub fn hold(&self) -> io::Result<Self> {
        let options = NTCREATEFILE_CREATE_OPTIONS(ITSELF.0 | FILE_DIRECTORY_FILE.0);
        let file =
            open_at(&self.file, "", BROWSE, HELD, FILE_OPEN, options).map_err(|refusal| {
                match Error::from(refusal) {
                    Error::Io(error) => error,
                    other => io::Error::other(other),
                }
            })?;
        Ok(Self { file })
    }

    /// Whether the entry under `name` of this folder is the object `expected`, right now.
    pub fn holds(&self, name: &str, expected: Identity) -> Result<bool, Error> {
        plain(name)?;
        match open_at(&self.file, name, LOOK, SHARED, FILE_OPEN, ITSELF) {
            Ok(file) => Ok(meta_of(&file)?.id == expected),
            Err(Refusal::Missing(_)) => Ok(false),
            Err(refusal) => Err(refusal.into()),
        }
    }

    /// Whether a move that the system accepted took `expected` to `name` of this folder.
    /// Here a move acts on the open handle of the entry itself: the handle is the proof,
    /// and asking again by name would only add doubt.
    pub fn arrived(&self, _name: &str, _expected: Identity) -> Result<bool, Error> {
        Ok(true)
    }

    /// Opens the entry `name` of this folder, itself: a reparse point is opened, not
    /// followed. The name has to be the one this folder lists, letter by letter: a short
    /// name or another case is an alias, not the entry.
    pub fn child(&self, name: &str) -> Result<Self, Error> {
        let node = self.listed(name)?;
        let wanted: Vec<u16> = name.encode_utf16().collect();
        let mut found = false;
        self.scan(|units| {
            found = units == wanted;
            !found
        })?;
        if !found {
            return Err(Error::Alias);
        }
        Ok(node)
    }

    /// Like [`Self::child`], for a name this folder just listed.
    pub fn listed(&self, name: &str) -> Result<Self, Error> {
        plain(name)?;
        let folder = NTCREATEFILE_CREATE_OPTIONS(ITSELF.0 | FILE_DIRECTORY_FILE.0);
        let file = match open_at(&self.file, name, BROWSE, SHARED, FILE_OPEN, folder) {
            Err(Refusal::NotADirectory(_)) => {
                open_at(&self.file, name, LOOK, SHARED, FILE_OPEN, ITSELF)
            }
            other => other,
        }?;
        Ok(Self { file })
    }

    /// The names in this folder, sorted.
    pub fn names(&self) -> io::Result<Vec<String>> {
        self.names_limited(usize::MAX)
    }

    pub fn names_limited(&self, limit: usize) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut not_text = false;
        self.scan(|units| {
            match String::from_utf16(units) {
                Ok(name) => names.push(name),
                Err(_) => not_text = true,
            }
            !not_text && names.len() <= limit
        })?;
        if not_text {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a name that is not text",
            ));
        }
        names.sort();
        Ok(names)
    }

    /// Hands every name of this folder to `each`, as the folder lists it.
    fn scan(&self, mut each: impl FnMut(&[u16]) -> bool) -> io::Result<()> {
        let broken = || io::Error::new(io::ErrorKind::InvalidData, "a listing that does not fit");
        let mut words = vec![0u64; 8192];
        let mut class = FileFullDirectoryRestartInfo;
        loop {
            match query(&self.file, class, &mut words) {
                Ok(()) => {}
                Err(error) if error.raw_os_error() == Some(ERROR_NO_MORE_FILES) => break,
                Err(error) => return Err(error),
            }
            class = FileFullDirectoryInfo;
            // FILE_FULL_DIR_INFO: next entry at 0, name length at 60, name from 68.
            let mut at = 0;
            loop {
                let next = u32_at(&words, at).ok_or_else(broken)? as usize;
                let length = u32_at(&words, at + 60).ok_or_else(broken)? as usize;
                let units = (0..length / 2)
                    .map(|unit| u16_at(&words, at + 68 + unit * 2))
                    .collect::<Option<Vec<u16>>>()
                    .ok_or_else(broken)?;
                const DOT: u16 = b'.' as u16;
                if units != [DOT] && units != [DOT, DOT] && !each(&units) {
                    return Ok(());
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
        }
        Ok(())
    }

    /// Makes the folder `name`, which must not exist. `Ok` is "made", and nothing else.
    pub fn make_dir(&self, name: &str) -> Result<(), Error> {
        plain(name)?;
        let options = NTCREATEFILE_CREATE_OPTIONS(ITSELF.0 | FILE_DIRECTORY_FILE.0);
        open_at(&self.file, name, BROWSE, SHARED, FILE_CREATE, options)?;
        Ok(())
    }

    /// Like [`Self::make_dir`], for a folder only this executor is meant to use. The access
    /// list is the one the folder inherits: nothing here narrows it.
    ///
    /// `Ok` carries the identity of the folder made, read on the handle the creation itself
    /// returned, before it is closed: that object and no other. `None` when the system did
    /// not say; the folder is made all the same.
    pub fn make_private_dir(&self, name: &str) -> Result<Option<Identity>, Error> {
        plain(name)?;
        let options = NTCREATEFILE_CREATE_OPTIONS(ITSELF.0 | FILE_DIRECTORY_FILE.0);
        let file = open_at(&self.file, name, BROWSE, SHARED, FILE_CREATE, options)?;
        Ok(meta_of(&file).ok().map(|meta| meta.id))
    }

    /// Creates the new, empty file `name`, which must not exist, open for writing. Writing
    /// it and having it on disk are the caller's next two steps.
    pub fn create_file(&self, name: &str) -> Result<File, Error> {
        plain(name)?;
        let options =
            NTCREATEFILE_CREATE_OPTIONS(FILE_NON_DIRECTORY_FILE.0 | FILE_SYNCHRONOUS_IO_NONALERT.0);
        let access = FILE_GENERIC_WRITE;
        Ok(open_at(
            &self.file,
            name,
            access,
            SHARED,
            FILE_CREATE,
            options,
        )?)
    }

    /// Like [`Self::create_file`], with the meta of the handle returned: the object this call
    /// created. It is created owned by the user of this process with an access list of that
    /// user alone, protected, so nothing the folder grants others reaches it.
    pub fn create_private_file(&self, name: &str) -> Result<(File, Meta), Error> {
        plain(name)?;
        let options =
            NTCREATEFILE_CREATE_OPTIONS(FILE_NON_DIRECTORY_FILE.0 | FILE_SYNCHRONOUS_IO_NONALERT.0);
        let access = FILE_ACCESS_RIGHTS(FILE_GENERIC_WRITE.0 | FILE_READ_ATTRIBUTES.0);
        let descriptor = private_descriptor()?;
        let file = open_with(
            &self.file,
            name,
            access,
            SHARED,
            FILE_CREATE,
            options,
            Some(&descriptor),
        )?;
        let meta = meta_of(&file)?;
        Ok((file, meta))
    }

    /// Removes the file `name` of this folder if it is the regular file `expected`, by the
    /// handle that was compared (see [`Self::claim_to_remove`]).
    pub fn remove_own_file(&self, name: &str, expected: Identity) -> Result<(), Error> {
        let claim = self.claim_to_remove(name, expected)?;
        if claim.meta().kind != Some(Kind::File) {
            return Err(Error::Changed);
        }
        claim.remove()
    }

    /// Reads the regular file `name`, at most `limit` bytes. What is checked is the file that
    /// was opened; a reparse point is not followed and a larger file is refused.
    pub fn read_file(&self, name: &str, limit: u64) -> Result<Vec<u8>, Error> {
        plain(name)?;
        let options = NTCREATEFILE_CREATE_OPTIONS(
            FILE_NON_DIRECTORY_FILE.0 | FILE_OPEN_REPARSE_POINT.0 | FILE_SYNCHRONOUS_IO_NONALERT.0,
        );
        let file = open_at(
            &self.file,
            name,
            FILE_GENERIC_READ,
            SHARED,
            FILE_OPEN,
            options,
        )?;
        if meta_of(&file)?.kind != Some(Kind::File) {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            )));
        }
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "larger than the limit",
            )));
        }
        Ok(bytes)
    }

    /// Opens the existing entry `name`, itself (a reparse point is not followed), to read it
    /// or, with `write`, to read and rewrite it while nobody else writes it. The meta is the
    /// one of the handle returned.
    pub fn open_file(&self, name: &str, write: bool) -> Result<(File, Meta), Error> {
        plain(name)?;
        let options = NTCREATEFILE_CREATE_OPTIONS(
            FILE_NON_DIRECTORY_FILE.0 | FILE_OPEN_REPARSE_POINT.0 | FILE_SYNCHRONOUS_IO_NONALERT.0,
        );
        let (access, share) = if write {
            (
                FILE_ACCESS_RIGHTS(FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0),
                FILE_SHARE_READ,
            )
        } else {
            (FILE_GENERIC_READ, SHARED)
        };
        let file = open_at(&self.file, name, access, share, FILE_OPEN, options)?;
        let meta = meta_of(&file)?;
        Ok((file, meta))
    }

    /// Has the entries of this folder (names created, moved, removed) on disk.
    pub fn sync(&self) -> io::Result<()> {
        let access = FILE_ACCESS_RIGHTS(FILE_ADD_FILE.0 | SYNCHRONIZE.0);
        let options = NTCREATEFILE_CREATE_OPTIONS(ITSELF.0 | FILE_DIRECTORY_FILE.0);
        let writable =
            open_at(&self.file, "", access, SHARED, FILE_OPEN, options).map_err(|refusal| {
                match Error::from(refusal) {
                    Error::Io(error) => error,
                    other => io::Error::other(other),
                }
            })?;
        writable.sync_all()
    }

    /// Takes hold of the entry `name` of this folder for one move: opens it with the right
    /// to move and delete it, and compares what was opened with `expected`. Others keep the
    /// right to rename it (see [`Self::claim_to_remove`] for the claim that takes it away).
    pub fn claim(&self, name: &str, expected: Identity) -> Result<Claim<'_>, Error> {
        self.claim_shared(name, expected, SHARED)
    }

    /// Takes hold of the entry `name` of this folder to remove it: like [`Self::claim`], but
    /// without granting others the right to delete. From the instant it is open, and for as
    /// long as the claim lives, the system refuses to rename, move or delete the entry
    /// (by any of its names), so the removal happens where it was claimed. Refused when
    /// someone already has the entry open with the right to delete.
    pub fn claim_to_remove(&self, name: &str, expected: Identity) -> Result<Claim<'_>, Error> {
        self.claim_shared(name, expected, HELD)
    }

    fn claim_shared(
        &self,
        name: &str,
        expected: Identity,
        share: FILE_SHARE_MODE,
    ) -> Result<Claim<'_>, Error> {
        plain(name)?;
        let access = FILE_ACCESS_RIGHTS(LOOK.0 | DELETE.0);
        let file = open_at(&self.file, name, access, share, FILE_OPEN, ITSELF)?;
        let meta = meta_of(&file)?;
        if meta.id != expected {
            return Err(Error::Changed);
        }
        Ok(Claim {
            file,
            meta,
            parent: std::marker::PhantomData,
        })
    }
}

/// An entry held for one mutation by its own open handle.
#[derive(Debug)]
pub struct Claim<'a> {
    file: File,
    meta: Meta,
    parent: std::marker::PhantomData<&'a Node>,
}

impl Claim<'_> {
    /// What the entry is, read when it was claimed.
    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// Removes the entry that is open: a file, a reparse point itself or an empty folder.
    pub fn remove(self) -> Result<(), Error> {
        // FILE_DISPOSITION_INFO_EX: flags.
        let words = [u64::from(DISPOSITION_DELETE)];
        apply(&self.file, FileDispositionInformationEx, &words, 4)
    }

    /// Moves the entry that is open to `name` in the open folder `to`. An existing
    /// destination is refused by the system itself.
    pub fn move_to(self, to: &Node, name: &str) -> Result<(), Error> {
        self.rename(to, name, false)
    }

    /// Like [`Self::move_to`], replacing the entry `name` of `to` if there is one. The system
    /// refuses it while the entry replaced is open.
    pub fn replace(self, to: &Node, name: &str) -> Result<(), Error> {
        self.rename(to, name, true)
    }

    fn rename(self, to: &Node, name: &str, replace: bool) -> Result<(), Error> {
        plain(name)?;
        // FILE_RENAME_INFORMATION: the replace flag, the root folder, the length of the name
        // and the name. The offsets are checked against the structure of the system at
        // compile time.
        let units: Vec<u16> = name.encode_utf16().collect();
        let length = u32::try_from(units.len() * 2).map_err(io::Error::other)?;
        let mut bytes = vec![0u8; RENAME_NAME];
        bytes[0] = u8::from(replace);
        bytes[RENAME_ROOT..RENAME_LENGTH].copy_from_slice(&(raw(&to.file).0 as u64).to_le_bytes());
        bytes[RENAME_LENGTH..RENAME_NAME].copy_from_slice(&length.to_le_bytes());
        bytes.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        let size = bytes.len().max(RENAME_SIZE);
        bytes.resize(size.div_ceil(8) * 8, 0);
        let words: Vec<u64> = bytes
            .chunks_exact(8)
            .map(|chunk| u64::from_le_bytes(chunk.try_into().expect("chunks of eight")))
            .collect();
        apply(&self.file, FileRenameInformation, &words, size)
    }
}
