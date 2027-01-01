//! Where you are inside a page, and the way back, as two things: "[‹] Docs / Raids / Bosses".
//! [`back_button`] is a framed arrow, and [`path`] says where you are: the names before the last
//! lead there. Where there's only one before it, that's [`out_of`] and [`inside`].
//!
//! The keys that do the same as the button are [`crate::keys::BACK`] and its like: they ask for
//! [`GoBack`], and what's around the keys goes back.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, ContainerQuery, Div, ElementId, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, container_query, div,
    prelude::FluentBuilder as _, px,
};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::tooltip::Tooltip;
use crate::ui_font::{ui_font, width_of};

actions!(yapp, [GoBack]);

/// The widest a name before the last gets, with the room around it.
const NAME_MOST: f32 = 160.0;
/// As high as the smallest thing to press.
const NAME_HIGH: f32 = 24.0;
/// What a name has around it: its padding and its frame.
const AROUND: f32 = 10.0;
/// So much of the last name stays before the first one goes behind "…" too.
const HERE_LEAST: f32 = 120.0;

type Go = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The way back to `to`, as `key` does if one goes there: a framed button with only the arrow, so
/// it isn't taken for a part of the path beside it.
pub(crate) fn back_button(
    id: impl Into<SharedString>,
    to: &str,
    key: Option<String>,
    t: &Theme,
) -> Stateful<Div> {
    let button = IconButton::new(id.into(), Icon::Previous, format!("Back to {to}"));
    let button = match key {
        Some(key) => button.shortcut(key),
        None => button,
    };
    button.build(t).border_color(t.colors.line)
}

/// A name on the path before the last. Pressed, it leads there.
pub(crate) struct Place {
    name: SharedString,
    /// What's shown of a name that's too long.
    cut: Option<SharedString>,
    more: Option<SharedString>,
    go: Go,
}

impl Place {
    pub(crate) fn new(
        name: impl Into<SharedString>,
        go: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Place {
        Place {
            name: name.into(),
            cut: None,
            more: None,
            go: Rc::new(go),
        }
    }

    /// What's to know about it besides its name.
    pub(crate) fn says(mut self, more: Option<SharedString>) -> Place {
        self.more = more;
        self
    }
}

/// Where you are: the last name on the path.
pub(crate) struct Here {
    pub(crate) id: &'static str,
    pub(crate) name: SharedString,
    /// What a screen reader says, where the name alone doesn't tell.
    pub(crate) says: SharedString,
}

impl Here {
    pub(crate) fn new(id: &'static str, name: impl Into<SharedString>) -> Here {
        let name = name.into();
        Here {
            id,
            says: name.clone(),
            name,
        }
    }
}

/// "Docs / Raids / Bosses", in the room that's left beside what else is in the header. With too
/// little of it the middle names go behind "…", which `behind` draws for those it's given; it's
/// asked with none too, when all of them are shown. Then the last name is cut.
pub(crate) fn path(
    id: &'static str,
    mut names: Vec<Place>,
    here: Here,
    behind: impl FnOnce(Range<usize>, &mut Window, &mut App) -> Option<AnyElement> + 'static,
    t: &Theme,
) -> ContainerQuery {
    let t = *t;
    container_query(move |room, window, cx| {
        let gap = f32::from(Theme::space(1));
        let wide = |words: &str, weight| {
            let mut font = ui_font();
            font.weight = weight;
            f32::from(width_of(window.text_system(), words, t.size.body, font))
        };
        let after = 2.0 * gap + wide("/", FontWeight::NORMAL);
        let whole = |name: &str| wide(name, FontWeight::NORMAL) + AROUND;
        for place in &mut names {
            place.cut = cut(&place.name, |words| whole(words) <= NAME_MOST);
        }
        let shown = names.iter().map(|p| p.cut.as_ref().unwrap_or(&p.name));
        let widths: Vec<f32> = shown.map(|name| whole(name) + after).collect();
        let dots = whole("…").max(NAME_HIGH) + after;
        let last = gap + AROUND / 2.0 + wide(&here.name, FontWeight::MEDIUM);
        let room = f32::from(room.width);
        let hidden = hidden(&widths, last, dots, room);
        let is_cut = taken(&widths, &hidden, dots) + last > room;

        let asked = match names.len() {
            // Back leads there too.
            1 => 0..0,
            _ => hidden.clone(),
        };
        let mut behind = behind(asked, window, cx);
        let mut shown = Vec::new();
        for (ix, place) in names.into_iter().enumerate() {
            let part = match hidden.contains(&ix) {
                // It has the place of the first of them.
                true => behind.take(),
                false => {
                    let whole = place.cut.as_ref().map(|_| place.name.clone());
                    let hint = place.more.clone().or(whole);
                    Some(name((id, ix), place, hint, &t).into_any_element())
                }
            };
            shown.extend(part.map(|part| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(gap))
                    .child(part)
                    .child(slash(&t))
            }));
        }
        let before = div()
            .id(id)
            .role(Role::Navigation)
            .aria_label("Where this is")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(gap))
            .children(shown);
        let whole = here.name.clone();
        let here = div()
            .id(here.id)
            .debug_selector(move || here.id.to_owned())
            .role(Role::Heading)
            .aria_label(here.says)
            .when(is_cut, |d| d.tooltip(Tooltip::builder(whole, t)))
            .flex_1()
            .min_w_0()
            // As far from its "/" as the others are.
            .ml(px(gap + AROUND / 2.0))
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .child(here.name);
        div()
            .size_full()
            .flex()
            .items_center()
            .child(before)
            .child(here)
    })
    .flex_1()
    .min_w_0()
    .h(px(t.layout.icon_button))
}

/// As much of `name` as `fits` with a "…" after it, if all of it doesn't. Its box is then as wide
/// as what's left of it, so the "/" after it is as near as after any other. A letter keeps its
/// accent, and a joined emoji stays whole.
fn cut(name: &str, fits: impl Fn(&str) -> bool) -> Option<SharedString> {
    if fits(name) {
        return None;
    }
    let ends: Vec<usize> = name.grapheme_indices(true).map(|(at, _)| at).collect();
    let left = |end: usize| format!("{}…", name[..end].trim_end());
    let fitting = ends.partition_point(|end| fits(&left(*end)));
    Some(left(ends[fitting.saturating_sub(1)]).into())
}

/// Which names go behind "…" where there's `room`, of `names` as wide as they are with what comes
/// after them: of the middle ones as few as it takes, from the top down. If the last one, `here`,
/// is cut to nearly nothing even so, all.
fn hidden(names: &[f32], here: f32, dots: f32, room: f32) -> Range<usize> {
    let all = names.len().max(1);
    let fits = |hidden: &Range<usize>, here: f32| taken(names, hidden, dots) + here <= room;
    let fewest = (1..=all).map(|to| 1..to).find(|h| fits(h, here));
    let middle = || Some(1..all).filter(|h| fits(h, here.min(HERE_LEAST)));
    fewest.or_else(middle).unwrap_or(0..names.len())
}

/// How wide it is before the last name, with those `hidden` behind "…". One alone has no "…".
fn taken(names: &[f32], hidden: &Range<usize>, dots: f32) -> f32 {
    let shown = (names.iter().enumerate()).filter(|(ix, _)| !hidden.contains(ix));
    let shown: f32 = shown.map(|(_, wide)| wide).sum();
    match hidden.is_empty() || names.len() == 1 {
        true => shown,
        false => shown + dots,
    }
}

/// "[‹] Roles", before [`inside`] and the name of what you're in: `back`, and beside it the name of
/// what it leads to, which does the same.
pub(crate) fn out_of(
    back: Stateful<Div>,
    to: impl Into<SharedString>,
    go: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> Div {
    let to = Place::new(to, go);
    let go = to.go.clone();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .child(back.on_click(move |click, window, cx| go(click, window, cx)))
        .child(name(("way-out", 0), to, None, t))
}

/// How wide [`out_of`] is with a "/" after it, and a gap between them.
pub(crate) fn wide_out_of(to: &str, t: &Theme, window: &Window) -> f32 {
    let wide = |words: &str| {
        f32::from(width_of(
            window.text_system(),
            words,
            t.size.body,
            ui_font(),
        ))
    };
    let gaps = 2.0 * f32::from(Theme::space(1));
    t.layout.icon_button + (wide(to) + AROUND).min(NAME_MOST) + wide("/") + gaps
}

/// Between the way back and the name of what you're in, in a row with a gap of 4.
pub(crate) fn inside(t: &Theme) -> Div {
    slash(t).pr(px(AROUND / 2.0))
}

/// Between two names of a path.
fn slash(t: &Theme) -> Div {
    div()
        .debug_selector(|| "slash".to_owned())
        .flex_none()
        .text_color(t.colors.muted)
        .child("/")
}

fn name(
    (id, ix): (&'static str, usize),
    place: Place,
    hint: Option<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let (theme, go) = (*t, place.go);
    part((id, ix), t)
        .debug_selector(move || format!("{id}-{ix}"))
        .role(Role::Link)
        .aria_label(place.name.clone())
        .when_some(place.more, |d, more| d.aria_description(more))
        .when_some(hint, |d, hint| d.tooltip(Tooltip::builder(hint, theme)))
        .on_click(move |click, window, cx| go(click, window, cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(place.cut.unwrap_or(place.name)),
        )
}

/// "…" for the names `behind` it ("Raids / Bosses"). Its press is the owner's, and so is the menu,
/// which has the tooltip's place while it `is_open`.
pub(crate) fn dots(id: &'static str, behind: String, is_open: bool, t: &Theme) -> Stateful<Div> {
    part(id, t)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(SharedString::from(format!("More of the path: {behind}")))
        .aria_expanded(is_open)
        .when(!is_open, |d| d.tooltip(Tooltip::builder(behind, *t)))
        .min_w(px(NAME_HIGH))
        .justify_center()
        .child("…")
}

/// Something on the path that can be pressed.
fn part(id: impl Into<ElementId>, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    reachable(div().id(id))
        .flex_none()
        .max_w(px(NAME_MOST))
        .h(px(NAME_HIGH))
        .px(px(AROUND / 2.0 - 1.0))
        .flex()
        .items_center()
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_color(c.muted)
        .hover(|s| s.bg(c.hover).text_color(c.text))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, FocusHandle, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext,
        size,
    };

    use super::*;
    use crate::{a11y_tree, form};

    #[test]
    fn the_middle_names_go_first_and_from_the_top() {
        let names = [50.0, 60.0, 70.0, 80.0];
        // All of them are 260 wide, and the last 100.
        for (room, gone) in [
            (360.0, 1..1),
            (359.0, 1..2),
            (330.0, 1..2),
            (329.0, 1..3),
            (260.0, 1..3),
            (259.0, 1..4),
            (180.0, 1..4),
            // Not all of the last fits any more, whatever goes.
            (179.0, 0..4),
            (10.0, 0..4),
        ] {
            assert_eq!(hidden(&names, 100.0, 30.0, room), gone, "{room}");
        }
    }

    #[test]
    fn a_long_last_name_is_cut_before_the_first_one_goes() {
        let names = [50.0, 60.0, 70.0];
        assert_eq!(hidden(&names, 900.0, 30.0, 300.0), 1..3);
        assert_eq!(hidden(&names, 900.0, 30.0, 80.0 + HERE_LEAST), 1..3);
        assert_eq!(hidden(&names, 900.0, 30.0, 79.0 + HERE_LEAST), 0..3);
    }

    #[test]
    fn one_name_alone_stays_or_goes_without_dots() {
        assert_eq!(hidden(&[50.0], 100.0, 30.0, 150.0), 1..1);
        assert_eq!(hidden(&[50.0], 900.0, 30.0, 170.0), 1..1);
        assert_eq!(hidden(&[50.0], 900.0, 30.0, 169.0), 0..1);
        assert_eq!(taken(&[50.0], &(0..1), 30.0), 0.0);
        assert_eq!(hidden(&[], 100.0, 30.0, 50.0), 0..0);
    }

    /// A header with a button at its right end. Tab goes round in it.
    struct Header {
        scope: FocusHandle,
        names: Vec<&'static str>,
        here: &'static str,
        went: Vec<String>,
    }

    impl Render for Header {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let names = self.names.clone();
            let places = names.iter().map(|name| {
                let name = *name;
                Place::new(
                    name,
                    cx.listener(move |this, _, _, _| this.went.push(name.into())),
                )
            });
            let places = places.collect();
            let behind = move |gone: Range<usize>, _: &mut Window, _: &mut App| {
                let gone = &names[gone];
                (!gone.is_empty())
                    .then(|| dots("dots", gone.join(" / "), false, &t).into_any_element())
            };
            let back = back_button("back", "Docs", Some("escape".into()), &t);
            form::trap_focus(div().id("header"), &self.scope)
                .w_full()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .text_size(px(t.size.body))
                .child(back.on_click(cx.listener(|this, _, _, _| this.went.push("Back".into()))))
                .child(path(
                    "way",
                    places,
                    Here::new("here", self.here),
                    behind,
                    &t,
                ))
                .child(IconButton::new("more", Icon::More, "More").build(&t))
        }
    }

    fn header<'a>(
        cx: &'a mut TestAppContext,
        names: &[&'static str],
        here: &'static str,
        wide: f32,
    ) -> (gpui::Entity<Header>, &'a mut VisualTestContext) {
        cx.update(crate::keys::bind_keys);
        let names = names.to_vec();
        let (header, cx) = cx.add_window_view(|window, cx| {
            let scope = cx.focus_handle();
            window.focus(&scope, cx);
            Header {
                scope,
                names,
                here,
                went: Vec::new(),
            }
        });
        cx.simulate_resize(size(px(wide), px(100.0)));
        cx.run_until_parked();
        (header, cx)
    }

    #[gpui::test]
    fn back_is_a_button_and_the_names_before_the_last_are_links(cx: &mut TestAppContext) {
        let (header, cx) = header(cx, &["Docs", "Raids"], "Bosses", 900.0);
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Button", "Back to Docs"));
        assert!(tree.has("Link", "Docs") && tree.has("Link", "Raids"));
        assert_eq!(tree.with_role("Link").len(), 2);
        assert_eq!(tree.one("Heading").label.as_deref(), Some("Bosses"));
        assert_eq!(
            crate::reach_tests::round(cx),
            ["Back to Docs", "Docs", "Raids", "More"]
        );
        let square = px(Theme::load(false).layout.icon_button);
        let back = cx.debug_bounds("back").expect("drawn");
        assert_eq!(back.size, size(square, square));
        for what in ["back", "way-0", "way-1"] {
            let at = cx.debug_bounds(what).expect(what);
            cx.simulate_click(at.center(), Modifiers::none());
        }
        let went = header.read_with(cx, |h, _| h.went.clone());
        assert_eq!(went, ["Back", "Docs", "Raids"]);
    }

    #[gpui::test]
    fn the_last_name_is_as_far_from_its_slash_as_the_one_before(cx: &mut TestAppContext) {
        let (_, cx) = header(cx, &["Docs"], "Bosses", 900.0);
        let mut at = |what| cx.debug_bounds(what).expect(what);
        let (before, slash, here) = (at("way-0"), at("slash"), at("here"));
        let to_name = slash.left() - (before.right() - px(AROUND / 2.0));
        assert_eq!(here.left() - slash.right(), to_name);
    }

    #[test]
    fn a_name_is_never_cut_inside_a_letter() {
        let fits = |most: usize| move |words: &str| words.chars().count() <= most;
        // "é" as "e" with its accent after it, and a family of three joined to one picture.
        assert_eq!(cut("Cafe\u{301} at noon", fits(5)).unwrap(), "Caf…");
        assert_eq!(cut("Cafe\u{301} at noon", fits(6)).unwrap(), "Cafe\u{301}…");
        let family = "Us \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} at home";
        for most in 4..9 {
            assert_eq!(cut(family, fits(most)).unwrap(), "Us…", "{most}");
        }
        assert_eq!(cut(family, fits(9)).unwrap(), format!("{}…", &family[..21]));
    }

    #[gpui::test]
    fn a_cut_name_takes_no_more_room_than_whats_left_of_it(cx: &mut TestAppContext) {
        let names = [
            "What everyone should have read",
            "Everything about the bosses and their friends",
            "Wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww",
        ];
        let (_, cx) = header(cx, &names, "Your copy", 1400.0);
        let size = Theme::load(false).size.body;
        let wide = |words: &str, cx: &mut VisualTestContext| {
            cx.update(|window, _| f32::from(width_of(window.text_system(), words, size, ui_font())))
        };
        for (ix, name) in names.into_iter().enumerate() {
            let cuts = name.char_indices().rev();
            let mut cuts = cuts.map(|(end, _)| format!("{}…", name[..end].trim_end()));
            let left = cuts.find(|cut| wide(cut, cx) + AROUND <= NAME_MOST);
            let left = wide(&left.expect("some of it fits"), cx) + AROUND;
            let at = cx.debug_bounds(["way-0", "way-1", "way-2"][ix]);
            let is = f32::from(at.expect("drawn").size.width);
            assert!((is - left).abs() < 1.0, "{name}: {is}, not {left}");
            assert!(
                a11y_tree::tree(cx).has("Link", name),
                "{name} is told whole"
            );
        }
    }

    #[gpui::test]
    fn in_any_room_the_buttons_stay_whole_and_all_names_are_told(cx: &mut TestAppContext) {
        let names = ["Docs", "Raids", "Everything about the bosses", "Kept"];
        let here = "What everyone should have read before the first evening";
        let (_, cx) = header(cx, &names, here, 1400.0);
        assert!(cx.debug_bounds("dots").is_none(), "there's room for all");
        for wide in (120..=1400).rev().step_by(10) {
            cx.simulate_resize(size(px(wide as f32), px(100.0)));
            cx.run_until_parked();
            for button in ["back", "more"] {
                let at = cx.debug_bounds(button).expect(button);
                assert_eq!(at.size.width, at.size.height, "{button}, {wide}");
                assert!(at.right() <= px(wide as f32), "{button}, {wide}: {at:?}");
            }
            let tree = a11y_tree::tree(cx);
            assert!(tree.has("Heading", here), "{wide}");
            let behind = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            let behind = behind.filter_map(|l| l.strip_prefix("More of the path: "));
            let behind: Vec<_> = behind.flat_map(|l| l.split(" / ")).collect();
            for name in names {
                let is_shown = tree.has("Link", name);
                assert!(is_shown != behind.contains(&name), "{name}, {wide}");
            }
        }
        assert!(cx.debug_bounds("dots").is_some());
    }
}
