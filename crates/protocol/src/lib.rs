//! YAPP wire protocol, version 1 (ADR-0007).
//!
//! JSON over HTTP under `/v1` and a WebSocket gateway at `/v1/gateway`. Clients ignore
//! unknown server frame types and unknown fields; the golden tests in `tests/golden`
//! freeze the serialized form.

pub mod apps;
pub mod bot;
pub mod bot_gateway;
pub mod events;
pub mod gateway;
pub mod http;
pub mod interactions;
pub mod invite;
pub mod polls;
pub mod scheduled;
pub mod share;
pub mod version;
pub mod widgets;
