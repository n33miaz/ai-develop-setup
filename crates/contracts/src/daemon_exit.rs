//! Exit code of the daemon that the launcher tells apart from a crash.

/// The terminal host does not answer yet. Says nothing about the daemon, so it is worth retrying.
pub const HOST_UNAVAILABLE: u8 = 75;
