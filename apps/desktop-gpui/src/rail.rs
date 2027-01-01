//! The rail down the window's left edge: Home (`your_place.rs`), then your workspaces' icons,
//! and a button for a new one. The open one has a ring around it. On an icon's corner is a red
//! number for what's for you there, or else a quiet dot for what's new; under it a speaker
//! while a friend is in a voice room. Pointing at one, or ⌘I on it, says more of that
//! (`rail/pointed.rs`).
//! While the sidebar is away, your call is at its foot (`sidebar.rs`).

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::WorkspaceView;

use crate::icons::{Icon, icon};
use crate::keys;
use crate::new_item::NewItem;
use crate::shell::{CloseTopmost, Shell};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::ShowMenu;
use crate::ui::pill;
use crate::ui::row::named;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::shortcut;
use crate::unread::{self, Attention};
use crate::workspace_icon::{WorkspaceIcon, corner, picture_of};
use crate::workspace_menu::{Hangs, MenuFor};

mod pointed;

pub(crate) use pointed::{ICON_CONTEXT, Pointed, WhatsThere};

/// Room around an icon for its ring: a gap, then the ring.
const RING: f32 = 2.0;
const GAP: f32 = 2.0;
/// Both of them.
pub(crate) const AROUND: f32 = RING + GAP;

/// Where the rail is scrolled to, and its icons' keys.
pub(crate) struct Rail {
    /// Home's.
    pub(crate) yours: FocusHandle,
    scroll: ScrollHandle,
    /// Each icon's, then the button's for a new workspace.
    keys: Vec<FocusHandle>,
    /// What was last brought into view.
    shown: Option<usize>,
}

impl Rail {
    pub(crate) fn new(cx: &App) -> Self {
        Rail {
            yours: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::default(),
            keys: Vec::new(),
            shown: None,
        }
    }

    /// Whether something on it has the keys: an icon, or the button for a new workspace.
    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        let mut all = self.keys.iter().chain([&self.yours]);
        all.any(|keys| keys.is_focused(window))
    }

    /// Where the rail ends, level with the top of its icon `at`.
    fn beside(&self, at: usize) -> Option<Point<Pixels>> {
        let icon = self.scroll.bounds_for_item(at)?;
        let top = icon.top() + self.scroll.offset().y;
        Some(point(self.scroll.bounds().right(), top))
    }

    /// Before each draw: bring the icon that has the keys into view, or else the open one,
    /// once that's another. Until then the rail stays where it was scrolled, as it does
    /// while an icon's menu is open (`held`), which has the icon's keys.
    fn settle(&mut self, icons: usize, open: usize, held: bool, window: &Window, cx: &mut App) {
        (self.keys).resize_with(icons + 1, || cx.focus_handle().tab_stop(true));
        if held {
            return;
        }
        let keyed = self.keys.iter().position(|k| k.is_focused(window));
        let show = keyed.unwrap_or(open);
        if self.shown != Some(show) {
            self.shown = Some(show);
            self.scroll.scroll_to_item(show);
        }
    }
}

/// What lets you go somewhere from the rail, `size` across, with a ring around it while you're
/// there (`open`).
pub(crate) fn ringed(place: Stateful<Div>, size: f32, open: bool, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    place
        .map(reachable)
        .relative()
        .flex_none()
        .p(px(GAP))
        .border_2()
        .rounded(px(corner(size) + AROUND))
        .border_color(match open {
            true => c.text,
            false => gpui::transparent_black(),
        })
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
}

/// What a workspace's icon says to a screen reader; `talks` if a friend is in a voice room,
/// else how many are `in_voice`. Who's online would have to be asked for first, and come after
/// the rest was said.
fn spoken(
    name: &str,
    open: bool,
    attention: &Attention,
    talks: bool,
    in_voice: usize,
) -> SharedString {
    let mut said = named(format!("Workspace {name}"), open);
    match attention {
        Attention::None => {}
        Attention::Unread => said.push_str(", unread"),
        Attention::ForYou(number) => said.push_str(&format!(", {number} for you")),
    }
    if talks {
        said.push_str(", a friend is in a voice room");
    } else if in_voice > 0 {
        said.push_str(&format!(", {in_voice} in voice"));
    }
    said.into()
}

/// The red number for what's for you, over the top right corner of an icon and as far out as
/// the rail goes, so it covers little of it.
pub(crate) fn number_on_corner(number: String, t: &Theme) -> Div {
    pill::count(number, pill::Count::ForYou, t)
        .min_w(px(20.0))
        .px(px(4.0))
        .line_height(px(16.0))
        .border_2()
        .border_color(t.colors.rail)
        .absolute()
        .top(px(-4.0))
        .right(px(-7.0))
}

/// The quiet dot in the same corner: something is new, and none of it is for you.
pub(crate) fn dot_on_corner(t: &Theme) -> Div {
    div()
        .size(px(12.0))
        .rounded_full()
        .bg(t.colors.muted)
        .border_2()
        .border_color(t.colors.rail)
        .absolute()
        .top(px(0.0))
        .right(px(0.0))
}

/// The speaker in the corner under it: a friend is in a voice room there.
fn speaker_on_corner(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .size(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(c.success)
        .border_2()
        .border_color(c.rail)
        .absolute()
        .bottom(px(-1.0))
        .right(px(-3.0))
        .child(icon(Icon::Voice, 10.0, c.rail))
}

impl Shell {
    pub(crate) fn render_rail(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let held = (self.workspace_menu.target()).is_some_and(|menu| menu.from == Hangs::Rail);
        self.rail
            .settle(self.workspaces.len(), self.ws_ix, held, window, cx);
        let card = self.keyed_card(window);
        self.fetch_icons(cx);
        let talks = self.where_friends_talk();
        let rooms = self.how_many_in_rooms();
        let icons: Vec<_> = (0..self.workspaces.len())
            .map(|i| {
                let ws = &self.workspaces[i];
                let there = ws.channels.iter().filter_map(|c| rooms.get(&c.id));
                self.render_rail_icon(i, talks.contains(&ws.id), there.sum(), cx)
            })
            .collect();
        let icons = div()
            .id("rail")
            .debug_selector(|| "rail".into())
            .role(Role::Navigation)
            .aria_label("Workspaces")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .py(Theme::space(1))
            .children(icons)
            .when(!self.fixture, |d| {
                d.child(
                    IconButton::new("new-workspace", Icon::Add, "New workspace")
                        .round(corner(t.layout.rail_tile))
                        .framed(c.line)
                        .build(&t)
                        .debug_selector(|| "new-workspace".into())
                        .track_focus(&self.rail.keys[self.workspaces.len()])
                        .flex_none()
                        .my(px(AROUND))
                        .size(px(t.layout.rail_tile))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_item(NewItem::Workspace, window, cx)
                        })),
                )
            })
            .scrolls_with(&self.rail.scroll, &t)
            .slim();
        // A fixture has nothing that's yours.
        let yours: Option<[AnyElement; 2]> =
            (!self.fixture).then(|| [self.render_home_button(cx), self.render_line_under_home()]);
        div()
            .flex_none()
            .w(px(t.layout.rail_width))
            .h_full()
            .bg(c.rail)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .items_center()
            .when(yours.is_some(), |d| d.pt(Theme::space(1)))
            .children(yours.into_iter().flatten())
            .child(icons)
            .children(self.render_call_in_rail(cx))
            .children(card.map(|card| deferred(card).with_priority(1)))
    }

    /// Start fetching the pictures on icons, so they show.
    fn fetch_icons(&mut self, cx: &mut Context<Self>) {
        let size = self.theme.layout.rail_tile;
        let looks = self
            .workspaces
            .iter()
            .map(|w| self.client.look_for_you(w.id));
        let pictures: Vec<_> = looks.filter_map(|look| picture_of(&look)).collect();
        for id in pictures {
            self.profile_images
                .picture(id, size, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                });
        }
    }

    /// `ws`'s icon as you see it, to draw at `size`.
    fn workspace_icon(&self, ws: &WorkspaceView, size: f32) -> WorkspaceIcon {
        let look = self.client.look_for_you(ws.id);
        let picture = picture_of(&look).and_then(|id| self.profile_images.ready_picture(id, size));
        WorkspaceIcon::of(ws.id, &ws.name, &look, picture)
    }

    /// The icon of the workspace at `i`, with its ring, its marks and its menu; `talks` if a
    /// friend is in a voice room there, and `in_voice` how many are.
    fn render_rail_icon(
        &self,
        i: usize,
        talks: bool,
        in_voice: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let ws = &self.workspaces[i];
        let attention = unread::workspace_attention(&ws.channels);
        let menu_for = MenuFor {
            workspace: ws.id,
            from: Hangs::Rail,
        };
        let open = i == self.ws_ix && !self.in_your_place();
        let id = ws.id;
        let size = t.layout.rail_tile;
        let tile = ringed(div().id(("ws", i)), size, open, &t)
            .debug_selector(move || format!("ws-{i}"))
            .role(Role::Button)
            .aria_label(spoken(&ws.name, open, &attention, talks, in_voice))
            .track_focus(&self.rail.keys[i])
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                this.points_at_icon(id, *over, cx);
            }))
            .on_mouse_exit(cx.listener(|this, _, _, _| this.left_window_from_icon()))
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.moved_on_icon(id, cx)))
            .tooltip(pointed::card(
                cx.weak_entity(),
                id,
                keys::WORKSPACE.keys.get(i).copied(),
            ))
            .on_click(cx.listener(move |this, press, window, cx| {
                this.pointed.drop_keyed();
                this.go_and_write_unless_keyed(press, window, cx, move |this, cx| {
                    this.switch_workspace(i, cx)
                })
            }))
            .when(!self.fixture, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        this.workspace_menu
                            .right_clicked(menu_for, press, window, cx);
                        cx.notify();
                    }),
                )
                .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                    this.workspace_menu.keyed(menu_for, window, cx);
                    cx.notify();
                }))
                .key_context(ICON_CONTEXT)
                .aria_description(format!(
                    "{} says what's going on there",
                    shortcut::spoken(keys::WHATS_THERE.shown())
                ))
                .on_action(cx.listener(move |this, _: &WhatsThere, window, cx| {
                    this.toggle_whats_there(id, window, cx)
                }))
                .on_action(cx.listener(|this, _: &CloseTopmost, window, cx| {
                    if !this.close_whats_there(window, cx) {
                        cx.propagate();
                    }
                }))
                .children(self.render_workspace_menu(ws, Hangs::Rail, cx))
            })
            .child(self.workspace_icon(ws, size).render(size));
        let mark = match attention {
            Attention::None => None,
            Attention::Unread => Some(dot_on_corner(&t)),
            Attention::ForYou(number) => Some(
                number_on_corner(number, &t).debug_selector(move || format!("number-on-ws-{i}")),
            ),
        };
        let speaker = talks
            .then(|| speaker_on_corner(&t).debug_selector(move || format!("speaker-on-ws-{i}")));
        // Beside it, or the ring would go over them.
        div()
            .flex_none()
            .relative()
            .child(tile)
            .children(mark)
            .children(speaker)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
    use yapp_domain::{ProfileColour, Role};
    use yapp_protocol::look::{IconDto, LookDto};

    use crate::a11y_tree;
    use crate::new_item::{NewItem, NewItemDialog};
    use crate::running::RunPage;
    use crate::shell::ModalKind;
    use crate::shell_fixture::{Opened, message, open, person, workspace};
    use crate::workspace_icon::Mark;

    fn menu(o: &mut Opened<'_>) -> Option<String> {
        let tree = a11y_tree::tree(o.cx);
        let menus = tree.with_role("Menu");
        menus.first().and_then(|m| m.label.clone())
    }

    fn rows(o: &mut Opened<'_>) -> Vec<String> {
        let tree = a11y_tree::tree(o.cx);
        let rows = tree.with_role("MenuItem").into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }

    fn right_click(o: &mut Opened<'_>, tile: &'static str) {
        let at = o.cx.debug_bounds(tile).expect("drawn").center();
        o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
    }

    #[gpui::test]
    fn a_right_click_opens_that_workspaces_menu_and_acts_there(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Owner, &["general"]);
        let work = workspace("Work", Role::Member, &["general"]);
        let there = work.channels[0].id;
        let hello = message(there, 1, &person("Mira"), "hello");
        let mut o = open(cx, vec![home, work], vec![hello]);
        right_click(&mut o, "ws-1");
        assert_eq!(menu(&mut o).as_deref(), Some("Work"));
        assert_eq!(rows(&mut o)[0], "Mark all as read");
        assert!(rows(&mut o).contains(&"Leave workspace".to_owned()));
        assert!(
            !rows(&mut o).contains(&"Catch up".to_owned()),
            "it would take you away"
        );

        o.cx.simulate_keystrokes("home enter");
        assert!(
            o.until(move |s| s.client.unread(there).unwrap() == 0),
            "marked read, though another workspace is open"
        );
        assert_eq!(o.shell(|s, _, _| s.ws_ix), 0, "you stay where you were");
    }

    #[gpui::test]
    fn an_icon_is_as_chosen_and_as_you_want_to_see_it(cx: &mut TestAppContext) {
        let home = workspace("Night Owls", Role::Member, &["general"]);
        let id = home.id;
        let mut o = open(cx, vec![home], vec![]);
        let icon = |o: &mut Opened<'_>| {
            o.shell(|s, _, cx| {
                cx.notify();
                s.workspace_icon(&s.workspaces[0], 36.0)
            })
        };
        assert_eq!(icon(&mut o).mark, Mark::Letters("NO".into()));
        let look = LookDto {
            colour: Some(ProfileColour::Rose),
            icon: IconDto::Emoji {
                emoji: "🦉".into()
            },
            ..LookDto::default()
        };
        o.shell(|s, _, _| s.client.pretend_look(id, look));
        assert_eq!(icon(&mut o).mark, Mark::Emoji("🦉".into()));
        assert_eq!(icon(&mut o).colour, ProfileColour::Rose);
        let own = yapp_client_core::OwnLook {
            colour: Some(ProfileColour::Teal),
            ..Default::default()
        };
        o.shell(|s, _, _| s.client.set_own_look(id, own).unwrap());
        assert_eq!(icon(&mut o).colour, ProfileColour::Teal);
    }

    #[gpui::test]
    fn the_keys_open_it_from_an_icon_and_come_back_there(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general"]));
        let mut o = open(cx, both.into(), vec![]);
        o.tab_to("Workspace Work");
        o.cx.simulate_keystrokes("shift-f10");
        assert_eq!(menu(&mut o).as_deref(), Some("Work"));
        o.cx.simulate_keystrokes("escape");
        assert_eq!(menu(&mut o), None);
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Workspace Work"));
    }

    #[gpui::test]
    fn a_screen_reader_hears_which_workspace_is_open(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general"]));
        let there = both[1].channels[0].id;
        let hello = message(there, 1, &person("Mira"), "hello");
        let mut o = open(cx, both.into(), vec![hello]);
        let icons = |o: &mut Opened<'_>| {
            let mut names = a11y_tree::tree(o.cx).buttons_in("Workspaces");
            names.retain(|name| name.starts_with("Workspace "));
            names
        };
        assert_eq!(
            icons(&mut o),
            ["Workspace Home, open", "Workspace Work, unread"]
        );
        o.shell(|s, _, cx| {
            s.switch_workspace(1, cx);
            cx.notify();
        });
        let now = icons(&mut o);
        assert_eq!(now[0], "Workspace Home");
        assert!(now[1].starts_with("Workspace Work, open"), "{now:?}");
    }

    #[gpui::test]
    fn something_new_there_is_made_there(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Admin, &["general"]));
        let mut o = open(cx, both.into(), vec![]);
        right_click(&mut o, "ws-1");
        assert_eq!(
            rows(&mut o)[..3],
            ["Run Work…", "Invite people", "New channel"]
        );
        o.cx.simulate_keystrokes("home down down enter");
        let dialog = o.shell(|s, _, _| s.modal_view::<NewItemDialog>(ModalKind::NewItem));
        let item = dialog
            .expect("open")
            .read_with(o.cx, |d, _| d.item().clone());
        assert!(
            matches!(&item, NewItem::Channel { workspace_name, .. } if workspace_name == "Work"),
            "in the workspace the menu was opened on"
        );
    }

    #[gpui::test]
    fn a_new_section_is_offered_only_where_its_seen(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Admin, &["general"]));
        let mut o = open(cx, both.into(), vec![]);
        o.shell(|s, _, _| s.client.pretend_server_has_sections_for_tests());
        let new_section = "New section".to_owned();
        right_click(&mut o, "ws-1");
        assert_eq!(menu(&mut o).as_deref(), Some("Work"));
        assert!(!rows(&mut o).contains(&new_section), "Home is the open one");
        o.cx.simulate_keystrokes("escape");
        right_click(&mut o, "ws-0");
        assert_eq!(menu(&mut o).as_deref(), Some("Home"));
        assert!(rows(&mut o).contains(&new_section));
    }

    #[gpui::test]
    fn run_there_leads_to_the_welcome_page_there(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Owner, &["general"]));
        let mut o = open(cx, both.into(), vec![]);
        o.shell(|s, window, cx| {
            let (id, me) = (s.workspaces[1].id, s.workspaces[1].standing);
            s.client.pretend_all_to_run(id, me);
            s.open_run(1, RunPage::Welcome, window, cx).expect("yours");
        });
        o.tab_to("Show the welcome page");
        o.press("enter");
        assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Welcome)));
        a11y_tree::tree(o.cx).labelled("Welcome to Work");
    }

    #[gpui::test]
    fn an_invite_to_another_workspace_doesnt_land_in_the_open_channel(cx: &mut TestAppContext) {
        let both = ["Home", "Work"].map(|name| workspace(name, Role::Admin, &["general"]));
        let open_channel = both[0].channels[0].id;
        let mut o = open(cx, both.into(), vec![]);
        o.shell(|s, _, cx| s.select_channel(open_channel, cx));
        assert_eq!(o.shell(|s, _, _| s.landing_in(0)), Some(open_channel));
        assert_eq!(o.shell(|s, _, _| s.landing_in(1)), None);
    }

    #[gpui::test]
    fn in_a_low_window_the_open_icon_and_the_one_with_the_keys_stay_in_view(
        cx: &mut TestAppContext,
    ) {
        let many: Vec<_> = (1..=14)
            .map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]))
            .collect();
        let mut o = open(cx, many, vec![]);
        o.cx.simulate_resize(size(px(700.0), px(400.0)));
        o.cx.run_until_parked();
        let in_view = |o: &mut Opened<'_>, tile| {
            let at = o.cx.debug_bounds(tile).expect("drawn");
            at.top() >= px(0.0) && at.bottom() <= px(400.0)
        };
        assert!(!in_view(&mut o, "ws-13"), "the test needs too many");
        o.shell(|s, _, cx| {
            s.switch_workspace(13, cx);
            cx.notify();
        });
        assert!(in_view(&mut o, "ws-13"), "the open one");

        o.tab_to("Workspace Place 1");
        assert!(in_view(&mut o, "ws-0"), "the one with the keys");
        o.cx.simulate_keystrokes("shift-f10");
        o.shell(|_, _, cx| cx.notify());
        assert!(menu(&mut o).is_some());
        assert!(in_view(&mut o, "ws-0"), "also while its menu has them");
        o.cx.simulate_keystrokes("escape");
        assert!(in_view(&mut o, "ws-0"), "and once they're back");
        o.tab_to("New workspace");
        assert!(
            in_view(&mut o, "new-workspace"),
            "and the button after them"
        );
    }

    #[gpui::test]
    fn a_wheel_over_the_rail_is_left_alone(cx: &mut TestAppContext) {
        let many: Vec<_> = (1..=14)
            .map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]))
            .collect();
        let mut o = open(cx, many, vec![]);
        o.cx.simulate_resize(size(px(700.0), px(400.0)));
        o.cx.run_until_parked();
        let first = o.cx.debug_bounds("ws-0").expect("drawn");
        o.cx.simulate_event(gpui::ScrollEvent {
            position: first.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
            ..Default::default()
        });
        o.shell(|_, _, cx| cx.notify());
        let now = o.cx.debug_bounds("ws-0").expect("drawn");
        assert!(
            now.top() < first.top(),
            "it scrolled, and a new draw keeps it there"
        );
    }
}
