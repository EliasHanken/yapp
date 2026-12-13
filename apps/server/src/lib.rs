//! YAPP application server: a modular monolith (ADR-0002).
//!
//! Every query, command and subscription is authorized here, on the server
//! (see `authz`). A resource the caller may not see is reported as not found.

pub mod authz;
pub mod db;
pub mod error;
pub mod messaging;
#[cfg(feature = "testing")]
pub mod testing;
