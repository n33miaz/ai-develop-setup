//! Decides when the launcher's pipe asks the window to close.

use std::{
    io::{ErrorKind, Read},
    thread,
    time::Duration,
};

const CLOSE_REQUEST: u8 = b'Q';
/// Overrides how long the window outlives a launcher that ended without a close request.
const GONE_WAIT_FLAG: &str = "--launcher-gone-wait-ms=";
const DEFAULT_GONE_WAIT: Duration = Duration::from_millis(1000);

/// `None` when the flag is present with an invalid value.
pub(super) fn gone_wait(flags: &[String]) -> Option<Duration> {
    match flags
        .iter()
        .find_map(|flag| flag.strip_prefix(GONE_WAIT_FLAG))
    {
        Some(value) => value
            .parse::<u32>()
            .ok()
            .map(|ms| Duration::from_millis(ms.into())),
        None => Some(DEFAULT_GONE_WAIT),
    }
}

/// Blocks until the launcher asks for the close or is gone, then calls `exit` once.
pub(super) fn watch(mut pipe: impl Read, gone_wait: Duration, exit: impl FnOnce()) {
    let mut command = [0];
    let requested = loop {
        match pipe.read(&mut command) {
            Ok(0) => break false,
            Ok(_) if command == [CLOSE_REQUEST] => break true,
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break false,
        }
    };
    if !requested {
        thread::sleep(gone_wait);
    }
    exit();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io, time::Instant};

    /// Fails the read once its bytes are used up.
    struct Broken<'a>(&'a [u8]);

    impl Read for Broken<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            self.0.read(buffer)
        }
    }

    fn exits(pipe: impl Read, wait: Duration) -> u32 {
        let count = Cell::new(0);
        watch(pipe, wait, || count.set(count.get() + 1));
        count.get()
    }

    #[test]
    fn close_request_exits_once_without_the_wait() {
        let wait = Duration::from_secs(5);
        let started = Instant::now();
        assert_eq!(exits(&b"QQ"[..], wait), 1);
        assert!(started.elapsed() < wait);
    }

    #[test]
    fn end_of_pipe_exits_once_after_the_wait() {
        let wait = Duration::from_millis(50);
        let started = Instant::now();
        assert_eq!(exits(io::empty(), wait), 1);
        assert!(started.elapsed() >= wait);
    }

    #[test]
    fn read_error_exits_once_after_the_wait() {
        let wait = Duration::from_millis(50);
        let started = Instant::now();
        assert_eq!(exits(Broken(b""), wait), 1);
        assert!(started.elapsed() >= wait);
    }

    #[test]
    fn other_bytes_do_not_exit_and_reading_goes_on() {
        /// Yields one byte per read and records whether the exit had been asked by then.
        struct Watched<'a> {
            bytes: &'a [u8],
            exited: &'a Cell<bool>,
            early: &'a Cell<bool>,
        }
        impl Read for Watched<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.early.set(self.early.get() || self.exited.get());
                self.bytes.read(buffer)
            }
        }
        let (exited, early) = (Cell::new(false), Cell::new(false));
        let mut bytes = &b"xq\0Qz"[..];
        let pipe = Watched {
            bytes,
            exited: &exited,
            early: &early,
        };
        watch(pipe, Duration::ZERO, || exited.set(true));
        assert!(exited.get());
        assert!(!early.get());

        // The request is the fourth byte: the ones before it are read and dropped.
        let count = Cell::new(0);
        watch(&mut bytes, Duration::ZERO, || count.set(count.get() + 1));
        assert_eq!(count.get(), 1);
        assert_eq!(bytes, b"z");
    }

    #[test]
    fn interrupted_read_is_retried() {
        struct Interrupted(bool);
        impl Read for Interrupted {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !std::mem::replace(&mut self.0, true) {
                    return Err(ErrorKind::Interrupted.into());
                }
                buffer[0] = CLOSE_REQUEST;
                Ok(1)
            }
        }
        let wait = Duration::from_secs(5);
        let started = Instant::now();
        assert_eq!(exits(Interrupted(false), wait), 1);
        assert!(started.elapsed() < wait);
    }

    #[test]
    fn wait_has_a_default_and_rejects_invalid_values() {
        let flags = |flag: &str| vec!["--minimized".to_owned(), flag.to_owned()];
        assert_eq!(gone_wait(&[]), Some(DEFAULT_GONE_WAIT));
        assert_eq!(gone_wait(&flags("--smoke-test")), Some(DEFAULT_GONE_WAIT));
        assert_eq!(
            gone_wait(&flags("--launcher-gone-wait-ms=0")),
            Some(Duration::ZERO)
        );
        assert_eq!(
            gone_wait(&flags("--launcher-gone-wait-ms=250")),
            Some(Duration::from_millis(250))
        );
        for invalid in ["", "-1", "abc", "4294967296"] {
            assert_eq!(
                gone_wait(&flags(&format!("--launcher-gone-wait-ms={invalid}"))),
                None
            );
        }
    }
}
