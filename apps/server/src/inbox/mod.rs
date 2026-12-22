//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md): the messages that need
//! someone, the same on all their devices. Mentions and replies are written down when the
//! message is ([`written`]), as a pointer without any text: a device that was away finds
//! them without searching its channels. What has a list of its own (requests, reminders,
//! threads, unread conversations, reports) isn't kept here a second time: apps show it
//! beside these.
//!
//! Who may see an item is asked when the list is read ([`store`]), by the same rule as
//! everywhere ([`crate::authz`]): someone who lost a channel since sees nothing of it.
//! A list is its owner's alone. Time-outs and lockdowns don't touch it: reading it says
//! nothing to anyone.

mod http;
mod store;
mod written;

pub use http::list_inbox;
pub(crate) use store::for_export;
pub(crate) use written::{after_delete, after_edit, after_post};
