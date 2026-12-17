//! YAPP application server: a modular monolith (ADR-0002).
//!
//! Every query, command and subscription is authorized here, on the server
//! (see `authz`). A resource the caller may not see is reported as not found.

pub mod app;
pub mod apps;
pub mod attachments;
pub mod auth;
pub mod authz;
pub mod blocks;
pub mod calls;
pub mod channel_members;
pub mod channel_settings;
pub mod chat;
pub mod client_addr;
pub mod config;
pub mod custom_emoji;
pub mod db;
pub mod direct;
pub mod error;
pub mod features;
pub mod forums;
pub mod frames;
pub mod gateway;
pub mod gifs;
pub mod http;
pub mod hub;
pub mod invites;
pub mod limits;
pub mod media;
pub mod messaging;
pub mod moderation;
pub mod mutes;
pub mod pins;
pub mod polls;
pub mod ports;
pub mod presence;
pub mod profiles;
pub mod reactions;
pub mod reading;
pub mod saved;
pub mod scheduled;
pub mod search;
pub mod seed;
pub mod server_keys;
pub mod sign_up_ceiling;
pub mod stickers;
pub mod storage;
#[cfg(feature = "testing")]
pub mod testing;
pub mod thread_follows;
pub mod threads;
pub mod tls;
pub mod typing;
pub mod version;
pub mod voice;
pub mod workspaces;
