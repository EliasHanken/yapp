//! Wrapped, selectable text for message bodies. The element holds no selection state:
//! the owner passes the current highlight in and receives mouse events out, because list
//! rows are rebuilt every frame.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, Size, Style, Window, point, px, relative,
};

use crate::text_layout::{Layout, MeasureKey, lay_out, runs_for, selection_quads};

/// What the pointer did, as a byte offset into the text.
#[derive(Clone, Copy, Debug)]
pub enum SelectEvent {
    Start(usize),
    Extend(usize),
    Finish,
}

type Handler = Rc<dyn Fn(SelectEvent, &mut Window, &mut App)>;

pub struct SelectableText {
    text: SharedString,
    color: Hsla,
    highlight: Option<(Range<usize>, Hsla)>,
    /// This text owns the drag in progress (so it receives moves and the release).
    dragging: bool,
    on_select: Handler,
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
            dragging: false,
            on_select: Rc::new(on_select),
        }
    }

    pub fn highlight(mut self, range: Option<Range<usize>>, color: Hsla) -> Self {
        self.highlight = range.map(|r| (r, color));
        self
    }

    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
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
        let runs = runs_for(text.len(), window.text_style().font(), self.color, None);
        let key = MeasureKey::new(text.clone(), usize::MAX, window);
        let id =
            window.request_keyed_measured_layout(style, key, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let (_, height) = lay_out(text.clone(), &runs, width, window);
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
        let runs = runs_for(
            self.text.len(),
            window.text_style().font(),
            self.color,
            None,
        );
        let (lines, height) = lay_out(self.text.clone(), &runs, Some(bounds.size.width), window);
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
        window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        let layout = &prepaint.layout;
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
        let on_select = self.on_select.clone();
        let at = offset_at.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && e.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                on_select(SelectEvent::Start(at(e.position)), window, cx);
            }
        });
        if self.dragging {
            let on_select = self.on_select.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.pressed_button == Some(MouseButton::Left) {
                    on_select(SelectEvent::Extend(offset_at(e.position)), window, cx);
                }
            });
            let on_select = self.on_select.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    on_select(SelectEvent::Finish, window, cx);
                }
            });
        }
    }
}
