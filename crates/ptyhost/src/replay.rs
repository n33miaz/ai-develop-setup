//! Bounded ring of sequence-numbered output chunks.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::types::{OutputChunk, PtyError, ReplayFrom, Seq};

#[derive(Debug)]
pub struct ReplayRing {
    capacity_bytes: usize,
    chunks: VecDeque<OutputChunk>,
    held_bytes: usize,
    next_seq: u64,
}

impl ReplayRing {
    pub fn new(capacity_bytes: usize) -> Self {
        Self {
            capacity_bytes: capacity_bytes.max(1),
            chunks: VecDeque::new(),
            held_bytes: 0,
            next_seq: 1,
        }
    }

    /// Numbers `data` and stores it, dropping the oldest chunks that no longer fit.
    /// Data larger than the ring is split so that no single chunk exceeds the capacity.
    pub fn push(&mut self, data: &[u8]) -> Vec<OutputChunk> {
        let mut added = Vec::new();
        for piece in data.chunks(self.capacity_bytes) {
            let chunk = OutputChunk {
                seq: Seq(self.next_seq),
                bytes: Arc::from(piece),
            };
            self.next_seq += 1;
            self.held_bytes += piece.len();
            self.chunks.push_back(chunk.clone());
            while self.held_bytes > self.capacity_bytes {
                match self.chunks.pop_front() {
                    Some(old) => self.held_bytes -= old.bytes.len(),
                    None => break,
                }
            }
            added.push(chunk);
        }
        added
    }

    /// Chunks from the requested point on, in order. A point outside the ring is an error,
    /// never a silent skip.
    pub fn replay(&self, from: ReplayFrom) -> Result<Vec<OutputChunk>, PtyError> {
        let requested = match from {
            ReplayFrom::Oldest => return Ok(self.chunks.iter().cloned().collect()),
            ReplayFrom::Seq(seq) => seq,
        };
        if requested > self.next_seq() {
            return Err(PtyError::ReplayAhead {
                requested,
                next: self.next_seq(),
            });
        }
        let oldest = self.oldest_seq();
        if requested < oldest {
            return Err(PtyError::ReplayEvicted { requested, oldest });
        }
        let skip = usize::try_from(requested.0 - oldest.0).unwrap_or(usize::MAX);
        Ok(self.chunks.iter().skip(skip).cloned().collect())
    }

    /// First chunk still held; equals `next_seq` when the ring is empty.
    pub fn oldest_seq(&self) -> Seq {
        self.chunks.front().map_or(self.next_seq(), |c| c.seq)
    }

    pub fn next_seq(&self) -> Seq {
        Seq(self.next_seq)
    }

    pub fn held_bytes(&self) -> usize {
        self.held_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seqs(chunks: &[OutputChunk]) -> Vec<u64> {
        chunks.iter().map(|c| c.seq.0).collect()
    }

    fn bytes(chunks: &[OutputChunk]) -> Vec<u8> {
        chunks
            .iter()
            .flat_map(|c| c.bytes.iter().copied())
            .collect()
    }

    #[test]
    fn numbers_chunks_from_one_without_gaps() {
        let mut ring = ReplayRing::new(64);
        ring.push(b"ab");
        ring.push(b"cd");
        ring.push(b"ef");
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [1, 2, 3]);
        assert_eq!(bytes(&all), b"abcdef");
    }

    #[test]
    fn replays_from_a_seq_inclusive() {
        let mut ring = ReplayRing::new(64);
        for part in [b"a", b"b", b"c", b"d"] {
            ring.push(part);
        }
        let tail = ring.replay(ReplayFrom::Seq(Seq(3))).unwrap();
        assert_eq!(seqs(&tail), [3, 4]);
        assert_eq!(bytes(&tail), b"cd");
    }

    #[test]
    fn replay_from_next_seq_is_empty() {
        let mut ring = ReplayRing::new(64);
        ring.push(b"a");
        assert!(ring.replay(ReplayFrom::Seq(Seq(2))).unwrap().is_empty());
    }

    #[test]
    fn empty_push_takes_no_seq() {
        let mut ring = ReplayRing::new(64);
        assert!(ring.push(b"").is_empty());
        assert_eq!(ring.next_seq(), Seq(1));
    }

    #[test]
    fn evicts_oldest_and_stays_within_capacity() {
        let mut ring = ReplayRing::new(10);
        for _ in 0..50 {
            ring.push(b"1234");
            assert!(ring.held_bytes() <= 10);
        }
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [49, 50]);
        assert_eq!(ring.oldest_seq(), Seq(49));
    }

    #[test]
    fn refuses_a_seq_that_left_the_ring() {
        let mut ring = ReplayRing::new(4);
        ring.push(b"aaaa");
        ring.push(b"bbbb");
        assert_eq!(
            ring.replay(ReplayFrom::Seq(Seq(1))),
            Err(PtyError::ReplayEvicted {
                requested: Seq(1),
                oldest: Seq(2)
            })
        );
    }

    #[test]
    fn refuses_a_seq_ahead_of_the_stream() {
        let mut ring = ReplayRing::new(4);
        ring.push(b"a");
        assert_eq!(
            ring.replay(ReplayFrom::Seq(Seq(9))),
            Err(PtyError::ReplayAhead {
                requested: Seq(9),
                next: Seq(2)
            })
        );
    }

    #[test]
    fn splits_data_larger_than_the_ring() {
        let mut ring = ReplayRing::new(4);
        let added = ring.push(b"0123456789");
        assert_eq!(seqs(&added), [1, 2, 3]);
        assert_eq!(bytes(&added), b"0123456789");
        assert!(ring.held_bytes() <= 4);
        assert_eq!(bytes(&ring.replay(ReplayFrom::Oldest).unwrap()), b"89");
    }

    #[test]
    fn minimum_capacity_is_one() {
        let mut ring = ReplayRing::new(0);
        assert_eq!(ring.capacity_bytes, 1);
        let added = ring.push(b"a");
        assert_eq!(seqs(&added), [1]);
        assert_eq!(ring.held_bytes(), 1);
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(bytes(&all), b"a");
    }

    #[test]
    fn capacity_boundary_exact_fit() {
        let mut ring = ReplayRing::new(4);
        ring.push(b"abcd");
        assert_eq!(ring.held_bytes(), 4);
        ring.push(b"ef");
        assert_eq!(ring.held_bytes(), 2);
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [2]);
        assert_eq!(bytes(&all), b"ef");
    }

    #[test]
    fn wraparound_skip_calculation() {
        let mut ring = ReplayRing::new(4);
        for byte in b"abcdef" {
            ring.push(&[*byte]);
        }
        assert_eq!(ring.oldest_seq(), Seq(3));
        let mid = ring.replay(ReplayFrom::Seq(Seq(5))).unwrap();
        assert_eq!(seqs(&mid), [5, 6]);
        assert_eq!(bytes(&mid), b"ef");
        let first = ring.replay(ReplayFrom::Seq(Seq(3))).unwrap();
        assert_eq!(seqs(&first), [3, 4, 5, 6]);
        let last = ring.replay(ReplayFrom::Seq(Seq(6))).unwrap();
        assert_eq!(bytes(&last), b"f");
    }

    #[test]
    fn replay_from_next_seq_returns_empty() {
        let mut ring = ReplayRing::new(64);
        ring.push(b"hello");
        let next = ring.next_seq();
        let result = ring.replay(ReplayFrom::Seq(next)).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn replay_from_seq_past_next_returns_error() {
        let mut ring = ReplayRing::new(64);
        ring.push(b"hello");
        let next = ring.next_seq();
        let err = ring.replay(ReplayFrom::Seq(Seq(next.0 + 5))).unwrap_err();
        match err {
            PtyError::ReplayAhead { requested, next: n } => {
                assert_eq!(requested.0, next.0 + 5);
                assert_eq!(n, next);
            }
            _ => panic!("expected ReplayAhead, got {err:?}"),
        }
    }

    #[test]
    fn multiple_empty_pushes_do_not_advance_seq() {
        let mut ring = ReplayRing::new(64);
        assert!(ring.push(b"").is_empty());
        assert!(ring.push(b"").is_empty());
        assert_eq!(ring.next_seq(), Seq(1));
        ring.push(b"a");
        assert_eq!(ring.next_seq(), Seq(2));
    }

    #[test]
    fn replay_oldest_on_empty_ring_returns_empty() {
        let ring = ReplayRing::new(64);
        let result = ring.replay(ReplayFrom::Oldest).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn eviction_preserves_sequence_order() {
        let mut ring = ReplayRing::new(5);
        ring.push(b"1");
        ring.push(b"2");
        ring.push(b"3");
        ring.push(b"4");
        ring.push(b"5");
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [1, 2, 3, 4, 5]);
        ring.push(b"6");
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [2, 3, 4, 5, 6]);
        ring.push(b"7");
        let all = ring.replay(ReplayFrom::Oldest).unwrap();
        assert_eq!(seqs(&all), [3, 4, 5, 6, 7]);
    }

    /// Exercises the ReplayFrom::Seq skip path with a ring that has
    /// multiple chunks after eviction. The skip calculation is
    /// `requested - oldest`. An off-by-one error here would return
    /// the wrong chunk or panic.
    #[test]
    fn replay_seq_skip_calculation_after_eviction() {
        let mut ring = ReplayRing::new(10);
        // Push 10 chunks of 1 byte each (seqs 1-10), capacity is 10 bytes
        for i in 1..=10 {
            ring.push(&[i as u8]);
        }
        // All 10 fit exactly
        assert_eq!(ring.oldest_seq(), Seq(1));
        assert_eq!(ring.next_seq(), Seq(11));

        // Push one more to trigger eviction of seq 1
        ring.push(&[11]);
        // Now oldest is 2, next is 12, held: seqs 2-11 (10 bytes)
        assert_eq!(ring.oldest_seq(), Seq(2));
        assert_eq!(ring.next_seq(), Seq(12));

        // Request seq 5: skip = 5 - 2 = 3, should get seqs 5-11
        let from_five = ring.replay(ReplayFrom::Seq(Seq(5))).unwrap();
        assert_eq!(seqs(&from_five), [5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(bytes(&from_five), [5, 6, 7, 8, 9, 10, 11]);

        // Request seq 2 (oldest): skip = 2 - 2 = 0, should get all
        let from_oldest = ring.replay(ReplayFrom::Seq(Seq(2))).unwrap();
        assert_eq!(seqs(&from_oldest), [2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);

        // Request seq 11 (newest): skip = 11 - 2 = 9, should get only seq 11
        let from_newest = ring.replay(ReplayFrom::Seq(Seq(11))).unwrap();
        assert_eq!(seqs(&from_newest), [11]);
        assert_eq!(bytes(&from_newest), [11]);

        // Request next_seq (12): should return empty
        let from_next = ring.replay(ReplayFrom::Seq(Seq(12))).unwrap();
        assert!(from_next.is_empty());
    }

    /// Tests skip calculation when the ring has wrapped around multiple times
    /// and we request a sequence in the middle of the held range.
    #[test]
    fn replay_seq_skip_multiple_wraps() {
        let mut ring = ReplayRing::new(4);
        // Push 20 single-byte chunks, capacity 4 -> only last 4 held
        for i in 1..=20 {
            ring.push(&[i as u8]);
        }
        // After 20 pushes of 1 byte each with capacity 4:
        // seqs 17, 18, 19, 20 held (4 bytes)
        assert_eq!(ring.oldest_seq(), Seq(17));
        assert_eq!(ring.next_seq(), Seq(21));

        // Request seq 18: skip = 18 - 17 = 1, should get 18, 19, 20
        let from_18 = ring.replay(ReplayFrom::Seq(Seq(18))).unwrap();
        assert_eq!(seqs(&from_18), [18, 19, 20]);
        assert_eq!(bytes(&from_18), [18, 19, 20]);

        // Request seq 19: skip = 19 - 17 = 2, should get 19, 20
        let from_19 = ring.replay(ReplayFrom::Seq(Seq(19))).unwrap();
        assert_eq!(seqs(&from_19), [19, 20]);
        assert_eq!(bytes(&from_19), [19, 20]);

        // Request seq 17 (oldest): skip = 0, should get all 4
        let from_17 = ring.replay(ReplayFrom::Seq(Seq(17))).unwrap();
        assert_eq!(seqs(&from_17), [17, 18, 19, 20]);
    }
}
