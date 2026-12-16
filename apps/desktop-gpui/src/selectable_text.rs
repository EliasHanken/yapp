//! Wrapped, selectable text for message bodies. The element holds no selection state:
//! the owner passes the current highlight in and receives pointer events out, because
//! list rows are rebuilt every frame. While a drag is active, every visible instance
//! reports pointer moves over its own rows, so a drag can cross messages.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, Size, Style, Window, point, px, relative,
};

use crate::mention_pills::{self, Pill, PillColors};
use crate::text_layout::{Layout, MeasureKey, TextMetrics, colored_runs, lay_out, selection_quads};
use crate::text_model::word_range;
use crate::theme::Theme;

/// What the pointer did, in byte offsets into this element's text.
#[derive(Clone, Debug)]
pub enum SelectEvent {
    /// Single click: start a selection here.
    Start(usize),
    /// Double click (word) or triple click (everything): select this range.
    Select(Range<usize>),
    /// A drag moved over this text.
    Extend(usize),
    /// The button was released.
    Finish,
}

type Handler = Rc<dyn Fn(SelectEvent, &mut Window, &mut App)>;

pub struct SelectableText {
    text: SharedString,
    color: Hsla,
    highlight: Option<(Range<usize>, Hsla)>,
    /// Mentions, drawn as pills.
    pills: Vec<(Range<usize>, PillColors)>,
    /// A selection drag is in progress somewhere in the list.
    drag_active: bool,
    /// Where pointer events go; none for text that's only read.
    on_select: Option<Handler>,
}

impl SelectableText {
    pub fn new(
        text: impl Into<SharedString>,
        color: Hsla,
        on_select: impl Fn(SelectEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        SelectableText {
            text: text.into(),
            color,
            highlight: None,
            pills: Vec::new(),
            drag_active: false,
            on_select: Some(Rc::new(on_select)),
        }
    }

    /// The same text, drawn alike (mentions included), but not for selecting.
    pub fn read_only(text: impl Into<SharedString>, color: Hsla) -> Self {
        SelectableText {
            on_select: None,
            ..SelectableText::new(text, color, |_, _, _| {})
        }
    }

    pub fn highlight(mut self, range: Option<Range<usize>>, color: Hsla) -> Self {
        self.highlight = range.map(|r| (r, color));
        self
    }

    /// Draw `pills` (mentions in this text) as pills in `t`'s colors.
    pub fn mentions(mut self, pills: Vec<Pill>, t: &Theme) -> Self {
        self.pills = pills
            .into_iter()
            .map(|p| (p.range, PillColors::of(p.named, t)))
            .collect();
        self
    }

    /// The text's runs: its color, and each mention's.
    fn runs(&self, window: &Window) -> Vec<gpui::TextRun> {
        let spans: Vec<_> = self
            .pills
            .iter()
            .map(|(range, colors)| (range.clone(), colors.text))
            .collect();
        colored_runs(
            self.text.len(),
            window.text_style().font(),
            self.color,
            &spans,
        )
    }

    pub fn drag_active(mut self, active: bool) -> Self {
        self.drag_active = active;
        self
    }
}

pub struct Prepaint {
    layout: Layout,
    hitbox: Hitbox,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let text = self.text.clone();
        let runs = self.runs(window);
        let key = MeasureKey::new(text.clone(), usize::MAX, window);
        let metrics = key.metrics();
        let id =
            window.request_keyed_measured_layout(style, key, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let (_, height) = lay_out(text.clone(), &runs, width, metrics, window);
                Size {
                    width: width.unwrap_or_default(),
                    height,
                }
            });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Prepaint {
        let runs = self.runs(window);
        let metrics = TextMetrics::of(window);
        let (lines, height) = lay_out(
            self.text.clone(),
            &runs,
            Some(bounds.size.width),
            metrics,
            window,
        );
        let layout = Layout {
            lines,
            line_height: window.line_height(),
            height,
        };
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        Prepaint { layout, hitbox }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = &prepaint.layout;
        for (range, colors) in &self.pills {
            let rows = selection_quads(
                layout,
                range.clone(),
                bounds.origin,
                bounds.size.width,
                colors.fill,
            );
            for row in rows {
                let bounds = mention_pills::pill_bounds(row.bounds);
                window.paint_quad(
                    gpui::fill(bounds, colors.fill).corner_radii(px(mention_pills::RADIUS)),
                );
            }
        }
        if let Some((range, color)) = self.highlight.clone() {
            for quad in selection_quads(layout, range, bounds.origin, bounds.size.width, color) {
                window.paint_quad(quad);
            }
        }
        for laid in &layout.lines {
            let origin = point(bounds.left(), bounds.top() + laid.y);
            let _ = laid.line.paint(
                origin,
                layout.line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        let Some(on_select) = self.on_select.clone() else {
            return;
        };
        window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        // Pointer offsets are answered from this frame's layout.
        let lines = std::mem::take(&mut prepaint.layout.lines);
        let layout = Rc::new(Layout {
            lines,
            line_height: prepaint.layout.line_height,
            height: prepaint.layout.height,
        });
        let len = self.text.len();
        let offset_at = {
            let layout = layout.clone();
            move |p: Point<Pixels>| -> usize {
                let local = point(p.x - bounds.left(), p.y - bounds.top());
                if local.y < px(0.) {
                    0
                } else if local.y >= layout.height {
                    len
                } else {
                    layout.index_for(local)
                }
            }
        };

        let hitbox = prepaint.hitbox.clone();
        let text = self.text.clone();
        let at = offset_at.clone();
        let on_down = on_select.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || e.button != MouseButton::Left
                || !hitbox.is_hovered(window)
            {
                return;
            }
            let offset = at(e.position);
            let event = match e.click_count {
                1 => SelectEvent::Start(offset),
                2 => SelectEvent::Select(word_range(&text, offset)),
                _ => SelectEvent::Select(0..text.len()),
            };
            on_down(event, window, cx);
        });
        if self.drag_active {
            let on_move = on_select.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                // Only the text whose rows are under the pointer answers, whatever the x.
                let over_rows = (bounds.top()..bounds.bottom()).contains(&e.position.y);
                if phase == DispatchPhase::Bubble
                    && e.pressed_button == Some(MouseButton::Left)
                    && over_rows
                {
                    on_move(SelectEvent::Extend(offset_at(e.position)), window, cx);
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    on_select(SelectEvent::Finish, window, cx);
                }
            });
        }
    }
}
