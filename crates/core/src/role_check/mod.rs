//! Pre-tool-call check of a launched session's role.
//!
//! [`shell`] splits a command into the simple commands that would run, so [`policy`] matches only
//! those and lets quoted mentions pass. [`event`] records what a rule matched and counts the records.

pub mod event;
pub mod policy;
pub mod shell;
