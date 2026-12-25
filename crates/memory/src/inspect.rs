//! Looks at the files of a store before SQLite, which would replay or delete some of them.

use crate::schema;
use crate::store::{MemoryError, check_file, file_error};
use ads_private_dir::ControlDir;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

/// The file header and, after it, the kind and the number of cells of the table list.
const START: usize = 100 + 5;
type Start = [u8; START];

const FRAME_HEADER: usize = 24;

/// Refuses what is not an empty file or one of this product. A leftover journal, or a log beside
/// an empty or missing file, may belong to a process creating the file now: it has until
/// `deadline` to go away.
pub(crate) fn wait(folder: &ControlDir, name: &str, deadline: Instant) -> Result<(), MemoryError> {
    while leftover(folder, name)? {
        if Instant::now() >= deadline {
            return Err(MemoryError::NotAMemoryFile);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn leftover(folder: &ControlDir, name: &str) -> Result<bool, MemoryError> {
    let (log, journal) = (format!("{name}-wal"), format!("{name}-journal"));
    let mut bytes = Vec::new();
    if check_file(folder, name)? {
        bytes = first_bytes(&folder.path().join(name)).map_err(file_error)?;
    }
    if !bytes.is_empty() {
        let start = bytes.try_into().map_err(|_| MemoryError::NotAMemoryFile)?;
        let page = page_size(&start)?;
        check(&start)?;
        // A file that was never checkpointed has its mark only in the log.
        if let Some(start) = logged_start(&folder.path().join(&log), page)? {
            check(&start)?;
        }
        return check_file(folder, &journal);
    }
    Ok(check_file(folder, &journal)? || check_file(folder, &log)?)
}

fn word(bytes: &[u8], at: usize) -> u32 {
    let bytes = bytes[at..at + 4].try_into();
    u32::from_be_bytes(bytes.expect("four bytes"))
}

fn page_size(start: &Start) -> Result<usize, MemoryError> {
    let page = match u16::from_be_bytes([start[16], start[17]]) {
        1 => 65536,
        page => usize::from(page),
    };
    let known = start.starts_with(b"SQLite format 3\0")
        && page >= 512
        && page.is_power_of_two()
        && start[18..20].iter().all(|version| [1, 2].contains(version));
    known.then_some(page).ok_or(MemoryError::NotAMemoryFile)
}

fn check(start: &Start) -> Result<(), MemoryError> {
    let integer = |at| i64::from(word(start, at).cast_signed());
    // 13 is a tree of a single page.
    let no_objects = start[100] == 13 && start[103..105] == [0, 0];
    schema::accepts(integer(68), integer(60), no_objects).map(drop)
}

/// The start of the first page as the last commit in the log left it; `None` when no commit
/// changed it. Checksums are left to SQLite: at worst, a damaged frame refuses the file.
fn logged_start(log: &Path, page: usize) -> Result<Option<Start>, MemoryError> {
    let file = match File::open(log) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(file_error)?,
    };
    let mut log = BufReader::new(file);
    let mut header = [0; 32];
    if !fill(&mut log, &mut header)? {
        return Ok(None);
    }
    if ![0x377f_0682, 0x377f_0683].contains(&word(&header, 0)) || word(&header, 8) as usize != page
    {
        return Err(MemoryError::NotAMemoryFile);
    }
    let (mut written, mut committed) = (None, None);
    let mut frame = [0; FRAME_HEADER + START];
    // A frame with another salt is left from before the log was last restarted.
    while fill(&mut log, &mut frame)? && frame[8..16] == header[16..24] {
        if word(&frame, 0) == 1 {
            written = frame.last_chunk().copied();
        }
        if word(&frame, 4) != 0 {
            committed = written;
        }
        log.seek_relative((page - START) as i64)
            .map_err(file_error)?;
    }
    Ok(committed)
}

fn fill(file: &mut impl Read, bytes: &mut [u8]) -> Result<bool, MemoryError> {
    match file.read_exact(bytes) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| true).map_err(file_error),
    }
}

/// Up to `START` bytes of the database.
#[cfg(windows)]
fn first_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(START as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Up to `START` bytes of the database. Closing any handle to it would release the locks SQLite
/// has on it in this process, so each file is opened once and stays open while it has a name.
#[cfg(unix)]
fn first_bytes(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::{FileExt, MetadataExt};
    use std::sync::{Mutex, PoisonError};
    static OPENED: Mutex<Vec<File>> = Mutex::new(Vec::new());

    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    opened.retain(|file| file.metadata().is_ok_and(|meta| meta.nlink() > 0));
    let wanted = std::fs::metadata(path)?;
    let same = |file: &File| {
        let meta = file.metadata();
        meta.is_ok_and(|meta| (meta.dev(), meta.ino()) == (wanted.dev(), wanted.ino()))
    };
    let index = match opened.iter().position(same) {
        Some(index) => index,
        None => {
            opened.push(File::open(path)?);
            opened.len() - 1
        }
    };
    let mut bytes = vec![0; START];
    let read = opened[index].read_at(&mut bytes, 0)?;
    bytes.truncate(read);
    Ok(bytes)
}
