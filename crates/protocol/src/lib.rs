//! YAPP wire protocol, version 1 (ADR-0007).
//!
//! JSON over HTTP under `/v1` and a WebSocket gateway at `/v1/gateway`. Clients ignore
//! unknown server frame types and unknown fields; the golden tests in `tests/golden`
//! freeze the serialized form.
//!
//! **The compatibility rule** (ADR-0007): every enum and tagged union a client decodes
//! from server output has an `Unknown` catch-all (`#[serde(other)]`), and every place
//! that reads one handles it (hide it, show it plainly, or skip it). A value a newer
//! server adds must never fail a whole response, frame or connection. Requests stay
//! strict: an enum field in a request is decoded with [`strict::known`], so the server
//! refuses what it doesn't know. `tests/newer_values.rs` holds one test per enum.

pub mod account;
pub mod agent_doing;
pub mod agent_offer;
pub mod agent_stops;
pub mod agent_tabs;
pub mod agents;
pub mod ai_tokens;
pub mod apps;
pub mod aside;
pub mod ask;
pub mod asks;
pub mod bot;
pub mod bot_gateway;
pub mod bot_storage;
pub mod bot_voice;
pub mod call_answers;
pub mod calls;
pub mod channel_access;
pub mod channel_bans;
pub mod channel_events;
pub mod chart;
pub mod company;
pub mod crash;
pub mod direct_calls;
pub mod dm_requests;
pub mod docs;
pub mod docs_comments;
pub mod docs_live;
pub mod docs_search;
pub mod doing;
pub mod events;
pub mod forum;
pub mod forward;
pub mod friends;
pub mod game_program;
pub mod game_seats;
pub mod game_tables;
pub mod games;
pub mod gateway;
pub mod http;
pub mod inbox;
pub mod interactions;
pub mod invite;
pub mod keys;
mod kinds;
pub mod lines;
pub mod link_cards;
pub mod live_lines;
pub mod look;
pub mod making;
pub mod official;
pub mod panels;
pub mod passkeys;
pub mod peace;
pub mod ping;
pub mod play_cards;
pub mod polls;
pub mod profile;
pub mod recovery;
pub mod reminders;
pub mod reports;
pub mod roles;
pub mod rooms;
pub mod scheduled;
pub mod sections;
pub mod share;
pub mod soundboard;
pub mod strict;
pub mod terminal;
pub mod thrown;
pub mod two_factor;
pub mod version;
pub mod videos;
pub mod voice_host;
pub mod voice_messages;
pub mod webhooks;
pub mod welcome;
pub mod widgets;
