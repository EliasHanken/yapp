//! Catch up: what's unread, one conversation at a time (idea 19). A button you choose,
//! never how the app opens. Each is the channel itself, at its first new message, with a
//! strip over it: Done (E), Reply (R), Later (L), Mute (M), and Space reads on. Until
//! you're done with one it stays unread, however far you read; Later leaves it so. After a
//! reply the caret stays in the message box, and Escape goes back to the strip. Before the
//! end it looks again at what came meanwhile; then it says so, and that's that: no streaks
//! and no scores.
//!
//! `catching_up.rs` is the other half: reading on in a channel you opened yourself.

mod deck;
#[cfg(test)]
mod shell_tests;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, InteractiveElement as _, IntoElement as _,
    KeyBinding, KeyDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div, px,
};
use yapp_domain::{ChannelId, Seq};

use crate::channel_menu::MuteFor;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::small_moves::dealing;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};
use crate::ui::empty_state::{empty_state, moves_row};
use crate::ui::icon_button::IconButton;
use deck::{Deck, Stands, Waiting, order};

actions!(
    yapp_catch_up,
    [
        /// A screen further.
        ReadOn,
        /// A screen back.
        ReadBack
    ]
);

const CONTEXT: &str = "CatchUp";

/// How many read messages show above the first new one, to know what it's about.
pub(crate) const BEFORE: usize = 2;

/// How much of a screen Space moves on.
const A_SCREEN: f32 = 0.85;

pub(crate) fn bind_keys(cx: &mut App) {
    let here = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", ReadOn, here),
        KeyBinding::new("pagedown", ReadOn, here),
        KeyBinding::new("shift-space", ReadBack, here),
        KeyBinding::new("pageup", ReadBack, here),
    ]);
}

/// Where Catch up stands in the shell.
pub(crate) struct CatchUp {
    deck: Option<Deck>,
    /// The strip's, or the end's: E, R, L and M are its.
    focus: FocusHandle,
}

impl CatchUp {
    pub(crate) fn new(cx: &mut App) -> Self {
        CatchUp {
            deck: None,
            focus: cx.focus_handle(),
        }
    }
}

impl Shell {
    fn unread_in_order(&self) -> Vec<ChannelId> {
        let channels = (self.workspaces.iter()).flat_map(|w| &w.channels).map(|c| {
            let waiting = Waiting {
                channel: c.id,
                unread: c.unread,
                yours: c.mentions > 0,
                muted: c.muted,
            };
            (waiting, c.mentions > 0)
        });
        let directs = self.directs.iter().map(|d| {
            let waiting = Waiting {
                channel: d.id,
                unread: d.unread,
                yours: true,
                muted: d.muted,
            };
            (waiting, false)
        });
        order(directs.chain(channels))
    }

    /// Begin.
    pub(crate) fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Deck::new(self.unread_in_order(), self.channel) {
            Some(deck) => self.deal(deck, window, cx),
            None => self.show_toast("Nothing new to catch up on", None, cx),
        }
    }

    /// Put `deck`'s next conversation in front of you, or the end.
    fn deal(&mut self, deck: Deck, window: &mut Window, cx: &mut Context<Self>) {
        let current = deck.current();
        self.catch_up.deck = Some(deck);
        if let Some(channel) = current {
            self.select_channel(channel, cx);
            self.go_to_first_new(false, window, cx);
        }
        window.focus(&self.catch_up.focus, cx);
        cx.notify();
    }

    /// Whether `channel` is the one dealt: then it stays unread until you say.
    pub(crate) fn is_dealt(&self, channel: ChannelId) -> bool {
        let deck = self.catch_up.deck.as_ref();
        deck.is_some_and(|deck| deck.current() == Some(channel))
    }

    /// Whether the last one is done and it says so, in the main area.
    pub(crate) fn caught_up(&self) -> bool {
        (self.catch_up.deck.as_ref()).is_some_and(|deck| deck.finished())
    }

    /// Whether you're catching up, and no page lies over it.
    pub(crate) fn catching_up_in_view(&self) -> bool {
        self.catch_up.deck.is_some() && (self.caught_up() || !self.page_open())
    }

    /// `channel` opens: chosen by you, not dealt, it ends Catch up.
    pub(crate) fn deck_follows(&mut self, channel: ChannelId) {
        if !self.is_dealt(channel) {
            self.catch_up.deck = None;
        }
    }

    /// The end goes when a page or a channel comes.
    pub(crate) fn close_caught_up(&mut self) {
        if self.caught_up() {
            self.catch_up.deck = None;
        }
    }

    /// Leave this one, which `stood` so before you did anything with it, and deal the next
    /// that's still unread.
    fn deal_next(&mut self, stood: Stands, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut deck) = self.catch_up.deck.take() {
            deck.next(stood, |channel| self.still_unread(channel));
            if deck.finished() {
                deck.deal_too(self.news(&deck));
            }
            self.deal(deck, window, cx);
        }
    }

    /// From the end, on with what came meanwhile, if anything did.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut deck) = self.catch_up.deck.take() {
            deck.deal_too(self.news(&deck));
            self.deal(deck, window, cx);
        }
    }

    /// What's unread and wasn't dealt, or has more since it was.
    fn news(&self, deck: &Deck) -> Vec<ChannelId> {
        let unread = self.unread_in_order().into_iter();
        unread
            .filter(|&channel| deck.is_news(channel, self.stands(channel)))
            .collect()
    }

    /// Both as they are now, which the sidebar may be a moment behind. The mark is read
    /// first: should it move in between, what's unread has moved too.
    fn stands(&self, channel: ChannelId) -> Stands {
        let read = self.client.read_up_to(channel).unwrap_or(Seq::ZERO);
        let unread = self.client.unread(channel).unwrap_or(0);
        Stands { read, unread }
    }

    fn dealt(&self) -> Option<ChannelId> {
        self.catch_up.deck.as_ref()?.current()
    }

    fn done_with_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.dealt() else {
            return;
        };
        let stood = self.stands(channel);
        self.kept_unread = None;
        self.mark_channel_read(channel, cx);
        self.deal_next(stood, window, cx);
    }

    fn later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.dealt() else {
            return;
        };
        let stood = self.stands(channel);
        // Having answered, you've read it: there's nothing left to come back to.
        if let Some(deck) = self.catch_up.deck.as_mut().filter(|_| stood.unread > 0) {
            deck.put_by();
        }
        self.deal_next(stood, window, cx);
    }

    /// Mute it until unmuted; a toast offers Undo.
    fn mute_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(channel) = self.dealt() {
            let stood = self.stands(channel);
            self.mute_channel(channel, MuteFor::Unmuted, cx);
            self.deal_next(stood, window, cx);
        }
    }

    /// The strip's letters. Not actions: those don't tell a key held down from one pressed,
    /// and E held down would be done with one conversation after another.
    fn strip_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let does: fn(&mut Self, &mut Window, &mut Context<Self>) = match &*ev.keystroke.key {
            "e" => Self::done_with_it,
            "r" => |this, window, cx| this.focus_composer(window, cx),
            "l" => Self::later,
            "m" => Self::mute_it,
            _ => return,
        };
        if ev.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        if !ev.is_held {
            does(self, window, cx);
        }
    }

    /// Escape: from the message box to the strip, from there out, staying where you are.
    /// From the end, back to where you began.
    pub(crate) fn leave_catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.caught_up() {
            return self.back_to_where_it_began(window, cx);
        }
        if !self.catch_up.focus.contains_focused(window, cx) {
            window.focus(&self.catch_up.focus, cx);
            return;
        }
        // From here it's read as any channel you're in.
        self.catch_up.deck = None;
        self.kept_unread = None;
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn back_to_where_it_began(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let began = self.catch_up.deck.take().and_then(|deck| deck.began);
        if let Some(channel) = began.filter(|&began| self.known_channels().any(|c| c == began)) {
            self.select_channel(channel, cx);
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Move `screens` through the messages. With a button of the strip in hand, Space is
    /// that button's.
    fn read_on(&mut self, screens: f32, window: &Window, cx: &mut Context<Self>) {
        if !self.catch_up.focus.is_focused(window) {
            return cx.propagate();
        }
        if let Some(list) = &self.list {
            let screen = list.state.viewport_bounds().size.height;
            list.state.scroll_by(screen * (A_SCREEN * screens));
            cx.notify();
        }
    }

    /// Over the messages: which one this is, and what to do with it.
    pub(crate) fn render_catch_up(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let channel = self.dealt()?;
        let (at, of) = self.catch_up.deck.as_ref()?.place();
        let place = format!("Catch up, {at} of {of}");
        let about = format!("{}, {}", self.muted_name(channel), self.news_since(channel));
        let keyed = |id, label: &'static str, key: &'static str, main: bool| {
            let button = match main {
                true => secondary_button(id, label, &t),
                false => ghost_button(id, label, &t),
            };
            button.aria_label(label).child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(key),
            )
        };
        let buttons: [Stateful<Div>; 4] = [
            keyed("catch-up-done", "Done", "E", true)
                .on_click(cx.listener(|this, _, window, cx| this.done_with_it(window, cx))),
            keyed("catch-up-reply", "Reply", "R", false)
                .on_click(cx.listener(|this, _, window, cx| this.focus_composer(window, cx))),
            keyed("catch-up-later", "Later", "L", false)
                .on_click(cx.listener(|this, _, window, cx| this.later(window, cx))),
            keyed("catch-up-mute", "Mute", "M", false)
                .on_click(cx.listener(|this, _, window, cx| this.mute_it(window, cx))),
        ];
        let leave = IconButton::new("catch-up-leave", Icon::Close, "Stop catching up (Esc)")
            .build(&t)
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.catch_up.focus, cx);
                this.leave_catch_up(window, cx)
            }));
        Some(
            div()
                .id("catch-up")
                .debug_selector(|| "catch-up".to_owned())
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{place}: {about}")))
                .aria_description("E done, R reply, L later, M mute, Space reads on")
                .key_context(CONTEXT)
                .track_focus(&self.catch_up.focus)
                .on_key_down(cx.listener(Self::strip_key))
                .on_action(
                    cx.listener(|this, _: &ReadOn, window, cx| this.read_on(1.0, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ReadBack, window, cx| this.read_on(-1.0, window, cx)),
                )
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.panel)
                .border_b_1()
                .border_color(c.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(Theme::space(2))
                        .child(dealing(
                            div()
                                .min_w(px(180.0))
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.muted)
                                        .child(place),
                                )
                                .child(div().truncate().child(about)),
                            channel,
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(Theme::space(1))
                                .children(buttons),
                        ),
                )
                .child(leave)
                .into_any_element(),
        )
    }

    fn still_unread(&self, channel: ChannelId) -> bool {
        self.unread_of(channel) > 0
    }

    /// The end, in the main area.
    pub(crate) fn render_caught_up(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let deck = self.catch_up.deck.as_ref().filter(|deck| deck.finished())?;
        if !self.news(deck).is_empty() {
            return Some(self.render_something_new(cx));
        }
        let left = match deck.left(|channel| self.still_unread(channel)) {
            0 => None,
            1 => Some("One waits for later, as unread as it was.".to_owned()),
            n => Some(format!("{n} wait for later, as unread as they were.")),
        };
        let back = primary_button("caught-up-back", "Back to where you were", true, &t)
            .on_click(cx.listener(|this, _, window, cx| this.back_to_where_it_began(window, cx)));
        let again = left.is_some().then(|| {
            secondary_button("caught-up-again", "Look at those now", &t).on_click(cx.listener(
                |this, _, window, cx| {
                    let deck = this.catch_up.deck.take();
                    let again = deck.and_then(|d| d.again(|c| this.still_unread(c)));
                    if let Some(deck) = again {
                        this.deal(deck, window, cx);
                    }
                },
            ))
        });
        let says = SharedString::from(match &left {
            Some(left) => format!("All caught up. {} {left}", deck.ending()),
            None => format!("All caught up. {}", deck.ending()),
        });
        Some(
            div()
                .id("caught-up")
                .role(Role::Status)
                .aria_label(says)
                .track_focus(&self.catch_up.focus)
                .size_full()
                .flex()
                .child(
                    empty_state(Icon::Check, "All caught up", Some(deck.ending().into()), &t)
                        .when_some(left, |d, left| {
                            d.child(
                                div()
                                    .text_size(px(t.size.small))
                                    .text_color(t.colors.muted)
                                    .child(left),
                            )
                        })
                        .children(moves_row([back].into_iter().chain(again))),
                )
                .into_any_element(),
        )
    }

    /// Where the end was, once more came in: it isn't all any more.
    fn render_something_new(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        const TITLE: &str = "Something new came in";
        let go_on = primary_button("caught-up-go-on", "Go on", true, &t)
            .on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx)));
        let back = secondary_button("caught-up-back", "Back to where you were", &t)
            .on_click(cx.listener(|this, _, window, cx| this.back_to_where_it_began(window, cx)));
        div()
            .id("caught-up")
            .role(Role::Status)
            .aria_label(format!("{TITLE}."))
            .track_focus(&self.catch_up.focus)
            .size_full()
            .flex()
            .child(
                empty_state(Icon::NewMessage, TITLE, None, &t).children(moves_row([go_on, back])),
            )
            .into_any_element()
    }
}
