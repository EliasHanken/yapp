//! Names and words in a line, where a long one is cut to fit. A cut one is narrower than the room it
//! got, as only whole letters stay, so what follows moves up to it.

use gpui::{
    AnyElement, App, Bounds, Display, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Style, StyledText, TextLayout, Window, point, px,
};

/// One of them. With `cut` it's what may be cut, and that's its text.
pub(crate) struct Part {
    shown: AnyElement,
    cut: Option<TextLayout>,
}

impl Part {
    pub(crate) fn whole(shown: impl IntoElement) -> Part {
        Part {
            shown: shown.into_any_element(),
            cut: None,
        }
    }

    /// `text` in what `draws` it, which can shrink and truncates it.
    pub(crate) fn cut<E: IntoElement>(
        text: StyledText,
        draws: impl FnOnce(StyledText) -> E,
    ) -> Part {
        let cut = Some(text.layout().clone());
        Part {
            shown: draws(text).into_any_element(),
            cut,
        }
    }

    /// What's left empty at its end.
    fn left_over(&self) -> Pixels {
        let Some(text) = &self.cut else {
            return px(0.0);
        };
        let lines = text.line_layouts();
        let wide = lines.iter().map(|line| line.width()).max();
        (text.bounds().size.width - wide.unwrap_or_default()).max(px(0.0))
    }
}

impl IntoElement for Part {
    type Element = AnyElement;

    fn into_element(self) -> AnyElement {
        self.shown
    }
}

/// `parts` in a line, with nothing between them.
pub(crate) fn closed_up(parts: Vec<Part>) -> ClosedUp {
    ClosedUp { parts }
}

pub(crate) struct ClosedUp {
    parts: Vec<Part>,
}

impl Element for ClosedUp {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            display: Display::Flex,
            ..Style::default()
        };
        style.min_size.width = px(0.0).into();
        let parts = self.parts.iter_mut();
        let parts: Vec<LayoutId> = parts.map(|p| p.shown.request_layout(window, cx)).collect();
        (window.request_layout(style, parts, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut empty = px(0.0);
        for part in &mut self.parts {
            window.with_element_offset(point(-empty, px(0.0)), |window| {
                part.shown.prepaint(window, cx);
            });
            // Known only once it's in its place.
            empty += part.left_over();
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for part in &mut self.parts {
            part.shown.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement as _, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualTestContext, div, size,
    };

    use super::*;

    /// A long name and what follows it, in a line that's `wide`.
    struct Line {
        wide: f32,
        name: Option<TextLayout>,
    }

    impl Render for Line {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = StyledText::new("Josephine Hallsworth");
            self.name = Some(text.layout().clone());
            let name = Part::cut(text, |text| div().min_w_0().truncate().child(text));
            let more = div().flex_none().debug_selector(|| "more".to_owned());
            let more = Part::whole(more.child("and 5 more"));
            (div().flex().w(px(self.wide))).child(closed_up(vec![name, more]))
        }
    }

    #[gpui::test]
    fn what_follows_a_cut_name_stands_right_after_it(cx: &mut TestAppContext) {
        let (line, cx) = cx.add_window_view(|_, _| Line {
            wide: 400.0,
            name: None,
        });
        cx.simulate_resize(size(px(600.0), px(100.0)));
        // Where the letters of the name end, and where the words begin.
        let look = |cx: &mut VisualTestContext, wide: f32| {
            line.update(cx, |line, cx| {
                line.wide = wide;
                cx.notify();
            });
            cx.run_until_parked();
            let name = line.read_with(cx, |line, _| line.name.clone()).unwrap();
            let letters = name.line_layouts()[0].width();
            let more = cx.debug_bounds("more").unwrap();
            (letters, name.bounds(), more.left())
        };
        let (whole, room, more) = look(cx, 400.0);
        let end = room.left() + whole;
        assert!((more - end).abs() < px(1.0), "{more:?} {end:?} {room:?}");
        let mut was_cut = false;
        for wide in 130..170 {
            let (letters, room, more) = look(cx, wide as f32);
            let end = room.left() + letters;
            assert!(
                (more - end).abs() < px(1.0),
                "{wide}: {more:?} {end:?} {room:?}"
            );
            was_cut |= letters < whole && letters + px(2.0) < room.size.width;
        }
        assert!(was_cut, "none left anything over");
    }
}
