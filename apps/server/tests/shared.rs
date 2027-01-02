//! The one copy of the helpers in support/, for all files of this program. A file with methods
//! of its own on `Ctx` puts a `Ctx` of its own around it (support/own.rs).
#![allow(dead_code)]

#[path = "support/agents.rs"]
pub mod agent_support;
#[path = "support/apps.rs"]
pub mod app_support;
#[path = "support/asks.rs"]
pub mod asking;
#[path = "support/authenticator.rs"]
pub mod authenticator;
#[path = "support/bot_gateway.rs"]
pub mod bot_gateway;
#[path = "support/doors.rs"]
pub mod doors;
#[path = "support/github.rs"]
pub mod github;
#[path = "support/hooks.rs"]
pub mod hooks;
#[path = "support/media.rs"]
pub mod media;
#[path = "support/peace.rs"]
pub mod peace;
#[path = "support/recordings.rs"]
pub mod recordings;
#[path = "support/roles.rs"]
pub mod roles;
#[path = "support/mod.rs"]
pub mod support;
#[path = "support/tree.rs"]
pub mod tree;
#[path = "support/voice.rs"]
pub mod voice;
