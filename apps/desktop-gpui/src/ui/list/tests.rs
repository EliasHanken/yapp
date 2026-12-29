//! The list as it's drawn, in each of its rooms.

use gpui::{Bounds, Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, size};

use super::*;
use crate::a11y_tree;

const WHO: Column = Column::new("Who", 104.0).in_middle(Wide::Px(18.0));
const WHEN: Column = Column::new("When", 72.0)
    .in_middle(Wide::Px(64.0))
    .in_narrow(Wide::Px(44.0))
    .at_end();
const HERE: Column = Column::new("Here", 80.0)
    .in_middle(Wide::Px(46.0))
    .in_narrow(Wide::AsNeeded);

const LONG: &str = "A name that goes on for longer than any list in any window is ever wide, and \
                    then on a little more, so that it has to be cut";

/// Two rows: one short, at the top, and one long, further in, that the keys are on.
struct Listed(f32);

fn marked(name: &'static str, width: f32) -> AnyElement {
    div()
        .debug_selector(move || name.to_owned())
        .flex_none()
        .size(px(width))
        .into_any_element()
}

impl Render for Listed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (t, room) = (Theme::load(true), Room::of(px(self.0)));
        let short = ListRow::new(room, Role::TreeItem, "Rules", "Rules. Mira, now".into())
            .in_tree(1, Some(marked("arrow", 14.0)))
            .lead(marked("icon 1", 15.0))
            .cell(&HERE, None)
            .cell(&WHO, Some(marked("who 1", 18.0)))
            .cell(&WHEN, Some(marked("when 1", 10.0)));
        let long = ListRow::new(room, Role::TreeItem, LONG, "Long. Leo, now".into())
            .in_tree(3, None)
            .held(Held::Keys { frame: true })
            .lead(marked("icon 2", 15.0))
            .beside(marked("dot", 6.0))
            .path("In a folder with a long name too")
            .cell(&HERE, Some(marked("here 2", 18.0)))
            .cell(&WHO, Some(marked("who 2", 18.0)))
            .cell(&WHEN, Some(marked("when 2", 10.0)))
            .actions(marked("more", 28.0));
        div()
            .w(px(self.0))
            .flex()
            .flex_col()
            .children(column_names("Name", &[HERE, WHO, WHEN], room, &t))
            .child(
                div()
                    .px(px(AROUND))
                    .child(group_name(None, "Studio".into(), Some(2), &t))
                    .child(short.build("one", &t).debug_selector(|| "row 1".into()))
                    .child(long.build("two", &t).debug_selector(|| "row 2".into())),
            )
    }
}

fn drawn(width: f32, cx: &mut TestAppContext) -> &mut VisualTestContext {
    let (_, cx) = cx.add_window_view(move |_, _| Listed(width));
    cx.simulate_resize(size(px(1000.0), px(400.0)));
    cx.run_until_parked();
    cx
}

fn at(cx: &mut VisualTestContext, what: &'static str) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(what)
}

#[test]
fn a_list_loses_columns_by_its_own_width() {
    let rooms = [719.0, 720.0, 419.0, 420.0].map(|w| Room::of(px(w)));
    assert_eq!(
        rooms,
        [Room::Middle, Room::Wide, Room::Narrow, Room::Middle]
    );
}

#[gpui::test]
fn columns_start_in_one_place_however_long_the_name_and_however_deep(cx: &mut TestAppContext) {
    for width in [900.0, 720.0, 560.0, 420.0, 300.0] {
        let cx = drawn(width, cx);
        let (when, more) = (at(cx, "when 1").unwrap(), at(cx, "when 2").unwrap());
        assert_eq!(when.left(), more.left(), "in {width}");
        assert!(more.right() <= px(width - 8.0), "in {width}: {more:?}");
        let who = [at(cx, "who 1"), at(cx, "who 2")];
        match Room::of(px(width)) {
            Room::Narrow => assert_eq!(who, [None, None]),
            _ => assert_eq!(who[0].unwrap().left(), who[1].unwrap().left(), "in {width}"),
        }
        // What stands beside a name that's cut is still there, before the columns.
        let (dot, here) = (at(cx, "dot").unwrap(), at(cx, "here 2").unwrap());
        assert!(dot.right() < here.left(), "in {width}: {dot:?} {here:?}");
        assert_eq!(dot.size.width, px(6.0));
    }
}

#[gpui::test]
fn a_row_is_one_line_high_and_the_next_follows_at_once(cx: &mut TestAppContext) {
    for width in [900.0, 300.0] {
        let cx = drawn(width, cx);
        let (one, two) = (at(cx, "row 1").unwrap(), at(cx, "row 2").unwrap());
        assert_eq!((one.size.height, two.size.height), (px(ROW), px(ROW)));
        assert_eq!(one.bottom(), two.top());
    }
}

#[gpui::test]
fn whats_in_something_stands_further_in_and_less_so_in_a_narrow_list(cx: &mut TestAppContext) {
    for (width, step) in [(900.0, 18.0), (560.0, 18.0), (300.0, 12.0)] {
        let cx = drawn(width, cx);
        let (one, two) = (at(cx, "icon 1").unwrap(), at(cx, "icon 2").unwrap());
        assert_eq!(two.left() - one.left(), px(2.0 * step), "in {width}");
    }
}

#[gpui::test]
fn a_screen_reader_hears_all_of_a_row_and_which_one_the_keys_are_on(cx: &mut TestAppContext) {
    let cx = drawn(900.0, cx);
    let tree = a11y_tree::tree(cx);
    assert!(tree.has("TreeItem", "Rules. Mira, now"));
    assert_eq!(tree.labelled("Long. Leo, now").selected, Some(true));
    assert_eq!(tree.labelled("Rules. Mira, now").selected, None);
}
