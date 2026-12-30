//! Your place (docs/plans/2026-12-29-for-you.md): what's yours and no community's, behind your
//! picture at the top of the rail. It has a sidebar of its own, with what waits for you, your
//! friends and your messages. A community's sidebar has only what's the community's.
//!
//! You're in it from when you open it, or a conversation does, until a channel or a page of a
//! community has the window ([`Shell::settle_your_place`]). Whoever had these things in the
//! community's sidebar is told once where they are ([`hint`]). Which conversations are listed is `few.rs`'s.

mod few;
mod hint;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Pixels, Point, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div, point,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::DirectView;
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, Presence};
use yapp_protocol::friends::FriendDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::profile::StatusTextDto;

use crate::activity::FOR_YOU;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::person_menu::MenuPlace;
use crate::rail::{AROUND, ringed};
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::status;
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::avatar::Badge;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::ShowMenu;
use crate::ui::pill;
use crate::ui::row::Row;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::{heading_button, section_label};
use crate::ui::shortcut;
use crate::ui::tooltip::Tooltip;
use crate::unread::badge;

actions!(yapp_your_place, [OpenYourPlace]);

/// How many more of your conversations All messages shows at a time.
const MORE: usize = 50;

/// What a screen reader says for Search, with the key as this system names it.
pub(crate) fn search_says() -> String {
    format!("Search ({})", shortcut::spoken(keys::SEARCH.shown()))
}

/// Your status on your picture in the rail, which has the number too.
const SMALL: Badge = Badge {
    dot: 10.0,
    ring: 2.0,
};

pub(crate) struct YourPlace {
    /// It has the sidebar.
    open: bool,
    hint: hint::Hint,
    /// Where it ends in the window, as last drawn.
    hint_ends: Rc<Cell<Pixels>>,
    /// Where it's noted that the hint was shown.
    told: hint::Told,
    /// Every conversation, who talked last first, as of when it was read.
    lately: Vec<ChannelId>,
    /// Somebody has written, or there are others, since.
    lately_is_old: bool,
    /// The conversations you pinned, on this device.
    pinned: Vec<ChannelId>,
    /// What the sidebar lists, as at the last draw.
    few: few::Few,
    /// Those in it with new messages.
    new: Vec<ChannelId>,
    /// The open conversation, and whether it had new messages as you opened it: it stays with
    /// those until you go on, so it doesn't move away under you.
    reading: Option<(ChannelId, bool)>,
    /// You went where there's no channel to show: none opens by itself anywhere else.
    without_channel: bool,
    /// How many of the others All messages shows; none while it's folded.
    unfolded: usize,
}

impl YourPlace {
    pub(crate) fn new(client: &ClientHandle, fixture: bool) -> Self {
        let told = hint::Told::on_this_device();
        YourPlace {
            open: false,
            // Tests don't have it over what they press, but for its own.
            hint: match fixture || cfg!(test) {
                true => hint::Hint::Over,
                false => hint::Hint::of(&told),
            },
            hint_ends: Rc::default(),
            told,
            lately: Vec::new(),
            lately_is_old: true,
            pinned: match fixture {
                true => Vec::new(),
                false => client.pinned_conversations(),
            },
            few: Default::default(),
            new: Vec::new(),
            reading: None,
            without_channel: false,
            unfolded: 0,
        }
    }

    /// Somebody wrote in one of your conversations, or there are others now.
    pub(crate) fn talked(&mut self) {
        self.lately_is_old = true;
    }

    /// These talked, in this order, without the cache having them.
    #[cfg(test)]
    pub(crate) fn pretend_lately(&mut self, lately: Vec<ChannelId>) {
        self.lately = lately;
        self.lately_is_old = false;
    }

    /// A channel is open.
    pub(crate) fn has_channel(&mut self) {
        self.without_channel = false;
    }

    pub(crate) fn leave(&mut self) {
        self.open = false;
    }
}

/// `name` as a screen reader hears it, with what's `more`; `open` if that's on screen.
fn said(name: &str, open: bool, more: Option<String>) -> SharedString {
    let open = open.then(|| "open".to_owned());
    let parts = [Some(name.to_owned()), open, more];
    parts
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
        .into()
}

impl Shell {
    /// Whether the sidebar is your place's.
    pub(crate) fn in_your_place(&self) -> bool {
        self.yours.open
    }

    /// Go to your place, which opens on what waits for you.
    pub(crate) fn open_your_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The settings are a page, which this leaves.
        if self.has_dialog() || self.covered_besides_dialogs() || self.fixture {
            return cx.propagate();
        }
        self.leave_settings_then(window, cx, |this, window, cx| {
            this.go_to_your_place(window, cx)
        });
    }

    fn go_to_your_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.enter_your_place();
        if self.client.server_has_inbox() {
            self.open_activity(window, cx);
        } else if self.friends_shown {
            self.open_friends(window, cx);
        } else {
            self.settle_conversations();
            match self.yours.few.listed.first().copied() {
                Some(latest) => {
                    self.go_and_write(window, cx, move |s, cx| s.go_and_read(latest, cx))
                }
                // An older server, and nobody yet: Settings and New message are here still.
                None => self.show_no_channel(cx),
            }
        }
        // Over the page, it's there for you to choose in.
        self.sidebar.stays();
        if self.sidebar.is_over() {
            window.focus(&self.rail.yours, cx);
        }
        cx.notify();
    }

    /// The sidebar is your place's from now on, for the page that opens in it.
    pub(crate) fn enter_your_place(&mut self) {
        if !self.yours.open {
            self.yours.unfolded = 0;
        }
        self.yours.open = true;
    }

    /// Before each draw: you've left it once a channel or a page of a community has the
    /// window. And what its sidebar lists.
    pub(crate) fn settle_your_place(&mut self) {
        let of_a_community = |channel| !self.directs.iter().any(|d| d.id == channel);
        // Beside For you, or in its place in a small window, you're in your place still.
        let on_screen = (self.channel).filter(|_| !self.page_open() && !self.in_for_you());
        let left = self.docs_open() || self.events_open() || on_screen.is_some_and(of_a_community);
        // Without a community there's nowhere else to be.
        let nowhere = self.workspaces.is_empty()
            && !self.fixture
            && self.client.connection() == ConnectionState::Online;
        if left {
            self.yours.leave();
        } else if on_screen.is_some() || nowhere {
            self.enter_your_place();
        }
        self.settle_hint();
        if self.yours.open {
            self.settle_conversations();
        }
    }

    fn settle_conversations(&mut self) {
        if std::mem::take(&mut self.yours.lately_is_old) {
            match self.client.directs_lately() {
                Ok(lately) => self.yours.lately = lately,
                Err(e) => log::warn!("reading who you talked with last: {e}"),
            }
        }
        let open = self.channel.filter(|_| !self.page_open());
        if self.yours.reading.map(|(channel, _)| channel) != open {
            let new = |channel: ChannelId| self.yours.new.contains(&channel);
            self.yours.reading = open.map(|channel| (channel, new(channel)));
        }
        let mut new: Vec<ChannelId> = (self.directs.iter())
            .filter(|d| d.unread > 0 && !d.muted)
            .map(|d| d.id)
            .collect();
        if let Some((channel, true)) = self.yours.reading {
            new.push(channel);
        }
        let YourPlace { lately, pinned, .. } = &self.yours;
        self.yours.few = few::few(lately, pinned, |one| new.contains(&one), open);
        self.yours.new = new;
    }

    /// The conversations its sidebar shows, top to bottom: ⌥↑ and ⌥↓ walk these.
    pub(crate) fn conversation_rows(&self) -> Vec<ChannelId> {
        let few = &self.yours.few;
        let others = few.others.iter().take(self.yours.unfolded);
        few.listed.iter().chain(others).copied().collect()
    }

    /// Every one of them, shown or not.
    pub(crate) fn conversations_as_listed(&self) -> Vec<&DirectView> {
        let few = &self.yours.few;
        let all = few.listed.iter().chain(&few.others);
        all.filter_map(|id| self.directs.iter().find(|d| d.id == *id))
            .collect()
    }

    /// Whether a conversation's menu offers to pin it (`true`) or to let it go again: in your
    /// place, where the order shows.
    pub(crate) fn offers_pin(&self, channel: ChannelId) -> Option<bool> {
        (self.yours.open).then(|| !self.yours.pinned.contains(&channel))
    }

    /// ⋯ on the row of `channel`, a conversation: its menu, `person`'s if that's who it's with.
    pub(crate) fn render_conversation_more(
        &self,
        channel: ChannelId,
        person: Option<UserDto>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        IconButton::new("conversation-more", Icon::More, "More")
            .build(&self.theme)
            .debug_selector(|| "conversation-more".into())
            // Not also a press on the row.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                cx.stop_propagation();
                match &person {
                    Some(person) => {
                        let place = MenuPlace::Conversation(channel);
                        this.person_more(person.clone(), place, click, window, cx)
                    }
                    None => this.channel_more(channel, click, window, cx),
                }
            }))
            .into_any_element()
    }

    pub(crate) fn pin_conversation(
        &mut self,
        channel: ChannelId,
        pin: bool,
        cx: &mut Context<Self>,
    ) {
        self.yours.pinned.retain(|one| *one != channel);
        if pin {
            self.yours.pinned.push(channel);
        }
        if let Err(e) = self.client.keep_pinned_conversations(&self.yours.pinned) {
            log::warn!("keeping the conversations you pinned: {e}");
        }
        cx.notify();
    }

    fn unfold_messages(&mut self, cx: &mut Context<Self>) {
        self.yours.unfolded = match self.yours.unfolded {
            0 => MORE,
            _ => 0,
        };
        cx.notify();
    }

    fn show_more_messages(&mut self, cx: &mut Context<Self>) {
        self.yours.unfolded += MORE;
        cx.notify();
    }

    /// Where your card hangs from at the top left: under your name while that's there, or
    /// beside your picture.
    fn your_card_from(&self, name: bool) -> Point<Pixels> {
        let layout = self.theme.layout;
        let left = px(layout.rail_width) + Theme::space(2);
        match name {
            true => point(left, px(layout.header_height)),
            false => point(left, px(0.0)),
        }
    }

    /// Where your card opens by itself: under your name if that's drawn, or beside your picture.
    pub(crate) fn your_card_at_the_top(&self) -> Point<Pixels> {
        self.your_card_from(self.yours.open && self.sidebar_is() != Sits::Away)
    }

    /// Whether something waits in your place that the number on your picture doesn't say: a
    /// group's messages, a friend who waves, a new version, and without For you's list also
    /// what that would count.
    pub(crate) fn waits_without_number(&self, cx: &App) -> bool {
        let friends = &self.friend_lists.friends;
        let waves = |f: &FriendDto| self.client.wave_with(f.user.id) == Wave::Theirs;
        let uncounted = || {
            self.directs.iter().any(|d| d.unread > 0 && !d.muted)
                || self.requests_waiting() + self.friend_requests_waiting() > 0
                || (self.offers_follows() && self.followed.threads_with_unread() > 0)
                || (self.offers_reminders() && self.reminders_due() > 0)
        };
        self.more_than_the_number().unwrap_or_else(uncounted)
            || (self.friends_shown && friends.iter().any(waves))
            || crate::updates::dot(cx)
    }

    /// No channel on screen, and none chosen for you. What you were writing waits in the one
    /// you leave, as it does when you go to another.
    pub(crate) fn show_no_channel(&mut self, cx: &mut Context<Self>) {
        self.close_pages(cx);
        self.leave_place(cx);
        self.keep_place();
        if let Some(channel) = self.channel {
            // An edit waits already, since `leave_place`.
            self.put_writing_away(channel, cx);
        }
        self.yours.without_channel = true;
        self.channel = None;
        self.list = None;
        self.forum = None;
        self.found = None;
        self.gone = None;
    }

    /// The channel to open by itself while none is, now that the lists have changed: where you
    /// left off. In a community that had none, only one of its own, and none in your place.
    pub(crate) fn channel_by_itself(&self) -> Option<(usize, ChannelId)> {
        if !self.yours.without_channel {
            return self.initial_channel();
        }
        let here = (!self.yours.open).then_some(self.ws_ix)?;
        Some((here, self.channel_left_in(here)?))
    }

    fn your_name_clicked(
        &mut self,
        press: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (me, at) = (self.client.user(), self.your_card_from(true));
        let pressed = crate::popover::pressed_at(press);
        self.toggle_card_under_your_name(me, at, pressed, window, cx);
    }
}

/// How it's drawn.
impl Shell {
    /// Your picture at the top of the rail, with how much waits for you: the way to your place.
    pub(crate) fn render_your_picture(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let size = t.layout.rail_tile;
        let me = self.client.user();
        let shown = self.shown_status();
        let number = match self.client.server_has_inbox() {
            true => self.activity.number,
            false => 0,
        };
        let mut words = vec![status::label(shown).to_lowercase()];
        let more = self.waits_without_number(cx);
        words.extend((number > 0).then(|| format!("{number} waiting for you")));
        words.extend(more.then(|| "something new".to_owned()));
        let name = format!("{}, {}", me.display_name, words.join(", "));
        let picture = self.render_avatar(&me, size, cx);
        let picture = status::with_badge(picture, size, shown, SMALL, c.rail, &t);
        let count = badge(number).map(|number| {
            pill::count(number, pill::Count::Mentions, &t)
                .debug_selector(|| "your-number".into())
                .min_w(px(20.0))
                .px(px(4.0))
                .line_height(px(16.0))
                .border_2()
                .border_color(c.rail)
                .absolute()
                // Over the corner, as far out as the rail goes: not over your face.
                .top(px(-5.0))
                .right(px(-7.0))
        });
        let dot = more.then(|| {
            div()
                .debug_selector(|| "your-dot".into())
                .absolute()
                .top(px(-3.0))
                .right(px(-3.0))
                .p(px(2.0))
                .rounded_full()
                .bg(c.rail)
                .child(crate::updates::quiet_dot(&t))
        });
        let beside = self.your_card_from(false);
        let picture = ringed(div().id("your-picture"), size, self.yours.open, &t)
            .debug_selector(|| "your-picture".into())
            .role(Role::Button)
            .aria_label(said("Your place", self.yours.open, Some(name)))
            .track_focus(&self.rail.yours)
            .tooltip(Tooltip::with_keys(
                "Your place",
                Some(keys::YOUR_PLACE.shown()),
                t,
            ))
            .on_click(cx.listener(|this, _, window, cx| this.open_your_place(window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let me = this.client.user();
                    let pressed = Some(press.position);
                    this.toggle_card_under_your_name(me, beside, pressed, window, cx);
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                let me = this.client.user();
                this.toggle_card_under_your_name(me, beside, None, window, cx);
            }))
            .child(picture);
        // Beside it, or the ring would go over the number.
        div()
            .flex_none()
            .relative()
            .child(picture)
            .children(count)
            .children(dot)
            .into_any_element()
    }

    /// The line between your picture and the communities.
    pub(crate) fn render_line_under_your_picture(&self) -> AnyElement {
        let t = self.theme;
        div()
            .flex_none()
            .w(px(t.layout.rail_tile - 2.0 * AROUND - 4.0))
            .h(px(1.0))
            .bg(t.colors.line)
            .into_any_element()
    }

    /// The sidebar of your place.
    pub(crate) fn render_your_sidebar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        self.lit_faces.begin();
        let update_notice = self.render_update_notice(window, cx);
        let call = self.render_your_call(window, cx);
        let sentence = self.my_sentence();
        let ends = sentence.as_ref().and_then(|s| s.clear_at);
        self.my_sentence_ends.follow(ends, cx);
        let sentence = sentence.map(|s| Sentence::line_of(&s, OffsetDateTime::now_utc()));
        let messages = self.render_your_messages(cx);
        let header = div()
            .h(px(t.layout.header_height))
            .flex_none()
            .flex()
            .items_center()
            .px(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .gap(Theme::space(1))
            .child(self.render_your_name(sentence, cx))
            .child(self.render_sidebar_button(cx));
        let settings = div()
            .flex_none()
            .p(Theme::space(2))
            .border_t_1()
            .border_color(c.line)
            .child(self.render_your_settings(cx));
        div()
            .id("your-place")
            .debug_selector(|| "your-place".into())
            .role(Role::Navigation)
            .aria_label("Your place")
            .flex_none()
            .w(px(t.layout.sidebar_width))
            .h_full()
            .bg(c.sidebar)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("your-rows")
                    .flex_1()
                    .px(Theme::space(2))
                    .py(Theme::space(3))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(self.render_your_places(cx))
                    .child(messages)
                    .scrolls(&t),
            )
            .children(update_notice)
            .children(call)
            .child(settings)
            .into_any_element()
    }

    /// Your status sentence while it shows, on a server with them. Not to yourself alone: while
    /// you're invisible nobody sees it.
    fn my_sentence(&self) -> Option<StatusTextDto> {
        let shows = self.client.server_has_profile_extras()
            && self.client.my_presence() != Presence::Invisible;
        (shows.then(|| self.client.status_text_of(self.client.user_id()))).flatten()
    }

    /// Your name, which opens your card: who you are and how you're shown. Under it what you're
    /// up to (`sentence`), or what's wrong with the connection.
    fn render_your_name(
        &self,
        sentence: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = self.theme;
        let c = t.colors;
        let name = self.client.user().display_name;
        let connection = crate::call_box::connection_words(self.shown_connection(), &t);
        let says = match (&connection, &sentence) {
            // Without the seconds left, which would be read out as they go.
            (Some((words, _)), _) => {
                let words = words.split(" · ").next().unwrap_or_default();
                format!("{name}, {words}, your profile and status")
            }
            (None, Some(sentence)) => format!("{name}, {sentence}, your profile and status"),
            (None, None) => format!("{name}, your profile and status"),
        };
        let under = connection.or_else(|| sentence.map(|words| (words, c.soft)));
        reachable(div().id("your-name"))
            .debug_selector(|| "your-name".into())
            .role(Role::Button)
            .aria_label(SharedString::from(says))
            .tooltip(Tooltip::builder("Your profile and status", t))
            .flex_1()
            .min_w_0()
            .px(Theme::space(2))
            .py(px(if under.is_some() { 0.0 } else { 4.0 }))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(div().truncate().child(name))
            .children(under.map(|(words, color)| {
                div()
                    .debug_selector(|| "under-your-name".into())
                    .truncate()
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(color)
                    .child(words)
            }))
            .on_click(
                cx.listener(|this, press, window, cx| this.your_name_clicked(press, window, cx)),
            )
    }

    /// A row of your place. The caller adds what's at its end, and `.on_click`.
    fn your_row(&self, id: &'static str, glyph: Icon, label: &'static str, open: bool) -> Row {
        let (t, c) = (self.theme, self.theme.colors);
        let tint = if open { c.text } else { c.muted };
        Row::new(id, label)
            .lead(icon(glyph, t.layout.icon, tint))
            .selected(open)
    }

    /// Quiet words at the end of a row.
    fn at_the_end(&self, words: impl Into<SharedString>) -> gpui::Div {
        div()
            .flex_none()
            .text_size(px(self.theme.size.caption))
            .text_color(self.theme.colors.muted)
            .child(words.into())
    }

    fn render_your_places(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let button = |row: Row, id: &'static str, says: SharedString| {
            row.build(&t)
                .role(Role::Button)
                .aria_label(says)
                .debug_selector(move || id.into())
        };
        let plain = |id, glyph, label: &'static str| {
            button(self.your_row(id, glyph, label, false), id, label.into())
        };
        let search = self
            .your_row("your-search", Icon::Search, "Search", false)
            .end(self.at_the_end(shortcut::label(keys::SEARCH.shown())));
        let inbox = self.client.server_has_inbox();
        // What they count is in For you, once and there. Without it they count it themselves.
        let counted = |n: usize| (!inbox && n > 0).then_some(n);
        let threads = counted(self.followed.threads_with_unread());
        let reminders = counted(self.reminders_due());
        let with_count = |id, glyph, label: &'static str, count: Option<usize>, what: &str| {
            let mut row = self.your_row(id, glyph, label, false);
            if let Some(n) = count {
                row = row.end(pill::count(n.to_string(), pill::Count::Unread, &t));
            }
            button(
                row,
                id,
                said(label, false, count.map(|n| format!("{n} {what}"))),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(
                button(search, "your-search", search_says().into())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))),
            )
            .child(match inbox {
                true => self.render_for_you(cx),
                false => plain("your-mentions", Icon::AtSign, "Your mentions")
                    .on_click(cx.listener(|this, _, window, cx| this.open_mentions(window, cx)))
                    .into_any_element(),
            })
            .when(self.friends_shown, |d| {
                d.child(self.render_your_friends(cx))
            })
            // With friends they're a tab there.
            .children(
                (!self.friends_shown)
                    .then(|| {
                        crate::dm_requests::requests_row(
                            self.friend_requests_waiting(),
                            self.requests_waiting(),
                            self.requests_open(),
                            &t,
                        )
                    })
                    .flatten()
                    .map(|row| {
                        row.on_click(
                            cx.listener(|this, _, window, cx| this.open_requests(window, cx)),
                        )
                    }),
            )
            .when(self.offers_follows(), |d| {
                let row = with_count(
                    "your-threads",
                    Icon::Thread,
                    "Threads",
                    threads,
                    "with new replies",
                );
                d.child(
                    row.on_click(cx.listener(|this, _, window, cx| this.open_threads(window, cx))),
                )
            })
            .child(
                plain("your-saved", Icon::Save, "Saved messages")
                    .on_click(cx.listener(|this, _, window, cx| this.open_saved(window, cx))),
            )
            .when(self.offers_reminders(), |d| {
                let row = with_count(
                    "your-reminders",
                    Icon::Pending,
                    "Reminders",
                    reminders,
                    "due",
                );
                d.child(
                    row.on_click(
                        cx.listener(|this, _, window, cx| this.open_reminders(window, cx)),
                    ),
                )
            })
    }

    fn render_for_you(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (open, number) = (self.in_for_you(), self.activity.number);
        let mut row = (self.your_row("for-you", Icon::Bell, FOR_YOU, open)).strong(number > 0);
        if let Some(number) = badge(number) {
            row = row.end(pill::count(number, pill::Count::Mentions, &t));
        }
        let new = (number > 0).then(|| format!("{number} new"));
        row.build(&t)
            .role(Role::Button)
            .aria_label(said(FOR_YOU, open, new))
            .debug_selector(|| "for-you".into())
            .on_click(cx.listener(|this, _, window, cx| this.open_activity(window, cx)))
            .into_any_element()
    }

    /// Your friends as one row, with how many are online, and a dot while one waves at you.
    fn render_your_friends(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // The requests are its last tab.
        let open = self.friends_open() || self.requests_open();
        let requests = self.friend_requests_waiting() + self.requests_waiting();
        let status =
            |friend: &FriendDto| crate::friends::is_online(self.client.status_of(friend.user.id));
        let online = self
            .friend_lists
            .friends
            .iter()
            .filter(|f| status(f))
            .count();
        let waves = |friend: &&FriendDto| self.client.wave_with(friend.user.id) == Wave::Theirs;
        let waves = self.friend_lists.friends.iter().find(waves);
        let mut row = self.your_row("your-friends", Icon::Members, "Friends", open);
        if waves.is_some() || requests > 0 {
            row = row.after_label(crate::updates::quiet_dot(&t));
        }
        if online > 0 {
            row = row.end(self.at_the_end(format!("{online} online")));
        }
        let connected = self.client.connection() == ConnectionState::Online;
        let mut says = match online {
            // Without a connection nobody shows as online: that's not to say they aren't.
            0 if !connected => Vec::new(),
            0 => vec!["nobody online".to_owned()],
            n => vec![format!("{n} online")],
        };
        if let Some(friend) = waves {
            says.push(format!("{} waves", friend.user.display_name));
        }
        match requests {
            0 => {}
            1 => says.push("1 request".to_owned()),
            n => says.push(format!("{n} requests")),
        }
        let says = Some(says.join(", ")).filter(|says| !says.is_empty());
        row.build(&t)
            .role(Role::Button)
            .aria_label(said("Friends", open, says))
            .debug_selector(|| "your-friends".into())
            .on_click(cx.listener(|this, _, window, cx| this.open_friends(window, cx)))
            .into_any_element()
    }

    /// Your conversations: the few listed, and the others under All messages.
    fn render_your_messages(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let few = std::mem::take(&mut self.yours.few);
        let unfolded = self.yours.unfolded;
        let shown = few.others.iter().take(unfolded);
        let listed: Vec<_> = (few.listed.iter())
            .filter_map(|id| self.render_your_conversation(*id, cx))
            .collect();
        let others: Vec<_> = shown
            .filter_map(|id| self.render_your_conversation(*id, cx))
            .collect();
        let heading = section_label("Messages", &t)
            .px(Theme::space(2))
            .py(px(4.0))
            .child(
                heading_button("new-direct", Icon::Add, "New message", &t)
                    .debug_selector(|| "new-direct".into())
                    .on_click(cx.listener(|this, _, window, cx| this.new_direct(window, cx))),
            );
        let nobody = few.listed.is_empty().then(|| {
            div()
                .px(Theme::space(2))
                .py(px(5.0))
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child("Nobody yet. Write to someone with +.")
        });
        let all = (!few.others.is_empty()).then(|| self.render_all_messages(&few, cx));
        let more = few.others.len().saturating_sub(unfolded).min(MORE);
        let more = (unfolded > 0 && more > 0).then(|| {
            let words = format!("Show {more} more");
            Row::new("more-messages", words.clone())
                .build(&t)
                .role(Role::Button)
                .aria_label(SharedString::from(words))
                .on_click(cx.listener(|this, _, _, cx| this.show_more_messages(cx)))
        });
        self.yours.few = few;
        let rows = || div().flex().flex_col().gap(px(1.0));
        let list = |id: &'static str, says: &'static str, those: Vec<AnyElement>| {
            let any = !those.is_empty();
            any.then(|| {
                rows()
                    .id(id)
                    .role(Role::List)
                    .aria_label(says)
                    .children(those)
            })
        };
        rows()
            .child(heading)
            .children(nobody)
            .children(list("your-messages", "Your conversations", listed))
            .children(all)
            .children(list("your-others", "Your other conversations", others))
            .children(more)
            .into_any_element()
    }

    fn render_your_conversation(
        &mut self,
        channel: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let direct = self.directs.iter().find(|d| d.id == channel)?.clone();
        let pinned = self.yours.pinned.contains(&channel);
        Some(self.direct_row(&direct, pinned, cx))
    }

    /// The row that unfolds the others, with how many conversations there are in all. A dot
    /// while one of those has new messages.
    fn render_all_messages(&self, few: &few::Few, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let unfolded = self.yours.unfolded > 0;
        let total = few.listed.len() + few.others.len();
        let new = (few.others.iter())
            .filter(|one| self.yours.new.contains(one))
            .count();
        let glyph = match unfolded {
            true => Icon::Unfold,
            false => Icon::Disclose,
        };
        let mut row = Row::new("all-messages", "All messages")
            .lead(icon(glyph, t.layout.icon, c.muted))
            .strong(new > 0);
        if new > 0 {
            row = row.after_label(crate::updates::quiet_dot(&t));
        }
        let more = (new > 0).then(|| format!("{total}, {new} of them unread"));
        row.end(self.at_the_end(total.to_string()))
            .build(&t)
            .role(Role::Button)
            .aria_label(said(
                "All messages",
                false,
                more.or_else(|| Some(total.to_string())),
            ))
            .aria_expanded(unfolded)
            .debug_selector(|| "all-messages".into())
            .on_click(cx.listener(|this, _, _, cx| this.unfold_messages(cx)))
            .into_any_element()
    }

    fn render_your_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let dot = crate::updates::dot(cx);
        let mut row = self.your_row("your-settings", Icon::Settings, "Settings", false);
        if dot {
            row = row.after_label(crate::updates::quiet_dot(&t));
        }
        let update = dot.then(|| "an update is waiting".to_owned());
        row.end(self.at_the_end(shortcut::label(keys::SETTINGS.shown())))
            .build(&t)
            .role(Role::Button)
            .aria_label(said("Settings", false, update))
            .debug_selector(|| "your-settings".into())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)))
            .into_any_element()
    }
}
