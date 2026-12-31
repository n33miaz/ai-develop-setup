use std::cell::Cell;
use std::convert::Infallible;
use std::net::{TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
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

fn plain<T>(socket: T) -> Result<T, Infallible> {
    Ok(socket)
}

fn records<T>(socket: T) -> Result<Records<T>, Infallible> {
    Ok(Records {
        socket,
        arriving: Vec::new(),
        ready: Vec::new(),
        leaving: Vec::new(),
        accepted: 0,
    })
}

/// Stands for TLS: one read or write loops on the socket until a whole record has passed, and
/// what a failed call left halfway is kept for the next one.
struct Records<T> {
    socket: T,
    arriving: Vec<u8>,
    ready: Vec<u8>,
    leaving: Vec<u8>,
    accepted: usize,
}

impl<T: Read> Read for Records<T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.ready.is_empty() {
            let wanted = match self.arriving[..] {
                [high, low, ..] => 2 + usize::from(u16::from_be_bytes([high, low])),
                _ => 2,
            };
            let mut part = vec![0; wanted - self.arriving.len()];
            let read = self.socket.read(&mut part)?;
            if read == 0 {
                return Ok(0);
            }
            self.arriving.extend(&part[..read]);
            if wanted > 2 && self.arriving.len() == wanted {
                self.ready = self.arriving.split_off(2);
                self.arriving.clear();
            }
        }
        let taken = buffer.len().min(self.ready.len());
        buffer[..taken].copy_from_slice(&self.ready[..taken]);
        self.ready.drain(..taken);
        Ok(taken)
    }
}

impl<T: Write> Write for Records<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.leaving.is_empty() {
            let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
            self.accepted = usize::from(length);
            self.leaving.extend(length.to_be_bytes());
            self.leaving.extend(&bytes[..self.accepted]);
        }
        while !self.leaving.is_empty() {
            let written = self.socket.write(&self.leaving)?;
            self.leaving.drain(..written);
        }
        Ok(self.accepted)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

/// The relay's socket: once `slow`, one byte every 20 ms until the device sets `hurry`.
struct Trickle {
    socket: TcpStream,
    slow: bool,
    hurry: Arc<AtomicBool>,
}

impl Read for Trickle {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket.read(buffer)
    }
}

impl Write for Trickle {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.slow || self.hurry.load(Ordering::SeqCst) {
            return self.socket.write(bytes);
        }
        thread::sleep(Duration::from_millis(20));
        self.socket.write(&bytes[..1])
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn link<T: Read + Write>(
    socket: T,
    device: &str,
    settings: &str,
) -> RelayLink<WebSocketRelay<impl Read + Write>> {
    link_for(socket, plain, device, settings, PATIENCE)
}

fn link_for<T: Read + Write, S: Read + Write>(
    socket: T,
    secure: impl FnOnce(DeadlineSocket<T>) -> Result<S, Infallible>,
    device: &str,
    settings: &str,
    receive_time: Duration,
) -> RelayLink<WebSocketRelay<S>> {
    let config = RelayConfig::from_toml(settings).unwrap();
    let transport = open(socket, secure, receive_time, &config).unwrap();
    RelayLink::new(transport, id(device), config)
}

fn open<T: Read + Write, S: Read + Write, E>(
    socket: T,
    secure: impl FnOnce(DeadlineSocket<T>) -> Result<S, E>,
    receive_time: Duration,
    config: &RelayConfig,
) -> Result<WebSocketRelay<S>, OpenError> {
    WebSocketRelay::open(socket, secure, "ws://relay.invalid/", receive_time, config)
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
    assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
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
        assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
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
fn an_envelope_above_the_limit_is_dropped_and_the_next_one_delivered() {
    let small = envelope(PHONE, PC, "AAAA");
    for extra in [800, 1024, 512 * 1024] {
        let above = envelope(PHONE, PC, &"A".repeat(65_536 + extra));
        let (stream, served) = pushing(vec![message(&above), message(&small)]);
        let mut pc = link(stream, PC, "");

        let received = pc.receive().unwrap();
        assert_eq!(received.envelopes, vec![small.clone()], "{extra}");
        assert_eq!(received.dropped.oversized, 1, "{extra}");
        drop(pc);
        served.join().unwrap();
    }
}

#[test]
fn a_message_above_the_ceiling_ends_the_connection() {
    let settings = "max_ciphertext_bytes = 8\noversized_room_bytes = 1024";
    let huge = envelope(PHONE, PC, &"AAAA".repeat(1024));
    let (stream, served) = pushing(vec![message(&huge)]);
    let mut pc = link(stream, PC, settings);

    assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
    drop(pc);
    served.join().unwrap();
}

#[test]
fn one_receive_holds_a_bounded_amount_of_oversized_envelopes() {
    let settings = "max_ciphertext_bytes = 8\noversized_room_bytes = 1024";
    let above = message(&envelope(PHONE, PC, &"AAAA".repeat(150)));
    let (stream, served) = pushing(vec![above; 4]);
    let mut pc = link(stream, PC, settings);

    for _ in 0..2 {
        assert_eq!(pc.receive().unwrap().dropped.oversized, 2);
    }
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
    let refused = open(stream, plain, PATIENCE, &RelayConfig::default());

    assert_eq!(refused.err(), Some(OpenError::Unreachable));
    served.join().unwrap();
}

#[test]
fn a_slow_upgrade_ends_with_the_time_limit() {
    /// Answers in small parts, each well within the read timeout of the device.
    struct Slow(TcpStream);
    impl Read for Slow {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }
    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            thread::sleep(Duration::from_millis(50));
            self.0.write(&bytes[..bytes.len().min(32)])
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let served = thread::spawn(move || accept(Slow(listener.accept().unwrap().0)).is_ok());
    let time = Duration::from_millis(100);
    let opened = open(stream, plain, time, &RelayConfig::default());

    assert_eq!(opened.as_ref().err(), Some(&OpenError::Unreachable));
    drop(opened);
    served.join().unwrap();
}

/// Reports each read of the device that expired with nothing to read.
struct Reporting(TcpStream, mpsc::Sender<()>);

impl Read for Reporting {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.0.read(buffer);
        if read.as_ref().is_err_and(nothing_waiting) {
            // The relay waits for the first report only.
            let _ = self.1.send(());
        }
        read
    }
}

impl Write for Reporting {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// A relay that runs `script` only after a read of the device has expired.
fn late<T: Send + 'static>(
    script: impl FnOnce(TcpStream) -> T + Send + 'static,
) -> (Reporting, JoinHandle<T>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let (report, expired) = mpsc::channel();
    let served = thread::spawn(move || {
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(PATIENCE)).unwrap();
        expired.recv_timeout(PATIENCE).unwrap();
        script(peer)
    });
    (Reporting(stream, report), served)
}

#[test]
fn an_upgrade_slower_than_the_read_timeout_still_opens() {
    let (stream, mailbox) = late(|peer| accept(peer).unwrap().read().unwrap());
    let mut pc = link(stream, PC, "");

    // Once open, an expired read still means that nothing is waiting.
    assert_eq!(pc.receive().unwrap().envelopes, vec![]);
    let sent = envelope(PC, PHONE, "AAAA");
    pc.send(&sent).unwrap();
    assert_eq!(mailbox.join().unwrap(), message(&sent));
}

#[test]
fn a_securing_step_slower_than_the_read_timeout_still_opens() {
    let (stream, served) = late(|mut peer| {
        peer.write_all(b"ready").unwrap();
        accept(peer).is_ok()
    });
    let handshake =
        |mut socket: DeadlineSocket<Reporting>| socket.read_exact(&mut [0; 5]).map(|()| socket);
    let opened = open(stream, handshake, PATIENCE, &RelayConfig::default());

    assert_eq!(opened.as_ref().err(), None);
    assert!(served.join().unwrap());
}

#[test]
fn a_silent_relay_is_waited_for_until_the_time_limit() {
    let (stream, served) = late(|mut peer| {
        // Holds the connection open, without an answer, until the device leaves.
        let _ = io::copy(&mut peer, &mut io::sink());
    });
    let time = Duration::from_millis(200);
    let started = Instant::now();
    let opened = open(stream, plain, time, &RelayConfig::default());

    assert_eq!(opened.as_ref().err(), Some(&OpenError::Unreachable));
    let waited = started.elapsed();
    // The relay only gives up after `PATIENCE`, far past this bound.
    assert!(waited >= time && waited < time * 10, "{waited:?}");
    drop(opened);
    served.join().unwrap();
}

#[test]
fn a_receive_time_that_bounds_nothing_is_refused() {
    for time in [Duration::ZERO, Duration::MAX] {
        let config = RelayConfig::default();
        let refused = open(io::empty(), plain, time, &config);
        let error = refused.err().unwrap().to_string();
        assert!(error.contains("receive_time"), "{error}");
    }
}

/// What a test changes in a connection already owned by the link.
struct Controls {
    read_timeout: Cell<Duration>,
    broken: Cell<Option<ErrorKind>>,
    refused_writes: Cell<usize>,
    write_delay: Cell<Duration>,
    write_most: Cell<usize>,
    writes: Cell<usize>,
}

struct Steered(TcpStream, Rc<Controls>);

impl Steered {
    fn new(stream: TcpStream) -> (Self, Rc<Controls>) {
        let controls = Rc::new(Controls {
            read_timeout: Cell::new(PATIENCE),
            broken: Cell::new(None),
            refused_writes: Cell::new(0),
            write_delay: Cell::new(Duration::ZERO),
            write_most: Cell::new(usize::MAX),
            writes: Cell::new(0),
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
        self.1.writes.set(self.1.writes.get() + 1);
        thread::sleep(self.1.write_delay.get());
        self.0
            .write(&bytes[..bytes.len().min(self.1.write_most.get())])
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
        plain,
        PC,
        "max_frames_per_receive = 1",
        Duration::from_millis(500),
    );

    assert_eq!(pc.receive().unwrap().envelopes, vec![]);
    returned.send(()).unwrap();
    assert!(!served.join().unwrap(), "receive waited for the relay");
    // The part that had arrived was kept: the message completes on the same connection.
    assert_eq!(pc.receive().unwrap().envelopes, vec![late]);
}

#[test]
fn slow_ping_replies_do_not_hold_the_caller() {
    let late = envelope(PHONE, PC, "AAAA");
    let mut messages = vec![Message::Ping(Vec::new().into()); 40];
    messages.push(message(&late));
    let (stream, mailbox) = relay(move |mut peer| {
        for message in messages {
            peer.send(message).unwrap();
        }
        std::iter::from_fn(|| peer.read().ok()).any(|message| message.is_text())
    });
    let (stream, controls) = Steered::new(stream);
    let settings = "max_frames_per_receive = 41";
    let mut pc = link_for(stream, plain, PC, settings, Duration::from_millis(500));
    controls.write_delay.set(Duration::from_millis(100));
    controls.writes.set(0);

    let mut received = pc.receive().unwrap().envelopes;
    // Five replies of 100 ms fill the 500 ms; the others wait, and the connection goes on.
    assert!(controls.writes.get() <= 5, "{}", controls.writes.get());
    controls.write_delay.set(Duration::ZERO);
    controls.read_timeout.set(Duration::from_millis(50));
    if received.is_empty() {
        received = pc.receive().unwrap().envelopes;
    }
    assert_eq!(received, vec![late.clone()]);
    // The time limit of a finished `receive` does not reach a later `send`.
    thread::sleep(Duration::from_millis(500));
    pc.send(&envelope(PC, PHONE, "AAAA")).unwrap();
    assert!(mailbox.join().unwrap(), "the relay got no envelope");
}

#[test]
fn a_slow_record_below_the_stream_does_not_hold_the_caller() {
    let late = envelope(PHONE, PC, "AAAA");
    let slow = message(&late);
    let hurry = Arc::new(AtomicBool::new(false));
    let sent = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let served = thread::spawn({
        let (hurry, sent) = (hurry.clone(), sent.clone());
        move || {
            let socket = listener.accept().unwrap().0;
            let slow_socket = Trickle {
                socket,
                slow: false,
                hurry,
            };
            let Ok(stream) = records(slow_socket);
            let mut peer = accept(stream).unwrap();
            peer.get_mut().socket.slow = true;
            peer.send(slow).unwrap();
            sent.store(true, Ordering::SeqCst);
            while peer.read().is_ok() {}
        }
    });
    let settings = "max_frames_per_receive = 1";
    let mut pc = link_for(stream, records, PC, settings, Duration::from_millis(500));

    let first = pc.receive().unwrap().envelopes;
    let waited = sent.load(Ordering::SeqCst);
    hurry.store(true, Ordering::SeqCst);
    assert!(!waited, "receive waited for the whole record");
    assert_eq!(first, vec![]);
    // The bytes that had arrived were kept: the record completes on the same connection.
    let mut received = Vec::new();
    for _ in 0..20 {
        received = pc.receive().unwrap().envelopes;
        if !received.is_empty() {
            break;
        }
    }
    assert_eq!(received, vec![late]);
    drop(pc);
    served.join().unwrap();
}

#[test]
fn a_slow_reply_below_the_stream_does_not_hold_the_caller() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let served = thread::spawn(move || {
        let Ok(stream) = records(listener.accept().unwrap().0);
        let mut peer = accept(stream).unwrap();
        peer.send(Message::Ping(vec![7; 40].into())).unwrap();
        [peer.read().unwrap(), peer.read().unwrap()]
    });
    let (stream, controls) = Steered::new(stream);
    let mut pc = link_for(stream, records, PC, "", Duration::from_millis(500));
    controls.write_delay.set(Duration::from_millis(100));
    controls.write_most.set(1);
    controls.writes.set(0);

    assert_eq!(pc.receive().unwrap().envelopes, vec![]);
    assert!(controls.writes.get() <= 5, "{}", controls.writes.get());
    // The rest of the reply leaves before the envelope, on the same connection.
    controls.write_delay.set(Duration::ZERO);
    controls.write_most.set(usize::MAX);
    let sent = envelope(PC, PHONE, "AAAA");
    pc.send(&sent).unwrap();
    let pong = Message::Pong(vec![7; 40].into());
    assert_eq!(served.join().unwrap(), [pong, message(&sent)]);
}

#[test]
fn a_slow_securing_step_ends_with_the_time_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let served = thread::spawn(move || {
        let mut slow = Trickle {
            socket: listener.accept().unwrap().0,
            slow: true,
            hurry: Arc::default(),
        };
        slow.write_all(&[0; 200]).is_ok()
    });
    let handshake =
        |mut socket: DeadlineSocket<TcpStream>| socket.read_exact(&mut [0; 200]).map(|()| socket);
    let time = Duration::from_millis(100);
    let started = Instant::now();
    let opened = open(stream, handshake, time, &RelayConfig::default());

    assert_eq!(opened.err(), Some(OpenError::Unreachable));
    // The whole answer takes 4 s.
    assert!(started.elapsed() < Duration::from_secs(2));
    served.join().unwrap();
}

#[test]
fn a_partial_message_before_a_close_may_have_left_the_mailbox() {
    let text = serde_json::to_string(&envelope(PHONE, PC, "AAAA")).unwrap();
    let part = Frame::message(text, OpCode::Data(Data::Text), false);
    let (stream, served) = pushing(vec![Message::Frame(part)]);
    let mut pc = link(stream, PC, "");

    assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
    drop(pc);
    served.join().unwrap();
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
        assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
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
    assert_eq!(pc.receive().unwrap_err(), TransportError::MaybeSent);
    assert_eq!(controls.refused_writes.get(), 1);
    drop(pc);
    assert!(mailbox.join().unwrap(), "the relay got an envelope");
}

#[test]
fn remote_devices_get_only_the_allowed_changes() {
    let (stream, served) = pushing(vec![message(&envelope(PHONE, PC, "AAAA"))]);
    let mut pc = link(stream, PC, "");
    let sender = pc.receive().unwrap().envelopes.remove(0).from;
    drop(pc);
    served.join().unwrap();
    // Stands for what the encrypted session yields after opening the ciphertext.
    let read_with = |settings: &str, method: &str, device| {
        let opened = serde_json::from_value(command(method, device)).unwrap();
        let config = RelayConfig::from_toml(settings).unwrap();
        remote_command(&sender, &opened, &config)
    };
    let read = |method: &str, device| read_with("", method, device);

    let phone = Some(PHONE);
    assert_eq!(read("queue.create", phone), Ok(RemoteCommand::CreateQueue));
    assert_eq!(read("queue.stop", phone), Ok(RemoteCommand::StopQueue));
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

    let allowing = |method, device| read_with("allow_approvals = true", method, device);
    assert_eq!(
        allowing("approval.answer", phone),
        Ok(RemoteCommand::AnswerApproval)
    );
    for method in ["approval.close", "approval.list", "queue.start"] {
        assert_eq!(
            allowing(method, phone),
            Err(CommandRefusal::NotAllowed),
            "{method}"
        );
    }
    assert_eq!(
        allowing("approval.answer", None),
        Err(CommandRefusal::NotRemote)
    );
    assert_eq!(
        allowing("approval.answer", Some("device-tablet")),
        Err(CommandRefusal::ForeignDevice)
    );
}
