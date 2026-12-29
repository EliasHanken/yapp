//! Activity (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md): the messages that need
//! someone, the same on all their devices. Mentions and replies are written down when the
//! message is ([`written`]), as a pointer without any text: a device that was away finds
//! them without searching its channels. What has a list of its own (requests, reminders,
//! threads, unread conversations, reports) isn't kept here a second time: apps show it
//! beside these.
//!
//! Who may see an item is asked when the list is read ([`store`]), by the same rule as
//! everywhere ([`crate::authz`]): someone who lost a channel since sees nothing of it.
//! A list is its owner's alone. Time-outs and lockdowns don't touch it: reading it, or
//! finishing something in it, says nothing to anyone.
//!
//! An item is finished by its owner, by their answer, or in time by the daily [`sweep()`].
//! Every change goes to the owner's devices as `inbox.changed`, which they answer by
//! reading the list again.

mod http;
mod store;
mod sweep;
mod written;

use yapp_domain::UserId;
use yapp_protocol::gateway::ServerFrame;

use crate::app::AppState;
use crate::hub::Audience;

pub use http::{list_inbox, set_inbox_done};
pub(crate) use store::for_export;
pub(crate) use sweep::spawn_sweeper;
pub use sweep::sweep;
pub(crate) use written::{
    EventNews, Texts, after_answer, after_delete, after_edit, after_post, before_channel_goes,
    event_news, needed_by, unfinished_cancelling,
};

/// How many days an item may need someone before the sweep finishes it for them. The
/// founder decides (question 3 of the plan): 90, or never by leaving that step out of
/// [`sweep()`], change nothing else.
pub const OPEN_DAYS: i32 = 30;

/// How many days a finished item is kept.
pub const DONE_DAYS: i32 = 30;

/// How many days an item put back is left before the sweep may finish it again, however
/// old it is.
pub const PUT_BACK_DAYS: i32 = 7;

/// The most items that may need one person: the sweep finishes the oldest beyond it.
pub const MAX_OPEN: i64 = 500;

/// How many of those one author's messages keep once there are more: theirs beyond it
/// make room first, so one busy person pushes out nobody else's.
pub const MAX_OPEN_BY_ONE: i64 = 100;

/// Tell each of `owners`' devices that speak Activity that their list changed. The frame
/// says nothing else: each device reads the list as its app may be sent it.
pub(crate) fn announce(state: &AppState, owners: &[UserId]) {
    for owner in owners {
        state
            .hub
            .send_to_user_as(*owner, &ServerFrame::InboxChanged, Audience::Inbox);
    }
}
