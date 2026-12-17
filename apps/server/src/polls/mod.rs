//! Native polls (#161). A poll is part of a message: its question is the message's body,
//! its options and votes are stored beside it, and it is read with the message
//! ([`poll_column`] in `select_messages!`), so every place a message shows carries its
//! poll. Votes follow the message rules: whoever may post in the channel may vote
//! (`messaging::lock_for_change`), and a vote counts against the per-account limit.

mod http;
mod store;
mod votes;

pub use http::{add_vote, close_poll, edit_poll, poll_voters, remove_vote};
pub use store::{CheckedPoll, attach_mine};
pub(crate) use store::{StoredPoll, create, poll_column, revise};
pub use votes::{Changed, close, vote};
