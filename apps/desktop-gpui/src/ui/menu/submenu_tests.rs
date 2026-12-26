//! Submenus beside their menu: by the pointer, with its safe triangle, and by the keys, and
//! what happens where there's no room or an item goes.

use std::time::Duration;

use gpui::{Modifiers, Render, TestAppContext, VisualTestContext, point, size};

use super::state::Why;
use super::*;
use crate::a11y_tree;

const NAMES: [&str; 8] = ["Ada", "Bo", "Cy", "Di", "Eli", "Flo", "Gus", "Hal"];

const LONG: &str = "Remove from the workspace";

/// A menu at `at`: Copy, Names (with one of eight), Mute (with An hour, and Longer, with
/// Never and Always), and after a line Delete.
struct Nest {
    keys: MenuState,
    at: Point<Pixels>,
    /// How often each name is there.
    names: usize,
    /// [`LONG`] is among them.
    long_name: bool,
    /// Mute is there, and may be chosen.
    mutes: bool,
    /// What's above Copy.
    more: Vec<&'static str>,
    heard: Vec<MenuEvent<&'static str>>,
}

impl Render for Nest {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(false);
        let plain = |label: &'static str| MenuItem::new(label, label);
        let names = NAMES.iter().cycle().take(NAMES.len() * self.names);
        let names = names.fold(Menu::new("names", "Names"), |menu, name| {
            menu.item(plain(name))
        });
        let names = match self.long_name {
            true => names.item(plain(LONG)),
            false => names,
        };
        let longer = Menu::new("longer", "Longer")
            .item(plain("Never").enabled(false))
            .item(plain("Always"));
        let mute = Menu::new("mute", "Mute")
            .item(plain("An hour"))
            .item(plain("Longer").submenu(longer));
        let menu = self
            .more
            .iter()
            .fold(Menu::new("first", "First"), |menu, label| {
                menu.item(plain(label))
            });
        let mut menu = (menu.item(plain("Copy"))).item(plain("Names").submenu(names));
        if self.mutes {
            menu = menu.item(plain("Mute").submenu(mute));
        }
        let menu = menu.separator().item(plain("Delete")).build(
            &self.keys,
            |this: &mut Self| &mut this.keys,
            |this, event, _, cx| {
                this.heard.push(event);
                cx.notify();
            },
            &t,
            cx,
        );
        div().size_full().child(floating(
            menu,
            Anchor::TopLeft,
            Point::default(),
            Some(self.at),
        ))
    }
}

struct Nested<'a> {
    view: gpui::Entity<Nest>,
    cx: &'a mut VisualTestContext,
}

/// [`Nest`] open at `x` in a window `wide` and 400 high.
fn nest(x: f32, wide: f32, cx: &mut TestAppContext) -> Nested<'_> {
    cx.update(crate::keys::bind_keys);
    let (view, cx) = cx.add_window_view(|_, cx| Nest {
        keys: MenuState::new(cx),
        at: point(px(x), px(40.0)),
        names: 1,
        long_name: false,
        mutes: true,
        more: Vec::new(),
        heard: Vec::new(),
    });
    cx.simulate_resize(size(px(wide), px(400.0)));
    cx.update(|window, cx| view.update(cx, |v, cx| v.keys.opened(window, cx)));
    cx.run_until_parked();
    Nested { view, cx }
}

impl Nested<'_> {
    fn row(&mut self, label: &'static str) -> gpui::Bounds<Pixels> {
        let row = self.drawn(label);
        row.unwrap_or_else(|| panic!("{label} isn't drawn"))
    }

    fn drawn(&mut self, label: &'static str) -> Option<gpui::Bounds<Pixels>> {
        self.cx.debug_bounds(format!("menu: {label}").leak())
    }

    /// How wide `label` is in a menu, uncut.
    fn words(&mut self, label: &'static str) -> Pixels {
        self.cx.update(|window, _| {
            let run = gpui::TextRun {
                len: label.len(),
                font: crate::ui_font::ui_font(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = px(Theme::load(false).size.body);
            let line = window.text_system().layout_line(label, size, &[run], None);
            line.width
        })
    }

    fn move_to(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.cx.run_until_parked();
    }

    /// The pointer goes to `at` in steps, taking 10 ms for each.
    fn sweep(&mut self, from: Point<Pixels>, to: Point<Pixels>, steps: usize) {
        for i in 0..=steps {
            let part = i as f32 / steps as f32;
            self.move_to(from + (to - from) * part);
            self.wait(10);
        }
    }

    fn wait(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
    }

    fn hover(&mut self, label: &'static str) {
        let at = self.row(label).center();
        self.move_to(at);
    }

    fn click(&mut self, label: &'static str) {
        let at = self.row(label).center();
        self.cx.simulate_click(at, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn change(&mut self, change: impl FnOnce(&mut Nest)) {
        self.view.update(self.cx, |v, cx| {
            change(v);
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    /// The menus on screen, by name.
    fn menus(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let mut names: Vec<_> = tree
            .with_role("Menu")
            .iter()
            .filter_map(|m| m.label.clone())
            .collect();
        names.sort();
        names
    }

    /// The item the keys are on.
    fn lit(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let active = tree.active.clone()?;
        tree.nodes.iter().find(|n| n.key == active)?.label.clone()
    }

    /// What was chosen since the last time.
    fn chosen(&mut self) -> Vec<MenuEvent<&'static str>> {
        let heard = self
            .view
            .update(self.cx, |v, _| std::mem::take(&mut v.heard));
        let told = |e: &MenuEvent<_>| !matches!(e, MenuEvent::Opened(_));
        heard.into_iter().filter(told).collect()
    }
}

fn rest() -> u64 {
    Why::Rest.lasts().as_millis() as u64
}

#[gpui::test]
fn resting_on_an_item_opens_its_submenu_beside_the_menu(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.hover("Names");
    n.wait(rest() - 10);
    assert_eq!(n.menus(), ["First"], "passing over it opens nothing");
    n.wait(10);
    assert_eq!(n.menus(), ["First", "Names"]);
    assert_eq!(n.lit().as_deref(), Some("Names"), "still, in the first");
    // Right beside it, level with its row and with no gap.
    let (row, first) = (n.row("Names"), n.row("Ada"));
    assert!(
        first.left() - px(1.0) < row.right() + px(1.0),
        "{row:?} {first:?}"
    );
    assert!((first.top() - row.top()).abs() < px(2.0));
    assert!(n.drawn("Back").is_none());
    n.click("Cy");
    assert_eq!(n.chosen(), [MenuEvent::Chose("Cy")]);
}

#[gpui::test]
fn a_click_opens_it_at_once_and_a_second_changes_nothing(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    for _ in 0..2 {
        n.click("Mute");
        assert_eq!(n.menus(), ["First", "Mute"]);
    }
    n.click("Names");
    assert_eq!(n.menus(), ["First", "Names"], "one at a time");
    n.click("Copy");
    assert_eq!(n.chosen(), [MenuEvent::Chose("Copy")]);
}

#[gpui::test]
fn on_the_way_to_it_other_items_are_only_crossed(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.click("Names");
    // Down over Mute and Delete, to the last.
    let (from, to) = (n.row("Names").center(), n.row("Hal"));
    let to = to.origin + point(px(10.0), px(10.0));
    for steps in [40, 12, 3, 1] {
        n.sweep(from, to, steps);
        assert_eq!(n.menus(), ["First", "Names"], "in {steps} steps");
        assert_eq!(n.lit().as_deref(), Some("Hal"), "in {steps} steps");
        n.wait(1000);
        assert_eq!(n.menus(), ["First", "Names"], "and once there");
        n.move_to(from);
    }
}

#[gpui::test]
fn stopping_on_the_way_gives_the_item_under_the_pointer_its_turn(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.click("Names");
    let from = n.row("Names").center();
    let on_mute = n.row("Mute").center() + point(px(50.0), px(0.0));
    n.sweep(from, on_mute, 6);
    let still = Why::Stopped.lasts().as_millis() as u64;
    n.wait(still - 20);
    assert_eq!(n.menus(), ["First", "Names"]);
    n.wait(20);
    assert_eq!(n.menus(), ["First", "Mute"]);
}

#[gpui::test]
fn turning_away_gives_the_item_under_the_pointer_its_turn(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.click("Names");
    let down = |n: &mut Nested<'_>, label| {
        let at = point(n.row("Names").center().x, n.row(label).center().y);
        n.move_to(at);
    };
    let turned = Why::Turned.lasts().as_millis() as u64;
    down(&mut n, "Mute");
    assert_eq!(n.lit().as_deref(), Some("Names"), "not at once");
    n.wait(turned);
    assert_eq!(n.menus(), ["First", "Mute"]);
    // One without a submenu closes it.
    down(&mut n, "Delete");
    n.wait(turned);
    assert_eq!(n.menus(), ["First"]);
    assert_eq!(n.lit().as_deref(), Some("Delete"));
}

#[gpui::test]
fn coming_back_to_its_item_or_the_submenu_keeps_it(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.click("Names");
    let names = n.row("Names").center();
    n.hover("Mute");
    n.wait(50);
    n.move_to(names);
    n.wait(1000);
    assert_eq!(n.menus(), ["First", "Names"]);
    n.hover("Mute");
    n.wait(50);
    n.hover("Gus");
    n.wait(1000);
    assert_eq!(n.menus(), ["First", "Names"]);
    assert_eq!(n.lit().as_deref(), Some("Gus"));
    // Off the menus altogether: nothing under the pointer wants a turn.
    n.hover("Mute");
    n.move_to(point(px(700.0), px(390.0)));
    n.wait(1000);
    assert_eq!(n.menus(), ["First", "Names"]);
}

#[gpui::test]
fn items_meet_without_a_gap_the_line_included(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    let rows = ["Copy", "Names", "Mute", "Delete"].map(|label| n.row(label));
    for pair in rows.windows(2) {
        assert_eq!(pair[0].bottom(), pair[1].top());
    }
}

#[gpui::test]
fn it_opens_on_the_left_where_there_is_no_room_on_the_right(cx: &mut TestAppContext) {
    let mut n = nest(500.0, 720.0, cx);
    n.click("Names");
    assert_eq!(n.menus(), ["First", "Names"]);
    let (row, last) = (n.row("Names"), n.row("Hal"));
    assert!(last.right() + px(1.0) > row.left() - px(1.0));
    assert!(last.left() < row.left());
    n.sweep(
        row.center(),
        last.top_right() + point(px(-10.0), px(10.0)),
        12,
    );
    assert_eq!(n.lit().as_deref(), Some("Hal"));
}

#[gpui::test]
fn a_menu_is_wide_enough_for_its_widest_item(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    let narrow = n.row("Copy").size.width;
    n.change(|v| v.more = vec![LONG]);
    let (wide, words) = (n.row("Copy").size.width, n.words(LONG));
    assert!(wide > narrow);
    assert!(
        wide >= words + px(48.0),
        "with the icon's place and the ends"
    );
    n.change(|v| v.more = vec!["Keep out of a channel with a name that never seems to end"]);
    assert_eq!(n.row("Copy").size.width, px(fit::MAX_WIDTH - 2.0));
}

/// The narrowest would fit on the right here.
#[gpui::test]
fn a_wide_one_opens_where_there_is_room_for_all_of_it(cx: &mut TestAppContext) {
    let mut n = nest(330.0, 748.0, cx);
    n.click("Names");
    assert!(n.row("Ada").left() > n.row("Copy").left());
    n.keys("escape");
    n.change(|v| v.long_name = true);
    n.click("Names");
    assert_eq!(n.menus(), ["First", "Names"]);
    assert!(n.row(LONG).right() <= n.row("Copy").left() + px(2.0));
}

#[gpui::test]
fn a_long_one_low_in_the_window_moves_up_and_scrolls(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.change(|v| v.at.y = px(260.0));
    n.click("Names");
    let last = n.row("Hal");
    assert!(last.bottom() <= px(400.0) - MARGIN, "moved up");
    n.keys("escape");
    n.change(|v| v.names = 4);
    n.click("Names");
    let window = n.row("Names").top();
    assert!(window < px(400.0));
    n.keys("end");
    // The last name of the last round is the one drawn last.
    let last = n.row("Hal");
    assert!(last.bottom() <= px(400.0) - MARGIN && last.top() >= MARGIN);
}

#[gpui::test]
fn with_no_room_on_either_side_it_takes_the_menus_place(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 380.0, cx);
    n.hover("Mute");
    n.wait(1000);
    assert_eq!(
        n.menus(),
        ["First"],
        "not under a pointer that only rests there"
    );
    // A double click opens it, and does nothing more.
    let at = n.row("Mute").center();
    n.click("Mute");
    let again = |click_count| gpui::MouseDownEvent {
        position: at,
        click_count,
        ..Default::default()
    };
    n.cx.simulate_event(again(2));
    n.cx.simulate_event(gpui::MouseUpEvent {
        position: at,
        click_count: 2,
        ..Default::default()
    });
    n.cx.run_until_parked();
    assert_eq!(n.menus(), ["Mute"]);
    assert_eq!(n.chosen(), []);
    n.click("Back");
    assert_eq!(
        (n.menus(), n.lit().as_deref()),
        (vec!["First".into()], Some("Mute"))
    );
    // By the keys, the first choice is past the way back.
    n.keys("right");
    assert_eq!(n.lit().as_deref(), Some("An hour"));
    n.keys("up");
    assert_eq!(n.lit().as_deref(), Some("Back"));
    n.keys("enter");
    assert_eq!(
        (n.menus(), n.lit().as_deref()),
        (vec!["First".into()], Some("Mute"))
    );
}

#[gpui::test]
fn a_window_made_too_narrow_puts_it_in_the_menus_place(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.keys("down down down right");
    assert_eq!(n.menus(), ["First", "Mute"]);
    n.cx.simulate_resize(size(px(380.0), px(400.0)));
    n.cx.run_until_parked();
    assert_eq!(n.menus(), ["Mute"]);
    assert_eq!(n.lit().as_deref(), Some("An hour"));
    n.keys("escape");
    assert_eq!(n.menus(), ["First"]);
}

#[gpui::test]
fn a_press_on_either_is_not_outside_the_other(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.click("Names");
    for on in ["Ada", "Copy"] {
        let at = n.row(on).center();
        n.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        n.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        // Let go elsewhere: nothing is chosen.
        n.cx.simulate_mouse_up(
            point(px(880.0), px(390.0)),
            MouseButton::Left,
            Modifiers::none(),
        );
        assert_eq!(n.chosen(), [], "{on}");
    }
    let away = point(px(880.0), px(390.0));
    n.cx.simulate_mouse_down(away, MouseButton::Left, Modifiers::none());
    assert_eq!(n.chosen(), [MenuEvent::PressedOutside(Some(away))]);
}

#[gpui::test]
fn right_or_enter_go_to_the_first_choice_and_left_or_escape_back(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    // Copy opens nothing, and there's nowhere to go back to.
    n.keys("down right left");
    assert_eq!(
        (n.menus(), n.lit().as_deref()),
        (vec!["First".into()], Some("Copy"))
    );
    n.keys("down");
    for (there, back) in [("right", "left"), ("enter", "escape")] {
        n.keys(there);
        assert_eq!(n.menus(), ["First", "Names"], "{there}");
        assert_eq!(n.lit().as_deref(), Some("Ada"), "{there}");
        n.keys(back);
        assert_eq!(
            (n.menus(), n.lit().as_deref()),
            (vec!["First".into()], Some("Names")),
            "{back}"
        );
    }
    // ↑ and ↓ stay in it.
    n.keys("right up");
    assert_eq!(n.lit().as_deref(), Some("Hal"));
    n.keys("down");
    assert_eq!(n.lit().as_deref(), Some("Ada"));
    n.keys("enter");
    assert_eq!(n.chosen(), [MenuEvent::Chose("Ada")]);
    n.keys("escape escape");
    assert_eq!(n.chosen(), [MenuEvent::Dismissed]);
}

#[gpui::test]
fn the_keys_go_on_in_one_the_pointer_opened(cx: &mut TestAppContext) {
    for key in ["right", "enter", "down"] {
        let mut cx = cx.clone();
        let mut n = nest(20.0, 900.0, &mut cx);
        n.hover("Names");
        n.wait(rest());
        n.keys(key);
        assert_eq!(n.lit().as_deref(), Some("Ada"), "{key}");
        assert_eq!(n.chosen(), []);
    }
}

#[gpui::test]
fn one_in_a_submenu_goes_on_the_same_way_or_takes_its_place(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.keys("down down down right down right");
    assert_eq!(n.menus(), ["First", "Longer", "Mute"]);
    assert_eq!(n.lit().as_deref(), Some("Always"), "Never can't be chosen");
    n.keys("escape");
    assert_eq!(
        (n.menus(), n.lit().as_deref()),
        (vec!["First".into(), "Mute".into()], Some("Longer"))
    );
    // No third one fits: it's where the second was, and the first stays.
    n.keys("escape");
    n.cx.simulate_resize(size(px(500.0), px(400.0)));
    n.keys("right down right");
    assert_eq!(n.menus(), ["First", "Longer"]);
    assert!(n.drawn("Back").is_some());
    n.keys("left");
    assert_eq!(
        (n.menus(), n.lit().as_deref()),
        (vec!["First".into(), "Mute".into()], Some("Longer"))
    );
}

#[gpui::test]
fn it_closes_when_its_item_goes_and_only_then(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    n.keys("down down down right");
    n.change(|v| v.more = vec!["Pin"]);
    assert_eq!(n.menus(), ["First", "Mute"], "its item moved");
    assert_eq!(n.lit().as_deref(), Some("An hour"));
    n.change(|v| v.mutes = false);
    assert_eq!(n.menus(), ["First"]);
    assert!(
        n.lit().is_some_and(|lit| lit != "Mute"),
        "the keys are on another"
    );
    n.keys("home enter");
    assert_eq!(n.chosen(), [MenuEvent::Chose("Pin")]);
}

#[gpui::test]
fn a_click_is_for_what_it_began_on(cx: &mut TestAppContext) {
    let mut n = nest(20.0, 900.0, cx);
    let at = n.row("Copy").center();
    let press = |n: &mut Nested<'_>, down| {
        match down {
            true => {
                n.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none())
            }
            false => {
                n.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none())
            }
        }
        n.cx.run_until_parked();
    };
    press(&mut n, true);
    n.change(|v| v.more = vec!["Pin"]);
    press(&mut n, false);
    assert_eq!(
        n.chosen(),
        [MenuEvent::Chose("Copy")],
        "Pin came in its place"
    );
    // The one pressed has gone: then it's for nothing.
    press(&mut n, true);
    n.change(|v| v.more.clear());
    press(&mut n, false);
    assert_eq!(n.chosen(), []);
}
