//! Reads the frames of a write-ahead log as SQLite recovers them.

use std::io::{self, ErrorKind, Read};

pub const HEADER: usize = 32;
pub const FRAME_HEADER: usize = 24;

const VERSION: u32 = 3_007_000;

/// Why the header of a log does not lead to frames, in the order SQLite checks it.
#[derive(Debug)]
pub enum WalError {
    Io(io::Error),
    /// The file does not start as a log: SQLite ignores it.
    NotALog,
    /// A page size that does not exist, or another checksum: SQLite ignores the whole log.
    Damaged,
    /// A sound header of another format: SQLite refuses the database, unless the header is `alone`
    /// in the log.
    Version {
        alone: bool,
    },
}

/// Where the valid frames of a log end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// No other whole frame.
    Length,
    /// A frame of another generation of the log, or one that does not match the checksum.
    Mismatch,
    /// A frame of page zero that matches the checksum.
    PageZero,
}

pub struct Frame<'a> {
    pub page: u32,
    /// The size of the database in pages if the frame is a commit, or zero.
    pub commit: u32,
    pub content: &'a [u8],
}

pub struct Frames<R> {
    log: R,
    big: bool,
    salts: [u8; 8],
    sums: [u32; 2],
    frame: Vec<u8>,
    end: Option<End>,
}

impl<R: Read> Frames<R> {
    /// Checks the header; `None` when the log is shorter than one.
    pub fn open(mut log: R) -> Result<Option<Self>, WalError> {
        let mut header = [0; HEADER];
        if !fill(&mut log, &mut header).map_err(WalError::Io)? {
            return Ok(None);
        }
        let big = match word(&header, 0) {
            0x377f_0682 => false,
            0x377f_0683 => true,
            _ => return Err(WalError::NotALog),
        };
        let page = word(&header, 8) as usize;
        let sums = checksum([0; 2], &header[..24], big);
        if !(512..=65536).contains(&page)
            || !page.is_power_of_two()
            || sums != [word(&header, 24), word(&header, 28)]
        {
            return Err(WalError::Damaged);
        }
        if word(&header, 4) != VERSION {
            let alone = !fill(&mut log, &mut [0]).map_err(WalError::Io)?;
            return Err(WalError::Version { alone });
        }
        Ok(Some(Self {
            log,
            big,
            salts: *header[16..].first_chunk().expect("eight bytes"),
            sums,
            frame: vec![0; FRAME_HEADER + page],
            end: None,
        }))
    }

    pub fn page_size(&self) -> usize {
        self.frame.len() - FRAME_HEADER
    }

    /// The next valid frame; `None` from the first one that is not, as `end` tells.
    pub fn read(&mut self) -> io::Result<Option<Frame<'_>>> {
        if self.end.is_some() {
            return Ok(None);
        }
        if !fill(&mut self.log, &mut self.frame)? {
            self.end = Some(End::Length);
            return Ok(None);
        }
        let (header, content) = self.frame.split_at(FRAME_HEADER);
        let sums = checksum(self.sums, &header[..8], self.big);
        let sums = checksum(sums, content, self.big);
        let page = word(header, 0);
        if header[8..16] != self.salts || sums != [word(header, 16), word(header, 20)] {
            self.end = Some(End::Mismatch);
        } else if page == 0 {
            self.end = Some(End::PageZero);
        }
        if self.end.is_some() {
            return Ok(None);
        }
        self.sums = sums;
        Ok(Some(Frame {
            page,
            commit: word(header, 4),
            content,
        }))
    }

    pub fn end(&self) -> Option<End> {
        self.end
    }

    /// Whether a commit of this generation of the log follows the frame that ended it.
    pub fn commit_after_end(&mut self) -> io::Result<bool> {
        if self.end == Some(End::Length) {
            return Ok(false);
        }
        while fill(&mut self.log, &mut self.frame)? {
            if self.frame[8..16] == self.salts && word(&self.frame, 4) != 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    let bytes = bytes[at..].first_chunk();
    u32::from_be_bytes(*bytes.expect("four bytes"))
}

/// The checksum goes on from the header to each frame: `sums` is the one before `bytes`.
pub fn checksum(sums: [u32; 2], bytes: &[u8], big: bool) -> [u32; 2] {
    let number = if big {
        u32::from_be_bytes
    } else {
        u32::from_le_bytes
    };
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

/// Whether the log had all these bytes.
fn fill(log: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match log.read_exact(bytes) {
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| true),
    }
}
