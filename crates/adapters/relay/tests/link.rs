use std::cell::RefCell;
use std::num::NonZeroUsize;
use std::rc::Rc;

use ads_adapter_relay::{
    Dropped, RelayConfig, RelayLink, RelayTransport, SendError, TransportError,
};
use ads_contracts::{
    CommonIdV1, CommonTimestampV1, CommonUlidV1, RelayEnvelopeV1, RelayEnvelopeV1Ciphertext,
};

const PC: &str = "device-pc";
const PHONE: &str = "device-phone";

#[derive(Default)]
struct Mailbox {
    waiting: Vec<RelayEnvelopeV1>,
    sends: usize,
    receives: Vec<(String, usize)>,
    fail_with: Option<TransportError>,
    ignore_limit: bool,
}

/// In-memory relay shared by every link built on it. Never looks inside a ciphertext.
#[derive(Clone, Default)]
struct FakeRelay(Rc<RefCell<Mailbox>>);

impl RelayTransport for FakeRelay {
    fn send(&mut self, envelope: &RelayEnvelopeV1) -> Result<(), TransportError> {
        let mut mailbox = self.0.borrow_mut();
        mailbox.sends += 1;
        if let Some(error) = mailbox.fail_with {
            return Err(error);
        }
        mailbox.waiting.push(envelope.clone());
        Ok(())
    }

    fn receive(
        &mut self,
        device: &CommonIdV1,
        limit: NonZeroUsize,
    ) -> Result<Vec<RelayEnvelopeV1>, TransportError> {
        let mut mailbox = self.0.borrow_mut();
        mailbox
            .receives
            .push((device.as_str().to_owned(), limit.get()));
        if let Some(error) = mailbox.fail_with {
            return Err(error);
        }
        let take = if mailbox.ignore_limit {
            mailbox.waiting.len()
        } else {
            mailbox.waiting.len().min(limit.get())
        };
        Ok(mailbox.waiting.drain(..take).collect())
    }
}

fn id(text: &str) -> CommonIdV1 {
    CommonIdV1::new(text).unwrap()
}

fn envelope(from: &str, to: &str, ciphertext: &str) -> RelayEnvelopeV1 {
    RelayEnvelopeV1 {
        id: CommonUlidV1::new("01ARZ3NDEKTSV4RRFFQ69G5FAB").unwrap(),
        from: id(from),
        to: id(to),
        expires_at: CommonTimestampV1::new("2030-01-02T03:09:05Z").unwrap(),
        ciphertext: RelayEnvelopeV1Ciphertext::new(ciphertext).unwrap(),
    }
}

fn config(text: &str) -> RelayConfig {
    RelayConfig::from_toml(text).unwrap()
}

fn link(relay: &FakeRelay, device: &str, settings: &str) -> RelayLink<FakeRelay> {
    RelayLink::new(relay.clone(), id(device), config(settings))
}

#[test]
fn an_envelope_crosses_the_relay_with_its_ciphertext_untouched() {
    let relay = FakeRelay::default();
    let mut pc = link(&relay, PC, "");
    let mut phone = link(&relay, PHONE, "");
    // Valid base64 that decrypts to nothing: the adapter must not care.
    let sent = envelope(PHONE, PC, "q83vEjRWeJA=");

    phone.send(&sent).unwrap();
    let received = pc.receive().unwrap();

    assert_eq!(received.envelopes, vec![sent]);
    assert_eq!(received.dropped, Dropped::default());
}

#[test]
fn receive_asks_only_for_the_local_device_and_the_configured_limit() {
    let relay = FakeRelay::default();
    let mut pc = link(&relay, PC, "max_frames_per_receive = 3");

    pc.receive().unwrap();

    assert_eq!(relay.0.borrow().receives, vec![(PC.to_owned(), 3)]);
}

#[test]
fn send_refuses_an_envelope_from_another_device_without_touching_the_transport() {
    let relay = FakeRelay::default();
    let mut pc = link(&relay, PC, "");

    let error = pc.send(&envelope(PHONE, PC, "AAAA")).unwrap_err();

    assert_eq!(error, SendError::ForeignSender);
    assert_eq!(relay.0.borrow().sends, 0);
}

#[test]
fn send_refuses_an_envelope_addressed_to_itself() {
    let relay = FakeRelay::default();
    let mut pc = link(&relay, PC, "");

    assert_eq!(
        pc.send(&envelope(PC, PC, "AAAA")).unwrap_err(),
        SendError::SelfAddressed
    );
    assert_eq!(relay.0.borrow().sends, 0);
}

#[test]
fn send_refuses_a_ciphertext_above_the_limit_and_accepts_one_at_it() {
    let relay = FakeRelay::default();
    let mut pc = link(&relay, PC, "max_ciphertext_bytes = 8");

    pc.send(&envelope(PC, PHONE, "AAAAAAAA")).unwrap();
    let error = pc.send(&envelope(PC, PHONE, "AAAAAAAAAAAA")).unwrap_err();

    assert_eq!(error, SendError::Oversized { bytes: 12, max: 8 });
    assert_eq!(relay.0.borrow().sends, 1);
}

#[test]
fn transport_failures_reach_the_caller_unchanged() {
    for failure in [TransportError::Unreachable, TransportError::MaybeSent] {
        let relay = FakeRelay::default();
        relay.0.borrow_mut().fail_with = Some(failure);
        let mut pc = link(&relay, PC, "");

        assert_eq!(
            pc.send(&envelope(PC, PHONE, "AAAA")).unwrap_err(),
            SendError::Transport(failure)
        );
        assert_eq!(pc.receive().unwrap_err(), failure);
    }
}

#[test]
fn receive_drops_misaddressed_and_oversized_envelopes() {
    let relay = FakeRelay::default();
    relay.0.borrow_mut().waiting = vec![
        envelope(PHONE, "device-tablet", "AAAA"),
        envelope(PC, PC, "AAAA"),
        envelope(PHONE, PC, "AAAAAAAAAAAA"),
        envelope(PHONE, PC, "BBBB"),
    ];
    let mut pc = link(&relay, PC, "max_ciphertext_bytes = 8");

    let received = pc.receive().unwrap();

    assert_eq!(received.envelopes, vec![envelope(PHONE, PC, "BBBB")]);
    assert_eq!(
        received.dropped,
        Dropped {
            misaddressed: 2,
            oversized: 1,
            over_limit: 0
        }
    );
    assert_eq!(received.dropped.total(), 3);
}

#[test]
fn receive_drops_what_a_transport_returns_beyond_the_limit() {
    let relay = FakeRelay::default();
    {
        let mut mailbox = relay.0.borrow_mut();
        mailbox.ignore_limit = true;
        mailbox.waiting = vec![
            envelope(PHONE, PC, "AAAA"),
            envelope(PHONE, PC, "BBBB"),
            envelope(PHONE, PC, "CCCC"),
        ];
    }
    let mut pc = link(&relay, PC, "max_frames_per_receive = 2");

    let received = pc.receive().unwrap();

    assert_eq!(
        received.envelopes,
        vec![envelope(PHONE, PC, "AAAA"), envelope(PHONE, PC, "BBBB")]
    );
    assert_eq!(received.dropped.over_limit, 1);
}

#[test]
fn errors_carry_no_ciphertext_or_address() {
    let messages = [
        SendError::ForeignSender.to_string(),
        SendError::SelfAddressed.to_string(),
        SendError::Oversized { bytes: 12, max: 8 }.to_string(),
        SendError::Transport(TransportError::MaybeSent).to_string(),
        format!("{:?}", SendError::Transport(TransportError::Unreachable)),
    ];
    for message in messages {
        assert!(
            !message.contains(PC) && !message.contains(PHONE),
            "{message}"
        );
        assert!(!message.contains("AAAA"), "{message}");
    }
}
