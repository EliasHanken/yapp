//! A window with a list of its pages on the left and one of them beside it, where typing
//! finds each page and what's on it: Settings, and the page that runs a workspace
//! (`crate::running`). What the pages hold is theirs; this is the list, the field over
//! it, the page's title, and how the keys get around. It lies over the page as a dialog, or
//! has the place of the sidebar and the page ([`fills`]), as Settings has.

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div,
    prelude::FluentBuilder as _, px,
};

use crate::confirm::{Ask, Confirmation, asks};
use crate::form;
use crate::icons::{Icon, icon};
use crate::shell::MODAL_TOP;
use crate::theme::Theme;
use crate::ui::in_view::KeptInView;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

#[cfg(test)]
pub(crate) mod at_the_edge;
mod fills;
pub(crate) mod find;
mod finder;
mod inner;
pub(crate) mod leaving;

use crate::text_input::TextInput;
pub(crate) use fills::Fills;
use find::{Found, Setting};
#[cfg(test)]
pub(crate) use finder::matches;
pub(crate) use finder::{Finder, KEY_CONTEXT as FINDER_CONTEXT};
pub(crate) use inner::Inner;

actions!(
    paged,
    [
        /// What the save bar of the page on screen would do.
        SaveChanges,
        /// To the field over the list.
        FindOnPages
    ]
);

pub(crate) const KEY_CONTEXT: &str = "Paged";

const WIDTH: f32 = 720.0;
const HEIGHT: f32 = 560.0;
const LIST_WIDTH: f32 = 168.0;
/// How high what's pinned on top of a page is.
pub(crate) const PINNED: f32 = 44.0;
/// Between the top of what scrolls and the page in it.
pub(crate) const PAGE_TOP: u8 = 2;

/// One of the pages.
pub(crate) trait Tab: Copy + PartialEq + std::fmt::Debug + 'static {
    fn label(self) -> &'static str;
    fn icon(self) -> Icon;
    /// What it's for, in a line under its title.
    fn description(self) -> &'static str;
    /// What's on it, to be found by name. Empty where the page is one thing.
    fn settings(self) -> &'static [Setting];
    /// Other words to find the page itself by.
    fn words(self) -> &'static str;
}

/// A section of the list, titled unless `title` is empty.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TabGroup<T> {
    pub title: &'static str,
    pub tabs: Vec<T>,
}

/// What such a window keeps of itself.
pub(crate) struct Frame<T> {
    pub tab: T,
    /// How far the page is scrolled.
    pub scroll: ScrollHandle,
    kept_in_view: KeptInView,
    /// The page inside it, while there is one.
    pub inner: Inner,
    pub finder: Finder,
    /// The window itself.
    pub focus: FocusHandle,
    /// The page: Tab goes on from its top, past the list.
    pub page: FocusHandle,
}

impl<T: Tab> Frame<T> {
    pub(crate) fn new<V: Paged<Tab = T>>(
        tab: T,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        find::forget(cx);
        Frame {
            tab,
            scroll: ScrollHandle::default(),
            kept_in_view: KeptInView::default(),
            inner: Inner::new(cx),
            finder: Finder::new(V::FIND, theme, window, cx),
            focus: cx.focus_handle(),
            page: cx.focus_handle(),
        }
    }

    /// Show `tab` from its top.
    pub(crate) fn turn_to(&mut self, tab: T) {
        self.tab = tab;
        self.scroll.set_offset(Default::default());
        self.inner.opened();
    }
}

/// What the view of such a window says of its pages, and what it gets for it.
pub(crate) trait Paged: Focusable + Render {
    type Tab: Tab;
    /// What its elements' ids begin with.
    const NAME: &'static str;
    /// In the empty field over the list.
    const FIND: &'static str;
    /// Said when what's typed finds nothing.
    const NONE_FOUND: &'static str;

    fn frame(&self) -> &Frame<Self::Tab>;
    fn frame_mut(&mut self) -> &mut Frame<Self::Tab>;
    fn theme(&self) -> Theme;
    /// The pages there are for you now, in their groups.
    fn menu(&self, cx: &App) -> Vec<TabGroup<Self::Tab>>;
    /// Whether what's called `name` is on `tab`'s page now.
    fn is_there(&self, tab: Self::Tab, name: &str, cx: &App) -> bool;
    fn select_tab(&mut self, tab: Self::Tab, cx: &mut Context<Self>);
    fn dismiss(cx: &mut Context<Self>);

    /// What it has of the window around it, if it has the place of the sidebar and the page.
    fn fills(&self) -> Option<&Fills> {
        None
    }

    /// What `found` is under, on its page, unfolds.
    fn unfold(&mut self, _found: Found<Self::Tab>, _cx: &mut Context<Self>) {}
    /// How a screen reader says `tab` in the list.
    fn name_of(&self, tab: Self::Tab) -> SharedString {
        tab.label().into()
    }
    /// What the list says beside `tab`, if anything.
    fn beside(&self, _tab: Self::Tab, _cx: &App) -> Option<AnyElement> {
        None
    }

    /// The page's own search, if it has one: Escape there drops what's typed first.
    fn search(&self) -> Option<&Entity<TextInput>> {
        None
    }

    /// The name of the page open inside the one on screen, if any ([`inner`]).
    fn inner_page(&self, _cx: &App) -> Option<SharedString> {
        None
    }
    /// Leave that one for the page it's inside.
    fn leave_inner_page(&mut self, _cx: &mut Context<Self>) {}

    /// Whether a secret is on screen that hasn't been copied: it's lost by leaving.
    fn has_uncopied(&self, _cx: &App) -> bool {
        false
    }
    /// It is to be lost.
    fn forget_uncopied(&mut self, _cx: &mut Context<Self>) {}
    /// What would be lost by leaving what's on screen, as a question, and what staying is
    /// called.
    fn loses(&self, cx: &App) -> Option<(Ask, &'static str)> {
        self.has_uncopied(cx).then(uncopied)
    }
    /// That is being asked: what goes on there waits for the answer.
    fn asked_to_leave(&mut self, _cx: &mut Context<Self>) {}
    /// Have the shell ask this.
    fn ask(confirmation: Confirmation, cx: &mut Context<Self>);

    /// Go away from what's on screen, as `go` does: at once, or once you've said so if
    /// something there would be lost by it.
    fn leave(
        &mut self,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let Some((ask, stay)) = self.loses(cx) else {
            return go(self, cx);
        };
        self.asked_to_leave(cx);
        let ask = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.forget_uncopied(cx);
            go(this, cx);
        });
        Self::ask(ask.or_stay(stay), cx);
    }

    /// Whether closing was put off to ask about that; it closes on yes.
    fn asks_before_closing(&mut self, cx: &mut Context<Self>) -> bool {
        let asks = self.loses(cx).is_some();
        if asks {
            self.leave(cx, |_, cx| Self::dismiss(cx));
        }
        asks
    }

    /// Back to the page the open one is inside, if it's inside one.
    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.inner_page(cx).is_some() {
            self.leave(cx, |this, cx| {
                this.leave_inner_page(cx);
                cx.notify();
            });
        }
    }

    /// The pages in the list now.
    fn pages(&self, cx: &App) -> Vec<Self::Tab> {
        let groups = self.menu(cx).into_iter();
        groups.flat_map(|group| group.tabs).collect()
    }

    /// A page picked in the list: nothing is being shown any more. The open one's own entry
    /// leads back from the page inside it.
    fn go_to(&mut self, tab: Self::Tab, cx: &mut Context<Self>) {
        self.leave(cx, move |this, cx| {
            find::forget(cx);
            if tab == this.frame().tab {
                this.go_back(cx);
            }
            this.select_tab(tab, cx);
        });
    }

    /// Open `found`'s page with it in view, marked for a moment, and the keys on it.
    fn show_found(&mut self, found: Found<Self::Tab>, cx: &mut Context<Self>) {
        self.leave(cx, move |this, cx| {
            this.select_tab(found.tab, cx);
            // It's on the page itself, not on one left open inside it.
            this.go_back(cx);
            this.unfold(found, cx);
            let (frame, colour) = (this.frame(), this.theme().colors.accent);
            let resting = [frame.focus.clone(), frame.page.clone()];
            find::seek(found.name, frame.scroll.clone(), colour, resting, cx);
            cx.notify();
        });
    }
}

/// A line of a page that stays on top of it, [`PINNED`] high, while the part it stands for is
/// scrolled away (`None` while that's in sight).
pub(crate) struct Pinned(pub Option<AnyElement>);

/// A secret that hasn't been copied is lost by leaving.
pub(crate) fn uncopied() -> (Ask, &'static str) {
    (asks::leave_uncopied(), "Stay")
}

/// What such a window shows now.
pub(crate) struct Shown {
    /// What it's called, for a screen reader.
    pub name: SharedString,
    /// Over the list, where it isn't clear from the pages.
    pub heading: Option<SharedString>,
    pub page: AnyElement,
    pub pinned: Option<Pinned>,
    /// Under the page, always in view.
    pub footer: Option<AnyElement>,
    /// Under the list, always in view.
    pub foot: Option<AnyElement>,
}

/// The window: as large as it's meant to be, or as there's room for.
pub(crate) fn window<V: Paged>(
    view: &V,
    shown: Shown,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Stateful<gpui::Div> {
    inner::keep_keys(view, window, cx);
    let t = view.theme();
    let c = t.colors;
    let frame = view.frame();
    let around = Theme::space(3);
    let room = window.viewport_size();
    let find = cx.listener(|this: &mut V, _: &FindOnPages, window, cx| {
        let field = this.frame().finder.input.focus_handle(cx);
        window.focus(&field, cx);
    });
    let fills = view.fills().is_some();
    let around_all = div().id(V::NAME);
    let around_all = match fills {
        // Tab goes on to what's around it.
        true => form::step_past(around_all, &frame.focus),
        false => form::trap_focus(around_all, &frame.focus),
    };
    leaving::leaves_fields(inner::goes_back(around_all, cx), cx)
        .key_context(format!("{KEY_CONTEXT} {}", form::KEY_CONTEXT).as_str())
        .on_action(find)
        .map(|d| match fills {
            // It takes the keys as it opens, so this is what's said then.
            true => d
                .role(Role::Region)
                .aria_label(format!("{}, {}", shown.name, frame.tab.label()))
                .flex_1()
                .min_h_0()
                .w_full(),
            false => d
                .role(Role::Dialog)
                .aria_label(shown.name.clone())
                .w(px(WIDTH).min(room.width - around * 2.0))
                .h(px(HEIGHT).min(room.height - px(MODAL_TOP) - around))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line),
        })
        .debug_selector(|| V::NAME.to_owned())
        .flex()
        .overflow_hidden()
        .bg(c.bg)
        .text_color(c.text)
        .text_size(px(t.size.small))
        .child(list(view, shown.heading.clone(), shown.foot, window, cx))
        .child(page(
            view,
            shown.heading.unwrap_or(shown.name),
            shown.page,
            shown.pinned,
            shown.footer,
            cx,
        ))
}

/// The page on screen under its title, and what stays in view below it.
fn page<V: Paged>(
    view: &V,
    name: SharedString,
    content: AnyElement,
    pinned: Option<Pinned>,
    footer: Option<AnyElement>,
    cx: &mut Context<V>,
) -> gpui::Div {
    let frame = view.frame();
    let inside = view.inner_page(cx).is_some();
    let scroll = match inside {
        true => &frame.inner.scroll,
        false => &frame.scroll,
    };
    let fills = view.fills().is_some();
    let in_the_middle = |content: AnyElement| match fills {
        true => fills::in_the_middle(content).into_any_element(),
        false => content,
    };
    // One that fills the window has its way back over the list, so there the title goes with
    // the page. The way back from a page inside it stays in view, as Close does in a dialog.
    let title = (fills && !inside).then(|| in_the_middle(fills::title(view).into_any_element()));
    let header = title.is_none().then(|| inner::header(view, cx));
    let over = pinned.as_ref().map_or(0.0, |_| PINNED);
    let c = view.theme().colors;
    let line = pinned.and_then(|Pinned(line)| line).map(|line| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(PINNED))
            .px(Theme::space(5))
            .flex()
            .items_center()
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .debug_selector(|| "pinned".to_owned())
            .block_mouse_except_scroll()
            .child(line)
    });
    div()
        .track_focus(&frame.page)
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .children(fills.then(|| fills::where_you_are(view, name)))
        // Over the page, not in it: Back and Close stay in view.
        .children(header.map(|header| {
            div()
                .flex_none()
                .px(Theme::space(5))
                .pt(Theme::space(5))
                .pb(Theme::space(3))
                .child(in_the_middle(header))
        }))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .on_children_prepainted(frame.kept_in_view.follow(scroll, px(over)))
                        .id(SharedString::from(format!("{}-content", V::NAME)))
                        .flex_1()
                        .min_h_0()
                        .px(Theme::space(5))
                        .pt(Theme::space(match title.is_some() {
                            true => 5,
                            false => PAGE_TOP,
                        }))
                        .pb(Theme::space(5))
                        .flex()
                        .flex_col()
                        .children(title)
                        .child(in_the_middle(content))
                        .scrolls_with(scroll, &view.theme()),
                )
                .children(line),
        )
        .children(footer.map(|footer| {
            div()
                .flex_none()
                .px(Theme::space(5))
                .pt(Theme::space(2))
                .pb(Theme::space(4))
                .child(in_the_middle(footer))
        }))
}

/// The pages down the left, in their groups, or what was found in their place.
fn list<V: Paged>(
    view: &V,
    heading: Option<SharedString>,
    foot: Option<AnyElement>,
    window: &Window,
    cx: &mut Context<V>,
) -> gpui::Div {
    let t = view.theme();
    let c = t.colors;
    let found = finder::found(view, cx);
    let groups = match &found {
        Some(_) => Vec::new(),
        None => view.menu(cx),
    };
    let heading = heading.map(|heading| {
        div()
            .px(Theme::space(2))
            .pb(Theme::space(2))
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(heading)
    });
    let fills = view.fills().cloned();
    let keys_shown = fills.is_some() && fills::roomy(window);
    div()
        .flex_none()
        .h_full()
        .map(|d| match fills {
            Some(_) => d.w(px(fills::list_width(&t, window))),
            // GPUI clips children to a rectangle, not to the panel's rounded corners:
            // follow them (concentric, inside the 1 px border).
            None => d.w(px(LIST_WIDTH)).rounded_l(px(t.radius.md - 1.0)),
        })
        .bg(c.sidebar)
        .border_r_1()
        .border_color(c.line)
        .flex()
        .flex_col()
        .children((fills.as_ref()).map(|fills| fills::way_back(view, fills, window, cx)))
        .child(
            div()
                .flex_none()
                .px(Theme::space(3))
                .pt(Theme::space(3))
                .children(heading)
                .child(finder::field(view, keys_shown, cx)),
        )
        // The pages scroll when they outgrow the window; what's at the foot stays in view.
        .child(
            div()
                .id(SharedString::from(format!("{}-tabs", V::NAME)))
                .debug_selector(|| format!("{}-tabs", V::NAME))
                .flex_1()
                .min_h_0()
                .px(Theme::space(3))
                .pb(Theme::space(3))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(found)
                .children(groups.into_iter().enumerate().map(|(g, group)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .when(g > 0, |d| {
                            d.mt(Theme::space(2))
                                .pt(Theme::space(3))
                                .border_t_1()
                                .border_color(c.line)
                        })
                        .when(!group.title.is_empty(), |d| {
                            d.child(
                                section_label(group.title, &t)
                                    .px(Theme::space(2))
                                    .pb(px(4.0)),
                            )
                        })
                        .children(group.tabs.into_iter().map(|tab| entry(view, tab, cx)))
                }))
                .scrolls(&t),
        )
        .children(fills.and_then(|fills| fills.call))
        .children(foot.map(|foot| {
            div()
                .flex_none()
                .p(Theme::space(3))
                .border_t_1()
                .border_color(c.line)
                .child(foot)
        }))
}

/// One entry of the list.
fn entry<V: Paged>(view: &V, tab: V::Tab, cx: &mut Context<V>) -> Stateful<gpui::Div> {
    let t = view.theme();
    let c = t.colors;
    let selected = tab == view.frame().tab;
    div()
        // By its name in code: two may share a label ("AI tools").
        .id(SharedString::from(format!("{}-tab-{tab:?}", V::NAME)))
        .role(Role::Tab)
        .aria_label(view.name_of(tab))
        .aria_selected(selected)
        .focusable()
        .tab_stop(true)
        .px(Theme::space(2))
        .py(px(5.0))
        .rounded(px(t.radius.sm))
        .cursor_pointer()
        .border_l_2()
        .border_color(if selected {
            c.accent
        } else {
            gpui::transparent_black()
        })
        .when(selected, |d| {
            d.bg(c.selected).font_weight(FontWeight::SEMIBOLD)
        })
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.bg(c.hover))
        .on_click(cx.listener(move |this, _, _, cx| this.go_to(tab, cx)))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .child(icon(
            tab.icon(),
            15.0,
            if selected { c.text } else { c.muted },
        ))
        .child(tab.label())
        .children(view.beside(tab, cx))
}
