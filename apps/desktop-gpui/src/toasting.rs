//! The shell's toast (`ui::toast`): showing one, letting it go when its time is up,
//! and Undo from its button or ⌘Z.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Canvas, ClickEvent, Context, IntoElement as _,
    ParentElement as _, Pixels, Point, SharedString, Size, Styled as _, Window, canvas, div, point,
    px, size,
};

use crate::composer::ComposeTarget;
use crate::escape::Layer;
use crate::sections::Part;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::ui::toast::{self, OnUndo};
use crate::watch_and_talk::Chat;

/// How far a toast stays from the edges of the page.
const FROM_EDGES: Pixels = px(16.0);
/// And from what it stands above.
const GAP: Pixels = px(8.0);
/// As wide as it gets before its words wrap.
const WIDEST: Pixels = px(440.0);
/// With less room than this its words need what the name of Undo's keys would take.
const KEYS_FROM: Pixels = px(320.0);
/// More than are ever read in the time it shows.
const MOST_ROWS: usize = 40;

/// What the last draw put where a toast goes. A section that wasn't drawn again keeps what it
/// said (`sections.rs`).
#[derive(Clone, Default)]
pub(crate) struct ToastRoom(Rc<RefCell<Placed>>);

#[derive(Default)]
struct Placed {
    /// The main area.
    page: Option<Bounds<Pixels>>,
    /// Never under a toast: what you write in, and what has buttons.
    taken: Vec<(Part, Bounds<Pixels>)>,
    /// The newest message's words, row by row: not under it where there's another place.
    words: Vec<(Part, Bounds<Pixels>)>,
    /// Which message that is, in the channel and in the thread.
    newest: Vec<(Part, usize)>,
}

impl ToastRoom {
    /// `part` is drawn anew, with `newest` at the end of its messages, if it shows that.
    pub(crate) fn begin(&self, part: Part, newest: Option<usize>) {
        let mut placed = self.0.borrow_mut();
        if part == Part::Shell {
            placed.page = None;
        }
        placed.taken.retain(|(of, _)| *of != part);
        placed.words.retain(|(of, _)| *of != part);
        placed.newest.retain(|(of, _)| *of != part);
        placed.newest.extend(newest.map(|key| (part, key)));
    }

    /// A child for what no toast may lie on, drawn by `part`.
    pub(crate) fn keeps_off(&self, part: Part) -> Canvas<()> {
        self.sees(move |placed, bounds| placed.taken.push((part, bounds)))
    }

    /// A child for the main area.
    pub(crate) fn is_page(&self) -> Canvas<()> {
        self.sees(|placed, bounds| placed.page = Some(bounds))
    }

    fn sees(&self, seen: impl FnOnce(&mut Placed, Bounds<Pixels>) + 'static) -> Canvas<()> {
        let room = self.0.clone();
        canvas(
            move |bounds, _, _| seen(&mut room.borrow_mut(), bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Who to tell where the words of the message `key` are, if it's the newest.
    pub(crate) fn words_of(&self, key: usize) -> Option<impl Fn(Bounds<Pixels>) + use<>> {
        let placed = self.0.borrow();
        let (part, _) = *placed.newest.iter().find(|(_, newest)| *newest == key)?;
        let room = self.0.clone();
        Some(move |row| room.borrow_mut().words.push((part, row)))
    }
}

impl Placed {
    /// Where a toast of this size goes: the bottom right corner of `page`, or as far above it as
    /// what's there needs. It doesn't go up into the upper half for words: a message that long
    /// has most of them clear of it all the same.
    fn corner(&self, page: Bounds<Pixels>, its: Size<Pixels>, chat: Option<Part>) -> Point<Pixels> {
        let of = |all: &[(Part, Bounds<Pixels>)]| -> Vec<Bounds<Pixels>> {
            let drawn = |part: &Part| *part == Part::Shell || Some(*part) == chat;
            (all.iter().filter(|(part, _)| drawn(part)))
                .map(|(_, bounds)| *bounds)
                .collect()
        };
        let taken = of(&self.taken);
        let all = [of(&self.words), taken.clone()].concat();
        let above_words = above(page, its, &all);
        match above_words.y >= page.center().y {
            true => above_words,
            false => above(page, its, &taken),
        }
    }
}

/// The lowest place at the right of `page` with a gap to all of `things`. Above the page's top
/// where there's no room for it.
fn above(page: Bounds<Pixels>, its: Size<Pixels>, things: &[Bounds<Pixels>]) -> Point<Pixels> {
    let corner = page.bottom_right() - point(FROM_EDGES, FROM_EDGES);
    let mut at = corner - point(its.width, its.height);
    while let Some(top) = (things.iter())
        .filter(|thing| {
            thing
                .dilate(GAP - px(0.5))
                .intersects(&Bounds::new(at, its))
        })
        .map(|thing| thing.top() - GAP - its.height)
        .reduce(Pixels::min)
    {
        at.y = top;
    }
    at
}

impl Shell {
    /// Show `text`, with Undo running `undo`; it goes on its own.
    pub(crate) fn show_toast(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        cx: &mut Context<Self>,
    ) {
        self.show_toast_for(text, undo, None, cx);
    }

    /// [`Self::show_toast`], staying `shown_for` when given.
    pub(crate) fn show_toast_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        shown_for: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.toasts.show_for(text, undo, shown_for, Instant::now());
        // Detached on purpose: it only clears this toast if it is still the one showing,
        // and does nothing once the shell is gone.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown.after).await;
            let _ = this.update(cx, |this, cx| {
                if this.toasts.expire(shown.id, Instant::now()) {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Undo what the toast showing offers to undo (its button, or ⌘Z). Not while a
    /// panel or a question covers the toast: ⌘Z there must not undo something you
    /// can't see. When nothing is undone the key goes on to whoever else wants it.
    pub(crate) fn undo_toast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.is_open(Layer::Panel, cx) || self.is_open(Layer::Confirm, cx);
        match self.toasts.take_undo(covered) {
            Some(undo) => {
                undo(self, window, cx);
                cx.notify();
            }
            None => cx.propagate(),
        }
    }

    /// `pane`'s messages are drawn anew. Which is the newest counts while they're followed.
    pub(crate) fn begin_toast_room(&mut self, pane: ComposeTarget) {
        let newest = self.list_of(pane).and_then(|list| {
            let followed = list.state.is_following_tail();
            let last = list.len().checked_sub(1).filter(|_| followed)?;
            Some(list.row(last)?.local_id as u64 as usize)
        });
        self.toast_room.begin(Part::of(pane), newest);
    }

    /// What draws the messages in the main area. What a section said where it was last counts
    /// only while it's there.
    fn chat_in_page(&self) -> Option<Part> {
        let under_a_page = self.page_open() && self.for_you_with_room().is_none();
        match self.chat_is() {
            _ if under_a_page => None,
            _ if self.thread_covers_the_chat() => Some(Part::Side),
            Some(Chat::LastMessage | Chat::Away) => None,
            _ => Some(Part::Messages),
        }
    }

    /// The toast showing, at the bottom right of the page. Where that is, it learns as it's
    /// placed, after all it may not lie on.
    pub(crate) fn render_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, undoable) = self.toasts.showing()?;
        let id = self.toasts.id()?;
        let (seen, comes) = (self.landings).note_seen(id, cx.background_executor().now());
        if seen == 0.0 && !comes {
            return None;
        }
        let shell = cx.entity();
        let (carried, theme) = (cx.has_active_drag(), self.theme);
        let room = self.toast_room.clone();
        let chat = self.chat_in_page();
        // Not over the foot of a sidebar that lies over the page.
        let under_sidebar = match self.sidebar_is() {
            Sits::Over => px(self.theme.layout.sidebar_width),
            Sits::Beside | Sits::Away => px(0.0),
        };
        let over_settings = self.open_dialogs().any(|dialog| dialog.is_large());
        let placed = canvas(
            move |window_is, window, cx| {
                if comes {
                    window.request_animation_frame();
                }
                let placed = room.0.borrow();
                let page = placed.page.filter(|_| !over_settings);
                let mut page = page.unwrap_or(window_is);
                page.origin.x += under_sidebar;
                page.size.width -= under_sidebar;
                let widest = (page.size.width - FROM_EDGES * 2.0).min(WIDEST);
                // With so many rows of its words, or all of them: where it goes, and if it fits.
                let mut lay = |rows, cx: &mut App| {
                    let shell = shell.clone();
                    let undo = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        shell.update(cx, |this, cx| this.undo_toast(window, cx))
                    };
                    let on_undo = undoable.then_some(undo);
                    let (text, with_keys) = (text.clone(), widest >= KEYS_FROM);
                    let toast = toast::toast(id, text, carried, on_undo, with_keys, rows, &theme);
                    let toast = div().flex().max_w(widest).opacity(seen).child(toast);
                    let mut toast = toast.into_any_element();
                    let room = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
                    let its = toast.layout_as_root(room, window, cx);
                    let at = match over_settings {
                        // What's under those is out of reach, and they're in the middle.
                        true => above(page, its, &[]),
                        false => placed.corner(page, its, chat),
                    };
                    (toast, at, at.y >= page.top() + FROM_EDGES)
                };
                let (mut toast, mut at, fits) = lay(None, cx);
                if !fits {
                    (toast, at, _) = lay(Some(1), cx);
                    for rows in 2..MOST_ROWS {
                        let (taller, higher, true) = lay(Some(rows), cx) else {
                            break;
                        };
                        (toast, at) = (taller, higher);
                    }
                }
                // Where there's no room for one row it stays in sight.
                at.y = at.y.max(page.top() + FROM_EDGES);
                drop(placed);
                toast.prepaint_at(at, window, cx);
                toast
            },
            |_, mut toast, window, cx| toast.paint(window, cx),
        );
        Some(placed.absolute().inset_0().into_any_element())
    }
}

#[cfg(test)]
mod tests;
