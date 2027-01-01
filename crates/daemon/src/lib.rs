//! Composition services used by the daemon.

pub mod api;
pub mod api_calls;
pub mod approvals;
pub mod audit;
pub mod auth;
mod diagnostic;
pub mod events;
pub mod gate;
pub mod handoff;
pub mod handoff_budget;
pub mod organize;
pub mod organize_startup;
pub mod pairing;
mod product;
pub mod pty_client;
pub mod queue;
pub mod scheduler;
pub mod startup;
pub mod tool_launcher;
