//! Across the top of the page: where you are (`Workspace / # channel`), the topic, and what
//! you can do there as icon buttons. In little room the workspace goes first, then the topic,
//! then buttons go into ⋯ ([`kept`]): the channel's name is the last to be cut.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, canvas, div, prelude::FluentBuilder as _, px,
};

use crate::activity::FOR_YOU;
use crate::channel_menu::opening::Place;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::look::Look;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem};
use crate::ui::way_back;
use crate::ui_font::{ui_font, width_of};
use crate::voice;

/// The widest a channel's name gets.
const TITLE_MOST: f32 = 240.0;
/// The least room for the community's name and the "/" after it; with less they go.
const PLACE_LEAST: f32 = 44.0;
/// The channel's icon before its name.
const GLYPH: f32 = 14.0;

/// What the header offers, as it stands there from left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    AddPanel,
    Call,
    Block,
    Mute,
    Pins,
    Members,
    Details,
}

impl Button {
    /// Who goes into ⋯ first: what's used least, and what can be done elsewhere too.
    const LEAVES: [Button; 7] = [
        Button::AddPanel,
        Button::Block,
        Button::Mute,
        Button::Pins,
        Button::Members,
        Button::Details,
        Button::Call,
    ];
}

/// Those of `buttons` that stay in the header where they have `room` in all, `each` wide with
/// `gap` between; the others are in ⋯, which has a place then.
fn kept(buttons: &[Button], room: f32, each: f32, gap: f32) -> Vec<Button> {
    let fits = |n: usize| n as f32 * (each + gap) - gap <= room;
    let mut stay = buttons.to_vec();
    // One alone takes no more than ⋯ would.
    if stay.len() < 2 || fits(stay.len()) {
        return stay;
    }
    // ⋯ for one button alone would take the place it gives.
    let mut leaves = (Button::LEAVES.iter()).filter(|b| buttons.contains(b));
    while stay.len() + 1 > buttons.len() - 1 || !fits(stay.len() + 1) {
        let Some(next) = leaves.next() else { break };
        stay.retain(|b| b != next);
    }
    stay
}

/// The header's own state.
pub(crate) struct ChannelHeader {
    more: ContextMenu<()>,
    /// How wide it was drawn last.
    width: Rc<Cell<f32>>,
}

impl ChannelHeader {
    pub(crate) fn new(cx: &mut App) -> Self {
        ChannelHeader {
            more: ContextMenu::new(cx),
            width: Rc::default(),
        }
    }

    pub(crate) fn menu_open(&self) -> bool {
        self.more.target().is_some()
    }

    pub(crate) fn close_menu(&mut self) {
        self.more.dismiss();
    }

    /// Before each draw: its closed menu gives the keys back.
    pub(crate) fn settle(&mut self, window: &mut Window, cx: &mut App) {
        self.more.settle(window, cx);
    }

    /// Finds out how wide it's drawn, and draws again if that changed.
    fn measure(&self) -> impl IntoElement + use<> {
        let width = self.width.clone();
        canvas(
            move |at, window, cx| {
                let now = f32::from(at.size.width);
                if width.replace(now) != now {
                    let view = window.current_view();
                    cx.defer(move |cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

impl Shell {
    /// What the header offers here, left to right.
    fn header_buttons(&self) -> Vec<Button> {
        let live = !self.fixture;
        [
            (self.offers_first_panel(), Button::AddPanel),
            (self.offers_call_here(), Button::Call),
            (self.one_to_one().is_some(), Button::Block),
            (live && self.channel.is_some(), Button::Mute),
            (live && self.channel.is_some(), Button::Pins),
            (live && self.current_channel().is_some(), Button::Members),
            (
                self.channel.is_some() && self.room_for_details(),
                Button::Details,
            ),
        ]
        .into_iter()
        .filter_map(|(there, button)| there.then_some(button))
        .collect()
    }

    /// How much of the header is left for buttons once `title` stands there whole.
    fn room_for_buttons(&self, title: &str, glyph: bool, back: bool, window: &Window) -> f32 {
        let t = self.theme;
        let space = |n| f32::from(Theme::space(n));
        let wide = |words: &str, size, weight| {
            let mut font = ui_font();
            font.weight = weight;
            f32::from(width_of(window.text_system(), words, size, font))
        };
        let whole = match self.header.width.get() {
            0.0 => self.room_of_the_channel(),
            width => width,
        };
        let mut taken = 2.0 * space(4) + wide(title, t.size.body, FontWeight::MEDIUM);
        if glyph {
            taken += GLYPH + space(1);
        }
        taken = taken.min(2.0 * space(4) + TITLE_MOST);
        // The topic has none of it, but a gap on both sides.
        taken += 2.0 * space(2);
        if self.sidebar_is() != Sits::Beside {
            taken += t.layout.icon_button;
        }
        if back {
            taken += way_back::wide_out_of(FOR_YOU, &t, window) + space(2);
        } else if self.channel.is_some() {
            // Where the channel is may be cut to nothing, but its gap stays.
            taken += space(2);
        }
        whole - taken
    }

    pub(crate) fn render_header(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let title = self.current_title();
        let glyph = self.current_channel().map(voice::channel_icon);
        // A channel sits in its workspace; a conversation among your direct messages.
        let place = match self.current_channel() {
            Some(_) => self.workspaces.get(self.ws_ix).map(|w| w.name.clone()),
            None => self.channel.map(|_| "Direct messages".to_owned()),
        };
        // Or where you came from, which leads back there.
        let back = self.render_back_to_activity(cx);
        let place = place.filter(|_| back.is_none());
        let room = self.room_for_buttons(&title, glyph.is_some(), back.is_some(), window);
        // Too little of it to read says nothing, and its "/" would stand alone.
        let place = place.filter(|_| room - self.wide_as_buttons(room) >= PLACE_LEAST);
        let buttons = self.render_header_buttons(room, cx);
        div()
            .relative()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .child(self.header.measure())
            .children(self.render_way_to_sidebar(cx).map(|way| {
                // As far from the edge as the sidebar's own things.
                div().flex_none().ml(-Theme::space(2)).child(way)
            }))
            .children(back.map(|back| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(back)
                    // The gap to the channel's name is room enough after it.
                    .child(way_back::inside(&t).pr_0())
            }))
            // The first to go in a small window, before the title.
            .children(place.map(|place| {
                crate::panels::gives_way(div())
                    .debug_selector(|| "channel-place".into())
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .text_color(c.muted)
                    .child(div().max_w(px(160.0)).truncate().child(place))
                    .child("/")
            }))
            .child(
                div()
                    .id("channel-title")
                    .role(Role::Heading)
                    .debug_selector(|| "channel-title".into())
                    .aria_label(title.clone())
                    .relative()
                    .min_w(px(0.0))
                    .max_w(px(TITLE_MOST))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .font_weight(FontWeight::MEDIUM)
                    .children(glyph.map(|g| icon(g, GLYPH, c.muted).flex_none()))
                    .child(div().truncate().child(title))
                    // A workspace channel's name opens its menu on a right-click.
                    .when_some(self.current_channel().map(|ch| ch.id), |d, channel| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, press, window, cx| {
                                this.channel_right_clicked(
                                    channel,
                                    Place::Header,
                                    press,
                                    window,
                                    cx,
                                )
                            }),
                        )
                        .children(self.render_channel_menu(
                            channel,
                            Place::Header,
                            cx,
                        ))
                    }),
            )
            .child(self.render_topic(cx))
            .child(buttons)
    }

    fn render_topic(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let topic = self
            .current_channel()
            .map(|ch| ch.topic.clone())
            .unwrap_or_default();
        let room = self
            .current_channel()
            .is_some_and(|ch| self.client.room(ch.id).is_some());
        let editable = !self.fixture && !room && self.may_edit_channel();
        let text = match (topic.is_empty(), editable) {
            (false, _) => Some(topic),
            (true, true) => Some("Add a topic".to_owned()),
            (true, false) => None,
        };
        div()
            .id("channel-topic")
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .children(text)
            .when(editable, |d| {
                d.role(Role::Button)
                    .aria_label("Edit the channel topic")
                    .map(reachable)
                    .cursor_pointer()
                    .hover(|s| s.text_color(c.text))
                    .focus_visible(|s| s.text_color(c.text))
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.open_channel_editor(true, window, cx)
                        }),
                    )
            })
    }

    /// The buttons that stand in the header with `room` for them, and those in its ⋯.
    fn stay_and_go(&self, room: f32) -> (Vec<Button>, Vec<Button>) {
        let all = self.header_buttons();
        let gap = f32::from(Theme::space(1));
        let kept = kept(&all, room, self.theme.layout.icon_button, gap);
        let others = (all.into_iter()).filter(|b| !kept.contains(b)).collect();
        (kept, others)
    }

    /// How wide the buttons are together, ⋯ with them.
    fn wide_as_buttons(&self, room: f32) -> f32 {
        let (kept, others) = self.stay_and_go(room);
        let n = kept.len() + usize::from(!others.is_empty());
        n as f32 * (self.theme.layout.icon_button + f32::from(Theme::space(1)))
    }

    fn render_header_buttons(&self, room: f32, cx: &mut Context<Self>) -> gpui::Div {
        let gap = f32::from(Theme::space(1));
        let (kept, others) = self.stay_and_go(room);
        let shown: Vec<AnyElement> = (kept.into_iter())
            .filter_map(|button| self.render_header_button(button, cx))
            .collect();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(gap))
            .children(shown)
            .when(!others.is_empty(), |d| {
                d.child(self.render_header_more(&others, cx))
            })
    }

    fn render_header_button(&self, button: Button, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let (glyph, label) = self.header_words(button);
        let button = match button {
            Button::AddPanel => return self.render_add_first_panel(cx),
            Button::Call => return self.render_call_button(cx),
            Button::Block => return self.render_block_toggle(cx),
            Button::Mute => IconButton::new("toggle-muted", glyph, label)
                .build(&t)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_muted(cx)))
                .into_any_element(),
            Button::Pins => IconButton::new("open-pins", glyph, label)
                .build(&t)
                .debug_selector(|| "open-pins".into())
                .on_click(cx.listener(|this, _, window, cx| this.open_pins(window, cx)))
                .into_any_element(),
            Button::Members => div()
                .relative()
                .child(
                    IconButton::new("open-members", glyph, label)
                        .build(&t)
                        .debug_selector(|| "open-members".into())
                        .on_click(cx.listener(|this, _, window, cx| this.open_members(window, cx))),
                )
                .children(self.render_reports_waiting())
                .into_any_element(),
            Button::Details => IconButton::new("toggle-details", glyph, label)
                .shortcut(crate::keys::DETAILS.shown())
                .look(Look::open(self.left_at.details_open))
                .build(&t)
                .debug_selector(|| "toggle-details".into())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx)))
                .into_any_element(),
        };
        Some(button)
    }

    /// What `button` shows and is called; with the reports waiting for you, if you work them.
    fn header_words(&self, button: Button) -> (Icon, SharedString) {
        let muted = self.channel.is_some_and(|channel| self.is_muted(channel));
        let blocked = (self.one_to_one()).is_some_and(|other| self.client.is_blocked(other.id));
        let (glyph, words) = match button {
            Button::AddPanel => (Icon::Add, "Add a panel"),
            Button::Call => (Icon::Call, self.call_words()),
            Button::Block if blocked => (Icon::Unblock, "Unblock"),
            Button::Block => (Icon::Block, "Block"),
            Button::Mute if muted => (Icon::BellOff, "Unmute notifications"),
            Button::Mute => (Icon::Bell, "Mute notifications"),
            Button::Pins => (Icon::Pin, "Pinned messages"),
            Button::Members => {
                let words = match self.reports_waiting() {
                    0 => "Members".into(),
                    1 => "Members, 1 report waiting".into(),
                    n => format!("Members, {n} reports waiting").into(),
                };
                return (Icon::Members, words);
            }
            Button::Details => (Icon::Details, "Details panel"),
        };
        (glyph, words.into())
    }

    /// How many reports wait for you, over a button.
    fn render_reports_waiting(&self) -> Option<gpui::Div> {
        let t = self.theme;
        crate::unread::badge(self.reports_waiting()).map(|n| {
            div()
                .absolute()
                .top(px(-2.0))
                .right(px(-2.0))
                .px(px(4.0))
                .rounded_full()
                .bg(t.colors.danger)
                .text_color(t.colors.bg)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(n)
        })
    }

    /// ⋯ with the buttons there's no room for.
    fn render_header_more(&self, others: &[Button], cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let reports = (others.contains(&Button::Members))
            .then(|| self.render_reports_waiting())
            .flatten();
        let name = match reports.is_some() {
            true => "More, reports waiting",
            false => "More",
        };
        let menu = others.iter().fold(
            Menu::new("header-more-menu", "More in this channel").width(224.0),
            |menu, button| {
                let (glyph, words) = self.header_words(*button);
                let item = MenuItem::new(*button, words).icon(glyph);
                let blocks = *button == Button::Block && glyph == Icon::Block;
                menu.item(if blocks { item.danger() } else { item })
            },
        );
        let menu = self.header.more.render_along(
            Edge::Right,
            menu,
            |this: &mut Shell| &mut this.header.more,
            |this, event, window, cx| {
                let restored = this.header.more.close(window, cx);
                if let (Some(()), MenuEvent::Chose(button)) = (restored, event) {
                    this.press_header_button(button, window, cx);
                }
                cx.notify();
            },
            &t,
            cx,
        );
        div()
            .relative()
            .child(
                icon_button("header-more", Icon::More, name, &t)
                    .debug_selector(|| "header-more".into())
                    .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                        this.header.more.button_clicked((), click, window, cx);
                        cx.notify();
                    })),
            )
            .children(reports)
            .children(menu)
    }

    fn press_header_button(&mut self, button: Button, window: &mut Window, cx: &mut Context<Self>) {
        match button {
            Button::AddPanel => self.add_panel_here(window, cx),
            Button::Call => {
                if let Some(channel) = self.channel {
                    self.place_call(channel, cx);
                }
            }
            Button::Block => {
                let Some(other) = self.one_to_one().cloned() else {
                    return;
                };
                match self.client.is_blocked(other.id) {
                    true => self.toggle_block(other.id, cx),
                    false => self.ask_to_block(&other, window, cx),
                }
            }
            Button::Mute => self.toggle_muted(cx),
            Button::Pins => self.open_pins(window, cx),
            Button::Members => self.open_members(window, cx),
            Button::Details => self.toggle_details(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, size};
    use yapp_domain::Role as WorkspaceRole;

    use super::*;
    use crate::a11y_tree;
    use crate::shell_fixture::{Opened, open, workspace};

    #[test]
    fn those_used_least_go_into_more_first_and_never_one_alone() {
        use Button::*;
        let all = [AddPanel, Mute, Pins, Members, Details];
        let kept = |room| kept(&all, room, 32.0, 4.0);
        assert_eq!(kept(176.0), all);
        // Two at once, as ⋯ needs a place too.
        assert_eq!(kept(175.0), [Pins, Members, Details]);
        assert_eq!(kept(140.0), [Pins, Members, Details]);
        assert_eq!(kept(139.0), [Members, Details]);
        assert_eq!(kept(68.0), [Details]);
        assert_eq!(kept(10.0), []);
        assert_eq!(super::kept(&[Pins], 10.0, 32.0, 4.0), [Pins]);
        assert_eq!(super::kept(&[], 0.0, 32.0, 4.0), []);
    }

    fn home(cx: &mut TestAppContext) -> Opened<'_> {
        let home = workspace("Home", WorkspaceRole::Owner, &["planning-the-walk"]);
        open(cx, vec![home], Vec::new())
    }

    fn wide(o: &mut Opened<'_>, width: f32) {
        o.cx.simulate_resize(size(px(width), px(700.0)));
        o.cx.run_until_parked();
    }

    /// Whether the channel's name stands there whole.
    fn whole(o: &mut Opened<'_>) -> bool {
        let title = o.cx.debug_bounds("channel-title").expect("a name");
        let size = o.shell(|s, _, _| s.theme.size.body);
        let needs = o.cx.update(|window, _| {
            let mut font = ui_font();
            font.weight = FontWeight::MEDIUM;
            width_of(window.text_system(), "planning-the-walk", size, font)
        });
        let has = title.size.width - px(GLYPH) - Theme::space(1);
        assert!(has < needs + px(2.0), "no more than it needs");
        has >= needs - px(1.0)
    }

    #[gpui::test]
    fn buttons_go_into_more_before_the_name_is_cut(cx: &mut TestAppContext) {
        let mut o = home(cx);
        wide(&mut o, 1200.0);
        assert!(whole(&mut o));
        assert!(o.cx.debug_bounds("header-more").is_none());
        assert!(o.cx.debug_bounds("channel-place").is_some());
        for width in [420.0, 400.0, 380.0, 360.0] {
            wide(&mut o, width);
            assert!(whole(&mut o), "{width}");
        }
        assert!(o.cx.debug_bounds("open-pins").is_none());
        assert!(
            o.cx.debug_bounds("channel-place").is_none(),
            "no \"/\" alone"
        );
        let more = o.cx.debug_bounds("header-more").expect("⋯").center();
        o.cx.simulate_click(more, Modifiers::none());
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("MenuItem", "Pinned messages"));
        let was = o.shell(|s, _, _| s.is_muted(s.channel.expect("open")));
        assert!(!was);
        let mute = a11y_tree::tree(o.cx);
        assert!(mute.has("MenuItem", "Mute notifications"));
        // By keyboard to the row, which does what the button does.
        let rows = mute.with_role("MenuItem");
        let at = rows
            .iter()
            .position(|r| r.label.as_deref() == Some("Pinned messages"));
        for _ in 0..=at.expect("there") {
            o.cx.simulate_keystrokes("down");
        }
        o.press("enter");
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.has_dialog()), "the pins");
    }
}
