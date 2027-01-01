//! Looks at the files of a store before SQLite, which would replay or delete some of them.

use crate::schema::{self, APPLICATION_ID, COPY_ID, SCHEMA_VERSION};
use crate::store::{MemoryError, check_file, file_error};
use ads_private_dir::ControlDir;
use ads_storage::wal::{Frames, WalError};
use std::io::{self, BufReader};
use std::time::{Duration, Instant, SystemTime};

/// The file header and, after it, the kind and the number of cells of the table list.
const START: usize = 100 + 5;
type Start = [u8; START];

const MAGIC: &[u8] = b"SQLite format 3\0";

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

/// Refuses the marks of another program, and the one of a copy, before SQLite touches the file:
/// `store::connect` reads the mark again on what it opened. The two marks of this product are
/// committed together, so one of them beside a zero was read, without a lock, while another process
/// wrote the header.
fn half_written(start: &Start) -> Result<bool, MemoryError> {
    let integer = |at| i64::from(word(start, at).cast_signed());
    let (id, version) = (integer(68), integer(60));
    if id == COPY_ID {
        return Err(MemoryError::IsCopy);
    }
    if [(APPLICATION_ID, 0), (0, SCHEMA_VERSION)].contains(&(id, version)) {
        return Ok(true);
    }
    // 13 is a tree of a single page.
    let no_objects = start[100] == 13 && start[103..105] == [0, 0];
    schema::accepts(id, version, no_objects).map(|_| false)
}

/// The start of the first page as the last commit in the log left it; `None` when no commit
/// changed it. A log that SQLite ignores is no log, and one that it refuses is refused here. So is
/// a file that is not a log: SQLite would write over what another program left.
fn logged_start(folder: &ControlDir, log: &str, page: usize) -> Result<Option<Start>, MemoryError> {
    let file = match folder.open_shared_file(log) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(file_error)?,
    };
    let mut frames = match Frames::open(BufReader::new(file)) {
        Ok(Some(frames)) => frames,
        Ok(None) | Err(WalError::Damaged | WalError::Version { alone: true }) => return Ok(None),
        Err(WalError::NotALog | WalError::Version { alone: false }) => {
            return Err(MemoryError::NotAMemoryFile);
        }
        Err(WalError::Io(error)) => return Err(file_error(error)),
    };
    // SQLite reads such a log but cannot move it to the database.
    let other_size = frames.page_size() != page;
    let (mut written, mut committed) = (None, None);
    while let Some(frame) = frames.read().map_err(file_error)? {
        if frame.page == 1 {
            written = frame.content.first_chunk().copied();
        }
        if frame.commit != 0 {
            if other_size {
                return Err(MemoryError::NotAMemoryFile);
            }
            committed = written;
        }
    }
    Ok(committed)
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
    use std::io::Read;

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
    use crate::folder::Folder;
    use ads_storage::wal::{FRAME_HEADER, checksum};
    use rusqlite::Connection;
    use std::io::Write;
    use std::time::UNIX_EPOCH;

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
        let mut page = header(marks);
        page.resize(4096, 0);
        log_of(&[(1, 1, &page)])
    }

    /// A log with these frames: the page, the size of the database if it is a commit, the content.
    fn log_of(frames: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in [0x377f_0682, 3_007_000, 4096, 0, 0, 0, 0, 0] {
            bytes.extend(u32::to_be_bytes(word));
        }
        for (page, size, content) in frames {
            bytes.extend([page.to_be_bytes(), size.to_be_bytes()].as_flattened());
            bytes.extend([0; 16]);
            bytes.extend(*content);
        }
        reseal(&mut bytes, 4096);
        bytes
    }

    /// Writes the checksums again, so that only what the test changed is wrong.
    fn reseal(log: &mut [u8], page: usize) {
        let (header, frames) = log.split_at_mut(32);
        let mut sums = checksum([0; 2], &header[..24], false);
        header[24..].copy_from_slice(sums.map(u32::to_be_bytes).as_flattened());
        for frame in frames.chunks_exact_mut(FRAME_HEADER + page) {
            sums = checksum(sums, &frame[..8], false);
            sums = checksum(sums, &frame[FRAME_HEADER..], false);
            frame[16..24].copy_from_slice(sums.map(u32::to_be_bytes).as_flattened());
        }
    }

    /// Writes over the file, private when new, without another handle being closed meanwhile.
    fn put(folder: &ControlDir, name: &str, bytes: &[u8]) {
        let mut file = folder.lock_file(name).unwrap();
        file.write_all(bytes).unwrap();
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(600)
    }

    #[test]
    fn a_half_written_header_is_read_again_until_it_is_complete() {
        for (index, half) in HALVES.into_iter().enumerate() {
            let folder = Folder::new(&format!("half-{index}"));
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
        let folder = Folder::new("log");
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
        let folder = Folder::new("frame-half");
        put(&folder, NAME, &header(OURS));
        put_log(&folder, &half_written_frame());
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {});
        assert_eq!(waited, Ok(()));
    }

    /// The mark of another program, in a first page that only the next frame commits: what the
    /// store and SQLite say of it, with the log as `change` leaves it. `None`: SQLite does not
    /// read the database or cannot move the log to it.
    fn commit_of_a_foreign_page(
        change: impl Fn(&mut Vec<u8>),
    ) -> (Result<(), MemoryError>, Option<u32>) {
        let folder = Folder::new("commit");
        let path = folder.path().join(NAME);
        put(&folder, NAME, &[]);
        let [version, id] = OURS;
        let made = Connection::open(&path).unwrap();
        made.execute_batch(&format!(
            "PRAGMA journal_mode = WAL; PRAGMA application_id = {id};
             PRAGMA user_version = {version}; CREATE TABLE t (x);"
        ))
        .unwrap();
        drop(made);
        let pages = std::fs::read(&path).unwrap();
        let (first, second) = pages.split_at(4096);
        let mut foreign = first.to_vec();
        foreign[68..72].copy_from_slice(&7_u32.to_be_bytes());
        let mut log = log_of(&[(1, 0, &foreign), (2, 2, second)]);
        change(&mut log);
        put(&folder, &format!("{NAME}-wal"), &log);
        let waited = wait_with(&folder, NAME, far(), first_bytes, || {});
        let database = Connection::open(&path).unwrap();
        let id = database.query_row("PRAGMA application_id", [], |row| row.get(0));
        let moved = database.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        (waited, id.and_then(|id| moved.map(|()| id)).ok())
    }

    #[test]
    fn a_whole_commit_in_the_log_counts_as_it_does_for_sqlite() {
        let found = commit_of_a_foreign_page(|_| {});
        assert_eq!(found, (Err(MemoryError::NotAMemoryFile), Some(7)));
    }

    #[test]
    fn a_commit_that_is_not_whole_does_not_count_as_it_does_not_for_sqlite() {
        let content = 32 + 2 * FRAME_HEADER + 4096;
        for length in [content, content + START, content + 4095] {
            let found = commit_of_a_foreign_page(|log| log.truncate(length));
            assert_eq!(found, (Ok(()), Some(OURS[1])), "{length}");
        }
        let found = commit_of_a_foreign_page(|log| log[content + START..].fill(b'x'));
        assert_eq!(found, (Ok(()), Some(OURS[1])), "another content");
    }

    /// A change of the log: where, the new number, whether the checksums are written again.
    fn with_number(at: usize, number: u32, sealed: bool) -> impl Fn(&mut Vec<u8>) {
        move |log| {
            log[at..at + 4].copy_from_slice(&number.to_be_bytes());
            if sealed {
                reseal(log, 4096);
            }
        }
    }

    #[test]
    fn a_log_with_a_header_that_sqlite_ignores_is_no_log() {
        for (at, number, sealed) in [
            // Each of these alone does not match the checksum.
            (4, 3_007_001, false),
            (12, 1, false),
            (24, 0, false),
            (28, 0, false),
            (8, 0, true),
            (8, 256, true),
            (8, 4097, true),
            (8, 131_072, true),
        ] {
            let found = commit_of_a_foreign_page(with_number(at, number, sealed));
            assert_eq!(found, (Ok(()), Some(OURS[1])), "{number} at {at}");
        }
    }

    /// SQLite ignores it too, but then writes its own log over it.
    #[test]
    fn a_file_that_is_not_a_log_is_refused() {
        let found = commit_of_a_foreign_page(with_number(0, 0x377f_0684, true));
        let refused = Err(MemoryError::NotAMemoryFile);
        assert_eq!(found, (refused, Some(OURS[1])));
    }

    #[test]
    fn a_log_of_another_version_is_refused_as_sqlite_refuses_it() {
        let version = with_number(4, 3_007_001, true);
        // The last frame, which has the mark of another program, is left out.
        for (length, expected) in [
            (
                32 + FRAME_HEADER + 4096,
                (Err(MemoryError::NotAMemoryFile), None),
            ),
            (33, (Err(MemoryError::NotAMemoryFile), None)),
            (32, (Ok(()), Some(OURS[1]))),
        ] {
            let found = commit_of_a_foreign_page(|log| {
                version(log);
                log.truncate(length);
            });
            assert_eq!(found, expected, "{length}");
        }
    }

    #[test]
    fn a_frame_of_page_zero_ends_the_log_as_it_does_for_sqlite() {
        let second = 32 + FRAME_HEADER + 4096;
        let found = commit_of_a_foreign_page(with_number(second, 0, true));
        assert_eq!(found, (Ok(()), Some(OURS[1])));
    }

    #[test]
    fn a_log_with_pages_of_another_size_counts_only_with_a_commit() {
        for size in [2048, 8192] {
            let found = commit_of_a_foreign_page(with_number(8, size, true));
            // No frame of this size matches: its checksum is of another length.
            assert_eq!(found, (Ok(()), Some(OURS[1])), "{size}: no commit");
            let found = commit_of_a_foreign_page(|log| {
                log[8..12].copy_from_slice(&size.to_be_bytes());
                log[36..40].copy_from_slice(&2_u32.to_be_bytes());
                log.truncate(32 + FRAME_HEADER + size as usize);
                reseal(log, size as usize);
            });
            let refused = Err(MemoryError::NotAMemoryFile);
            assert_eq!(found, (refused, None), "{size}: a commit");
        }
    }

    #[test]
    fn a_log_frame_that_changes_in_the_same_tick_is_looked_at_again() {
        let folder = Folder::new("frame");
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
        let folder = Folder::new("frame-stays");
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
            let folder = Folder::new(&format!("stays-{index}"));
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
        let folder = Folder::new("torn");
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
        let folder = Folder::new("short");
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
            let folder = Folder::new(&format!("short-{length}"));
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
        let folder = Folder::new("short-foreign");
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
            let folder = Folder::new(&format!("foreign-{index}"));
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
