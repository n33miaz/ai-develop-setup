//! Looks at the files of a store before SQLite, which would replay or delete some of them.

use crate::schema::{self, APPLICATION_ID, SCHEMA_VERSION};
use crate::store::{MemoryError, check_file, file_error};
use ads_private_dir::ControlDir;
use std::io::{self, BufReader, Read};
use std::time::{Duration, Instant, SystemTime};

/// The file header and, after it, the kind and the number of cells of the table list.
const START: usize = 100 + 5;
type Start = [u8; START];

const MAGIC: &[u8] = b"SQLite format 3\0";

const FRAME_HEADER: usize = 24;

/// Refuses what is not an empty file or one of this product. Another process may be creating the
/// file now: a half written header, a leftover journal, or a log beside an empty or missing file
/// has until `deadline` to be completed or go away. What looks foreign, in the file or in its log,
/// is refused only when a second look, after one pause, finds the same.
pub(crate) fn wait(folder: &ControlDir, name: &str, deadline: Instant) -> Result<(), MemoryError> {
    let pause = || std::thread::sleep(Duration::from_millis(5));
    wait_with(folder, name, deadline, first_bytes, pause)
}

fn wait_with(
    folder: &ControlDir,
    name: &str,
    deadline: Instant,
    mut read: impl FnMut(&ControlDir, &str) -> io::Result<Vec<u8>>,
    mut pause: impl FnMut(),
) -> Result<(), MemoryError> {
    let mut refused = None;
    loop {
        let seen = look(folder, name, &mut read)?;
        match judge(folder, name, &seen) {
            Ok(false) => return Ok(()),
            Ok(true) => refused = None,
            Err(MemoryError::NotAMemoryFile) if refused.as_ref() != Some(&seen) => {
                refused = Some(seen);
            }
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(MemoryError::NotAMemoryFile);
        }
        pause();
    }
}

/// What one look finds. The size and the time alone do not tell two writes in the same tick of the
/// clock apart, nor a frame written over an old one.
#[derive(PartialEq)]
struct Look {
    /// The start of the database.
    bytes: Vec<u8>,
    /// What the log says of that start.
    logged: Result<Option<Start>, MemoryError>,
    /// The size and the time of the database and of the log.
    stamps: [Option<(u64, SystemTime)>; 2],
}

fn look(
    folder: &ControlDir,
    name: &str,
    read: &mut impl FnMut(&ControlDir, &str) -> io::Result<Vec<u8>>,
) -> Result<Look, MemoryError> {
    let stamp = |name: &str| {
        let info = folder.entry_info(name).ok()?;
        Some((info.len, info.modified))
    };
    let log = format!("{name}-wal");
    let stamps = [stamp(name), stamp(&log)];
    let bytes = match check_file(folder, name)? {
        true => read(folder, name).map_err(file_error)?,
        false => Vec::new(),
    };
    let logged = match database_start(&bytes) {
        Ok((_, page)) => logged_start(folder, &log, page),
        // Judged by its own start, whatever the log says.
        Err(_) => Ok(None),
    };
    Ok(Look {
        bytes,
        logged,
        stamps,
    })
}

/// Whether another process may still be writing the files: see `wait`.
fn judge(folder: &ControlDir, name: &str, seen: &Look) -> Result<bool, MemoryError> {
    let (log, journal) = (format!("{name}-wal"), format!("{name}-journal"));
    if seen.bytes.is_empty() {
        return Ok(check_file(folder, &journal)? || check_file(folder, &log)?);
    }
    let count = seen.bytes.len();
    if count < START && MAGIC.starts_with(&seen.bytes[..count.min(MAGIC.len())]) {
        return Ok(true);
    }
    if half_written(&database_start(&seen.bytes)?.0)? {
        return Ok(true);
    }
    // A file that was never checkpointed has its mark only in the log.
    if let Some(start) = seen.logged?
        && half_written(&start)?
    {
        return Ok(true);
    }
    check_file(folder, &journal)
}

/// The start of a database and the size of its pages.
fn database_start(bytes: &[u8]) -> Result<(Start, usize), MemoryError> {
    let start = bytes.try_into().map_err(|_| MemoryError::NotAMemoryFile)?;
    Ok((start, page_size(&start)?))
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
    let known = start.starts_with(MAGIC)
        && page >= 512
        && page.is_power_of_two()
        && start[18..20].iter().all(|version| [1, 2].contains(version));
    known.then_some(page).ok_or(MemoryError::NotAMemoryFile)
}

/// Refuses the marks of another program. The two marks of this product are committed together, so
/// one of them beside a zero was read, without a lock, while another process wrote the header.
fn half_written(start: &Start) -> Result<bool, MemoryError> {
    let integer = |at| i64::from(word(start, at).cast_signed());
    let (id, version) = (integer(68), integer(60));
    if [(APPLICATION_ID, 0), (0, SCHEMA_VERSION)].contains(&(id, version)) {
        return Ok(true);
    }
    // 13 is a tree of a single page.
    let no_objects = start[100] == 13 && start[103..105] == [0, 0];
    schema::accepts(id, version, no_objects).map(|_| false)
}

/// The start of the first page as the last commit in the log left it; `None` when no commit
/// changed it. A first page without its checksum is half written: for SQLite, the log ends there.
/// The other checksums are left to SQLite.
fn logged_start(folder: &ControlDir, log: &str, page: usize) -> Result<Option<Start>, MemoryError> {
    let file = match folder.open_shared_file(log) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(file_error)?,
    };
    let mut log = BufReader::new(file);
    let mut header = [0; 32];
    if !fill(&mut log, &mut header)? {
        return Ok(None);
    }
    let number: fn([u8; 4]) -> u32 = match word(&header, 0) {
        0x377f_0682 => u32::from_le_bytes,
        0x377f_0683 => u32::from_be_bytes,
        _ => return Err(MemoryError::NotAMemoryFile),
    };
    if word(&header, 8) as usize != page {
        return Err(MemoryError::NotAMemoryFile);
    }
    let mut sums = [word(&header, 24), word(&header, 28)];
    let mut content = vec![0; page];
    let (mut written, mut committed) = (None, None);
    let mut frame = [0; FRAME_HEADER + START];
    // A frame with another salt is left from before the log was last restarted.
    while fill(&mut log, &mut frame)? && frame[8..16] == header[16..24] {
        let before = std::mem::replace(&mut sums, [word(&frame, 16), word(&frame, 20)]);
        if word(&frame, 0) == 1 {
            let (start, rest) = content.split_at_mut(START);
            start.copy_from_slice(&frame[FRAME_HEADER..]);
            let whole = fill(&mut log, rest)?;
            let before = checksum(before, &frame[..8], number);
            if !whole || checksum(before, &content, number) != sums {
                break;
            }
            written = frame.last_chunk().copied();
        } else {
            log.seek_relative((page - START) as i64)
                .map_err(file_error)?;
        }
        if word(&frame, 4) != 0 {
            committed = written;
        }
    }
    Ok(committed)
}

/// The checksum of a log goes on from one frame to the next: `sums` is the one before `bytes`.
fn checksum(sums: [u32; 2], bytes: &[u8], number: fn([u8; 4]) -> u32) -> [u32; 2] {
    let (pairs, _) = bytes.as_chunks::<8>();
    pairs.iter().fold(sums, |[first, second], pair| {
        let [a, b, c, d, e, f, g, h] = *pair;
        let first = first
            .wrapping_add(number([a, b, c, d]))
            .wrapping_add(second);
        let second = second
            .wrapping_add(number([e, f, g, h]))
            .wrapping_add(first);
        [first, second]
    })
}

fn fill(file: &mut impl Read, bytes: &mut [u8]) -> Result<bool, MemoryError> {
    match file.read_exact(bytes) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| true).map_err(file_error),
    }
}

/// Up to `START` bytes of the database, from one call to `read`: another process may write between
/// two.
fn start_of(read: impl FnOnce(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; START];
    let count = read(&mut bytes)?;
    bytes.truncate(count);
    Ok(bytes)
}

#[cfg(windows)]
fn first_bytes(folder: &ControlDir, name: &str) -> io::Result<Vec<u8>> {
    let mut file = folder.open_shared_file(name)?;
    start_of(|bytes| file.read(bytes))
}

/// Closing any handle to it would release the locks SQLite
/// has on it in this process, so each file is opened once and stays open while it has a name.
#[cfg(unix)]
fn first_bytes(folder: &ControlDir, name: &str) -> io::Result<Vec<u8>> {
    use std::fs::File;
    use std::os::unix::fs::{FileExt, MetadataExt};
    use std::sync::{Mutex, PoisonError};
    static OPENED: Mutex<Vec<File>> = Mutex::new(Vec::new());

    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    opened.retain(|file| file.metadata().is_ok_and(|meta| meta.nlink() > 0));
    let wanted = folder.entry_info(name)?.id;
    let same = |file: &File| {
        let meta = file.metadata();
        meta.is_ok_and(|meta| [meta.dev(), meta.ino(), 0] == wanted)
    };
    let index = match opened.iter().position(same) {
        Some(index) => index,
        None => {
            opened.push(folder.open_shared_file(name)?);
            opened.len() - 1
        }
    };
    start_of(|bytes| opened[index].read_at(bytes, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    const NAME: &str = "memory.db";
    const OURS: [u32; 2] = [SCHEMA_VERSION as u32, APPLICATION_ID as u32];
    const HALVES: [[u32; 2]; 2] = [[OURS[0], 0], [0, OURS[1]]];

    /// The start of a database with a table and these marks: `user_version`, `application_id`.
    fn header([version, id]: [u32; 2]) -> Vec<u8> {
        let mut bytes = vec![0; START];
        bytes[..16].copy_from_slice(b"SQLite format 3\0");
        bytes[16..20].copy_from_slice(&[0x10, 0, 2, 2]);
        bytes[60..64].copy_from_slice(&version.to_be_bytes());
        bytes[68..72].copy_from_slice(&id.to_be_bytes());
        bytes[100] = 13;
        bytes[104] = 1;
        bytes
    }

    /// A log with the same start as its only commit.
    fn log(marks: [u32; 2]) -> Vec<u8> {
        let mut bytes = vec![0; 32 + FRAME_HEADER + 4096];
        bytes[..4].copy_from_slice(&0x377f_0682_u32.to_be_bytes());
        bytes[8..12].copy_from_slice(&4096_u32.to_be_bytes());
        bytes[35] = 1;
        bytes[39] = 1;
        bytes[32 + FRAME_HEADER..][..START].copy_from_slice(&header(marks));
        let sums = checksum([0; 2], &bytes[..24], u32::from_le_bytes);
        bytes[24..28].copy_from_slice(&sums[0].to_be_bytes());
        bytes[28..32].copy_from_slice(&sums[1].to_be_bytes());
        let sums = checksum(sums, &bytes[32..40], u32::from_le_bytes);
        let sums = checksum(sums, &bytes[32 + FRAME_HEADER..], u32::from_le_bytes);
        bytes[48..52].copy_from_slice(&sums[0].to_be_bytes());
        bytes[52..56].copy_from_slice(&sums[1].to_be_bytes());
        bytes
    }

    /// Writes over the file, private when new, without another handle being closed meanwhile.
    fn put(folder: &ControlDir, name: &str, bytes: &[u8]) {
        let mut file = folder.lock_file(name).unwrap();
        file.write_all(bytes).unwrap();
    }

    /// A private folder that leaves the disk with the files of its test.
    struct Folder(Option<ControlDir>);

    impl std::ops::Deref for Folder {
        type Target = ControlDir;

        fn deref(&self) -> &ControlDir {
            self.0.as_ref().expect("held until the end of the test")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let path = self.path().to_path_buf();
            self.0 = None;
            for name in [NAME, &format!("{NAME}-wal")] {
                let _ = std::fs::remove_file(path.join(name));
            }
            let _ = std::fs::remove_dir(path);
        }
    }

    fn folder(label: &str) -> Folder {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let stamp = stamp.as_nanos();
        let name = format!("ads-memory-{label}-{}-{stamp}", std::process::id());
        let path = std::env::temp_dir().join(name);
        Folder(Some(ControlDir::open_user_owned(&path, true).unwrap()))
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(600)
    }

    #[test]
    fn a_half_written_header_is_read_again_until_it_is_complete() {
        for (index, half) in HALVES.into_iter().enumerate() {
            let folder = folder(&format!("half-{index}"));
            put(&folder, NAME, &header(half));
            let mut pauses = 0;
            let waited = wait_with(&folder, NAME, far(), first_bytes, || {
                pauses += 1;
                if pauses == 3 {
                    put(&folder, NAME, &header(OURS));
                }
            });
            assert_eq!((waited, pauses), (Ok(()), 3), "{half:?}");
        }
    }

    #[test]
    fn a_half_written_header_in_the_log_is_read_again() {
        let folder = folder("log");
        let log_name = format!("{NAME}-wal");
        put(&folder, NAME, &header(OURS));
        put(&folder, &log_name, &log(HALVES[1]));
        let mut pauses = 0;
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {
            pauses += 1;
            put(&folder, &log_name, &log(OURS));
        });
        assert_eq!((waited, pauses), (Ok(()), 1));
    }

    /// Writes the log with the time of a first write, as a second one in the same tick leaves it.
    fn put_log(folder: &ControlDir, bytes: &[u8]) {
        let mut file = folder.lock_file(&format!("{NAME}-wal")).unwrap();
        file.write_all(bytes).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    }

    /// The header of a new commit over the page of an old frame.
    fn half_written_frame() -> Vec<u8> {
        let mut bytes = log(OURS);
        bytes[32 + FRAME_HEADER..].fill(b'x');
        bytes
    }

    #[test]
    fn a_log_frame_that_stays_half_written_does_not_refuse_the_file() {
        let folder = folder("frame-half");
        put(&folder, NAME, &header(OURS));
        put_log(&folder, &half_written_frame());
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {});
        assert_eq!(waited, Ok(()));
    }

    #[test]
    fn a_log_frame_that_changes_in_the_same_tick_is_looked_at_again() {
        let folder = folder("frame");
        put(&folder, NAME, &header(OURS));
        put_log(&folder, &log([0, 7]));
        let mut pauses = 0;
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {
            pauses += 1;
            put_log(&folder, &log(OURS));
        });
        assert_eq!((waited, pauses), (Ok(()), 1));
    }

    #[test]
    fn a_log_frame_that_stays_foreign_is_refused_after_one_pause() {
        let folder = folder("frame-stays");
        put(&folder, NAME, &header(OURS));
        put_log(&folder, &log([0, 7]));
        let mut pauses = 0;
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {
            pauses += 1;
            assert_eq!(pauses, 1, "waited for more than one look");
        });
        assert_eq!((waited, pauses), (Err(MemoryError::NotAMemoryFile), 1));
    }

    #[test]
    fn a_header_that_stays_half_written_is_refused_after_the_deadline() {
        for (index, half) in HALVES.into_iter().enumerate() {
            let folder = folder(&format!("stays-{index}"));
            put(&folder, NAME, &header(half));
            let deadline = Instant::now() + Duration::from_secs(1);
            let waited = wait_with(&folder, NAME, deadline, first_bytes, || {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            });
            assert_eq!(waited, Err(MemoryError::NotAMemoryFile), "{half:?}");
            assert!(Instant::now() >= deadline, "{half:?}: refused too early");
            let kept = std::fs::read(folder.path().join(NAME)).unwrap();
            assert_eq!(kept, header(half), "{half:?}");
        }
    }

    #[test]
    fn a_header_that_changed_between_two_looks_is_read_again() {
        let folder = folder("torn");
        put(&folder, NAME, &header(OURS));
        // One of the marks as another process was writing it.
        let mut torn = header(OURS);
        torn[69..72].fill(0);
        let (mut reads, mut pauses) = (0, 0);
        let read = |folder: &ControlDir, name: &str| {
            reads += 1;
            if reads == 1 {
                Ok(torn.clone())
            } else {
                first_bytes(folder, name)
            }
        };
        let waited = wait_with(&folder, NAME, far(), read, || pauses += 1);
        assert_eq!((waited, pauses), (Ok(()), 1));
    }

    #[test]
    fn a_short_read_of_the_header_is_looked_at_again() {
        let folder = folder("short");
        put(&folder, NAME, &header(OURS));
        let (mut reads, mut pauses) = (0, 0);
        let read = |folder: &ControlDir, name: &str| {
            reads += 1;
            if reads > 1 {
                return first_bytes(folder, name);
            }
            start_of(|bytes| {
                bytes[..68].copy_from_slice(&header(OURS)[..68]);
                Ok(68)
            })
        };
        let waited = wait_with(&folder, NAME, far(), read, || pauses += 1);
        assert_eq!((waited, pauses), (Ok(()), 1));
    }

    #[test]
    fn a_short_header_is_waited_for_until_it_is_complete() {
        for length in [1, 68, START - 1] {
            let folder = folder(&format!("short-{length}"));
            put(&folder, NAME, &header(OURS)[..length]);
            let refused = Err(MemoryError::NotAMemoryFile);
            assert_eq!(wait(&folder, NAME, Instant::now()), refused, "{length}");
            let mut pauses = 0;
            let waited = wait_with(&folder, NAME, far(), first_bytes, || {
                pauses += 1;
                if pauses == 3 {
                    put(&folder, NAME, &header(OURS));
                }
            });
            assert_eq!((waited, pauses), (Ok(()), 3), "{length}");
        }
    }

    #[test]
    fn a_short_file_of_something_else_is_refused_after_one_pause() {
        let folder = folder("short-foreign");
        put(&folder, NAME, &[b'x'; 68]);
        let mut pauses = 0;
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {
            pauses += 1;
            assert_eq!(pauses, 1, "waited for more than one look");
        });
        assert_eq!((waited, pauses), (Err(MemoryError::NotAMemoryFile), 1));
    }

    /// The files that are looked at are of the held folder, wherever its path leads by now.
    #[test]
    fn a_link_that_changes_does_not_move_the_look() {
        let log_name = format!("{NAME}-wal");
        for foreign in [NAME, &log_name] {
            let links = crate::links::Links::new("look-link");
            let other = ControlDir::open_user_owned(&links.second, false).unwrap();
            let held = links.hold();
            for folder in [&held, &other] {
                put(folder, NAME, &header(OURS));
                put(folder, &log_name, &log(OURS));
            }
            let bytes = if foreign == NAME {
                header([0, 7])
            } else {
                log([0, 7])
            };
            put(&other, foreign, &bytes);
            links.change();
            assert_eq!(wait(&held, NAME, Instant::now()), Ok(()), "{foreign}");
        }
    }

    #[test]
    fn a_header_of_another_program_is_refused_after_one_pause() {
        // Another program's mark beside our number of the version is not a write in progress.
        for (index, marks) in [[0, 0], [7, 0], [0, 7], [OURS[0], 7]]
            .into_iter()
            .enumerate()
        {
            let folder = folder(&format!("foreign-{index}"));
            put(&folder, NAME, &header(marks));
            let mut pauses = 0;
            let waited = wait_with(&folder, NAME, far(), first_bytes, || {
                pauses += 1;
                assert_eq!(pauses, 1, "{marks:?}: waited for more than one look");
            });
            let refused = Err(MemoryError::NotAMemoryFile);
            assert_eq!((waited, pauses), (refused, 1), "{marks:?}");
        }
    }
}
