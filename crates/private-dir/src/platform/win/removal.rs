use super::{apply, file_information, os_error, status_error};
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
};
use windows::{
    Wdk::Storage::FileSystem::FileDispositionInformation,
    Win32::{
        Foundation::{ERROR_HANDLE_EOF, HANDLE},
        Storage::FileSystem::{
            CommitTransaction, CreateFileTransactedW, CreateTransaction, DELETE,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
            FILE_SHARE_READ, FILE_STANDARD_INFO, FILE_WRITE_ATTRIBUTES, FileStandardInfo,
            FileStreamInfo, OPEN_EXISTING,
        },
    },
    core::PCWSTR,
};

/// Closing an uncommitted transaction rolls back all its staged removals.
pub struct RemovalTransaction(OwnedHandle);

pub struct RemovalEntry(File);

impl RemovalTransaction {
    pub fn begin() -> io::Result<Self> {
        // SAFETY: null selects the defaults for security, identifier and description.
        let handle =
            unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, PCWSTR::null()) }
                .map_err(os_error)?;
        // SAFETY: the successful call transferred a fresh transaction handle.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    /// Write-attribute access enlists a writer and excludes writers to *every* data stream.
    pub fn open(&self, path: &Path, removable: bool) -> io::Result<RemovalEntry> {
        let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::Error::other("embedded NUL in installation path"));
        }
        name.push(0);
        let access = if removable {
            FILE_WRITE_ATTRIBUTES.0 | DELETE.0
        } else {
            0
        };
        // SAFETY: name is NUL-terminated and the transaction stays open throughout the call.
        let handle = unsafe {
            CreateFileTransactedW(
                PCWSTR(name.as_ptr()),
                FILE_GENERIC_READ.0 | access,
                FILE_SHARE_READ,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
                HANDLE(self.0.as_raw_handle()),
                None,
                None,
            )
        }
        .map_err(os_error)?;
        // SAFETY: the successful open transferred a fresh file handle.
        let file = File::from(unsafe { OwnedHandle::from_raw_handle(handle.0) });
        if removable {
            verify_streams(&file)?;
        }
        Ok(RemovalEntry(file))
    }

    pub fn commit(self) -> io::Result<()> {
        // SAFETY: self owns the live transaction handle until the call returns.
        unsafe { CommitTransaction(HANDLE(self.0.as_raw_handle())) }.map_err(os_error)
    }
}

impl RemovalEntry {
    pub fn file(&self) -> &File {
        &self.0
    }

    pub fn stage(self) -> io::Result<()> {
        apply(&self.0, FileDispositionInformation, &[1], 1).map_err(status_error)
    }
}

fn verify_streams(file: &File) -> io::Result<()> {
    // FILE_STANDARD_INFO holds the link count after the two 64-bit sizes.
    const _: () = assert!(std::mem::offset_of!(FILE_STANDARD_INFO, NumberOfLinks) == 16);
    let standard = file_information::<3>(file, FileStandardInfo)?;
    if standard[2] as u32 != 1 {
        return Err(io::Error::other("entry has additional links"));
    }
    // One FILE_STREAM_INFO with exactly the unnamed ::$DATA stream fits in 40 bytes.
    // Any longer list or name fails closed, including a named stream on a directory.
    let words = match file_information::<5>(file, FileStreamInfo) {
        Err(e)
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF.0 as i32) && file.metadata()?.is_dir() =>
        {
            return Ok(());
        }
        result => result?,
    };
    let name = [words[3].to_le_bytes(), words[4].to_le_bytes()].concat();
    if words[0] != 14_u64 << 32 || &name[..14] != b":\0:\0$\0D\0A\0T\0A\0" {
        return Err(io::Error::other("entry has unrecorded data streams"));
    }
    Ok(())
}
