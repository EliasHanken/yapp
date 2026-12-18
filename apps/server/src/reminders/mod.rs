//! Remind me (`reminders.v1`, beta slice 9). A reminder is one person's, about one
//! message, kept here so it comes due at its time even with every app closed. Only its
//! owner can set, list or clear it ([`store`]); nothing of it reaches anyone else. The
//! scheduled messages' loop also brings reminders due ([`due`]): one at its time either
//! becomes due, once, or is dropped if its owner can't read the message any more or
//! "only if nobody replies" found a reply. Every change goes to the owner's devices as
//! `reminders.changed`, which they answer by reading the list again ([`http`]).

mod due;
mod http;
mod store;

pub use due::bring_due;
pub use http::{clear_reminder, list_reminders, set_reminder};
pub(crate) use store::list;
