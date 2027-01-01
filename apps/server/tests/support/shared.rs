//! The one copy of the helpers in this folder, for all files of this program. A file with methods
//! of its own on `Ctx` puts a `Ctx` of its own around it (own.rs).
#![allow(dead_code)]

#[path = "agents.rs"]
pub mod agent_support;
#[path = "apps.rs"]
pub mod app_support;
#[path = "authenticator.rs"]
pub mod authenticator;
#[path = "bot_gateway.rs"]
pub mod bot_gateway;
#[path = "doors.rs"]
pub mod doors;
#[path = "github.rs"]
pub mod github;
#[path = "hooks.rs"]
pub mod hooks;
#[path = "media.rs"]
pub mod media;
#[path = "peace.rs"]
pub mod peace;
#[path = "recordings.rs"]
pub mod recordings;
#[path = "roles.rs"]
pub mod roles;
#[path = "mod.rs"]
pub mod support;
#[path = "tree.rs"]
pub mod tree;
#[path = "voice.rs"]
pub mod voice;
