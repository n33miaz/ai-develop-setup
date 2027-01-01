//! Single-use pairing code of the remote session, shown only on the terminal of this machine.

use std::ffi::OsString;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::iter::Peekable;
use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Turns the code on. Without it no code exists.
pub const PAIRING_FLAG: &str = "--pairing-code";
/// Changes how long the code is valid, in seconds.
pub const PAIRING_SECONDS_FLAG: &str = "--pairing-code-seconds";

/// Digits of the code, as the pairing form of the interface expects.
pub const PAIRING_CODE_DIGITS: usize = 6;
pub const MIN_PAIRING_SECONDS: u64 = 30;
pub const MAX_PAIRING_SECONDS: u64 = 600;

/// Limits of the validity, for the argument and for `pairing_code_seconds` alike.
pub(crate) fn valid_seconds(seconds: u64) -> bool {
    (MIN_PAIRING_SECONDS..=MAX_PAIRING_SECONDS).contains(&seconds)
}

const CODES: u32 = 10u32.pow(PAIRING_CODE_DIGITS as u32);

/// Why there is no code. Never carries the code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingError {
    /// The validity is missing, is not a number or is out of range.
    Seconds,
    /// The output is a file or a pipe, which could keep the code.
    NotATerminal,
    /// The operating system gave no random bytes.
    Random,
    Output,
}

impl fmt::Display for PairingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Seconds => write!(
                f,
                "{PAIRING_SECONDS_FLAG} needs a number from {MIN_PAIRING_SECONDS} to {MAX_PAIRING_SECONDS}"
            ),
            Self::NotATerminal => write!(
                f,
                "{PAIRING_FLAG} shows the code only on a terminal; do not redirect the error output"
            ),
            Self::Random => f.write_str("no random bytes for the pairing code"),
            Self::Output => f.write_str("the pairing code could not be shown"),
        }
    }
}

impl std::error::Error for PairingError {}

/// The user's request for a code at startup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingRequest {
    seconds: Option<u64>,
}

impl PairingRequest {
    /// Takes `--pairing-code [--pairing-code-seconds <n>]` from the front of the arguments.
    pub fn take(
        args: &mut Peekable<impl Iterator<Item = OsString>>,
    ) -> Result<Option<Self>, PairingError> {
        if args.next_if(|arg| arg == PAIRING_FLAG).is_none() {
            return Ok(None);
        }
        let seconds = match args.next_if(|arg| arg == PAIRING_SECONDS_FLAG) {
            Some(_) => Some(
                args.next()
                    .and_then(|value| value.to_str()?.parse().ok())
                    .filter(|seconds| valid_seconds(*seconds))
                    .ok_or(PairingError::Seconds)?,
            ),
            None => None,
        };
        Ok(Some(Self { seconds }))
    }

    /// The argument wins over the configured validity.
    fn valid_for(&self, configured_seconds: u64) -> Duration {
        Duration::from_secs(self.seconds.unwrap_or(configured_seconds))
    }

    /// Refuses an output that is not a terminal, before anything starts.
    pub fn check_output(&self, out: &impl IsTerminal) -> Result<(), PairingError> {
        if out.is_terminal() {
            Ok(())
        } else {
            Err(PairingError::NotATerminal)
        }
    }

    /// Creates a code and shows it on `out`. The validity starts now.
    pub fn show(
        &self,
        configured_seconds: u64,
        out: &mut (impl Write + IsTerminal),
    ) -> Result<PairingCode, PairingError> {
        self.check_output(out)?;
        let valid_for = self.valid_for(configured_seconds);
        let code = PairingCode::generate(valid_for, Instant::now())?;
        code.write_to(out).map_err(|_| PairingError::Output)?;
        Ok(code)
    }
}

/// One code, consumed by the first attempt, right or wrong. Cleared from memory when consumed
/// or dropped.
pub struct PairingCode {
    digits: Option<Zeroizing<[u8; PAIRING_CODE_DIGITS]>>,
    issued_at: Instant,
    valid_for: Duration,
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingCode([redacted])")
    }
}

impl PairingCode {
    fn generate(valid_for: Duration, now: Instant) -> Result<Self, PairingError> {
        let mut bytes = Zeroizing::new([0; 4]);
        let mut number = loop {
            getrandom::fill(bytes.as_mut_slice()).map_err(|_| PairingError::Random)?;
            if let Some(number) = uniform(u32::from_le_bytes(*bytes)) {
                break Zeroizing::new(number);
            }
        };
        let mut digits = Zeroizing::new([b'0'; PAIRING_CODE_DIGITS]);
        for digit in digits.iter_mut().rev() {
            *digit += (*number % 10) as u8;
            *number /= 10;
        }
        Ok(Self {
            digits: Some(digits),
            issued_at: now,
            valid_for,
        })
    }

    fn write_to(&self, out: &mut impl Write) -> io::Result<()> {
        let Some(digits) = &self.digits else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        out.write_all(b"Pairing code: ")?;
        out.write_all(digits.as_slice())?;
        writeln!(
            out,
            " (single use, valid for {} seconds)",
            self.valid_for.as_secs()
        )?;
        out.flush()
    }

    /// Whether `candidate` is this code and it is still valid at `now`. Any call consumes the
    /// code, so a wrong guess leaves nothing to guess again.
    pub fn redeem(&mut self, candidate: &str, now: Instant) -> bool {
        let Some(digits) = self.digits.take() else {
            return false;
        };
        let in_time = now
            .checked_duration_since(self.issued_at)
            .is_some_and(|age| age < self.valid_for);
        let same: bool = digits.as_slice().ct_eq(candidate.as_bytes()).into();
        in_time && same
    }
}

/// Maps a random word to a code, or rejects the tail that would favour some codes.
fn uniform(word: u32) -> Option<u32> {
    (word < u32::MAX - u32::MAX % CODES).then_some(word % CODES)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_FOR: Duration = Duration::from_secs(300);

    fn take(args: &[&str]) -> (Result<Option<PairingRequest>, PairingError>, Vec<OsString>) {
        let mut args = args.iter().map(OsString::from).peekable();
        let request = PairingRequest::take(&mut args);
        (request, args.collect())
    }

    fn issue(now: Instant) -> (PairingCode, String) {
        let code = PairingCode::generate(VALID_FOR, now).unwrap();
        let text = String::from_utf8(code.digits.as_ref().unwrap().to_vec()).unwrap();
        (code, text)
    }

    #[test]
    fn no_code_is_requested_without_the_flag() {
        for args in [
            &[][..],
            &["--config", "user.toml"],
            &[PAIRING_SECONDS_FLAG, "60"],
        ] {
            let (request, rest) = take(args);
            assert_eq!(request, Ok(None));
            assert_eq!(rest.len(), args.len());
        }
    }

    #[test]
    fn the_argument_wins_over_the_configured_validity() {
        let (request, rest) = take(&[PAIRING_FLAG, "--config", "user.toml"]);
        assert_eq!(request.unwrap().unwrap().valid_for(300), VALID_FOR);
        assert_eq!(rest, ["--config", "user.toml"]);

        for seconds in ["30", "600"] {
            let (request, rest) = take(&[PAIRING_FLAG, PAIRING_SECONDS_FLAG, seconds]);
            let valid_for = request.unwrap().unwrap().valid_for(300);
            assert_eq!(valid_for.as_secs().to_string(), seconds);
            assert!(rest.is_empty());
        }
        for seconds in ["29", "601", "0", "-1", "five", ""] {
            let (request, _) = take(&[PAIRING_FLAG, PAIRING_SECONDS_FLAG, seconds]);
            assert_eq!(request, Err(PairingError::Seconds), "{seconds}");
        }
        let (request, _) = take(&[PAIRING_FLAG, PAIRING_SECONDS_FLAG]);
        assert_eq!(request, Err(PairingError::Seconds));
    }

    #[test]
    fn the_right_code_works_once() {
        let now = Instant::now();
        let (mut code, text) = issue(now);
        assert!(code.redeem(&text, now));
        assert!(!code.redeem(&text, now));
    }

    #[test]
    fn a_wrong_attempt_consumes_the_code() {
        let now = Instant::now();
        let (_, text) = issue(now);
        let other = if text == "000000" { "000001" } else { "000000" };
        for wrong in [
            other,
            "",
            &text[1..],
            &format!("{text}0"),
            &format!(" {text}"),
        ] {
            let mut code = PairingCode {
                digits: Some(Zeroizing::new(text.as_bytes().try_into().unwrap())),
                issued_at: now,
                valid_for: VALID_FOR,
            };
            assert!(!code.redeem(wrong, now), "{wrong:?}");
            assert!(!code.redeem(&text, now), "{wrong:?}");
        }
    }

    #[test]
    fn the_code_expires() {
        let now = Instant::now();
        let (mut code, text) = issue(now);
        assert!(code.redeem(&text, now + VALID_FOR - Duration::from_millis(1)));
        let (mut code, text) = issue(now);
        assert!(!code.redeem(&text, now + VALID_FOR));
        assert!(!code.redeem(&text, now));
        // A reading from before the code existed is not trusted.
        let (mut code, text) = issue(now + VALID_FOR);
        assert!(!code.redeem(&text, now));
    }

    #[test]
    fn codes_are_six_digits_and_differ() {
        let codes: std::collections::HashSet<_> =
            (0..64).map(|_| issue(Instant::now()).1).collect();
        assert!(codes.len() > 32);
        for code in codes {
            assert_eq!(code.len(), PAIRING_CODE_DIGITS);
            assert!(code.bytes().all(|digit| digit.is_ascii_digit()));
        }
    }

    #[test]
    fn the_biased_tail_of_the_random_word_is_rejected() {
        assert_eq!(uniform(0), Some(0));
        assert_eq!(uniform(1_999_999), Some(999_999));
        assert_eq!(uniform(4_293_999_999), Some(999_999));
        assert_eq!(uniform(4_294_000_000), None);
        assert_eq!(uniform(u32::MAX), None);
    }

    #[test]
    fn the_code_is_written_once_and_never_by_debug() {
        let (mut code, text) = issue(Instant::now());
        let mut out = Vec::new();
        code.write_to(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("Pairing code: {text} (single use, valid for 300 seconds)\n")
        );
        assert_eq!(format!("{code:?}"), "PairingCode([redacted])");

        code.redeem("", Instant::now());
        let mut out = Vec::new();
        assert!(code.write_to(&mut out).is_err());
        assert!(out.is_empty());
    }
}
