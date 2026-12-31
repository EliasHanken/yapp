//! The terminal of someone in your call that you watch, as its tile draws it (small, to
//! see that something happens) and as it fills the main area (to read). A view of its own:
//! up to twenty changes a second draw it, and not the app around it.
//!
//! Lines above the screen are there to scroll back to. The view stays at the end unless
//! you scrolled away from it. Nothing new is read aloud by itself, as a build's log would
//! never stop; a screen reader finds each line in view as text.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, ListHorizontalSizingBehavior, MouseButton, MouseDownEvent, ParentElement as _,
    Pixels, Point, Render, Role, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    Task, UniformListScrollHandle, Window, actions, canvas, div, point,
    prelude::FluentBuilder as _, px, size, uniform_list,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::TerminalWatch;
use yapp_domain::UserId;
use yapp_terminal::wire::Row;
use yapp_terminal::{Past, State, View};

use crate::icons::{Icon, icon};
use crate::stage::{Detail, LABEL_ROOM, TileAction, named};
use crate::terminal_grid::{Cells, Cost, Grid, READABLE, TILE_EDGE, last_rows, paint_row};
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::scrollbar::HasScrollbar as _;
use crate::watchers::{Watchers, render_beside};

actions!(
    yapp_terminal,
    [
        LineUp,
        LineDown,
        PageUp,
        PageDown,
        ToStart,
        ToEnd,
        ColumnsLeft,
        ColumnsRight
    ]
);

pub(crate) const KEY_CONTEXT: &str = "TerminalScreen";

/// Columns the left and right keys move by.
const COLUMNS: f32 = 8.0;

/// Where it's drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Tile,
    /// Filling the main area.
    Open,
    /// The same with nothing around it, its own buttons included (`watch_and_talk.rs`).
    Alone,
}

/// What was pressed in the opened view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalScreenEvent {
    Back,
    /// The screen itself was pressed, this many times in a row.
    Pressed(usize),
    /// Leave only the terminal in the window, or bring the rest back.
    OnlyScreen,
    /// Stop watching it, or hide your own from yourself.
    PutAway,
    /// Your own: it's over for everyone.
    StopSharing,
}

/// Your own, as its tile and its page are called.
pub(crate) const YOUR_TERMINAL: &str = "Your terminal";

/// A terminal by whose it is.
pub(crate) fn terminal_name(name: &str) -> String {
    format!("{name}'s terminal")
}

/// What is said about `name`'s terminal instead of its screen, or over it; none while the
/// screen says it all.
pub(crate) fn note(watch: &TerminalWatch, state: State, name: &str) -> Option<String> {
    Some(match (watch, state) {
        (TerminalWatch::Refused, _) => format!("{name} isn't showing you this terminal."),
        (TerminalWatch::Unreadable, _) => {
            format!("{} sent something YAPP can't show.", terminal_name(name))
        }
        (_, State::Ended) => format!("{name} stopped sharing."),
        (TerminalWatch::Opening, _) => format!("Opening {}…", terminal_name(name)),
        (_, State::Paused) => format!("{name} paused."),
        (TerminalWatch::CatchingUp, _) => "Catching up…".to_owned(),
        (TerminalWatch::Live, State::Live) => return None,
    })
}

/// The same about your own, which nobody keeps from you.
fn your_note(watch: &TerminalWatch, state: State) -> Option<&'static str> {
    Some(match (watch, state) {
        (TerminalWatch::Refused | TerminalWatch::Unreadable, _) => {
            "Others may see your terminal. YAPP can't show it here."
        }
        (_, State::Ended) => "It's no longer shared.",
        (TerminalWatch::Opening, _) => "Waiting for its first lines…",
        (_, State::Paused) => "You paused. Others see nothing new.",
        (TerminalWatch::CatchingUp, _) => "Catching up…",
        (TerminalWatch::Live, State::Live) => return None,
    })
}

/// Whether there is a screen to draw, note or not.
fn drawn(watch: &TerminalWatch, view: &View) -> bool {
    matches!(watch, TerminalWatch::Live | TerminalWatch::CatchingUp)
        && view.state() == State::Live
        && view.size() != [0, 0]
}

/// How many lines went by too fast to send, said in their place.
pub(crate) fn skipped(lines: u64) -> String {
    match lines {
        1 => "1 line skipped".to_owned(),
        n => format!("{} lines skipped", grouped(n)),
    }
}

/// `n` with commas: 1,240.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut said = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

/// One line of the view: a row and where the cursor is in it, or how many were skipped.
enum Line {
    Row(Row, Option<usize>),
    Skipped(u64),
}

/// Line `ix` of everything there is, counted from the oldest.
fn line(view: &View, ix: usize) -> Option<Line> {
    let past = view.past();
    if let Some(line) = past.get(ix) {
        return Some(match line {
            Past::Line(row) => Line::Row(row.clone(), None),
            Past::Skipped(lines) => Line::Skipped(*lines),
        });
    }
    let row = ix - past.len();
    let cursor = view
        .cursor()
        .filter(|[at, _]| usize::from(*at) == row)
        .map(|[_, col]| usize::from(col));
    Some(Line::Row(view.screen().get(row)?.clone(), cursor))
}

/// How long to wait before the next drawing, `since` after the last one began, which took
/// `took`. A screen full of colours can take longer to draw than changes are apart, and
/// someone could send nothing else: it gets at most a quarter of the app's time, however
/// long that makes the wait.
fn breather(took: Duration, since: Duration) -> Option<Duration> {
    let wait = (took * 4).checked_sub(since)?;
    (wait > Duration::ZERO).then_some(wait)
}

/// What the view reads of the terminal before it draws.
struct Seen {
    size: [u16; 2],
    lines: usize,
    note: Option<String>,
    drawn: bool,
}

pub(crate) struct TerminalScreen {
    client: ClientHandle,
    user: UserId,
    name: String,
    /// Your own, as the others see it.
    yours: bool,
    /// Who watches it, if it's yours.
    watched_by: Option<Watchers>,
    place: Place,
    pub(crate) focus: FocusHandle,
    /// Around all of it when it's opened, its buttons too.
    pub(crate) around: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The room it had for its lines when last drawn, which decides the text's size.
    area: Size<Pixels>,
    /// When it was last drawn, and what that cost.
    began: Instant,
    cost: Rc<Cost>,
    /// Until the next drawing, if that has to wait.
    waits: Option<Task<()>>,
}

impl EventEmitter<TerminalScreenEvent> for TerminalScreen {}

impl TerminalScreen {
    pub(crate) fn new(
        client: ClientHandle,
        user: UserId,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        TerminalScreen {
            yours: user == client.user_id(),
            client,
            user,
            name,
            watched_by: None,
            place: Place::Tile,
            focus: cx.focus_handle().tab_stop(true),
            around: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            area: size(px(0.0), px(0.0)),
            began: cx.background_executor().now(),
            cost: Rc::default(),
            waits: None,
        }
    }

    /// Something new came to show: draws it, or once it's time to ([`breather`]).
    pub(crate) fn came(&mut self, cx: &mut Context<Self>) {
        if self.waits.is_some() {
            return;
        }
        let since = cx.background_executor().now() - self.began;
        let Some(wait) = breather(self.cost.took(), since) else {
            return cx.notify();
        };
        let time = cx.background_executor().timer(wait);
        self.waits = Some(cx.spawn(async move |this, cx| {
            time.await;
            let _ = this.update(cx, |this, cx| {
                this.waits = None;
                cx.notify();
            });
        }));
    }

    /// Set by whoever draws it, right before. No need to say so: what was drawn in another
    /// place, of another size, isn't used again.
    pub(crate) fn drawn_in(&mut self, place: Place) {
        let from = std::mem::replace(&mut self.place, place);
        if (from == Place::Tile) != (place == Place::Tile) {
            // Opened, it begins at the end, where things happen.
            self.scroll = UniformListScrollHandle::new();
        }
    }

    /// Set by whoever draws it, right before. Whether that's news, for which it has to be
    /// drawn again.
    pub(crate) fn is_watched_by(&mut self, watchers: Option<Watchers>) -> bool {
        let news = self.watched_by != watchers;
        self.watched_by = watchers;
        news
    }

    fn title(&self) -> String {
        match self.yours {
            true => YOUR_TERMINAL.to_owned(),
            false => terminal_name(&self.name),
        }
    }

    fn seen(&self) -> Option<Seen> {
        let watch = self.client.terminal_watch(self.user)?;
        self.client.with_terminal(self.user, |view| Seen {
            size: view.size(),
            lines: view.past().len() + view.screen().len(),
            note: match self.yours {
                true => your_note(&watch, view.state()).map(str::to_owned),
                false => note(&watch, view.state(), &self.name),
            },
            drawn: drawn(&watch, view),
        })
    }

    /// Scroll by some of the lines and columns in view.
    fn scroll_by(&mut self, change: Point<Pixels>, cx: &mut Context<Self>) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let (at, most) = (handle.offset(), handle.max_offset());
        let within = |to: Pixels, most: Pixels| to.min(px(0.0)).max(-most);
        handle.set_offset(point(
            within(at.x - change.x, most.x),
            within(at.y - change.y, most.y),
        ));
        cx.notify();
    }

    fn page(&self) -> Pixels {
        self.scroll.0.borrow().base_handle.bounds().size.height
    }

    /// Notes how much room there is for the lines, and draws again if that changed.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                let known = this.read_with(cx, |this, _| this.area == bounds.size);
                if known.unwrap_or(true) {
                    return;
                }
                // Afterwards: it is being drawn now.
                let this = this.clone();
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.area = bounds.size;
                        cx.notify();
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The whole screen where its letters can be read, else its last lines, cut off at the
    /// right: that's where it happens, and a tiny whole one is only a grey pattern.
    fn render_small(&self, theme: Theme) -> AnyElement {
        let (client, user) = (self.client.clone(), self.user);
        let cost = self.cost.clone();
        canvas(
            move |_, _, _| {
                client.with_terminal(user, |v| (v.size(), v.cursor(), v.screen().to_vec()))
            },
            move |bounds, seen, window, cx| {
                let Some((size, cursor, rows)) = seen else {
                    return;
                };
                let grid = Grid {
                    cols: usize::from(size[0]),
                    cells: Cells::fitting(size, bounds.size, READABLE, window),
                    theme,
                };
                let room = (bounds.size.height / grid.cells.height).floor() as usize;
                let cursor = cursor.map(|at| at.map(usize::from));
                let shown = last_rows(&rows, cursor.map(|[row, _]| row), room);
                for (down, i) in shown.enumerate() {
                    let at = bounds.origin + point(px(0.0), grid.cells.height * down as f32);
                    let cursor = cursor.filter(|[row, _]| *row == i).map(|[_, col]| col);
                    paint_row(&grid, &rows[i], cursor, at, &cost, window, cx);
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    /// Every line, as large as fits and can be read, to scroll through.
    fn render_lines(&self, seen: &Seen, grid: Grid) -> AnyElement {
        // At the end it stays there. Said before the new lines are counted in.
        if self.scroll.is_scrolled_to_end().unwrap_or(true) {
            self.scroll.scroll_to_bottom();
        }
        let (client, user) = (self.client.clone(), self.user);
        let cost = self.cost.clone();
        let theme = grid.theme;
        let width = grid.cells.width * grid.cols as f32;
        uniform_list("terminal-lines", seen.lines, move |range, _, _| {
            let lines: Vec<(usize, Option<Line>)> = client
                .with_terminal(user, |view| range.map(|ix| (ix, line(view, ix))).collect())
                .unwrap_or_default();
            let lines = lines.into_iter().map(|(ix, line)| {
                let place = div().id(("terminal-line", ix)).h(grid.cells.height);
                let c = grid.theme.colors;
                match line {
                    Some(Line::Row(row, cursor)) => {
                        let text = row.text();
                        let cost = cost.clone();
                        place
                            .w(width)
                            // An empty line is nothing to stop at.
                            .when(!text.trim().is_empty(), |d| {
                                d.role(Role::Paragraph).aria_label(SharedString::from(text))
                            })
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |at, _, window, cx| {
                                        let to = at.origin;
                                        paint_row(&grid, &row, cursor, to, &cost, window, cx);
                                    },
                                )
                                .size_full(),
                            )
                    }
                    Some(Line::Skipped(lines)) => place
                        .role(Role::Paragraph)
                        .aria_label(skipped(lines))
                        .text_size(grid.cells.text)
                        .line_height(grid.cells.height)
                        .text_color(c.muted)
                        .child(format!("· {} ·", skipped(lines))),
                    None => place,
                }
            });
            lines.collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .size_full()
        .scrollbar("terminal-bar", &self.scroll, &theme)
        .into_any_element()
    }

    fn render_note(&self, note: String, over: bool, t: &Theme) -> AnyElement {
        let c = t.colors;
        let words = div()
            .id("terminal-note")
            .role(Role::Status)
            .aria_label(note.clone())
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .text_center()
            .child(note);
        match over {
            true => words
                .absolute()
                .top(Theme::space(2))
                .right(Theme::space(2))
                .px(Theme::space(2))
                .rounded(px(t.radius.sm))
                .bg(c.panel)
                .into_any_element(),
            false => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(Theme::space(3))
                .child(words)
                .into_any_element(),
        }
    }

    /// Whose it is, its size, the way back, and Stop watching; for your own, Hide for me and
    /// Stop sharing.
    fn render_header(
        &self,
        title: &str,
        seen: Option<&Seen>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *t;
        let c = t.colors;
        let put_away = match self.yours {
            true => TileAction::Hide,
            false => TileAction::StopWatching,
        };
        let away = [(put_away, TerminalScreenEvent::PutAway)];
        // How many, and who under the pointer.
        let watchers = (self.watched_by.as_ref())
            .and_then(|by| render_beside(by, self.yours, Detail::Label, &t))
            .map(|sign| div().flex_none().text_size(px(t.size.caption)).child(sign));
        let stop =
            (self.yours).then_some((TileAction::StopSharing, TerminalScreenEvent::StopSharing));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .py(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .child(icon(Icon::Terminal, 16.0, c.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .children(watchers)
            .children(seen.filter(|seen| seen.drawn).map(|seen| {
                div()
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(format!("{} × {}", seen.size[0], seen.size[1]))
            }))
            .child(
                IconButton::new("terminal-alone", Icon::FullScreen, "Only the terminal")
                    .shortcut(crate::keys::ONLY_PICTURE.shown())
                    .build(&t)
                    .on_click(cx.listener(|this, _, window, cx| {
                        // This button goes; the terminal keeps the keys.
                        window.focus(&this.focus, cx);
                        cx.emit(TerminalScreenEvent::OnlyScreen)
                    })),
            )
            .child(
                IconButton::new("terminal-back", Icon::Shrink, "Back to the call")
                    .shortcut(crate::keys::CLOSE.shown())
                    .build(&t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalScreenEvent::Back))),
            )
            .children(away.into_iter().chain(stop).map(|(action, event)| {
                let (glyph, label) = named(action);
                let button = IconButton::new(label, glyph, label);
                let button = match action {
                    TileAction::StopSharing => button.tint(c.danger),
                    _ => button,
                };
                (button.build(&t)).on_click(cx.listener(move |_, _, _, cx| cx.emit(event)))
            }))
            .into_any_element()
    }

    fn render_open(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::appearance::theme(window, cx);
        let c = t.colors;
        let title = self.title();
        let seen = self.seen();
        let shown = seen.as_ref().filter(|seen| seen.drawn);
        let lines = shown.map(|seen| {
            let grid = Grid {
                cols: usize::from(seen.size[0]),
                cells: Cells::fitting(seen.size, self.area, READABLE, window),
                theme: t,
            };
            (self.render_lines(seen, grid), grid.cells)
        });
        let cells = lines.as_ref().map(|(_, cells)| *cells);
        let (step, columns) = match cells {
            Some(cells) => (cells.height, cells.width * COLUMNS),
            None => (px(0.0), px(0.0)),
        };
        let note = (seen.as_ref()).and_then(|seen| seen.note.clone());
        let over = lines.is_some();
        // Both ends are further away than anything can be long.
        let far = px(1.0e7);
        div()
            .id("opened-terminal")
            .track_focus(&self.around)
            .role(Role::Region)
            .aria_label(SharedString::from(title.clone()))
            .size_full()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .children(
                (self.place == Place::Open)
                    .then(|| self.render_header(&title, seen.as_ref(), &t, cx)),
            )
            .child(
                div().flex_1().min_h_0().p(Theme::space(3)).child(
                    div()
                        .id("terminal-screen")
                        .role(Role::Terminal)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, press: &MouseDownEvent, _, cx| {
                                cx.emit(TerminalScreenEvent::Pressed(press.click_count))
                            }),
                        )
                        .aria_label(SharedString::from(title))
                        .track_focus(&self.focus)
                        .key_context(KEY_CONTEXT)
                        .on_action(cx.listener(move |this, _: &LineUp, _, cx| {
                            this.scroll_by(point(px(0.0), -step), cx)
                        }))
                        .on_action(cx.listener(move |this, _: &LineDown, _, cx| {
                            this.scroll_by(point(px(0.0), step), cx)
                        }))
                        .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                            this.scroll_by(point(px(0.0), -this.page()), cx)
                        }))
                        .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                            this.scroll_by(point(px(0.0), this.page()), cx)
                        }))
                        .on_action(cx.listener(move |this, _: &ToStart, _, cx| {
                            this.scroll_by(point(px(0.0), -far), cx)
                        }))
                        .on_action(cx.listener(move |this, _: &ToEnd, _, cx| {
                            this.scroll_by(point(px(0.0), far), cx)
                        }))
                        .on_action(cx.listener(move |this, _: &ColumnsLeft, _, cx| {
                            this.scroll_by(point(-columns, px(0.0)), cx)
                        }))
                        .on_action(cx.listener(move |this, _: &ColumnsRight, _, cx| {
                            this.scroll_by(point(columns, px(0.0)), cx)
                        }))
                        .relative()
                        .size_full()
                        .rounded(px(t.radius.md))
                        .overflow_hidden()
                        .p(Theme::space(2))
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.line)
                        .focus_visible(|s| s.border_color(c.focus_ring))
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .child(self.measure(cx))
                                .children(lines.map(|(lines, _)| lines)),
                        )
                        .children(note.map(|note| self.render_note(note, over, &t))),
                ),
            )
            .into_any_element()
    }

    fn render_tile(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::appearance::theme(window, cx);
        let seen = self.seen();
        let drawn = seen.as_ref().is_some_and(|seen| seen.drawn);
        let note = seen.and_then(|seen| seen.note);
        div()
            .relative()
            .size_full()
            .p(px(TILE_EDGE))
            .pb(px(TILE_EDGE + LABEL_ROOM))
            .bg(t.colors.bg)
            .when(drawn, |d| d.child(self.render_small(t)))
            .children(note.map(|note| self.render_note(note, drawn, &t)))
            .into_any_element()
    }
}

impl Render for TerminalScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.began = cx.background_executor().now();
        self.cost.start_over();
        match self.place {
            Place::Tile => self.render_tile(window, cx),
            Place::Open | Place::Alone => self.render_open(window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_says_why_there_is_no_screen_or_an_old_one() {
        let said = |watch, state| note(&watch, state, "Mira");
        assert_eq!(said(TerminalWatch::Live, State::Live), None);
        assert_eq!(
            said(TerminalWatch::Opening, State::Live).as_deref(),
            Some("Opening Mira's terminal…")
        );
        assert_eq!(
            said(TerminalWatch::CatchingUp, State::Live).as_deref(),
            Some("Catching up…")
        );
        assert_eq!(
            said(TerminalWatch::Live, State::Paused).as_deref(),
            Some("Mira paused.")
        );
        assert_eq!(
            said(TerminalWatch::CatchingUp, State::Ended).as_deref(),
            Some("Mira stopped sharing.")
        );
        assert_eq!(
            said(TerminalWatch::Refused, State::Live).as_deref(),
            Some("Mira isn't showing you this terminal.")
        );
        assert_eq!(
            said(TerminalWatch::Unreadable, State::Live).as_deref(),
            Some("Mira's terminal sent something YAPP can't show.")
        );
    }

    #[test]
    fn a_screen_that_is_slow_to_draw_is_drawn_less_often() {
        let ms = Duration::from_millis;
        assert_eq!(breather(ms(1), ms(50)), None, "an ordinary one, every time");
        assert_eq!(breather(ms(12), ms(50)), None);
        assert_eq!(breather(ms(60), ms(50)), Some(ms(190)));
        assert_eq!(breather(ms(60), ms(240)), None, "it had its rest");
        // As it is known at its end, when it already took all of that time.
        assert_eq!(breather(ms(1_200), ms(1_200)), Some(ms(3_600)));
        assert_eq!(breather(ms(5_000), ms(5_100)), Some(ms(14_900)));
    }

    #[test]
    fn skipped_lines_are_counted_in_words() {
        assert_eq!(skipped(1), "1 line skipped");
        assert_eq!(skipped(240), "240 lines skipped");
        assert_eq!(skipped(1_234_567), "1,234,567 lines skipped");
    }
}
