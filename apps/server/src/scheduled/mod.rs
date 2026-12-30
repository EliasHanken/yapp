//! Sending later (#165). A scheduled message is stored apart from the channel's messages,
//! keyed by its author: only they can list, change or cancel it ([`store`]), and nothing
//! of it reaches anyone else until it's due. Then the [`sender`] posts it through the
//! normal path ([`crate::messaging::post_in`]), checking the read and post rules again,
//! in the same transaction that takes it off the queue; if the rules refuse it, it stays
//! with the author marked failed. Every change goes to the author's own devices as
//! `scheduled.changed`.

mod http;
mod sender;
mod store;
mod told;

pub use http::{cancel_scheduled, edit_scheduled, list_scheduled, schedule_message};
pub use sender::{SEND_EVERY, spawn_sender};
pub(crate) use store::list;
pub use told::Told;
