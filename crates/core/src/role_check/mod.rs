//! Pre-tool-call check of a launched session's role.
//!
//! [`shell`] splits a command into the simple commands that would run, so a later check can match
//! only those and let quoted mentions pass.

pub mod shell;
