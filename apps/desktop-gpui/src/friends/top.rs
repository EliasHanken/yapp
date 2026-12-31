//! What's at the top of Friends and of the requests, which are its last tab: the title with
//! Add friend, and the tabs, each with how many are in it.

use gpui::{
    App, Div, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::{button, pill, tabs::Tabs};

/// Across, at most: names and what's beside them stay together in a wide window.
const WIDEST: f32 = 880.0;
/// Room for two people side by side.
pub(crate) const TWO: f32 = 640.0;
/// The search field and the tabs beside it are this high.
pub(crate) const HIGH: f32 = 32.0;

/// How the page is laid out in the room it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    /// Two columns, and the tabs beside the search field.
    pub two: bool,
}

impl Fit {
    pub fn of(room: Pixels) -> Self {
        Fit {
            two: room >= px(TWO),
        }
    }

    /// `el` with the page's edges, its content no wider than reads well.
    pub fn edges<E: Styled>(self, el: E) -> E {
        el.w_full().max_w(px(WIDEST)).mx_auto().px(match self.two {
            true => Theme::space(8),
            false => Theme::space(3),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Online,
    All,
    Requests,
}

/// How many are in each tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// `None` while there's no connection to know it from.
    pub online: Option<usize>,
    pub all: usize,
    /// Friend and message requests waiting on you.
    pub requests: usize,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Online, Tab::All, Tab::Requests];

    fn id(self) -> &'static str {
        match self {
            Tab::Online => "friends-tab-online",
            Tab::All => "friends-tab-all",
            Tab::Requests => "friends-tab-requests",
        }
    }

    fn words(self, n: Counts) -> String {
        match self {
            Tab::Online => match n.online {
                Some(online) => format!("Online {online}"),
                None => "Online".to_owned(),
            },
            Tab::All => format!("All {}", n.all),
            Tab::Requests => "Requests".to_owned(),
        }
    }

    fn says(self, n: Counts) -> String {
        match self {
            Tab::Online => match n.online {
                Some(online) => format!("Online, {online}"),
                None => "Online".to_owned(),
            },
            Tab::All => format!("All, {}", n.all),
            Tab::Requests if n.requests == 0 => "Requests".to_owned(),
            Tab::Requests => format!("Requests, {} waiting", n.requests),
        }
    }
}

/// The title, and Add friend, which the caller gives its `.on_click`.
pub(crate) fn header(t: &Theme, add: impl FnOnce(Stateful<Div>) -> Stateful<Div>) -> Div {
    let button = button::primary_button("friends-add", "Add friend", true, t)
        .debug_selector(|| "friends-add".to_owned());
    div()
        .flex_none()
        .h(px(t.layout.header_height))
        .px(Theme::space(4))
        .flex()
        .items_center()
        .justify_between()
        .gap(Theme::space(2))
        .border_b_1()
        .border_color(t.colors.line)
        .child(
            div()
                .id("friends-title")
                .role(Role::Heading)
                .aria_label("Friends")
                .font_weight(FontWeight::MEDIUM)
                .child("Friends"),
        )
        .child(add(button))
}

/// The tabs, on `on`. `go` is told which was chosen, and whether by the keys on them.
pub(crate) fn strip(
    tabs: &Tabs,
    on: Tab,
    counts: Counts,
    fit: Fit,
    window: &Window,
    t: &Theme,
    go: impl Fn(Tab, bool, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let choices = Tab::ALL.map(|tab| {
        let go = go.clone();
        let waiting = Some(counts.requests).filter(|n| tab == Tab::Requests && *n > 0);
        let waiting = waiting.and_then(|n| crate::unread::badge(u32::try_from(n).ok()?));
        let choice = segment(tab.id(), tab.words(counts), tab == on, t)
            .aria_label(SharedString::from(tab.says(counts)))
            .debug_selector(move || tab.id().to_owned())
            .tab_stop(false)
            .when(fit.two, |d| d.flex_none())
            .h_full()
            .py_0()
            .items_center()
            .gap(px(6.0))
            .children(waiting.map(|n| pill::count(n, pill::Count::ForYou, t)))
            .on_click(move |_, window, cx| go(tab, false, window, cx));
        tabs.tab(choice.relative(), tab == on, window, t)
    });
    let row = segmented("friends-tabs", "Friends", t)
        .role(Role::TabList)
        .flex_none()
        .h(px(HIGH));
    let at = Tab::ALL.iter().position(|tab| *tab == on);
    tabs.row(
        row,
        at.unwrap_or_default(),
        Tab::ALL.len(),
        window,
        move |ix, window, cx| go(Tab::ALL[ix], true, window, cx),
    )
    .children(choices)
}

/// The tabs with what's `beside` them, or under it where there isn't the room.
pub(crate) fn bar(beside: Option<gpui::AnyElement>, strip: Stateful<Div>, fit: Fit) -> Div {
    let room = || div().flex_1().min_w_0();
    let row = match fit.two {
        true => fit
            .edges(div())
            .flex()
            .child(beside.unwrap_or_else(|| room().into_any_element())),
        false => fit.edges(div()).flex().flex_col().children(beside),
    };
    row.flex_none()
        .gap(Theme::space(3))
        .pt(Theme::space(4))
        .child(strip)
}
