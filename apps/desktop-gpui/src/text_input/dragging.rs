//! Selecting with the mouse in a one-line field. The drag goes on when the pointer leaves
//! the field, up or down too: then it's the letters past the edge that are selected, one
//! after the other for as long as it's held there, and the text scrolls along.
//!
//! A field with several rows hears the pointer only over it.

use std::time::Duration;

use gpui::{Context, DispatchPhase, Entity, MouseMoveEvent, Pixels, Point, Task, Window};

use super::TextInput;

/// How often a drag held past an edge goes on. The further out, the more letters each time.
const GOES_ON: Duration = Duration::from_millis(50);

/// The side of the field the pointer is past.
#[derive(Clone, Copy, PartialEq)]
enum Past {
    Left,
    Right,
}

/// Hear the pointer wherever it is in the window while `input` is dragged in. While
/// painting.
pub(super) fn follow(input: Entity<TextInput>, window: &mut Window) {
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture && input.read(cx).is_selecting {
            input.update(cx, |input, cx| input.dragged(event, window, cx));
        }
    });
}

impl TextInput {
    fn dragged(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The button came up where nobody told us.
        if !event.dragging() {
            return self.drag_ends();
        }
        let at = self.index_for_mouse_position(event.position);
        self.drag_to(at, window, cx);
        self.dragging_on =
            (self.past(event.position)).map(|past| self.drag_on(past, event.position, window, cx));
    }

    pub(super) fn drag_ends(&mut self) {
        self.is_selecting = false;
        self.dragging_on = None;
    }

    fn drag_to(&mut self, at: usize, window: &Window, cx: &mut Context<Self>) {
        if at != self.cursor_offset() {
            self.select_to(at, window, cx);
        }
    }

    fn past(&self, position: Point<Pixels>) -> Option<Past> {
        let bounds = self.last_bounds?;
        if position.x < bounds.left() {
            Some(Past::Left)
        } else {
            (position.x > bounds.right()).then_some(Past::Right)
        }
    }

    /// Go on selecting while the pointer is held at `position`, a letter each time at least.
    fn drag_on(
        &self,
        past: Past,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(GOES_ON).await;
                let went = this.update_in(cx, |this, window, cx| {
                    let (there, now) = (
                        this.index_for_mouse_position(position),
                        this.cursor_offset(),
                    );
                    let at = match past {
                        Past::Left => there.min(this.previous_boundary(now)),
                        Past::Right => there.max(this.next_boundary(now)),
                    };
                    this.drag_to(at, window, cx)
                });
                if went.is_err() {
                    return;
                }
            }
        })
    }
}
