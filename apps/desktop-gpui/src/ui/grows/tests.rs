use std::cell::Cell;

use gpui::{
    Context, InteractiveElement as _, Modifiers, MouseButton, ParentElement as _, Render,
    TestAppContext, VisualTestContext, div,
};

use super::*;
use crate::a11y_tree;
use crate::motion::frames::{frame, until_still};
use crate::theme::Theme;
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem};

thread_local! {
    /// The box as it was painted last.
    pub(super) static SEEN: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// Something with a right-click menu, in a window that shows what leaves.
struct Page {
    menu: ContextMenu<()>,
    chose: Vec<&'static str>,
    presses: usize,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(true);
        let menu = Menu::new("actions", "Message")
            .item(MenuItem::new("copy", "Copy text"))
            .item(MenuItem::new("pin", "Pin"))
            .item(MenuItem::new("delete", "Delete"));
        let menu = self.menu.render(
            menu,
            |page: &mut Page| &mut page.menu,
            |page, event, window, cx| {
                page.menu.close(window, cx);
                if let MenuEvent::Chose(what) = event {
                    page.chose.push(what);
                }
                cx.notify();
            },
            &t,
            cx,
        );
        div()
            .id("page")
            .size_full()
            .relative()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|page, _, _, _| page.presses += 1),
            )
            .children(menu)
            .child(leaving())
    }
}

fn page(cx: &mut TestAppContext) -> (gpui::Entity<Page>, &mut VisualTestContext) {
    cx.update(crate::keys::bind_keys);
    SEEN.set(None);
    DRAWN.take();
    cx.add_window_view(|_, cx| Page {
        menu: ContextMenu::new(cx),
        chose: Vec::new(),
        presses: 0,
    })
}

const AT: Point<Pixels> = point(px(200.0), px(120.0));

fn open(page: &gpui::Entity<Page>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.menu.open_at((), AT, window, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
}

fn close(page: &gpui::Entity<Page>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.menu.close(window, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
}

fn seen() -> Bounds<Pixels> {
    SEEN.get().expect("a menu was painted")
}

/// How many are on their way out.
fn going() -> usize {
    DRAWN.with_borrow(|all| all.iter().filter(|one| one.leaves).count())
}

#[gpui::test]
fn a_menu_grows_from_the_pointer_to_its_place_and_rests(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    open(&page, cx);
    assert_eq!(seen(), Bounds::new(AT, size(px(0.0), px(0.0))));
    frame(cx);
    frame(cx);
    let midway = seen();
    let its = cx.debug_bounds("actions").unwrap();
    assert!(midway.size.width > px(0.0) && midway.size.width < its.size.width);
    assert!(until_still(cx) > 0);
    assert_eq!(seen(), its);
    assert_eq!(until_still(cx), 0, "nothing is drawn at rest");
}

#[gpui::test]
fn a_row_can_be_clicked_and_is_read_from_the_first_frame(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    open(&page, cx);
    let first = a11y_tree::tree(cx);
    let pin = cx.debug_bounds("actions").unwrap().center();
    cx.simulate_click(pin, Modifiers::none());
    assert_eq!(page.read_with(cx, |page, _| page.chose.clone()), ["pin"]);
    open(&page, cx);
    until_still(cx);
    let told = |tree: &a11y_tree::A11yTree| {
        let nodes = tree.nodes.iter();
        let nodes = nodes.map(|node| (node.role.clone(), node.label.clone()));
        nodes.collect::<Vec<_>>()
    };
    assert_eq!(told(&first), told(&a11y_tree::tree(cx)));
}

#[gpui::test]
fn a_closed_menu_goes_back_and_is_gone(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    open(&page, cx);
    until_still(cx);
    close(&page, cx);
    assert_eq!(going(), 1);
    assert!(until_still(cx) > 0);
    assert_eq!(DRAWN.with_borrow(Vec::len), 0);
    assert_eq!(until_still(cx), 0);
}

#[gpui::test]
fn opened_again_on_its_way_out_it_goes_on_from_there(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    open(&page, cx);
    until_still(cx);
    let whole = seen();
    close(&page, cx);
    frame(cx);
    open(&page, cx);
    assert!(seen().size.width > whole.size.width / 2.0);
    assert_eq!(going(), 0);
    until_still(cx);
    assert_eq!(seen(), whole);
}

#[gpui::test]
fn what_is_under_one_on_its_way_out_can_be_pressed(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    open(&page, cx);
    until_still(cx);
    close(&page, cx);
    let at = AT + point(px(20.0), px(20.0));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    assert_eq!(going(), 1, "it's still drawn there");
    assert_eq!(page.read_with(cx, |page, _| page.presses), 1);
}

#[gpui::test]
fn with_less_motion_it_is_there_and_gone_at_once(cx: &mut TestAppContext) {
    let (page, cx) = page(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    open(&page, cx);
    assert_eq!(seen(), cx.debug_bounds("actions").unwrap());
    assert_eq!(until_still(cx), 0);
    close(&page, cx);
    assert_eq!(until_still(cx), 0);
    assert_eq!(DRAWN.with_borrow(Vec::len), 0);
}

#[test]
fn it_begins_at_the_edge_nearest_to_what_opened_it() {
    let its = bounds(point(px(100.0), px(100.0)), size(px(200.0), px(300.0)));
    let button = bounds(point(px(120.0), px(420.0)), size(px(30.0), px(30.0)));
    let begins = Begins::There(button).nearest(its);
    assert_eq!(
        begins,
        bounds(point(px(120.0), px(400.0)), size(px(30.0), px(0.0)))
    );
    let corner = Begins::Corner(Anchor::BottomLeft, point(px(0.0), px(-6.0))).nearest(its);
    assert_eq!(corner.origin, point(px(100.0), px(400.0)));
}
