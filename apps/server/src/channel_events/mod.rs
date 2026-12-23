//! Events in a channel (`events.v1`, docs/plans/2026-12-22-events.md). Not to be taken for
//! what bots are told of, which is an event too ([`crate::apps`]).
//!
//! An event belongs to the message it was posted with: that message's author made it, and
//! who sees it is the channel's business ([`crate::authz`]). It's read with the message
//! ([`event_column`] in `select_messages!`), so every place a message shows carries it, and
//! goes when the message does ([`before_message_goes`]).
//!
//! When it starts is kept as written, and the real moment worked out from that
//! ([`times`]), again whenever a zone's rules may have changed ([`upkeep`]). Making and
//! changing one is in [`making`], what people answer in [`answers`], and telling each of
//! them once before it starts in [`reminders`].
//!
//! Anything that changes an event, or an answer to it, holds its channel's row first, as
//! every change in a channel does. A reminder being told holds only itself.

mod answers;
pub mod http;
mod making;
mod reminders;
mod settings;
mod store;
mod times;
mod upkeep;

pub(crate) use making::{CheckedEvent, before_message_goes, create, lock_workspace, refuse_edit};
pub use reminders::tell_due;
pub use store::{Exported, attach_mine, for_export};
pub(crate) use store::{StoredEvent, event_column, still_belongs};
pub(crate) use upkeep::count_again;
pub use upkeep::{UPKEEP_EVERY, spawn_upkeep, tidy, work_out_again};
