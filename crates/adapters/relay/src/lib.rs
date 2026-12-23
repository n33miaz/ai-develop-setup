//! Adapter for the relay transport.
//!
//! Carries end-to-end encrypted envelopes (`urn:ads:relay:envelope:1`) between devices through a
//! [`RelayTransport`]; [`WebSocketRelay`] is the one that talks to a relay. The adapter checks
//! addresses and ciphertext size only: it never decodes, decrypts or logs the ciphertext.
//! [`remote_queue_command`] names the only commands a remote device may ask for, once the caller
//! has opened them.

mod config;
mod link;
mod transport;

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use ads_contracts::{
    CommandRequestV1, CommandRequestV1ParamsMetaOrigin, CommonIdV1, RelayEnvelopeV1,
};
use tokio_tungstenite::tungstenite::{
    Error, Message, WebSocket, client::client_with_config, protocol::WebSocketConfig,
};

pub use config::{
    ConfigError, DEFAULT_POLICY, MAX_CIPHERTEXT_CEILING, MAX_FRAMES_CEILING, RelayConfig,
};
pub use link::{Dropped, Received, RelayLink, SendError};
pub use transport::{RelayTransport, TransportError};

// The WebSocket library traces whole frames; the ciphertext stays out of every log only while the
// `max_level_off` feature removes those calls from the build.
const _: () = assert!(matches!(log::STATIC_MAX_LEVEL, log::LevelFilter::Off));

/// Room for the envelope fields around the ciphertext; the Schema keeps them below 300 bytes.
const ENVELOPE_OVERHEAD_BYTES: usize = 1024;

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

/// A [`RelayTransport`] over one WebSocket, where every text message is exactly one envelope.
///
/// The first failure, close or message that is not an envelope ends the connection: every later
/// call answers [`TransportError::Unreachable`] and the caller opens another one.
pub struct WebSocketRelay<S> {
    socket: WebSocket<Watched<S>>,
    receive_time: Duration,
    usable: bool,
}

impl<S: Read + Write> WebSocketRelay<S> {
    /// Upgrades `stream`, already connected to the relay that `url` names.
    ///
    /// The caller opens the connection, with TLS outside the machine, and sets the read and write
    /// timeouts on this same handle (on Windows a clone does not share them): they bound each read
    /// and write, and an expired read is how `receive` learns that nothing is waiting. Any failure
    /// here is `Unreachable`, because no envelope was sent or taken.
    ///
    /// `receive_time` must be above zero. Once it has passed, a `receive` starts no other read, so
    /// a relay that never stops sending holds the caller for that long plus one read timeout. What
    /// arrived of an unfinished message stays for the next call.
    pub fn open(
        stream: S,
        url: &str,
        receive_time: Duration,
        config: &RelayConfig,
    ) -> Result<Self, TransportError> {
        let largest = Some(config.max_ciphertext_bytes() + ENVELOPE_OVERHEAD_BYTES);
        let limits = WebSocketConfig::default()
            .max_message_size(largest)
            .max_frame_size(largest);
        let stream = Watched {
            stream,
            deadline: None,
            write_failed: false,
        };
        let (socket, _) = client_with_config(url, stream, Some(limits))
            .map_err(|_| TransportError::Unreachable)?;
        Ok(Self {
            socket,
            receive_time,
            usable: true,
        })
    }

    /// Ends the connection, first delivering what this call already took from the mailbox.
    fn finish(
        &mut self,
        taken: Vec<RelayEnvelopeV1>,
        error: TransportError,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError> {
        self.usable = false;
        if taken.is_empty() {
            Err(error)
        } else {
            Ok(taken)
        }
    }
}

impl<S: Read + Write> RelayTransport for WebSocketRelay<S> {
    fn send(&mut self, envelope: &RelayEnvelopeV1) -> Result<(), TransportError> {
        if !self.usable {
            return Err(TransportError::Unreachable);
        }
        let text = serde_json::to_string(envelope).map_err(|_| TransportError::Unreachable)?;
        self.socket.send(Message::text(text)).map_err(|_| {
            // The library keeps an unwritten frame and would send it again on the next call.
            self.usable = false;
            TransportError::MaybeSent
        })
    }

    /// The relay picks the mailbox when the connection opens; [`RelayLink`] drops an envelope
    /// addressed to any other device. Control messages count towards `limit`.
    fn receive(
        &mut self,
        _device: &CommonIdV1,
        limit: NonZeroUsize,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError> {
        if !self.usable {
            return Err(TransportError::Unreachable);
        }
        self.socket.get_mut().deadline = Instant::now().checked_add(self.receive_time);
        let mut taken = Vec::new();
        for _ in 0..limit.get() {
            let read = self.socket.read();
            let write_failed = self.socket.get_ref().write_failed;
            match read {
                Ok(Message::Text(text)) => match serde_json::from_str(&text) {
                    Ok(envelope) => taken.push(envelope),
                    Err(_) => return self.finish(taken, TransportError::MaybeSent),
                },
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Ok(Message::Close(_)) | Err(Error::ConnectionClosed | Error::AlreadyClosed) => {
                    return self.finish(taken, TransportError::Unreachable);
                }
                Err(Error::Io(error)) if !write_failed && nothing_waiting(&error) => break,
                Ok(_) | Err(_) => return self.finish(taken, TransportError::MaybeSent),
            }
            // The library hides a reply that would block and goes on reading.
            if write_failed {
                return self.finish(taken, TransportError::MaybeSent);
            }
        }
        Ok(taken)
    }
}

/// The caller's stream. Reading a message may also write the reply to a ping, and the library
/// reports both failures alike, so this records which side failed.
struct Watched<S> {
    stream: S,
    /// When the current `receive` stops reading.
    deadline: Option<Instant>,
    write_failed: bool,
}

impl<S: Read> Read for Watched<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.read(buffer)
    }
}

impl<S: Write> Write for Watched<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes);
        self.write_failed |= written.is_err();
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.stream.flush();
        self.write_failed |= flushed.is_err();
        flushed
    }
}

// An expired read timeout is `WouldBlock` on Unix and `TimedOut` on Windows.
fn nothing_waiting(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// A queue change that a remote device may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteQueueCommand {
    /// `queue.create`: a new queue, always stopped.
    Create,
    /// `queue.stop`.
    Stop,
}

/// Why a command that came through the relay goes no further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRefusal {
    /// The command claims a local origin.
    NotRemote,
    /// The command names another device than the sender of its envelope.
    ForeignDevice,
    /// Remote devices may not ask for this command.
    NotAllowed,
}

impl fmt::Display for CommandRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotRemote => "the command does not declare a remote origin",
            Self::ForeignDevice => "the command names another device than its sender",
            Self::NotAllowed => "remote devices may not ask for this command",
        })
    }
}

impl std::error::Error for CommandRefusal {}

/// Reads an opened command as one of the queue changes allowed to remote devices; anything not
/// listed is refused. `sender` is the `from` of the envelope that carried it.
///
/// This narrows what may be asked and authorizes nothing: signature, `nonce`, `counter`,
/// `expires_at`, parameters and queue owner are still for the core to check.
pub fn remote_queue_command(
    sender: &CommonIdV1,
    command: &CommandRequestV1,
) -> Result<RemoteQueueCommand, CommandRefusal> {
    let meta = &command.params.meta;
    let remote = match (meta.origin, &meta.remote) {
        (CommandRequestV1ParamsMetaOrigin::Remote, Some(remote)) => remote,
        _ => return Err(CommandRefusal::NotRemote),
    };
    if remote.device_id != *sender {
        return Err(CommandRefusal::ForeignDevice);
    }
    match command.method.as_str() {
        "queue.create" => Ok(RemoteQueueCommand::Create),
        "queue.stop" => Ok(RemoteQueueCommand::Stop),
        _ => Err(CommandRefusal::NotAllowed),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::net::{TcpListener, TcpStream};
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};

    use serde_json::{Value, json};
    use tokio_tungstenite::tungstenite::{
        accept,
        protocol::frame::{
            Frame,
            coding::{Data, OpCode},
        },
    };

    use super::*;

    const PC: &str = "device-pc";
    const PHONE: &str = "device-phone";
    const PATIENCE: Duration = Duration::from_secs(20);

    type Peer = WebSocket<TcpStream>;

    /// A relay on the loopback that accepts one connection and runs `script` on it.
    fn relay<T: Send + 'static>(
        script: impl FnOnce(Peer) -> T + Send + 'static,
    ) -> (TcpStream, JoinHandle<T>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        stream.set_write_timeout(Some(PATIENCE)).unwrap();
        let served = thread::spawn(move || {
            let (peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(PATIENCE)).unwrap();
            script(accept(peer).unwrap())
        });
        (stream, served)
    }

    /// A relay that pushes `messages` and then closes. The device may leave at any point.
    fn pushing(messages: Vec<Message>) -> (TcpStream, JoinHandle<()>) {
        relay(move |mut peer| {
            let pushed = messages
                .into_iter()
                .try_for_each(|message| peer.send(message));
            if pushed.and_then(|()| peer.close(None)).is_ok() {
                // Waits for the device to leave, so nothing pushed is lost to a reset.
                while peer.read().is_ok() {}
            }
        })
    }

    fn id(text: &str) -> CommonIdV1 {
        CommonIdV1::new(text).unwrap()
    }

    fn link<S: Read + Write>(
        stream: S,
        device: &str,
        settings: &str,
    ) -> RelayLink<WebSocketRelay<S>> {
        link_for(stream, device, settings, PATIENCE)
    }

    fn link_for<S: Read + Write>(
        stream: S,
        device: &str,
        settings: &str,
        receive_time: Duration,
    ) -> RelayLink<WebSocketRelay<S>> {
        let config = RelayConfig::from_toml(settings).unwrap();
        let transport =
            WebSocketRelay::open(stream, "ws://relay.invalid/", receive_time, &config).unwrap();
        RelayLink::new(transport, id(device), config)
    }

    fn envelope(from: &str, to: &str, ciphertext: &str) -> RelayEnvelopeV1 {
        serde_json::from_value(json!({
            "id": "01ARZ3NDEKTSV4RRFFQ69G5FAB",
            "from": from,
            "to": to,
            "expires_at": "2030-01-02T03:09:05Z",
            "ciphertext": ciphertext,
        }))
        .unwrap()
    }

    fn message(envelope: &RelayEnvelopeV1) -> Message {
        Message::text(serde_json::to_string(envelope).unwrap())
    }

    fn command(method: &str, device: Option<&str>) -> Value {
        let mut meta = json!({
            "idempotency_key": "01ARZ3NDEKTSV4RRFFQ69G5FAE",
            "origin": if device.is_some() { "remote" } else { "local" },
        });
        if let Some(device) = device {
            meta["remote"] = json!({
                "device_id": device,
                "signature": format!("{}==", "A".repeat(86)),
                "nonce": "AAAAAAAAAAAAAAAAAAAAAA==",
                "counter": 1,
                "expires_at": "2030-01-02T03:09:05Z",
            });
        }
        json!({
            "jsonrpc": "2.0",
            "id": "01ARZ3NDEKTSV4RRFFQ69G5FAD",
            "method": method,
            "params": { "queue_id": "queue-01", "_meta": meta },
        })
    }

    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(crate_name(), "ads-adapter-relay");
    }

    #[test]
    fn an_envelope_crosses_a_local_relay_with_its_ciphertext_untouched() {
        // Valid base64 that decrypts to nothing: neither side may care.
        let sent = envelope(PHONE, PC, "q83vEjRWeJA=");
        let (stream, mailbox) = relay(|mut peer| peer.read().unwrap());
        link(stream, PHONE, "").send(&sent).unwrap();
        let stored = mailbox.join().unwrap();
        let seen: Value = serde_json::from_str(stored.to_text().unwrap()).unwrap();
        assert_eq!(seen, serde_json::to_value(&sent).unwrap());

        let (stream, served) = pushing(vec![stored]);
        let mut pc = link(stream, PC, "");
        let received = pc.receive().unwrap();

        assert_eq!(received.envelopes, vec![sent]);
        assert_eq!(received.dropped, Dropped::default());
        drop(pc);
        served.join().unwrap();
    }

    #[test]
    fn envelopes_beyond_the_limit_wait_for_the_next_receive() {
        let waiting = ["AAAA", "BBBB", "CCCC"].map(|text| envelope(PHONE, PC, text));
        let (stream, served) = pushing(waiting.iter().map(message).collect());
        let mut pc = link(stream, PC, "max_frames_per_receive = 2");

        assert_eq!(pc.receive().unwrap().envelopes, waiting[..2]);
        assert_eq!(pc.receive().unwrap().envelopes, waiting[2..]);
        assert_eq!(pc.receive().unwrap_err(), TransportError::Unreachable);
        drop(pc);
        served.join().unwrap();
    }

    #[test]
    fn control_messages_count_towards_the_limit() {
        let late = envelope(PHONE, PC, "AAAA");
        let ping = Message::Ping(Vec::new().into());
        let (stream, served) = pushing(vec![ping.clone(), ping, message(&late)]);
        let mut pc = link(stream, PC, "max_frames_per_receive = 2");

        assert_eq!(pc.receive().unwrap().envelopes, vec![]);
        assert_eq!(pc.receive().unwrap().envelopes, vec![late]);
        drop(pc);
        served.join().unwrap();
    }

    #[test]
    fn a_command_in_the_clear_ends_the_connection() {
        let good = envelope(PHONE, PC, "AAAA");
        for method in ["queue.stop", "session.write"] {
            let plain = Message::text(command(method, Some(PHONE)).to_string());
            let (stream, served) = pushing(vec![message(&good), plain.clone(), message(&good)]);
            let mut pc = link(stream, PC, "");
            assert_eq!(pc.receive().unwrap().envelopes, vec![good.clone()]);
            assert_eq!(pc.receive().unwrap_err(), TransportError::Unreachable);
            drop(pc);
            served.join().unwrap();

            let (stream, served) = pushing(vec![plain]);
            let mut pc = link(stream, PC, "");
            assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
            drop(pc);
            served.join().unwrap();
        }
    }

    #[test]
    fn a_message_above_the_size_limit_ends_the_connection() {
        let settings = "max_ciphertext_bytes = 8";
        let above = envelope(PHONE, PC, &"AAAA".repeat(3));
        let huge = envelope(PHONE, PC, &"AAAA".repeat(ENVELOPE_OVERHEAD_BYTES));
        let (stream, served) = pushing(vec![message(&above), message(&huge)]);
        let mut pc = link(stream, PC, settings);

        // Slightly above: read, then dropped and counted. Far above: never buffered whole.
        let received = pc.receive().unwrap();
        assert_eq!(
            (received.envelopes.len(), received.dropped.oversized),
            (0, 1)
        );
        assert_eq!(pc.receive().unwrap_err(), TransportError::Unreachable);
        drop(pc);
        served.join().unwrap();
    }

    #[test]
    fn a_refused_upgrade_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let served = thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                peer.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            peer.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")
                .unwrap();
        });
        let refused = WebSocketRelay::open(
            stream,
            "ws://relay.invalid/",
            PATIENCE,
            &RelayConfig::default(),
        );

        assert_eq!(refused.err(), Some(TransportError::Unreachable));
        served.join().unwrap();
    }

    /// What a test changes in a connection already owned by the link.
    struct Controls {
        read_timeout: Cell<Duration>,
        broken: Cell<Option<ErrorKind>>,
        refused_writes: Cell<usize>,
    }

    struct Steered(TcpStream, Rc<Controls>);

    impl Steered {
        fn new(stream: TcpStream) -> (Self, Rc<Controls>) {
            let controls = Rc::new(Controls {
                read_timeout: Cell::new(PATIENCE),
                broken: Cell::new(None),
                refused_writes: Cell::new(0),
            });
            (Self(stream, controls.clone()), controls)
        }
    }

    impl Read for Steered {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.set_read_timeout(Some(self.1.read_timeout.get()))?;
            self.0.read(buffer)
        }
    }

    impl Write for Steered {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(kind) = self.1.broken.get() {
                self.1.refused_writes.set(self.1.refused_writes.get() + 1);
                return Err(kind.into());
            }
            self.0.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    #[test]
    fn an_idle_relay_yields_nothing_and_stays_usable() {
        let (stream, mailbox) = relay(|mut peer| peer.read().unwrap());
        let (stream, controls) = Steered::new(stream);
        let mut pc = link(stream, PC, "");
        controls.read_timeout.set(Duration::from_millis(50));

        assert_eq!(pc.receive().unwrap().envelopes, vec![]);
        let sent = envelope(PC, PHONE, "AAAA");
        pc.send(&sent).unwrap();
        assert_eq!(mailbox.join().unwrap(), message(&sent));
    }

    #[test]
    fn a_message_that_never_ends_does_not_hold_the_caller() {
        let late = envelope(PHONE, PC, "AAAA");
        let text = serde_json::to_string(&late).unwrap();
        let (returned, device_returned) = mpsc::channel();
        let (stream, served) = relay(move |mut peer| {
            let part = |text: String, kind, last| {
                Message::Frame(Frame::message(text, OpCode::Data(kind), last))
            };
            peer.send(part(text, Data::Text, false)).unwrap();
            // Gives up after 5 s, so a device without a deadline fails the test instead of hanging.
            let mut held = true;
            for _ in 0..5_000 {
                if device_returned.try_recv().is_ok() {
                    held = false;
                    break;
                }
                peer.send(part(String::new(), Data::Continue, false))
                    .unwrap();
                thread::sleep(Duration::from_millis(1));
            }
            peer.send(part(String::new(), Data::Continue, true))
                .unwrap();
            held
        });
        let mut pc = link_for(
            stream,
            PC,
            "max_frames_per_receive = 1",
            Duration::from_millis(100),
        );

        assert_eq!(pc.receive().unwrap().envelopes, vec![]);
        returned.send(()).unwrap();
        assert!(!served.join().unwrap(), "receive waited for the relay");
        // The part that had arrived was kept: the message completes on the same connection.
        assert_eq!(pc.receive().unwrap().envelopes, vec![late]);
    }

    #[test]
    fn a_failed_ping_reply_ends_the_connection() {
        let [first, second] = ["AAAA", "BBBB"].map(|text| envelope(PHONE, PC, text));
        let ping = Message::Ping(Vec::new().into());
        // An expired write timeout is `WouldBlock` on Unix, where the library still reads on.
        for (kind, delivered) in [
            (ErrorKind::TimedOut, vec![first.clone()]),
            (ErrorKind::WouldBlock, vec![first.clone(), second.clone()]),
        ] {
            let (stream, served) = pushing(vec![message(&first), ping.clone(), message(&second)]);
            let (stream, controls) = Steered::new(stream);
            let mut pc = link(stream, PC, "max_frames_per_receive = 3");
            controls.broken.set(Some(kind));

            assert_eq!(pc.receive().unwrap().envelopes, delivered, "{kind}");
            controls.broken.set(None);
            assert_eq!(pc.receive().unwrap_err(), TransportError::Unreachable);
            drop(pc);
            served.join().unwrap();
        }

        let (stream, served) = pushing(vec![ping, message(&first)]);
        let (stream, controls) = Steered::new(stream);
        let mut pc = link(stream, PC, "max_frames_per_receive = 2");
        controls.broken.set(Some(ErrorKind::TimedOut));
        assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
        drop(pc);
        served.join().unwrap();
    }

    #[test]
    fn a_failed_send_is_never_retried() {
        let (stream, mailbox) = relay(|mut peer| peer.read().is_err());
        let (stream, controls) = Steered::new(stream);
        let mut pc = link(stream, PC, "");
        controls.broken.set(Some(ErrorKind::TimedOut));
        let sent = envelope(PC, PHONE, "AAAA");

        let failure = |error| Err(SendError::Transport(error));
        assert_eq!(pc.send(&sent), failure(TransportError::MaybeSent));
        controls.broken.set(None);
        assert_eq!(pc.send(&sent), failure(TransportError::Unreachable));
        assert_eq!(pc.receive().unwrap_err(), TransportError::Unreachable);
        assert_eq!(controls.refused_writes.get(), 1);
        drop(pc);
        assert!(mailbox.join().unwrap(), "the relay got an envelope");
    }

    #[test]
    fn remote_devices_get_only_the_allowed_queue_changes() {
        let (stream, served) = pushing(vec![message(&envelope(PHONE, PC, "AAAA"))]);
        let mut pc = link(stream, PC, "");
        let sender = pc.receive().unwrap().envelopes.remove(0).from;
        drop(pc);
        served.join().unwrap();
        // Stands for what the encrypted session yields after opening the ciphertext.
        let read = |method: &str, device| {
            let opened = serde_json::from_value(command(method, device)).unwrap();
            remote_queue_command(&sender, &opened)
        };

        let phone = Some(PHONE);
        assert_eq!(read("queue.create", phone), Ok(RemoteQueueCommand::Create));
        assert_eq!(read("queue.stop", phone), Ok(RemoteQueueCommand::Stop));
        for method in [
            "queue.start",
            "queue.add",
            "queue.get",
            "queue.stop.all",
            "queue",
            "session.open",
            "session.write",
            "approval.answer",
            "organize.apply",
            "auth.hello",
        ] {
            assert_eq!(
                read(method, phone),
                Err(CommandRefusal::NotAllowed),
                "{method}"
            );
        }
        assert_eq!(read("queue.stop", None), Err(CommandRefusal::NotRemote));
        assert_eq!(
            read("queue.stop", Some("device-tablet")),
            Err(CommandRefusal::ForeignDevice)
        );
    }
}
