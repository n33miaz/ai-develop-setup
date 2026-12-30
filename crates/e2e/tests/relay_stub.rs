//! Sealed frames carried in relay envelopes through an in-memory stub. `Scripted` stands in for the key agreement and
//! offers no security: this covers how sealed frames travel, not how the keys are agreed.

use std::cell::RefCell;
use std::rc::Rc;

use ads_contracts::{
    CommonIdV1, CommonTimestampV1, CommonUlidV1, RelayEnvelopeV1, RelayEnvelopeV1Ciphertext,
};
use ads_e2e::{
    AgreementError, DEFAULT_LIMITS, Error, Handshake, KeyAgreement, Limits, Role, Session,
    SessionSecrets,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

const PC: &str = "device-pc";
const PHONE: &str = "device-phone";

/// Holds envelopes by addressee and keeps a copy of each, as a hostile operator could.
#[derive(Default)]
struct Mailbox {
    waiting: Vec<RelayEnvelopeV1>,
    seen: Vec<RelayEnvelopeV1>,
}

type StubRelay = Rc<RefCell<Mailbox>>;

struct Scripted {
    seen: u8,
}

impl KeyAgreement for Scripted {
    fn message_count(&self) -> u8 {
        2
    }

    fn write_message(&mut self) -> Result<Vec<u8>, AgreementError> {
        self.seen += 1;
        Ok(vec![self.seen])
    }

    fn read_message(&mut self, message: &[u8]) -> Result<(), AgreementError> {
        self.seen += 1;
        (message == [self.seen]).then_some(()).ok_or(AgreementError)
    }

    fn finish(self) -> Result<SessionSecrets, AgreementError> {
        Ok(SessionSecrets {
            initiator_to_responder: Zeroizing::new([1; 32]),
            responder_to_initiator: Zeroizing::new([2; 32]),
            transcript_hash: [9; 32],
        })
    }
}

struct Device {
    name: &'static str,
    relay: StubRelay,
}

impl Device {
    fn new(relay: &StubRelay, name: &'static str) -> Self {
        Self {
            name,
            relay: Rc::clone(relay),
        }
    }

    fn send(&self, to: &str, frame: &[u8]) {
        let envelope = RelayEnvelopeV1 {
            id: CommonUlidV1::new("01ARZ3NDEKTSV4RRFFQ69G5FAB").unwrap(),
            from: CommonIdV1::new(self.name).unwrap(),
            to: CommonIdV1::new(to).unwrap(),
            expires_at: CommonTimestampV1::new("2030-01-02T03:09:05Z").unwrap(),
            ciphertext: RelayEnvelopeV1Ciphertext::new(STANDARD.encode(frame)).unwrap(),
        };
        let mut mailbox = self.relay.borrow_mut();
        mailbox.waiting.push(envelope.clone());
        mailbox.seen.push(envelope);
    }

    fn receive(&self) -> Vec<u8> {
        let mut mailbox = self.relay.borrow_mut();
        let next = mailbox
            .waiting
            .iter()
            .position(|envelope| envelope.to.as_str() == self.name)
            .expect("an envelope for this device");
        frame(&mailbox.waiting.remove(next))
    }
}

fn frame(envelope: &RelayEnvelopeV1) -> Vec<u8> {
    STANDARD.decode(envelope.ciphertext.as_str()).unwrap()
}

/// Runs the handshake through the relay, with the phone as initiator.
fn connect(pc: &Device, phone: &Device) -> (Session, Session) {
    let limits = Limits::from_toml(DEFAULT_LIMITS).unwrap();
    let start = |role| Handshake::new(role, Scripted { seen: 0 }, limits).unwrap();
    let mut initiator = start(Role::Initiator);
    let mut responder = start(Role::Responder);
    phone.send(PC, &initiator.write().unwrap());
    responder.read(&pc.receive()).unwrap();
    pc.send(PHONE, &responder.write().unwrap());
    initiator.read(&phone.receive()).unwrap();
    (
        responder.into_session().unwrap(),
        initiator.into_session().unwrap(),
    )
}

#[test]
fn sealed_messages_cross_the_relay_without_exposing_their_text() {
    let relay = StubRelay::default();
    let (pc, phone) = (Device::new(&relay, PC), Device::new(&relay, PHONE));
    let (mut pc_session, mut phone_session) = connect(&pc, &phone);

    pc.send(PHONE, &pc_session.seal(b"approval pending").unwrap());
    let request = phone_session.open(&phone.receive()).unwrap();
    phone.send(PC, &phone_session.seal(b"approve").unwrap());
    let reply = pc_session.open(&pc.receive()).unwrap();

    assert_eq!(*request, b"approval pending");
    assert_eq!(*reply, b"approve");
    for envelope in &relay.borrow().seen {
        let frame = frame(envelope);
        for text in [b"approval pending".as_slice(), b"approve"] {
            assert!(!frame.windows(text.len()).any(|part| part == text));
        }
    }
}

#[test]
fn a_frame_the_relay_delivers_twice_or_alters_is_refused() {
    let relay = StubRelay::default();
    let (pc, phone) = (Device::new(&relay, PC), Device::new(&relay, PHONE));
    let (mut pc_session, mut phone_session) = connect(&pc, &phone);

    phone.send(PC, &phone_session.seal(b"approve").unwrap());
    let frame = pc.receive();
    let mut altered = frame.clone();
    *altered.last_mut().unwrap() ^= 1;

    assert_eq!(pc_session.open(&altered).err(), Some(Error::Authentication));
    assert!(pc_session.open(&frame).is_ok());
    assert_eq!(pc_session.open(&frame).err(), Some(Error::Replayed));
}
