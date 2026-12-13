//! Portable YAPP client core (ADR-0005).
//!
//! Owns the local SQLite cache and outbox, the HTTP and gateway connections, and the
//! sync engine. UIs consume typed state and commands from here and never touch the
//! wire protocol or storage directly.

pub mod cache;
pub mod error;
pub mod paths;

pub use error::ClientError;
