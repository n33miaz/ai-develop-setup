//! Builds a private committed image without SQLite accessing the source files.
use crate::StorageError;
use crate::wal::{End, FRAME_HEADER, Frames, HEADER, WalError};
use std::{fs::File, io::Read, path::Path};

fn read(path: &Path, limit: usize) -> Result<Vec<u8>, StorageError> {
    let file = File::open(path)?;
    let length = usize::try_from(file.metadata()?.len()).map_err(|_| StorageError::Full)?;
    if length > limit {
        return Err(StorageError::Full);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| StorageError::Full)?;
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(StorageError::Full);
    }
    Ok(bytes)
}

pub(crate) fn image(path: &Path, limit: usize) -> Result<Vec<u8>, StorageError> {
    let mut image = read(path, limit)?;
    if image.len() < 100 {
        return Err(StorageError::Corrupt);
    }
    let page = u16::from_be_bytes([image[16], image[17]]);
    let page = if page == 1 { 65536 } else { usize::from(page) };
    if !(512..=65536).contains(&page) || !page.is_power_of_two() {
        return Err(StorageError::Corrupt);
    }
    let wal = match read(&wal_path(path), limit) {
        Ok(wal) => wal,
        Err(StorageError::CantOpen) => Vec::new(),
        Err(error) => return Err(error),
    };
    if !wal.is_empty() {
        overlay(&mut image, &wal, page, limit)?;
    }
    // Deserialized databases use rollback mode; these bytes belong only to the copy.
    image[18] = 1;
    image[19] = 1;
    Ok(image)
}

fn wal_path(path: &Path) -> std::path::PathBuf {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    wal.into()
}

/// Refuses any header that SQLite would ignore, and pages of another size.
fn frames<R: Read>(wal: R, page: usize) -> Result<Option<Frames<R>>, StorageError> {
    match Frames::open(wal) {
        Ok(Some(frames)) if frames.page_size() != page => Err(StorageError::Corrupt),
        Ok(frames) => Ok(frames),
        Err(WalError::Io(error)) => Err(error.into()),
        Err(WalError::NotALog | WalError::Damaged | WalError::Version { .. }) => {
            Err(StorageError::Corrupt)
        }
    }
}

/// Product files skip the image, but SQLite silently discards a WAL with a
/// damaged header, and every frame after the first invalid one. Refuse when
/// a later commit marker has the current salt.
pub(crate) fn check_product_wal(
    path: &Path,
    page: usize,
) -> Result<Option<(i32, i32)>, StorageError> {
    let file = match File::open(wal_path(path)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let Some(mut frames) = frames(std::io::BufReader::new(file), page)? else {
        return Ok(None);
    };
    let mut pending_identity = None;
    let mut committed_identity = None;
    while let Some(frame) = frames.read()? {
        if frame.page == 1 {
            pending_identity = Some((
                i32::from_be_bytes(frame.content[68..72].try_into().unwrap()),
                i32::from_be_bytes(frame.content[60..64].try_into().unwrap()),
            ));
        }
        if frame.commit != 0 {
            committed_identity = pending_identity;
        }
    }
    // After a break, a current-salt commit marker is evidence of possible loss.
    if frames.commit_after_end()? {
        return Err(StorageError::Corrupt);
    }
    Ok(committed_identity)
}

fn overlay(image: &mut Vec<u8>, wal: &[u8], page: usize, limit: usize) -> Result<(), StorageError> {
    let Some(mut frames) = frames(wal, page)? else {
        return Ok(());
    };
    let (mut count, mut committed) = (0, None);
    while let Some(frame) = frames.read()? {
        count += 1;
        if frame.commit != 0 {
            committed = Some((count, frame.commit as usize));
        }
    }
    if frames.end() == Some(End::PageZero) {
        return Err(StorageError::Corrupt);
    }
    if let Some((count, pages)) = committed {
        let size = pages
            .checked_mul(page)
            .filter(|n| *n <= limit)
            .ok_or(StorageError::Full)?;
        if size > image.len() {
            image
                .try_reserve_exact(size - image.len())
                .map_err(|_| StorageError::Full)?;
        }
        image.resize(size, 0);
        for frame in wal[HEADER..].chunks_exact(FRAME_HEADER + page).take(count) {
            let number = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
            if number <= pages {
                image[(number - 1) * page..number * page].copy_from_slice(&frame[FRAME_HEADER..]);
            }
        }
    }
    Ok(())
}
