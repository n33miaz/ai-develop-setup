//! Behaviour of the public contract. `Scripted` is a stand-in for the key agreement and
//! offers no security; these tests cover ordering, framing and data protection only.

use ads_e2e::{
    AgreementError, DEFAULT_LIMITS, Error, Handshake, KeyAgreement, Limits, LimitsError, Role,
    Session, SessionSecrets,
};
use zeroize::Zeroizing;

struct Scripted {
    keys: [u8; 2],
    count: u8,
    seen: u8,
}

impl Scripted {
    fn new(keys: [u8; 2]) -> Self {
        Self {
            keys,
            count: 3,
            seen: 0,
        }
    }
}

impl KeyAgreement for Scripted {
    fn message_count(&self) -> u8 {
        self.count
    }

    fn write_message(&mut self) -> Result<Vec<u8>, AgreementError> {
        let message = vec![b'm', self.seen];
        self.seen += 1;
        Ok(message)
    }

    fn read_message(&mut self, message: &[u8]) -> Result<(), AgreementError> {
        if message != [b'm', self.seen] {
            return Err(AgreementError);
        }
        self.seen += 1;
        Ok(())
    }

    fn finish(self) -> Result<SessionSecrets, AgreementError> {
        Ok(SessionSecrets {
            initiator_to_responder: Zeroizing::new([self.keys[0]; 32]),
            responder_to_initiator: Zeroizing::new([self.keys[1]; 32]),
            transcript_hash: [9; 32],
        })
    }
}

fn limits(plaintext: usize, gap: u64, frames: u64) -> Limits {
    Limits::from_toml(&format!(
        "max_handshake_bytes = 64\nmax_plaintext_bytes = {plaintext}\n\
         max_sequence_gap = {gap}\nmax_frames_per_direction = {frames}\n"
    ))
    .unwrap()
}

fn start(role: Role, keys: [u8; 2], limits: Limits) -> Handshake<Scripted> {
    Handshake::new(role, Scripted::new(keys), limits).unwrap()
}

fn pair_with(initiator: [u8; 2], responder: [u8; 2], limits: Limits) -> (Session, Session) {
    let mut a = start(Role::Initiator, initiator, limits);
    let mut b = start(Role::Responder, responder, limits);
    b.read(&a.write().unwrap()).unwrap();
    a.read(&b.write().unwrap()).unwrap();
    b.read(&a.write().unwrap()).unwrap();
    assert!(a.is_complete() && b.is_complete());
    (a.into_session().unwrap(), b.into_session().unwrap())
}

fn pair(limits: Limits) -> (Session, Session) {
    pair_with([1, 2], [1, 2], limits)
}

fn open(session: &mut Session, frame: &[u8]) -> Result<Vec<u8>, Error> {
    session.open(frame).map(|plaintext| plaintext.to_vec())
}

#[test]
fn both_directions_round_trip_without_exposing_plaintext() {
    let (mut a, mut b) = pair(limits(64, 0, 10));
    for text in [b"first".as_slice(), b"", b"third"] {
        let frame = a.seal(text).unwrap();
        assert!(text.is_empty() || !frame.windows(text.len()).any(|part| part == text));
        assert_eq!(open(&mut b, &frame).unwrap(), text);
    }
    let reply = b.seal(b"reply").unwrap();
    assert_eq!(open(&mut a, &reply).unwrap(), b"reply");
    assert_eq!(a.transcript_hash(), b.transcript_hash());
}

#[test]
fn any_altered_or_truncated_frame_is_refused_and_changes_nothing() {
    let (mut a, mut b) = pair(limits(64, u64::MAX, 10));
    let frame = a.seal(b"payload").unwrap();
    for index in 0..frame.len() {
        let mut altered = frame.clone();
        altered[index] ^= 1;
        assert!(b.open(&altered).is_err(), "byte {index}");
        assert!(b.open(&frame[..index]).is_err(), "length {index}");
    }
    let mut extended = frame.clone();
    extended.push(0);
    assert_eq!(open(&mut b, &extended), Err(Error::Authentication));
    assert_eq!(open(&mut b, &frame).unwrap(), b"payload");
}

#[test]
fn repeated_old_and_reflected_frames_are_refused() {
    let (mut a, mut b) = pair(limits(64, 1, 10));
    let first = a.seal(b"one").unwrap();
    let second = a.seal(b"two").unwrap();
    assert_eq!(open(&mut a, &first), Err(Error::Authentication));
    b.open(&second).unwrap();
    assert_eq!(open(&mut b, &second), Err(Error::Replayed));
    assert_eq!(open(&mut b, &first), Err(Error::Replayed));
}

#[test]
fn missing_frames_are_tolerated_only_up_to_the_gap() {
    for (gap, accepted) in [(0, 0), (2, 2)] {
        let (mut a, mut b) = pair(limits(64, gap, 10));
        let frames: Vec<_> = (0..4).map(|_| a.seal(b"x").unwrap()).collect();
        assert_eq!(open(&mut b, &frames[accepted + 1]), Err(Error::Gap));
        assert!(b.open(&frames[accepted]).is_ok());
    }
}

#[test]
fn wrong_keys_and_frames_of_another_session_do_not_open() {
    let limits = limits(64, 0, 10);
    let (mut a, mut b) = pair_with([1, 2], [3, 4], limits);
    let to_b = a.seal(b"secret").unwrap();
    let to_a = b.seal(b"secret").unwrap();
    assert_eq!(open(&mut b, &to_b), Err(Error::Authentication));
    assert_eq!(open(&mut a, &to_a), Err(Error::Authentication));

    let (_, mut later) = pair_with([5, 6], [5, 6], limits);
    assert_eq!(open(&mut later, &to_b), Err(Error::Authentication));
}

#[test]
fn one_key_for_both_directions_is_refused() {
    let limits = limits(64, 0, 10);
    let mut a = start(Role::Initiator, [7, 7], limits);
    let mut b = start(Role::Responder, [7, 7], limits);
    b.read(&a.write().unwrap()).unwrap();
    a.read(&b.write().unwrap()).unwrap();
    a.write().unwrap();
    assert_eq!(a.into_session().err(), Some(Error::Contract));
}

#[test]
fn handshake_follows_the_turn_order() {
    let limits = limits(64, 0, 10);
    let mut a = start(Role::Initiator, [1, 2], limits);
    let mut b = start(Role::Responder, [1, 2], limits);
    assert_eq!(b.write().err(), Some(Error::OutOfTurn));
    let first = a.write().unwrap();
    assert_eq!(a.write().err(), Some(Error::OutOfTurn));
    assert_eq!(a.read(&first), Err(Error::OutOfTurn));
    b.read(&first).unwrap();
    // A redelivered message is refused and the handshake goes on.
    assert_eq!(b.read(&first), Err(Error::OutOfTurn));
    a.read(&b.write().unwrap()).unwrap();
    let third = a.write().unwrap();
    assert_eq!(a.write().err(), Some(Error::OutOfTurn));
    assert!(!b.is_complete());
    b.read(&third).unwrap();
    assert!(b.is_complete());
}

#[test]
fn unfinished_handshake_gives_no_session() {
    let mut a = start(Role::Initiator, [1, 2], limits(64, 0, 10));
    a.write().unwrap();
    assert_eq!(a.into_session().err(), Some(Error::Incomplete));
}

#[test]
fn a_message_refused_by_the_agreement_ends_the_handshake() {
    let limits = limits(64, 0, 10);
    let mut a = start(Role::Initiator, [1, 2], limits);
    let mut b = start(Role::Responder, [1, 2], limits);
    let first = a.write().unwrap();
    let mut altered = first.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert_eq!(b.read(&altered), Err(Error::Agreement));
    assert_eq!(b.read(&first), Err(Error::Agreement));
    assert_eq!(b.write().err(), Some(Error::Agreement));
    assert!(!b.is_complete());
    assert_eq!(b.into_session().err(), Some(Error::Agreement));
}

#[test]
fn handshake_and_data_frames_are_not_interchangeable() {
    let limits = limits(64, 0, 10);
    let (mut a, mut b) = pair(limits);
    let data = a.seal(b"x").unwrap();
    let mut initiator = start(Role::Initiator, [1, 2], limits);
    let hello = initiator.write().unwrap();
    assert_eq!(open(&mut b, &hello), Err(Error::UnexpectedKind));
    let mut responder = start(Role::Responder, [1, 2], limits);
    assert_eq!(responder.read(&data), Err(Error::UnexpectedKind));
}

#[test]
fn sizes_and_frame_count_are_bounded() {
    let (mut a, mut b) = pair(limits(4, 0, 2));
    assert_eq!(a.seal(b"12345").err(), Some(Error::TooLarge));
    assert_eq!(open(&mut b, &[0; 64]), Err(Error::TooLarge));
    for _ in 0..2 {
        b.open(&a.seal(b"1234").unwrap()).unwrap();
    }
    assert_eq!(a.seal(b"x").err(), Some(Error::Exhausted));

    let mut responder = start(Role::Responder, [1, 2], limits(4, 0, 2));
    assert_eq!(responder.read(&[0; 128]), Err(Error::TooLarge));
}

#[test]
fn receiver_enforces_its_own_frame_count() {
    let (mut a, _) = pair(limits(64, 0, 10));
    let (_, mut strict) = pair(limits(64, 5, 1));
    let first = a.seal(b"x").unwrap();
    let second = a.seal(b"x").unwrap();
    assert_eq!(open(&mut strict, &second), Err(Error::Gap));
    assert!(open(&mut strict, &first).is_ok());
    assert_eq!(open(&mut strict, &second), Err(Error::Exhausted));
}

#[test]
fn deserialized_limits_get_the_same_range_check() {
    let text: String = DEFAULT_LIMITS
        .lines()
        .map(|line| match line.starts_with("max_plaintext_bytes") {
            true => "max_plaintext_bytes = 65520\n".to_string(),
            false => format!("{line}\n"),
        })
        .collect();
    assert!(Limits::from_toml(&text).is_err());
    assert!(toml::from_str::<Limits>(&text).is_err());
}

#[test]
fn failed_write_ends_our_turn() {
    let tight = Limits::from_toml(
        &DEFAULT_LIMITS.replace("max_handshake_bytes = ", "max_handshake_bytes = 1 #"),
    )
    .unwrap();
    let mut handshake = start(Role::Initiator, [1, 2], tight);
    assert!(handshake.is_our_turn());
    assert_eq!(handshake.write().err(), Some(Error::TooLarge));
    assert!(!handshake.is_our_turn());
    assert_eq!(handshake.write().err(), Some(Error::Agreement));
}

#[test]
fn default_limits_load_and_invalid_ones_are_refused() {
    Limits::from_toml(DEFAULT_LIMITS).unwrap();
    for (key, value) in [
        ("max_handshake_bytes", "65536"),
        ("max_plaintext_bytes", "65520"),
        ("max_frames_per_direction", "0"),
    ] {
        let text: String = DEFAULT_LIMITS
            .lines()
            .map(|line| match line.starts_with(key) {
                true => format!("{key} = {value}\n"),
                false => format!("{line}\n"),
            })
            .collect();
        assert_eq!(Limits::from_toml(&text), Err(LimitsError::Range(key)));
    }
    let unknown = format!("{DEFAULT_LIMITS}\nallow_replay = true\n");
    assert!(matches!(
        Limits::from_toml(&unknown),
        Err(LimitsError::Syntax(_))
    ));
}
