//! Where the sidebar is (docs/plans/2026-12-29-hide-the-sidebar.md): beside the page as
//! usual, away when you hid it or the window is too small for it, or over the page for as
//! long as you pick something. What's in it is drawn by `Shell::render_sidebar`.
//!
//! One button puts it away and brings it back. It's in the sidebar while that's drawn and at
//! the top left of the page while it isn't, with the same keys, so they stay on it as it moves.
//! While the sidebar is away, your call is in the rail ([`Shell::render_call_in_rail`]).

use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Window, actions, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::VoiceInput;
use yapp_client_core::call::YourCamera;
use yapp_client_core::waves::Wave;

use crate::icons::Icon;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::small_moves::{just_now, sliding_over, time};
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::voice::{Tone, tone_color};
use crate::workspace_menu::Hangs;

#[cfg(test)]
mod tests;

actions!(yapp_sidebar, [ToggleSidebar]);

/// The narrowest window with room for it beside the page, which then has 468.
pub(crate) const BESIDE_FROM: f32 = 760.0;
/// The lowest window with room for your call under the settings' list, which then has 217.
const CALL_UNDER_LIST_FROM: f32 = 480.0;
/// How wide the button's place is, left of a page that has a header of its own.
const BUTTONS_PLACE: f32 = 36.0;

/// Where the sidebar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sits {
    Beside,
    Away,
    /// Over the page, which stays as it is under it.
    Over,
}

/// The sidebar over the page.
struct Over {
    since: Instant,
    /// What had the keys. `None` if that was only the press that opened it.
    keys_before: Option<FocusHandle>,
    /// You chose something in it, so it goes.
    chose: bool,
}

pub(crate) struct Sidebar {
    over: Option<Over>,
    /// It went from over the page with a press that was in it, or beside it. If that was the
    /// first of a double-click, the second comes where the page is by now.
    went: bool,
    /// Where it was drawn last.
    was: Sits,
    /// The button's keys, wherever it is.
    button: FocusHandle,
    /// Holds everything in the sidebar.
    around: FocusHandle,
}

impl Sidebar {
    pub(crate) fn new(cx: &App) -> Self {
        Sidebar {
            over: None,
            went: false,
            was: Sits::Beside,
            button: cx.focus_handle().tab_stop(true),
            around: cx.focus_handle(),
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.over.is_some()
    }

    /// It's over the page and stays there: nothing was chosen.
    pub(crate) fn stays_over(&self) -> bool {
        self.over.as_ref().is_some_and(|over| !over.chose)
    }

    /// A press that's no part of the last one's double-click.
    pub(crate) fn pressed_anew(&mut self) {
        self.went = false;
    }

    /// Whether what the press before this was on went with it.
    pub(crate) fn went_under_the_press(&self) -> bool {
        self.went
    }

    /// Something was opened: over the page, the sidebar is in its way now.
    pub(crate) fn chose(&mut self) {
        if let Some(over) = &mut self.over {
            over.chose = true;
        }
    }

    /// What was opened was only another workspace, for its channels to be seen.
    pub(crate) fn stays(&mut self) {
        if let Some(over) = &mut self.over {
            over.chose = false;
        }
    }
}

impl Shell {
    /// Where the sidebar is in a window as big as at the last draw.
    pub(crate) fn sidebar_is(&self) -> Sits {
        // The settings' list is there instead, also with the sidebar hidden.
        if self.settings_page().is_some() {
            return match self.sidebar_fits() {
                // In a low window the list needs the room your call would have.
                true if self.window_is.height >= CALL_UNDER_LIST_FROM => Sits::Beside,
                _ => Sits::Away,
            };
        }
        match (&self.sidebar.over, self.sidebar_fits()) {
            (_, true) if !self.left_at.sidebar_hidden => Sits::Beside,
            (Some(_), _) => Sits::Over,
            (None, _) => Sits::Away,
        }
    }

    fn sidebar_fits(&self) -> bool {
        self.window_is.width >= BESIDE_FROM
    }

    /// Hide the sidebar or have it beside the page, and keep it so. In a small window, which
    /// has no room for that, it goes over the page or away, and what you chose stays.
    pub(crate) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_covered() || self.picture_alone() {
            return cx.propagate();
        }
        match (self.sidebar_fits(), self.sidebar_is()) {
            (true, sits) => {
                self.left_at.sidebar_hidden = sits == Sits::Beside;
                self.keep_left_at();
            }
            (false, Sits::Over) => self.put_sidebar_back(window, cx),
            (false, _) => {
                let keys = window.focused(cx);
                self.lay_sidebar_over(keys, window, cx)
            }
        }
        cx.notify();
    }

    fn lay_sidebar_over(
        &mut self,
        keys_before: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // From a low window's settings it's beside the page again.
        if self.sidebar_is() == Sits::Beside {
            return;
        }
        self.close_menus();
        self.sidebar.over = Some(Over {
            since: time(),
            keys_before,
            chose: false,
        });
        window.focus(&self.sidebar.button, cx);
        cx.notify();
    }

    /// The button was pressed.
    fn press_sidebar_button(
        &mut self,
        press: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_is() != Sits::Away {
            return self.toggle_sidebar(window, cx);
        }
        // A mouse took the keys to the button only to press it.
        let keys = press.is_keyboard().then(|| self.sidebar.button.clone());
        self.lay_sidebar_over(keys, window, cx);
    }

    /// Away from over the page, with nothing chosen: the keys go back to what had them.
    pub(crate) fn put_sidebar_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(over) = self.sidebar.over.take() else {
            return;
        };
        let drawn = |keys: &FocusHandle| *keys == self.sidebar.button || keys.is_rendered(window);
        match over.keys_before.filter(drawn) {
            Some(keys) => window.focus(&keys, cx),
            None => self.focus_where_you_were(window, cx),
        }
        cx.notify();
    }

    /// Before each draw: over the page it ends once you chose something or it has its own
    /// place again, and nothing of it is left open or has the keys once it's away.
    pub(crate) fn settle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chose = self.sidebar.over.as_ref().is_some_and(|over| over.chose);
        let own_place = self.sidebar_is() == Sits::Beside || self.settings_page().is_some();
        if chose || own_place || self.picture_alone() {
            self.sidebar.went |= chose;
            self.sidebar.over = None;
        }
        let now = self.sidebar_is();
        if now == Sits::Away || self.picture_alone() {
            self.chip_out_of_sight(cx);
        }
        let was = std::mem::replace(&mut self.sidebar.was, now);
        if now != Sits::Away {
            return;
        }
        // It notes where its faces are as it's drawn.
        self.lit_faces.begin();
        if was == Sits::Away {
            return;
        }
        self.close_what_hangs_in_the_sidebar(window, cx);
        let button = &self.sidebar.button;
        if button.is_focused(window) || !self.sidebar.around.contains_focused(window, cx) {
            return;
        }
        match chose {
            // Chosen with Enter. Not to the message box: a second Enter would send what's
            // written there.
            true => window.focus(&button.clone(), cx),
            false => self.focus_where_you_were(window, cx),
        }
    }

    pub(crate) fn close_what_hangs_in_the_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menus();
        self.channel_list.dismiss_menu();
        let of_the_name = |menu: &crate::workspace_menu::MenuFor| menu.from == Hangs::Name;
        if self.workspace_menu.target().is_some_and(of_the_name) {
            self.workspace_menu.dismiss();
        }
        self.call_details.close();
        self.pointed_room = None;
        self.card_beside = Default::default();
        if [Opener::ProfileBar, Opener::YourName]
            .into_iter()
            .any(|opener| self.profile_card.opened_by(opener))
        {
            self.card_gives_way(window, cx);
        }
        // They give their keys back to what they hung from, which goes now.
        self.settle_menus(window, cx);
    }

    /// Tab, with the sidebar over the page: round that and the rail, never to what's covered.
    pub(crate) fn step_beside_the_page(
        &self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = window.focused(cx);
        // Bounded: the order may not come round to where it began.
        for _ in 0..1000 {
            match forward {
                true => window.focus_next(cx),
                false => window.focus_prev(cx),
            }
            let there =
                self.sidebar.around.contains_focused(window, cx) || self.rail.has_keys(window);
            if there || window.focused(cx) == first {
                return;
            }
        }
    }

    /// The button, in the sidebar while that's drawn.
    pub(crate) fn render_sidebar_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let keys = crate::keys::SIDEBAR.shown();
        let (name, hint, keys) = match (self.sidebar_is(), self.sidebar_fits()) {
            (Sits::Beside, _) | (Sits::Over, false) => {
                ("Sidebar, shown", "Hide the sidebar", Some(keys))
            }
            (Sits::Over, true) => (
                "Sidebar, shown",
                "Keep the sidebar beside the page",
                Some(keys),
            ),
            // There the keys do more than the button: they have it beside the page again.
            (Sits::Away, fits) => (
                "Sidebar, hidden",
                match self.new_in_the_sidebar(cx) {
                    true => "Show the sidebar over the page. Something new is there",
                    false => "Show the sidebar over the page",
                },
                (!fits).then_some(keys),
            ),
        };
        let button = IconButton::new("sidebar-button", Icon::Sidebar, name).hint(hint);
        match keys {
            Some(keys) => button.shortcut(keys),
            None => button,
        }
        .build(&self.theme)
        .track_focus(&self.sidebar.button)
        .on_click(
            cx.listener(|this, press, window, cx| this.press_sidebar_button(press, window, cx)),
        )
    }

    /// The button at the top left of the page, with a dot while something new is in the
    /// sidebar that the rail doesn't show. While the sidebar is over it, only its place, so
    /// nothing beside it moves. `None` while the sidebar has its own place.
    pub(crate) fn render_way_to_sidebar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.theme;
        let place = div().relative().flex_none().size(px(t.layout.icon_button));
        match self.sidebar_is() {
            Sits::Beside => None,
            Sits::Over => Some(place),
            Sits::Away => {
                let dot = self.new_in_the_sidebar(cx).then(|| {
                    div()
                        .debug_selector(|| "new-in-the-sidebar".into())
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .child(crate::updates::quiet_dot(&t))
                });
                Some(place.child(self.render_sidebar_button(cx)).children(dot))
            }
        }
    }

    /// Whether something waits that only the sidebar says: a conversation, a request, replies
    /// in a thread you follow, a reminder, a friend who waves or a new version. What For you
    /// counts is on your picture in the rail.
    fn new_in_the_sidebar(&self, cx: &App) -> bool {
        self.directs.iter().any(|d| d.unread > 0 && !d.muted)
            || self.requests_waiting() + self.friend_requests_waiting() > 0
            || (self.offers_follows() && self.followed.threads_with_unread() > 0)
            || (self.offers_reminders() && self.reminders_due() > 0)
            || (self.friends_in_sidebar().iter())
                .any(|friend| self.client.wave_with(friend.id) == Wave::Theirs)
            || crate::updates::dot(cx)
    }

    /// `page`, which has a header of its own, with the button in a column at its left. The line
    /// under the header goes on over it.
    pub(crate) fn with_way_to_sidebar(
        &self,
        page: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(way) = self.render_way_to_sidebar(cx) else {
            return page.into_any_element();
        };
        let t = self.theme;
        let top = div()
            .flex_none()
            .h(px(t.layout.header_height))
            .pl(Theme::space(2))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(t.colors.line)
            .child(way);
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .child(div().flex_none().w(px(BUTTONS_PLACE)).child(top))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(page),
            )
            .into_any_element()
    }

    /// The sidebar as a section of the window, in the width it always has.
    pub(crate) fn render_sidebar_section(
        &self,
        window: &Window,
        _: &mut Context<Self>,
    ) -> AnyElement {
        let style = StyleRefinement::default()
            .flex_none()
            .w(px(self.theme.layout.sidebar_width))
            .h_full();
        let on_nothing = self.focus.clone();
        div()
            .flex_none()
            .h_full()
            .track_focus(&self.sidebar.around)
            // A press on nothing in it gives the window the keys, as everywhere.
            .on_any_mouse_down(move |_, window, cx| {
                if !window.default_prevented() {
                    window.focus(&on_nothing, cx);
                    window.prevent_default();
                }
            })
            .child(crate::sections::place(
                &self.sections.sidebar,
                style,
                window,
            ))
            .into_any_element()
    }

    /// The sidebar over the page, which is dimmed: a press there puts it away.
    pub(crate) fn render_sidebar_over(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let since = self.sidebar.over.as_ref().map(|over| over.since);
        let dimmed = div()
            .id("sidebar-scrim")
            .debug_selector(|| "sidebar-scrim".into())
            .absolute()
            .inset_0()
            .bg(t.colors.scrim)
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.put_sidebar_back(window, cx);
                this.sidebar.went = true;
                // The window would take the keys now.
                window.prevent_default();
            }));
        let sidebar = div()
            .h_full()
            .occlude()
            .shadow_lg()
            .child(self.render_sidebar_section(window, cx));
        div()
            .debug_selector(|| "sidebar-over".into())
            .absolute()
            .left(px(t.layout.rail_width))
            .right_0()
            .top_0()
            .bottom_0()
            // It comes from under the rail.
            .overflow_hidden()
            .occlude()
            .child(dimmed)
            .child(sliding_over(sidebar, since.is_some_and(just_now)))
            .child(self.lit_faces.light.clone())
            .into_any_element()
    }

    /// Your call at the foot of the rail while the sidebar, which has its box, is away: the
    /// room, your microphone and Leave, and your camera while others see it. They're the box's
    /// own buttons, and the room says and shows what its line does.
    pub(crate) fn render_call_in_rail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.sidebar_is() != Sits::Away {
            return None;
        }
        let channel = self.client.my_voice_channel()?;
        let t = self.theme;
        let c = t.colors;
        let name = self.call_name(channel);
        let here = self.client.voice_here() == Some(channel);
        let line = self.how_your_call_is(channel);
        let leaving = here.then(|| self.about_to_leave_alone()).flatten();
        let not_told = here.then(|| self.not_told()).flatten();
        let aside = self.aside_in_words();
        // What else the box has a line for. It can't be seen here, so it's in what's said.
        let mut more: Vec<String> = not_told.into_iter().map(str::to_owned).collect();
        more.extend(aside.iter().flat_map(|aside| aside.says.clone()));
        let more = SharedString::from(more.join(". "));
        let said = match more.is_empty() {
            true => SharedString::from(line.said(&name)),
            false => SharedString::from(format!("{}. {more}", line.said(&name))),
        };
        let held = aside.as_ref().is_some_and(|aside| aside.held);
        let wrong = aside.as_ref().is_some_and(|aside| aside.wrong);
        let to_you = aside.as_ref().is_some_and(|aside| aside.to_you);
        let color = match line.tone {
            Tone::Bad => c.danger,
            _ if leaving.is_some() || not_told.is_some() || wrong => c.warning,
            _ if held || to_you => c.accent_text,
            tone => tone_color(tone, &c),
        };
        let hint = match leaving {
            Some(leaving) if more.is_empty() => SharedString::from(leaving),
            Some(leaving) => format!("{leaving} {more}").into(),
            None => said.clone(),
        };
        // Only the box has what ends these.
        let to_the_box = held || not_told.is_some();
        let (glyph, does) = match (held, to_the_box) {
            (true, _) => (
                Icon::TalkAside,
                "Your aside is held. Show the call in the sidebar".to_owned(),
            ),
            (false, true) => (Icon::Voice, "Show the call in the sidebar".to_owned()),
            (false, false) => (Icon::Voice, format!("Back to the call in {name}")),
        };
        let room = IconButton::new("rail-call-room", glyph, SharedString::from(does))
            .hint(hint)
            .tint(color)
            .build(&t)
            .on_click(cx.listener(
                move |this, press: &ClickEvent, window, cx| match to_the_box {
                    true => {
                        let keys = press.is_keyboard().then(|| window.focused(cx)).flatten();
                        this.leave_settings_then(window, cx, move |this, window, cx| {
                            this.lay_sidebar_over(keys, window, cx)
                        })
                    }
                    false => this.go_and_write_unless_keyed(press, window, cx, move |this, cx| {
                        this.select_channel(channel, cx)
                    }),
                },
            ));
        // Read out as it changes, as the box's own lines are.
        let announced = (!more.is_empty()).then(|| {
            div()
                .id("rail-call-says")
                .role(Role::Status)
                .aria_label(more)
                .absolute()
                .size_0()
        });
        // What the box says in words, "Talking".
        let talks =
            here && self.client.voice_input() == VoiceInput::PushToTalk && self.client.mic_open();
        let microphone = self
            .render_microphone("rail-call", cx)
            .when(talks, |b| b.border_color(c.success));
        let camera = (self.client.camera() != YourCamera::Off)
            .then(|| self.render_voice_bar_camera(cx))
            .flatten();
        let leave = self.render_leave_voice("rail-call-leave", cx);
        Some(
            div()
                .id("rail-call")
                .debug_selector(|| "rail-call".into())
                .role(Role::Region)
                .aria_label(said)
                .relative()
                .flex_none()
                .my(Theme::space(2))
                .w(px(t.layout.rail_tile))
                .py(px(3.0))
                .flex()
                .flex_col()
                .items_center()
                // Room for the keyboard's ring around the microphone.
                .gap(px(4.0))
                .rounded(px(t.radius.lg))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .children(announced)
                .child(room)
                .child(microphone)
                .children(camera)
                .child(leave)
                .into_any_element(),
        )
    }
}
