//! Random bytes for the frame reader of the terminal channel.
//!
//! `PROPTEST_CASES` sets the cases of each property (default 256). A failure prints the smallest
//! input: keep it as a plain `#[test]` below. Nothing is written to disk.

use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};

use ads_ptyhost::wire::{
    Frame, KIND_JSON, KIND_OUTPUT, SessionId, WireError, decode_payload, encode_json,
    encode_output, read_frame,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;
use tokio::io::{AsyncRead, ReadBuf};

const PREFIX: usize = 5;

fn config() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// A peer that sent `bytes` and closed: at most `step` bytes per read, then the end, never a
/// wait. Keeps the largest buffer it was asked to fill.
struct ClosedPeer<'a> {
    bytes: &'a [u8],
    step: usize,
    largest_buffer: usize,
}

impl AsyncRead for ClosedPeer<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.largest_buffer = self.largest_buffer.max(buf.remaining());
        let count = self.bytes.len().min(self.step).min(buf.remaining());
        let (now, later) = self.bytes.split_at(count);
        buf.put_slice(now);
        self.bytes = later;
        Poll::Ready(Ok(()))
    }
}

impl<'a> ClosedPeer<'a> {
    fn new(bytes: &'a [u8], step: usize) -> Self {
        Self {
            bytes,
            step,
            largest_buffer: 0,
        }
    }

    /// Reads one frame in a single poll: the peer always answers, so a reader that is not done
    /// would be waiting for something that never comes.
    fn read(&mut self, max_payload: usize) -> Result<Option<Frame>, WireError> {
        let read = pin!(read_frame(self, max_payload));
        match read.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("the reader waits on a closed channel"),
        }
    }
}

fn session() -> impl Strategy<Value = SessionId> {
    "[A-Za-z0-9][A-Za-z0-9._:-]{0,63}".prop_map(|text| SessionId::new(text).unwrap())
}

fn output() -> impl Strategy<Value = (SessionId, u64, Vec<u8>)> {
    (session(), 1..=u64::MAX, vec(any::<u8>(), 1..200))
}

/// A whole frame as this side writes it.
fn frame() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        any::<String>().prop_map(|text| encode_json(&text).unwrap()),
        output().prop_map(|(id, seq, bytes)| encode_output(&id, seq, &bytes).unwrap()),
    ]
}

/// Raw bytes, a prefix that may lie about what follows, or a good frame with bytes changed.
fn hostile() -> impl Strategy<Value = Vec<u8>> {
    let lying_prefix = (
        prop_oneof![Just(KIND_JSON), Just(KIND_OUTPUT), any::<u8>()],
        prop_oneof![0..400_u32, any::<u32>()],
        vec(any::<u8>(), 0..300),
    )
        .prop_map(|(kind, len, rest)| [&[kind][..], &len.to_be_bytes(), &rest].concat());
    let damaged =
        (frame(), vec((any::<Index>(), any::<u8>()), 0..4)).prop_map(|(mut bytes, changes)| {
            for (at, value) in changes {
                let at = at.index(bytes.len());
                bytes[at] = value;
            }
            bytes
        });
    prop_oneof![vec(any::<u8>(), 0..300), lying_prefix, damaged]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn no_bytes_make_the_reader_panic_wait_or_pass_the_limit(
        bytes in hostile(),
        step in 1..64_usize,
        max in 0..512_usize,
    ) {
        let mut peer = ClosedPeer::new(&bytes, step);
        let result = peer.read(max);
        let used = bytes.len() - peer.bytes.len();
        prop_assert!(peer.largest_buffer <= max.max(PREFIX - 1), "{} > {max}", peer.largest_buffer);
        match result {
            Ok(None) => prop_assert!(bytes.is_empty()),
            Ok(Some(Frame::Json(payload))) => {
                prop_assert_eq!(&payload[..], &bytes[PREFIX..used]);
                prop_assert!(payload.capacity() <= max);
            }
            Ok(Some(Frame::Output { header, bytes: data })) => {
                prop_assert_eq!(header.length.get() as usize, data.len());
                prop_assert!(bytes[..used].ends_with(&data));
                prop_assert!(data.capacity() <= max);
            }
            Err(WireError::TooLarge { len, max: limit }) => {
                prop_assert_eq!(limit, max);
                prop_assert!(len > max);
                prop_assert_eq!(used, PREFIX, "read on after the refusal");
            }
            Err(_) => {}
        }
    }

    #[test]
    fn a_length_over_the_limit_is_refused_before_the_payload(
        kind in prop_oneof![Just(KIND_JSON), Just(KIND_OUTPUT)],
        max in 0..4096_usize,
        over in 1..=u32::MAX - 4096,
    ) {
        let len = max as u32 + over;
        let bytes = [&[kind][..], &len.to_be_bytes(), &[0; 64]].concat();
        let mut peer = ClosedPeer::new(&bytes, usize::MAX);
        let result = peer.read(max);
        prop_assert!(matches!(result, Err(WireError::TooLarge { .. })), "{result:?}");
        prop_assert_eq!(bytes.len() - peer.bytes.len(), PREFIX);
        prop_assert!(peer.largest_buffer < PREFIX);
    }

    #[test]
    fn output_is_the_same_after_writing_and_reading(
        frames in vec(output(), 1..4),
        step in 1..64_usize,
    ) {
        let stream: Vec<u8> = frames
            .iter()
            .flat_map(|(id, seq, bytes)| encode_output(id, *seq, bytes).unwrap())
            .collect();
        let mut peer = ClosedPeer::new(&stream, step);
        for (id, seq, sent) in frames {
            let Some(Frame::Output { header, bytes }) = peer.read(stream.len()).unwrap() else {
                return Err(TestCaseError::fail("expected an output frame"));
            };
            prop_assert_eq!((header.session_id, header.seq.get()), (id, seq));
            prop_assert_eq!(bytes, sent);
        }
        prop_assert_eq!(peer.read(stream.len()).unwrap(), None);
    }

    #[test]
    fn json_is_the_same_after_writing_and_reading(text in any::<String>(), step in 1..64_usize) {
        let stream = encode_json(&text).unwrap();
        // The exact size of the payload is still inside the limit.
        let max = stream.len() - PREFIX;
        let Some(Frame::Json(payload)) = ClosedPeer::new(&stream, step).read(max).unwrap() else {
            return Err(TestCaseError::fail("expected a JSON frame"));
        };
        prop_assert_eq!(serde_json::from_slice::<String>(&payload).unwrap(), text);
    }

    #[test]
    fn a_cut_frame_is_an_error(frame in frame(), at in any::<Index>(), step in 1..64_usize) {
        let cut = 1 + at.index(frame.len() - 1);
        let result = ClosedPeer::new(&frame[..cut], step).read(frame.len());
        prop_assert!(
            matches!(&result, Err(WireError::Io(err)) if err.kind() == io::ErrorKind::UnexpectedEof),
            "{result:?}"
        );
    }

    /// The payload alone, with a header length that may point anywhere.
    #[test]
    fn a_cut_output_payload_is_an_error((id, seq, bytes) in output(), at in any::<Index>()) {
        let payload = encode_output(&id, seq, &bytes).unwrap().split_off(PREFIX);
        let cut = payload[..at.index(payload.len())].to_vec();
        let result = decode_payload(KIND_OUTPUT, cut);
        prop_assert!(matches!(result, Err(WireError::BadOutputFrame(_))), "{result:?}");
    }
}
