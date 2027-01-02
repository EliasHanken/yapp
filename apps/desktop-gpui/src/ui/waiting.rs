//! An empty shape where something is on its way: as large as what comes, so nothing jumps,
//! and never like what's drawn for "there is none" (#835). What comes soon shows no sign of
//! loading at all: the shape is only a gap until [`SLOW`] has passed. What comes as a list or a
//! chat has a shape of its own ([`shapes`](super::shapes)).

use std::panic::Location;
use std::time::Duration;

use gpui::{
    App, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;

/// What comes sooner than this comes without a word.
pub const SLOW: Duration = Duration::from_millis(150);

/// Whether something has been awaited for long enough to say so.
struct Awaited {
    slow: bool,
}

impl Awaited {
    fn new(cx: &mut Context<Self>) -> Awaited {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = this.update(cx, |this, cx| {
                this.slow = true;
                cx.notify();
            });
        })
        .detach();
        Awaited { slow: false }
    }
}

/// Whether `id`, which is being drawn, is awaited for longer than [`SLOW`]. It's drawn again then.
pub(super) fn is_slow(id: ElementId, window: &mut Window, cx: &mut App) -> bool {
    let awaited = window.use_keyed_state(id, cx, |_, cx| Awaited::new(cx));
    awaited.read(cx).slow
}

/// The place of `what` ("Loading their bio…", for a screen reader), `width` by `height`,
/// for as long as it's drawn.
pub fn waiting(
    id: impl Into<ElementId>,
    what: impl Into<SharedString>,
    (width, height): (f32, f32),
    t: &Theme,
) -> Waiting {
    Waiting {
        id: id.into(),
        what: what.into(),
        size: (width, height),
        theme: *t,
    }
}

#[derive(IntoElement)]
pub struct Waiting {
    id: ElementId,
    what: SharedString,
    size: (f32, f32),
    theme: Theme,
}

impl RenderOnce for Waiting {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slow = is_slow(self.id.clone(), window, cx);
        let (width, height) = self.size;
        div()
            .id(self.id)
            .flex_none()
            .w(px(width))
            .max_w_full()
            .h(px(height))
            .rounded(px(self.theme.radius.sm))
            .when(slow, |d| {
                d.bg(self.theme.colors.hover)
                    .role(Role::Status)
                    .aria_label(self.what)
            })
    }
}

/// `words` ("Loading…") in the quiet colour, where there's no shape to keep. Their place is
/// there from the start, and they come, for a screen reader too, once it's been slow. They
/// go by where they were made: two at once from the same line each need a parent with an id.
#[track_caller]
pub fn loading(words: impl Into<SharedString>, t: &Theme) -> Loading {
    Loading {
        id: ElementId::CodeLocation(*Location::caller()),
        words: words.into(),
        size: None,
        theme: *t,
    }
}

#[derive(IntoElement)]
pub struct Loading {
    id: ElementId,
    words: SharedString,
    size: Option<f32>,
    theme: Theme,
}

impl Loading {
    /// As small as an explanation in Settings.
    pub fn small(mut self) -> Self {
        self.size = Some(self.theme.size.small);
        self
    }
}

impl RenderOnce for Loading {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let awaited = window.use_keyed_state(self.id.clone(), cx, |_, cx| Awaited::new(cx));
        let slow = awaited.read(cx).slow;
        div()
            .id(self.id)
            .text_color(self.theme.colors.muted)
            .when_some(self.size, |d, size| d.text_size(px(size)))
            .map(|d| match slow {
                true => d.role(Role::Status).aria_label(self.words.clone()),
                false => d.invisible(),
            })
            .child(self.words)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{Render, TestAppContext};

    use super::*;
    use crate::a11y_tree;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let words = loading("Loading them…", &t);
            div()
                .child(waiting("coming", "Loading it…", (80.0, 20.0), &t))
                .child(div().debug_selector(|| "words".into()).child(words))
        }
    }

    #[gpui::test]
    fn nothing_says_its_loading_until_it_took_a_while(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        let says = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let tree = a11y_tree::tree(cx);
            ["Loading it…", "Loading them…"].map(|words| tree.has("Status", words))
        };
        assert_eq!(says(cx), [false; 2]);
        let place = cx.debug_bounds("words").expect("its place is kept");
        assert!(place.size.height > px(0.0));
        cx.executor().advance_clock(Duration::from_millis(149));
        assert_eq!(says(cx), [false; 2], "too soon");
        cx.executor().advance_clock(Duration::from_millis(2));
        assert_eq!(says(cx), [true; 2]);
        assert_eq!(cx.debug_bounds("words"), Some(place), "nothing jumps");
    }

    /// Rows that one line draws, each on its way.
    struct Rows;

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let rows = (0..2usize).map(|at| div().id(("row", at)).child(loading("Loading…", &t)));
            div().children(rows.collect::<Vec<_>>())
        }
    }

    #[gpui::test]
    fn rows_from_one_line_each_say_it(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Rows);
        cx.run_until_parked();
        cx.executor().advance_clock(SLOW + Duration::from_millis(1));
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        let says = tree.with_role("Status");
        assert_eq!(says.len(), 2);
        assert_ne!(says[0].key, says[1].key);
    }

    /// Where `source` writes the word by hand, by line.
    fn by_hand(source: &str) -> Vec<usize> {
        let drawn = |line: &str| {
            [
                ".child(\"Loading",
                "note(\"Loading",
                "helper_text(\"Loading",
            ]
            .iter()
            .any(|by_hand| line.contains(by_hand))
        };
        (source.lines().enumerate())
            .filter(|(_, line)| drawn(line))
            .map(|(at, _)| at + 1)
            .collect()
    }

    /// Those that wait by themselves before they say it.
    const WAIT: [&str; 2] = ["image_viewer.rs", "video_message/card.rs"];

    fn look(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                look(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("ui/waiting.rs")
                && !WAIT.iter().any(|waits| path.ends_with(waits))
            {
                let source = std::fs::read_to_string(&path).expect("a source file");
                let lines = by_hand(&source).into_iter();
                found.extend(lines.map(|line| format!("{}:{line}", path.display())));
            }
        }
    }

    #[test]
    fn nobody_writes_loading_by_hand() {
        let mut found = Vec::new();
        look(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.is_empty(),
            "say it with `ui::waiting::loading`, or it flashes by: {found:#?}"
        );
        assert_eq!(by_hand("div()\n.child(\"Loading…\")"), [2]);
    }
}
