//! Finding what's on the pages by typing: by its name and the words people would really
//! use, and showing the one chosen where it is on its page.

use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, Div, ElementId, FocusHandle, Global, Hsla, InteractiveElement as _,
    IntoElement, ParentElement, Pixels, RenderOnce, ScrollHandle, Styled, Task, Window, canvas,
    div, fill, outline, point, px,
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

/// The setting being shown: brought into view on its page and marked for a moment, with the
/// keys on it.
pub(crate) struct Sought {
    name: &'static str,
    page: ScrollHandle,
    /// What the mark is drawn in.
    colour: Hsla,
    /// What has the keys until someone moves them: then they stay where they were put.
    resting: [FocusHandle; 2],
    /// The controls drawn that would take the keys, by a handle just inside each. `None`
    /// once the keys were given, which is done once.
    controls: Option<Vec<(FocusHandle, Bounds<Pixels>)>>,
    /// Runs from when it was first drawn, as a page may load first, and ends the mark.
    time: Option<Task<()>>,
}

impl Global for Sought {}

/// Show what's called `name` on the page that scrolls with `page`, once it's drawn.
/// The mark is drawn in `colour`. The keys go to it if they're on one of `resting`.
pub(super) fn seek(
    name: &'static str,
    page: ScrollHandle,
    colour: Hsla,
    resting: [FocusHandle; 2],
    cx: &mut App,
) {
    cx.set_global(Sought {
        name,
        page,
        colour,
        resting,
        controls: Some(Vec::new()),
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
        self.relative().child(Spot { name })
    }

    /// This control takes the keys when the setting it's in is found: its switch, its
    /// list, or the chosen one of its options. It must be a tab stop.
    fn takes_found_keys(self) -> Self {
        self.relative().child(Control)
    }
}

impl<E: ParentElement + Styled> Findable for E {}

/// Fills what holds it, and draws the mark there while `name` is sought.
#[derive(IntoElement)]
struct Spot {
    name: &'static str,
}

impl RenderOnce for Spot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let keys = window.use_keyed_state(self.name, cx, |_, cx| cx.focus_handle());
        let keys = keys.read(cx).clone();
        filling().child(step(&keys)).child(mark(self.name, keys))
    }
}

/// Is in a control that takes the keys when it's in what's found. Only a control's own
/// element can have a handle to it, so this has one just inside, a step after it.
#[derive(IntoElement)]
struct Control;

impl RenderOnce for Control {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::from("takes-found-keys");
        let inside = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle());
        let inside = inside.read(cx).clone();
        let draw = canvas(
            {
                let inside = inside.clone();
                move |at, _, cx| drew_control(inside, at, cx)
            },
            |_, _, _, _| {},
        );
        filling().child(step(&inside)).child(draw.size_full())
    }
}

/// As large as what it's in, over it.
fn filling() -> Div {
    div().absolute().top_0().left_0().size_full()
}

/// Where the keys can be put, at the start of what it's in. It has no size, so a click
/// there still goes to what it's in.
fn step(keys: &FocusHandle) -> Div {
    div().absolute().size_0().track_focus(keys)
}

/// A control that takes the keys was drawn `at`; `inside` is just in it.
fn drew_control(inside: FocusHandle, at: Bounds<Pixels>, cx: &mut App) {
    let waits = |s: &Sought| s.controls.is_some();
    if !cx.try_global::<Sought>().is_some_and(waits) {
        return;
    }
    if let Some(controls) = &mut cx.global_mut::<Sought>().controls {
        controls.retain(|(handle, _)| *handle != inside);
        controls.push((inside, at));
    }
}

/// `name` was drawn `at`: the keys go to the control in it, or if it has none that takes
/// them to `keys`, from where Tab goes on. Not if the person moved them meanwhile.
fn give_keys(
    name: &'static str,
    at: Bounds<Pixels>,
    keys: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    if !cx.try_global::<Sought>().is_some_and(|s| s.name == name) {
        return;
    }
    let sought = cx.global_mut::<Sought>();
    let controls = sought.controls.take().unwrap_or_default();
    if !sought.resting.iter().any(|h| h.is_focused(window)) {
        return;
    }
    let mut controls = controls.into_iter();
    match controls.find(|(_, control)| at.contains(&control.center())) {
        Some((inside, _)) => {
            window.focus(&inside, cx);
            window.focus_prev(cx);
        }
        None => window.focus(keys, cx),
    }
}

/// The mark of what's called `name`, while it's sought.
fn mark(name: &'static str, keys: FocusHandle) -> impl IntoElement {
    canvas(
        move |at, window, cx| {
            #[cfg(test)]
            testing::drew(name, cx);
            reached(name, at, keys, window, cx)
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
    .size_full()
}

/// `name` is drawn at `at`. Its mark's colour, if it's the one sought; the first time,
/// bring it into view and start the time its mark has.
fn reached(
    name: &'static str,
    at: Bounds<Pixels>,
    keys: FocusHandle,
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
    // Once all of it is drawn.
    window.defer(cx, move |window, cx| give_keys(name, at, &keys, window, cx));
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
