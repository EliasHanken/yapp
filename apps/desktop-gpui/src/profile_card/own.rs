//! What only your own card has: how you're shown to others, where someone else's says how
//! they are, and your status under it ([`StatusLine`]).

use gpui::{
    AnyElement, Div, Entity, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{Presence, Status};

use super::head;
use super::status_line::StatusLine;
use super::{CardAction, OnAction};
use crate::segmented::{segmented, shape_segment};
use crate::status;
use crate::theme::Theme;

/// The status shapes' size.
const SHAPE: f32 = 10.0;

/// Your own card's part.
#[derive(Clone)]
pub struct Own {
    pub presence: Presence,
    /// You're connected: what you choose reaches the server.
    pub connected: bool,
    /// Your status in words, where there's something to show of it.
    pub status: Option<Entity<StatusLine>>,
}

/// Your name, @username and how you're shown, your picture beside them.
pub fn own_head(
    name: AnyElement,
    username: &str,
    own: &Own,
    picture: AnyElement,
    on: OnAction,
    t: &Theme,
) -> Div {
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(name)
        .child(head::handle(username, None, t))
        // Only as wide as it needs to be.
        .child(div().mt(px(11.0)).flex().child(show_me_as(own, on, t)));
    head::beside(words, picture)
}

/// The four ways to be shown, the chosen one with its word.
fn show_me_as(own: &Own, on: OnAction, t: &Theme) -> impl gpui::IntoElement + use<> {
    let connected = own.connected;
    let choices = Presence::ALL.into_iter().map(|presence| {
        let on = on.clone();
        let (label, chosen) = (status::choice_label(presence), presence == own.presence);
        // The shapes are cut out of what's behind them.
        let behind = if chosen {
            t.colors.bg
        } else {
            t.colors.sidebar
        };
        let shape = status::badge(shape(presence), SHAPE, behind, t);
        let hint = status::choice_hint(presence);
        shape_segment(label, shape, label, hint, chosen, t)
            .debug_selector(move || format!("show-me-{presence:?}"))
            .when(connected, |d| {
                d.on_click(move |click, window, cx| {
                    on(CardAction::ShowAs(presence), click, window, cx)
                })
            })
    });
    segmented("show-me-as", "Show me as", t)
        .max_w_full()
        .when(!connected, |d| d.opacity(0.5))
        .children(choices)
}

/// How someone who chose `presence` looks to others.
fn shape(presence: Presence) -> Status {
    match presence {
        Presence::Invisible => Status::Offline,
        presence => presence.shown(true),
    }
}
