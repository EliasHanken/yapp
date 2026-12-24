//! Finding what's on the pages by typing: by its name and the words people would really
//! use, and showing the one chosen where it is on its page.

use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, Global, Hsla, IntoElement, ParentElement, Pixels, ScrollHandle,
    Styled, Task, Window, canvas, fill, outline, point, px,
};

use super::Tab;

#[cfg(test)]
pub(crate) mod testing;

/// How many are offered at most.
pub(crate) const MAX_FOUND: usize = 8;
/// How long the chosen one stays marked.
pub(crate) const MARKED_FOR: Duration = Duration::from_millis(2500);
/// How far the mark reaches around the setting, and it stays from the page's edges.
const AROUND: Pixels = px(4.0);
const FROM_EDGE: Pixels = px(20.0);

/// A setting on a page: its name there, and other words to find it by.
pub(crate) type Setting = (&'static str, &'static str);

/// A setting that was found: where to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found<T> {
    pub tab: T,
    /// The setting's name, or the page's own when it's the page that was found.
    pub name: &'static str,
}

impl<T: Tab> Found<T> {
    /// The setting called `name` on `tab`'s page, for a button that leads to it.
    pub(crate) fn on(tab: T, name: &'static str) -> Self {
        let listed = tab.settings().iter().any(|(n, _)| *n == name);
        debug_assert!(listed, "{name} is not on {tab:?}");
        Found { tab, name }
    }

    /// The page it's on, to say beside its name; `None` when it's the page itself.
    pub(crate) fn page(self) -> Option<&'static str> {
        (self.name != self.tab.label()).then(|| self.tab.label())
    }
}

/// How well `query` fits: 0 when `name` begins with it, 1 when its words all begin words
/// of `name`, 2 when they need `words` too, `None` when one is in neither.
pub(crate) fn fit(query: &str, name: &str, words: &str) -> Option<u8> {
    let begins = |text: &str, typed: &str| {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(typed))
    };
    let whole = query.trim().to_lowercase();
    if !whole.is_empty() && name.to_lowercase().starts_with(&whole) {
        return Some(0);
    }
    let mut fit = None;
    for typed in query.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if typed.is_empty() {
            continue;
        }
        let this = match (begins(name, typed), begins(words, typed)) {
            (true, _) => 1,
            (false, true) => 2,
            (false, false) => return None,
        };
        fit = fit.max(Some(this));
    }
    fit
}

/// The settings on `tabs` that `query` finds and `there` says are there,
/// those named so first. None for an empty query.
pub(crate) fn matching<T: Tab>(
    query: &str,
    tabs: &[T],
    there: impl Fn(T, &str) -> bool,
) -> Vec<Found<T>> {
    let mut found = Vec::new();
    for &tab in tabs {
        let page = (tab.label(), tab.words());
        for &(name, words) in std::iter::once(&page).chain(tab.settings()) {
            if let Some(fit) = fit(query, name, words).filter(|_| there(tab, name)) {
                found.push((fit, Found { tab, name }));
            }
        }
    }
    found.sort_by_key(|(fit, _)| *fit);
    found.truncate(MAX_FOUND);
    found.into_iter().map(|(_, found)| found).collect()
}

/// The setting being shown: brought into view on its page and marked for a moment.
pub(crate) struct Sought {
    name: &'static str,
    page: ScrollHandle,
    /// What the mark is drawn in.
    colour: Hsla,
    /// Runs from when it was first drawn, as a page may load first, and ends the mark.
    time: Option<Task<()>>,
}

impl Global for Sought {}

/// Show what's called `name` on the page that scrolls with `page`, once it's drawn.
/// The mark is drawn in `colour`.
pub(super) fn seek(name: &'static str, page: ScrollHandle, colour: Hsla, cx: &mut App) {
    cx.set_global(Sought {
        name,
        page,
        colour,
        time: None,
    });
}

/// Nothing is being shown: the person went elsewhere.
pub(super) fn forget(cx: &mut App) {
    if cx.has_global::<Sought>() {
        cx.remove_global::<Sought>();
    }
}

/// Whether the setting called `name` is marked now.
#[cfg(test)]
pub(crate) fn marked(name: &str, cx: &App) -> bool {
    cx.try_global::<Sought>()
        .is_some_and(|s| s.name == name && s.time.is_some())
}

/// A place on a page that finding something goes to.
pub(crate) trait Findable: ParentElement + Styled + Sized {
    /// This is what's called `name` in its page's [`Tab::settings`].
    fn findable(self, name: &'static str) -> Self {
        self.relative().child(spot(name))
    }
}

impl<E: ParentElement + Styled> Findable for E {}

/// Fills what holds it, and draws the mark there while `name` is sought.
fn spot(name: &'static str) -> impl IntoElement {
    canvas(
        move |at, window, cx| {
            #[cfg(test)]
            testing::drew(name, cx);
            reached(name, at, window, cx)
        },
        |at, mark, window, _| {
            if let Some(colour) = mark {
                let around = at.dilate(AROUND);
                let round = AROUND * 2.0;
                window.paint_quad(fill(around, colour.opacity(0.1)).corner_radii(round));
                let line = outline(around, colour, BorderStyle::Solid);
                window.paint_quad(line.corner_radii(round));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// `name` is drawn at `at`. Its mark's colour, if it's the one sought; the first time,
/// bring it into view and start the time its mark has.
fn reached(
    name: &'static str,
    at: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Hsla> {
    let sought = cx.try_global::<Sought>().filter(|s| s.name == name)?;
    let mark = Some(sought.colour);
    if sought.time.is_some() {
        return mark;
    }
    let page = sought.page.clone();
    let shown = page.bounds();
    if at.top() < shown.top() + FROM_EDGE || at.bottom() > shown.bottom() - FROM_EDGE {
        // The page keeps it from going past its end.
        let up = at.top() - shown.top() - FROM_EDGE;
        let offset = page.offset();
        page.set_offset(point(offset.x, offset.y - up));
    }
    let window = window.window_handle();
    let draw_again = move |cx: &mut App| {
        // The window may have closed.
        let _ = window.update(cx, |_, window, _| window.refresh());
    };
    cx.defer(draw_again);
    let time = cx.spawn(async move |cx| {
        cx.background_executor().timer(MARKED_FOR).await;
        cx.update(|cx| {
            forget(cx);
            draw_again(cx);
        })
    });
    cx.global_mut::<Sought>().time = Some(time);
    mark
}
