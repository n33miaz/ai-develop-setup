//! Adapter for the relay transport.
//!
//! Carries end-to-end encrypted envelopes (`urn:ads:relay:envelope:1`) between devices through a
//! [`RelayTransport`]; [`WebSocketRelay`] is the one that talks to a relay. The adapter checks
//! addresses and ciphertext size only: it never decodes, decrypts or logs the ciphertext.
//! [`remote_command`] names the only commands a remote device may ask for, once the caller
//! has opened them.

mod config;
mod link;
mod transport;

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ads_contracts::{
    CommandRequestV1, CommandRequestV1ParamsMetaOrigin, CommonIdV1, RelayEnvelopeV1,
};
use tokio_tungstenite::tungstenite::{
    Error, Message, WebSocket, client::client_with_config, protocol::WebSocketConfig,
};

pub use config::{
    ConfigError, DEFAULT_POLICY, MAX_CIPHERTEXT_CEILING, MAX_FRAMES_CEILING,
    OVERSIZED_ROOM_CEILING, RelayConfig,
};
pub use link::{Dropped, Received, RelayLink, SendError};
pub use transport::{RelayTransport, TransportError};

// The WebSocket library traces whole frames; the ciphertext stays out of every log only while the
// `max_level_off` feature removes those calls from the build.
const _: () = assert!(matches!(log::STATIC_MAX_LEVEL, log::LevelFilter::Off));

/// Package name as declared in the manifest.
pub const fn crate_name() -> &'static str {
    env!("CARGO_PKG_NAME")
}

/// Why [`WebSocketRelay::open`] gave no connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// `receive_time` is zero or does not fit the clock; the socket was not used.
    ReceiveTime,
    /// Securing the socket or the upgrade failed, or both took longer than `receive_time`.
    Unreachable,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReceiveTime => "receive_time must be above zero and fit the clock",
            Self::Unreachable => "the relay could not be reached",
        })
    }
}

impl std::error::Error for OpenError {}

/// A [`RelayTransport`] over one WebSocket, where every text message is exactly one envelope.
///
/// The first failure, close or message that is not an envelope ends the connection, and the caller
/// opens another one: every later `send` answers [`TransportError::Unreachable`]. `receive` only
/// fails with [`TransportError::MaybeSent`], because the relay pushes on its own and may have taken
/// from the mailbox an envelope that was never read.
///
/// Dropping the transport sends no close frame: the relay only sees the stream end.
/// The caller enables TCP keepalive, because an idle connection and a dead one look the same here.
pub struct WebSocketRelay<S> {
    socket: WebSocket<Watched<S>>,
    receive_time: Duration,
    max_ciphertext: usize,
    oversized_room: usize,
    usable: bool,
}

impl<S: Read + Write> WebSocketRelay<S> {
    /// Secures `socket`, already connected to the relay that `url` names, and upgrades it.
    ///
    /// `secure` does the TLS handshake, required outside the machine, over the socket it receives;
    /// inside the machine it may return that socket as it is. One TLS read or write can take many
    /// on the socket, so the time limit has to sit below TLS.
    ///
    /// The caller sets the read and write timeouts on this same blocking `socket` handle (on
    /// Windows a clone does not share them): they bound each read and write, and an expired read is
    /// how `receive` learns that nothing is waiting. Here it ends nothing: `secure` and the upgrade
    /// read again while time remains, so the read timeout may be shorter than the relay's answer.
    ///
    /// `receive_time` bounds `secure` with the upgrade, and each `receive`. Once it has passed, no
    /// other read or write starts on the socket, so a slow relay holds the caller for that long
    /// plus one socket timeout. What arrived of an unfinished message, and a reply still to be
    /// written, stay for the next call, as long as the TLS stream resumes after `WouldBlock`.
    pub fn open<T: Read + Write, E>(
        socket: T,
        secure: impl FnOnce(DeadlineSocket<T>) -> Result<S, E>,
        url: &str,
        receive_time: Duration,
        config: &RelayConfig,
    ) -> Result<Self, OpenError> {
        let deadline = Instant::now()
            .checked_add(receive_time)
            .filter(|_| !receive_time.is_zero())
            .ok_or(OpenError::ReceiveTime)?;
        let max_ciphertext = config.max_ciphertext_bytes();
        let oversized_room = config.oversized_room_bytes();
        let largest = Some(max_ciphertext + oversized_room);
        let limits = WebSocketConfig::default()
            .max_message_size(largest)
            .max_frame_size(largest);
        let clock = Clock::default();
        clock.open(deadline);
        let stream = secure(DeadlineSocket {
            socket,
            clock: clock.clone(),
        })
        .map_err(|_| OpenError::Unreachable)?;
        let stream = Watched {
            stream,
            clock,
            write_failed: false,
        };
        let (socket, _) =
            client_with_config(url, stream, Some(limits)).map_err(|_| OpenError::Unreachable)?;
        socket.get_ref().clock.set(None);
        Ok(Self {
            socket,
            receive_time,
            max_ciphertext,
            oversized_room,
            usable: true,
        })
    }

    /// Ends the connection, first delivering what this call already took from the mailbox.
    fn finish(
        &mut self,
        taken: Vec<RelayEnvelopeV1>,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError> {
        self.usable = false;
        if taken.is_empty() {
            Err(TransportError::MaybeSent)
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
        self.socket.get_ref().clock.set(None);
        self.socket.send(Message::text(text)).map_err(|_| {
            // The library keeps an unwritten frame and would send it again on the next call.
            self.usable = false;
            TransportError::MaybeSent
        })
    }

    /// The relay picks the mailbox when the connection opens; [`RelayLink`] drops an envelope
    /// addressed to any other device, or above the size limit. Control messages count towards
    /// `limit`, and the call ends early once its oversized envelopes pass `oversized_room_bytes`.
    fn receive(
        &mut self,
        _device: &CommonIdV1,
        limit: NonZeroUsize,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError> {
        if !self.usable {
            return Err(TransportError::MaybeSent);
        }
        let deadline = Instant::now().checked_add(self.receive_time);
        self.socket.get_ref().clock.set(deadline);
        let mut taken = Vec::new();
        let mut oversized = 0;
        for _ in 0..limit.get() {
            let read = self.socket.read();
            let write_failed = self.socket.get_ref().write_failed;
            match read {
                Ok(Message::Text(text)) => {
                    let Ok(envelope) = serde_json::from_str::<RelayEnvelopeV1>(&text) else {
                        return self.finish(taken);
                    };
                    let bytes = envelope.ciphertext.as_str().len();
                    taken.push(envelope);
                    if bytes > self.max_ciphertext {
                        oversized += bytes;
                    }
                }
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Err(Error::Io(error)) if !write_failed && nothing_waiting(&error) => break,
                Ok(_) | Err(_) => return self.finish(taken),
            }
            // The library hides a reply that would block and goes on reading.
            if write_failed {
                return self.finish(taken);
            }
            if oversized > self.oversized_room {
                break;
            }
        }
        Ok(taken)
    }
}

/// The time limit of the current call, shared by both sides of the TLS stream.
#[derive(Clone, Default)]
struct Clock(Arc<Mutex<Limit>>);

#[derive(Default)]
struct Limit {
    /// When `open` or the current `receive` stops reading and writing.
    deadline: Option<Instant>,
    /// Whether the deadline has refused a read or write since it was set.
    refused: bool,
    /// Whether an expired read is tried again, as `open` does until the deadline.
    opening: bool,
}

impl Clock {
    fn limit(&self) -> MutexGuard<'_, Limit> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, deadline: Option<Instant>) {
        *self.limit() = Limit {
            deadline,
            ..Limit::default()
        };
    }

    fn open(&self, deadline: Instant) {
        *self.limit() = Limit {
            deadline: Some(deadline),
            opening: true,
            ..Limit::default()
        };
    }

    fn opening(&self) -> bool {
        self.limit().opening
    }

    /// `WouldBlock` leaves what is unread or unwritten in place, to be tried on the next call.
    fn in_time(&self) -> io::Result<()> {
        let mut limit = self.limit();
        if limit.deadline.is_some_and(|end| Instant::now() >= end) {
            limit.refused = true;
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    fn refused(&self) -> bool {
        self.limit().refused
    }
}

/// The caller's socket under the time limit of [`WebSocketRelay::open`], which hands it to the TLS
/// step. A read or write past the limit answers `WouldBlock` without touching the socket.
pub struct DeadlineSocket<T> {
    socket: T,
    clock: Clock,
}

impl<T: Read> Read for DeadlineSocket<T> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            self.clock.in_time()?;
            match self.socket.read(buffer) {
                Err(error) if self.clock.opening() && nothing_waiting(&error) => {}
                read => return read,
            }
        }
    }
}

impl<T: Write> Write for DeadlineSocket<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.clock.in_time()?;
        self.socket.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.clock.in_time()?;
        self.socket.flush()
    }
}

/// The secured stream. Reading a message may also write the reply to a ping, and the library
/// reports both failures alike, so this records which side failed. A write that only ran out of
/// time did not fail: the rest of it waits for the next call.
struct Watched<S> {
    stream: S,
    clock: Clock,
    write_failed: bool,
}

impl<S: Read> Read for Watched<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.clock.in_time()?;
        self.stream.read(buffer)
    }
}

impl<S: Write> Write for Watched<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.clock.in_time()?;
        let written = self.stream.write(bytes);
        self.write_failed |= written.is_err() && !self.clock.refused();
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        self.clock.in_time()?;
        let flushed = self.stream.flush();
        self.write_failed |= flushed.is_err() && !self.clock.refused();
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

/// A change that a remote device may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteCommand {
    /// `queue.create`: a new queue, always stopped.
    CreateQueue,
    /// `queue.stop`.
    StopQueue,
    /// `approval.answer`, only with `allow_approvals` on.
    AnswerApproval,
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

/// Reads an opened command as one of the changes allowed to remote devices; anything not listed
/// is refused. `sender` is the `from` of the envelope that carried it.
///
/// This narrows what may be asked and authorizes nothing: signature, `nonce`, `counter`,
/// `expires_at`, parameters, queue owner and the pending approval are still for the core to check.
pub fn remote_command(
    sender: &CommonIdV1,
    command: &CommandRequestV1,
    config: &RelayConfig,
) -> Result<RemoteCommand, CommandRefusal> {
    let meta = &command.params.meta;
    let remote = match (meta.origin, &meta.remote) {
        (CommandRequestV1ParamsMetaOrigin::Remote, Some(remote)) => remote,
        _ => return Err(CommandRefusal::NotRemote),
    };
    if remote.device_id != *sender {
        return Err(CommandRefusal::ForeignDevice);
    }
    match command.method.as_str() {
        "queue.create" => Ok(RemoteCommand::CreateQueue),
        "queue.stop" => Ok(RemoteCommand::StopQueue),
        "approval.answer" if config.allow_approvals() => Ok(RemoteCommand::AnswerApproval),
        _ => Err(CommandRefusal::NotAllowed),
    }
}

#[cfg(test)]
mod tests;
