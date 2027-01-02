//! Where a game is drawn: what the box says, checked by `yapp_box_game::picture`, in the
//! person's theme, scaled to the room there is. Tab reaches it, Enter or a click gives it the
//! keys, and Esc always takes them back.
//!
//! A game never hears a key, only that one of its controls was pressed or let go. Everything
//! let go of is told when the keys go elsewhere, so nothing goes on by itself.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, KeyUpEvent, ParentElement as _, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TextAlign, TextRun, TruncateFrom,
    Window, canvas, div, fill, point, prelude::FluentBuilder as _, px, size,
};
use yapp_box_game::link::Happened;
use yapp_box_game::picture::{
    Align, Area, Canvas, Change, Colour, Ink, Item, Text, TooManyLetters, WIDE,
};
use yapp_box_game::pieces::Note;

use crate::shell::CloseTopmost;
use crate::theme::Theme;
use crate::ui_font::ui_font;

/// Whether the game has the keys changed.
pub(super) struct BoardEvent;

pub(super) struct Board {
    theme: Theme,
    note: Note,
    drawn: Rc<RefCell<Canvas>>,
    /// The words on it, for screen readers.
    words: SharedString,
    focus: FocusHandle,
    /// Whether the game gets the keys while the board has them.
    given: bool,
    /// The controls that are pressed.
    down: Vec<u8>,
    happened: Vec<Happened>,
    _left: Subscription,
}

impl EventEmitter<BoardEvent> for Board {}

impl Board {
    pub(super) fn new(
        theme: Theme,
        note: Note,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let left = cx.on_focus_out(&focus, window, |this, _, _, cx| this.keep_keys(cx));
        Board {
            theme,
            note,
            drawn: Rc::default(),
            words: SharedString::default(),
            focus,
            given: false,
            down: Vec::new(),
            happened: Vec::new(),
            _left: left,
        }
    }

    /// Nothing drawn and nothing pressed, for a game that starts.
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        self.keep_keys(cx);
        self.happened.clear();
        self.drawn.borrow_mut().clear();
        self.words = SharedString::default();
        cx.notify();
    }

    /// Draw `changes`, and return how many things were left out.
    pub(super) fn change(
        &mut self,
        changes: Vec<Change>,
        cx: &mut Context<Self>,
    ) -> Result<usize, TooManyLetters> {
        let mut drawn = self.drawn.borrow_mut();
        let left_out = drawn.change(changes)?;
        let words: Vec<_> = drawn
            .items()
            .filter_map(|item| match item {
                Item::Text(text) => Some(text.words.as_str()),
                Item::Block(_) => None,
            })
            .collect();
        let words = words.join(", ");
        if self.words != words {
            self.words = words.into();
        }
        cx.notify();
        Ok(left_out)
    }

    /// What was pressed and let go since the last time, the oldest `most`.
    pub(super) fn happened(&mut self, most: usize) -> Vec<Happened> {
        let most = most.min(self.happened.len());
        self.happened.drain(..most).collect()
    }

    pub(super) fn has_keys(&self, window: &Window) -> bool {
        self.given && self.focus.is_focused(window)
    }

    pub(super) fn take_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.given = true;
        cx.emit(BoardEvent);
        cx.notify();
    }

    /// The keys are YAPP's again.
    fn keep_keys(&mut self, cx: &mut Context<Self>) {
        self.given = false;
        for number in std::mem::take(&mut self.down) {
            let down = false;
            self.happened.push(Happened::Control { number, down });
        }
        cx.emit(BoardEvent);
        cx.notify();
    }

    fn close(&mut self, _: &CloseTopmost, _: &mut Window, cx: &mut Context<Self>) {
        match self.given {
            true => self.keep_keys(cx),
            false => cx.propagate(),
        }
    }

    fn key_down(&mut self, press: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &press.keystroke;
        // With one of these it's a shortcut, and those are YAPP's or the system's.
        if key.modifiers.modified() {
            return;
        }
        if !self.given {
            if key.key == "enter" {
                self.take_keys(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let Some(number) = self.note.control(&key.key) else {
            return;
        };
        cx.stop_propagation();
        if !self.down.contains(&number) {
            self.down.push(number);
            let down = true;
            self.happened.push(Happened::Control { number, down });
        }
    }

    fn key_up(&mut self, press: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let number = self.note.control(&press.keystroke.key);
        let at = self.down.iter().position(|down| Some(*down) == number);
        if let Some(at) = at {
            let number = self.down.remove(at);
            let down = false;
            self.happened.push(Happened::Control { number, down });
        }
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let (theme, drawn) = (self.theme, self.drawn.clone());
        let c = theme.colors;
        let edge = match self.focus.is_focused(window) {
            true => c.focus_ring,
            false => c.line,
        };
        let label = format!("{}: {}", self.note.name, self.words);
        div()
            .id("play-board")
            .track_focus(&self.focus.clone().tab_stop(true))
            .role(Role::Application)
            .aria_label(label)
            .size_full()
            .border_1()
            .border_color(edge)
            .rounded(px(theme.radius.sm))
            .overflow_hidden()
            .bg(c.bg)
            .when(!self.given, |board| board.cursor_pointer())
            .on_action(cx.listener(Self::close))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_click(cx.listener(|this, _, window, cx| this.take_keys(window, cx)))
            .child(
                canvas(
                    |_, _, _| {},
                    move |at, (), window, cx| {
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: at }),
                            |window| {
                                paint(&drawn.borrow(), at, &theme, window, cx);
                            },
                        );
                    },
                )
                .size_full(),
            )
    }
}

fn colour(colour: Colour, theme: &Theme) -> Hsla {
    let c = &theme.colors;
    match colour {
        Colour::Rgba(all) => gpui::rgba(all).into(),
        Colour::Theme(ink) => match ink {
            Ink::Ink => c.text,
            Ink::Quiet => c.muted,
            Ink::Paper => c.bg,
            Ink::Raised => c.raised,
            Ink::Edge => c.line,
            Ink::Accent => c.accent_strong,
            Ink::OnAccent => c.on_strong,
        },
    }
}

fn paint(drawn: &Canvas, within: Bounds<Pixels>, theme: &Theme, window: &mut Window, cx: &mut App) {
    let scale = within.size.width / px(WIDE);
    let place = |area: Area| Bounds {
        origin: within.origin + point(px(area.x * scale), px(area.y * scale)),
        size: size(px(area.w * scale), px(area.h * scale)),
    };
    for item in drawn.items() {
        match item {
            Item::Block(block) => {
                let quad = fill(place(block.at), colour(block.fill, theme));
                window.paint_quad(quad.corner_radii(px(block.radius * scale)));
            }
            Item::Text(text) => paint_text(text, place(text.at), scale, theme, window, cx),
        }
    }
}

/// `text` on one line in its box, cut with "…" where it's longer.
fn paint_text(
    text: &Text,
    within: Bounds<Pixels>,
    scale: f32,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let mut font = ui_font();
    if text.bold {
        font.weight = FontWeight::BOLD;
    }
    let size = px(text.size * scale);
    let run = |len| TextRun {
        len,
        font: font.clone(),
        color: colour(text.colour, theme),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shape = |words: SharedString, window: &Window| {
        let run = run(words.len());
        window.text_system().shape_line(words, size, &[run], None)
    };
    let mut line = shape(text.words.clone().into(), window);
    if line.width > within.size.width {
        let mut wrapper = window.text_system().line_wrapper(font.clone(), size);
        let runs = [run(text.words.len())];
        let (cut, _) = wrapper.truncate_line(
            text.words.clone().into(),
            within.size.width,
            "…",
            &runs,
            TruncateFrom::End,
        );
        drop(wrapper);
        line = shape(cut, window);
    }
    let room = within.size.width - line.width;
    let left = match text.align {
        Align::Start => px(0.0),
        Align::Middle => room / 2.0,
        Align::End => room,
    };
    let at = within.origin + point(left.max(px(0.0)), px(0.0));
    window.with_content_mask(Some(gpui::ContentMask { bounds: within }), |window| {
        let painted = line.paint(at, within.size.height, TextAlign::Left, None, window, cx);
        if let Err(e) = painted {
            log::debug!("a game's text couldn't be drawn: {e}");
        }
    });
}
