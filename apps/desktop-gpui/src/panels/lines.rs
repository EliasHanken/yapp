//! Lines on a panel (`WidgetNode::Lines`): code, a log, what a program printed, in letters of
//! one width, on tabs if there's more than one sheet. A view of its own, which keeps where
//! you read on each sheet while new pages come.
//!
//! The text is one Tab stop: ↑ and ↓ go from line to line, with Shift they mark, ⌘C copies
//! what's marked or else the line you're on, and Esc goes back to the panel. What's copied is
//! the words alone, without numbers and signs, so that code still runs.
//!
//! The bot says what a colour or a mark is for, and the app picks ones that can be read here
//! (`lines/looks.rs`). A long line isn't wrapped, as then nothing lines up: it goes on to the
//! side, with an arrow at the edge it goes past, and its number and sign stay in sight.
//!
//! A sheet may also be a log that's followed as it's written: `lines/live.rs`.

mod live;
mod looks;

use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    FontWeight, InteractiveElement as _, IntoElement, ListHorizontalSizingBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement as _, Render, Role, ScrollHandle, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, actions, div, point, prelude::FluentBuilder as _, px,
    uniform_list,
};
use yapp_protocol::lines::{Line, LineMark, Sheet};
use yapp_protocol::widgets::WidgetNode;

use self::live::Follow;
pub(crate) use self::live::{LiveFacts, LiveIn};
use self::looks::{Cut, Looks, Measured};
use super::drawing::{foot, soft_ends};
use crate::icons::Icon;
use crate::shell::Shell;
use crate::terminal_grid::Cells;
use crate::theme::Theme;
use crate::ui::gliding::{Look, child, here_under, pill, words};
use crate::ui::grid::Step;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::menu::{ContextMenu, Opener, ShowMenu};
use crate::ui::scrollbar::HasScrollbar as _;
use crate::ui::tabs::Tabs;

/// Go to another line, and mark what's between.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = yapp_lines, no_json)]
pub(crate) struct Go {
    pub to: Step,
    pub marks: bool,
}

actions!(yapp_lines, [Copy, All, Leave]);

pub(crate) const KEY_CONTEXT: &str = "Lines";

/// Lines shown at once. More scroll in their own box, so that what's under it isn't far.
const ROWS: usize = 14;
const ROW: f32 = 19.0;
/// Above the first line and under the last.
const PAD: f32 = 7.0;
const HEADER: f32 = 34.0;
/// The longest a tab's name gets before it's cut.
const TAB_NAME: f32 = 160.0;
/// How wide the sign is that says that a line goes on to a side.
pub(super) const GOES_ON: f32 = 17.0;
/// Letters the left and right keys move by.
const SIDEWAYS: f32 = 8.0;

/// What was done in a box of lines that the app around it has to hear of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinesEvent {
    Copied,
    /// Esc: the keys go back to the panel.
    Left,
    /// You'll watch live sheets, or not any more.
    Watch(bool),
    /// Have everyone here watch this live sheet, or only those who manage the channel.
    LetWatch {
        sheet: String,
        title: SharedString,
        everyone: bool,
    },
}

/// One block's sheets, and where they're read.
pub(crate) struct LinesBox {
    sheets: Vec<Open>,
    /// The sheet that's shown.
    on: usize,
    /// The text.
    focus: FocusHandle,
    tabs: Tabs,
    tabs_scroll: ScrollHandle,
    /// The bot's remark under the text (`drawing::foot`).
    foot: Option<String>,
    menu: ContextMenu<()>,
    /// Whose live sheets these are, once the app has said so.
    whose: Option<LiveIn>,
    facts: LiveFacts,
    /// When a screen reader was last told that something's wrong, and in what words.
    told: Option<(SharedString, Instant)>,
    began: Instant,
}

/// A sheet, and where it's read.
struct Open {
    id: String,
    title: SharedString,
    live: bool,
    lines: Rc<[Line]>,
    measured: Measured,
    /// The line you're on, and the one where marking began.
    at: usize,
    from: Option<usize>,
    scroll: UniformListScrollHandle,
    /// Its lines come live, and you watch them: they're those [`lines`](Self::lines).
    follow: Option<Follow>,
}

impl Open {
    fn new(sheet: &Sheet) -> Self {
        // It opens on what the bot points at.
        let here = (sheet.lines.iter()).position(|line| line.mark == Some(LineMark::Here));
        let scroll = UniformListScrollHandle::new();
        if let Some(at) = here {
            scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
        Open {
            id: sheet.id.clone(),
            title: sheet.title.clone().into(),
            live: sheet.live,
            lines: sheet.lines.as_slice().into(),
            measured: Measured::default().now(&sheet.lines),
            at: here.unwrap_or(0),
            from: None,
            scroll,
            follow: None,
        }
    }

    /// The same sheet, with what it says now. Whoever reads its end stays there.
    fn now(self, sheet: &Sheet) -> Self {
        if self.live && sheet.live {
            // What's on it doesn't come with the page.
            return Open {
                title: sheet.title.clone().into(),
                ..self
            };
        }
        let last = sheet.lines.len().saturating_sub(1);
        let grew = *self.lines != *sheet.lines;
        if grew && self.scroll.is_scrolled_to_end() == Some(true) {
            self.scroll.scroll_to_bottom();
        }
        Open {
            title: sheet.title.clone().into(),
            live: sheet.live,
            lines: match grew {
                true => sheet.lines.as_slice().into(),
                false => self.lines,
            },
            measured: match grew {
                true => self.measured.now(&sheet.lines),
                false => self.measured,
            },
            at: self.at.min(last),
            // Other lines are where the marked ones were.
            from: self.from.filter(|_| !grew),
            follow: None,
            ..self
        }
    }

    fn marked(&self) -> Option<RangeInclusive<usize>> {
        let from = self.from?;
        Some(from.min(self.at)..=from.max(self.at))
    }

    fn go(&mut self, to: usize, marks: bool) {
        self.from = marks.then(|| self.from.unwrap_or(self.at));
        self.at = to.min(self.lines.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.at, ScrollStrategy::Nearest);
    }

    /// The words of `lines`, as they'd be in a file.
    fn words(&self, lines: RangeInclusive<usize>) -> String {
        let lines = self.lines.get(lines).unwrap_or_default();
        lines.iter().map(Line::words).collect::<Vec<_>>().join("\n")
    }
}

impl EventEmitter<LinesEvent> for LinesBox {}

impl LinesBox {
    pub(crate) fn new(cx: &mut App) -> Self {
        LinesBox {
            sheets: Vec::new(),
            on: 0,
            focus: cx.focus_handle(),
            tabs: Tabs::new(cx),
            tabs_scroll: ScrollHandle::new(),
            foot: None,
            menu: ContextMenu::new(cx),
            whose: None,
            facts: LiveFacts::default(),
            told: None,
            began: Instant::now(),
        }
    }

    /// Shows `sheets` from now on. You stay on the sheet you're on, by its id.
    pub(crate) fn set(&mut self, sheets: &[Sheet], foot: Option<&String>) {
        self.foot = foot.cloned();
        let shown = self.sheets.get(self.on).map(|sheet| sheet.id.clone());
        let mut before = std::mem::take(&mut self.sheets);
        self.sheets = (sheets.iter())
            .map(
                |sheet| match before.iter().position(|open| open.id == sheet.id) {
                    Some(at) => before.swap_remove(at).now(sheet),
                    None => Open::new(sheet),
                },
            )
            .collect();
        let still = shown.and_then(|id| self.sheets.iter().position(|open| open.id == id));
        self.on = still.unwrap_or(self.on.min(sheets.len().saturating_sub(1)));
    }

    /// The text has them, or its tabs.
    fn has_keys(&self, window: &Window) -> bool {
        self.focus.is_focused(window) || self.tabs.has_keys(window)
    }

    fn turn_to(&mut self, sheet: usize, cx: &mut Context<Self>) {
        self.on = sheet;
        self.menu.dismiss();
        self.follow_whats_shown(cx);
        self.tabs_scroll.scroll_to_item(child(sheet));
        cx.notify();
    }

    fn go(&mut self, go: &Go, window: &Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get_mut(self.on) else {
            return;
        };
        let at = sheet.at;
        let to = match go.to {
            Step::Up => at.saturating_sub(1),
            Step::Down => at + 1,
            Step::PageUp => at.saturating_sub(ROWS - 1),
            Step::PageDown => at + ROWS - 1,
            Step::First => 0,
            Step::Last => usize::MAX,
            Step::Left | Step::Right => {
                let by = Cells::of(looks::TEXT, window).width * SIDEWAYS;
                let handle = sheet.scroll.0.borrow().base_handle.clone();
                let from = handle.offset();
                let to = if go.to == Step::Left { by } else { -by };
                let to = (from.x + to).max(-handle.max_offset().x).min(px(0.0));
                handle.set_offset(point(to, from.y));
                return cx.notify();
            }
        };
        sheet.go(to, go.marks);
        let last = sheet.at + 1 >= sheet.lines.len();
        if let Some(follow) = &mut sheet.follow {
            follow.went(last && !go.marks);
        }
        cx.notify();
    }

    /// To line `i`, for the bench that draws them (`drawing_bench/lines.rs`).
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn go_to(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(sheet) = self.sheets.get_mut(self.on) {
            sheet.go(i, false);
            cx.notify();
        }
    }

    fn mark_all(&mut self, cx: &mut Context<Self>) {
        if let Some(sheet) = self.sheets.get_mut(self.on) {
            // What's in view stays: nobody asked to go to the end.
            (sheet.from, sheet.at) = (Some(0), sheet.lines.len().saturating_sub(1));
            if let Some(follow) = &mut sheet.follow {
                follow.went(false);
            }
            cx.notify();
        }
    }

    /// Copies what's marked, or the line you're on.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get(self.on) else {
            return;
        };
        let lines = sheet.marked().unwrap_or(sheet.at..=sheet.at);
        self.copied(sheet.words(lines), cx);
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get(self.on) else {
            return;
        };
        self.copied(sheet.words(0..=sheet.lines.len().saturating_sub(1)), cx);
    }

    fn copied(&self, words: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(words));
        cx.emit(LinesEvent::Copied);
    }

    /// The tabs, or the one title, and Copy.
    fn render_header(
        &self,
        sheet: &Open,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let names = match self.sheets.len() {
            1 => div()
                .id("lines-title")
                .role(Role::Heading)
                .aria_label(sheet.title.clone())
                .px(Theme::space(3))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(sheet.title.clone())
                .into_any_element(),
            _ => self.render_tabs(t, window, cx),
        };
        let by_button = self.menu.opener() == Some(Opener::Button);
        let copy = (!sheet.lines.is_empty()).then(|| {
            icon_button("lines-copy", Icon::Copy, "Copy all lines", t)
                .debug_selector(|| "lines-copy".into())
                .on_click(cx.listener(|this, _, _, cx| this.copy_all(cx)))
        });
        // Where there's more to do than what the buttons beside it do.
        let more = sheet.live.then(|| {
            div()
                .relative()
                .child(
                    icon_button("lines-more", Icon::More, "More", t)
                        .debug_selector(|| "lines-more".into())
                        .on_click(cx.listener(|this, click, window, cx| {
                            this.menu.button_clicked((), click, window, cx);
                            cx.notify();
                        })),
                )
                .children(self.render_menu(sheet, t, cx).filter(|_| by_button))
        });
        div()
            .flex_none()
            .h(px(HEADER))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .pr(px(3.0))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .text_size(px(t.size.small))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(names)
                    .child(soft_ends(&self.tabs_scroll, t)),
            )
            .children(self.live_sign(sheet, t))
            .children(copy)
            .children(more)
    }

    fn render_tabs(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = t.colors;
        let tabs = self.sheets.iter().enumerate().map(|(i, sheet)| {
            let chosen = i == self.on;
            let tab = div()
                .id(("lines-tab", i))
                .debug_selector(move || format!("lines-tab-{i}"))
                .aria_label(sheet.title.clone());
            (self.tabs.tab(tab, chosen, window, t))
                .relative()
                .flex_none()
                .max_w(px(TAB_NAME))
                .h_full()
                .px(px(9.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_color(if chosen { c.text } else { c.muted })
                .hover(|s| s.text_color(c.text))
                .child(
                    div()
                        .min_w_0()
                        .child(words(sheet.title.clone(), chosen, [c.muted, c.text])),
                )
                .when(chosen, |d| d.child(here_under(px(9.0))))
                .on_click(cx.listener(move |this, _, _, cx| this.turn_to(i, cx)))
        });
        let tabs: Vec<_> = tabs.collect();
        let this = cx.entity().downgrade();
        let row = div().id("lines-tabs").role(Role::TabList);
        self.tabs
            .row(row, self.on, self.sheets.len(), window, move |i, _, cx| {
                let _ = this.update(cx, |this, cx| this.turn_to(i, cx));
            })
            .aria_label("Sheets")
            .debug_selector(|| "lines-tabs".into())
            .size_full()
            .px(px(3.0))
            .flex()
            .overflow_x_scroll()
            .track_scroll(&self.tabs_scroll)
            .child(pill(Look::new(c.accent, 0.0)))
            .children(tabs)
            .into_any_element()
    }

    /// The lines in view.
    fn render_text(
        &self,
        sheet: &Open,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = t.colors;
        let count = sheet.lines.len();
        let looks = Looks::of(&sheet.measured, t, window);
        let looks = Rc::new(match sheet.follow {
            Some(_) => looks.that_grow(),
            None => looks,
        });
        let has_keys = self.focus.is_focused(window);
        let (lines, at, marked) = (sheet.lines.clone(), sheet.at, sheet.marked());
        let this = cx.entity().downgrade();
        let list = uniform_list("lines", count, move |range, _, _| {
            let line = |i: usize| {
                let line = lines.get(i)?.clone();
                let cut = Cut {
                    marked: marked.as_ref().is_some_and(|marked| marked.contains(&i)),
                    lit: has_keys && i == at,
                };
                let looks = looks.clone();
                let on = this.clone();
                let down = move |down: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                    let _ = on.update(cx, |this, cx| this.mouse_to(i, down.modifiers.shift, cx));
                };
                let on = this.clone();
                let over = move |moved: &MouseMoveEvent, window: &mut Window, cx: &mut App| {
                    if moved.pressed_button == Some(MouseButton::Left) {
                        let _ = on.update(cx, |this, cx| {
                            if this.focus.is_focused(window) {
                                this.mouse_to(i, true, cx);
                            }
                        });
                    }
                };
                let place = div()
                    .id(("line", i))
                    .debug_selector(move || format!("line-{i}"))
                    .role(Role::ListItem)
                    .aria_label(said(&line))
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(count)
                    .when(cut.lit, |d| d.aria_active_descendant())
                    .h(px(ROW))
                    .w_full()
                    .min_w(looks.width)
                    .on_mouse_down(MouseButton::Left, down)
                    .on_mouse_move(over);
                Some(place.child(looks.draw(line, cut)))
            };
            range.filter_map(line).collect::<Vec<_>>()
        })
        .track_scroll(&sheet.scroll)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        // Live, it's as high as it gets: what's under it doesn't jump.
        .h(px(
            ROW * if sheet.live { ROWS } else { count.min(ROWS) } as f32
        ))
        .w_full()
        .scrollbar("lines-bar", &sheet.scroll, t);
        let of = match count {
            1 => format!("{}, 1 line", sheet.title),
            n => format!("{}, {n} lines", sheet.title),
        };
        div()
            .id("lines-text")
            .debug_selector(|| "lines-text".into())
            .role(Role::List)
            .aria_label(of)
            .track_focus(&self.focus.clone().tab_stop(true))
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, go: &Go, window, cx| this.go(go, window, cx)))
            .on_action(cx.listener(|this, _: &All, _, cx| this.mark_all(cx)))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|_, _: &Leave, _, cx| cx.emit(LinesEvent::Left)))
            .py(px(PAD))
            .cursor_text()
            .rounded_b(px(t.radius.md))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(list)
            .into_any_element()
    }

    /// A click on line `i`, or the mouse going over it, held down.
    fn mouse_to(&mut self, i: usize, marks: bool, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get_mut(self.on) else {
            return;
        };
        if sheet.at != i || (sheet.from.is_some() && !marks) {
            sheet.go(i, marks);
            if let Some(follow) = &mut sheet.follow {
                follow.went(false);
            }
            cx.notify();
        }
    }
}

impl Render for LinesBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::appearance::theme(window, cx);
        let c = t.colors;
        self.menu.settle(window, cx);
        let Some(sheet) = self.sheets.get(self.on) else {
            return div().into_any_element();
        };
        let words = "Nothing here yet";
        let nothing = || {
            div()
                .id("lines-instead")
                .role(Role::Note)
                .aria_label(words)
                .p(Theme::space(3))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(words)
                .into_any_element()
        };
        let instead = match sheet.live {
            true => self.render_no_lines(sheet, &t, cx),
            false => sheet.lines.is_empty().then(nothing),
        };
        let text = instead.unwrap_or_else(|| self.render_text(sheet, &t, window, cx));
        let menu = self.menu.opener().is_some_and(|by| by != Opener::Button);
        let menu = menu.then(|| self.render_menu(sheet, &t, cx)).flatten();
        let all = div()
            .debug_selector(|| "lines-box".into())
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(looks::ground(&t))
            .child(self.render_header(sheet, &t, window, cx))
            .child(
                div()
                    .relative()
                    .child(text)
                    .children(self.render_newer(sheet, &t, cx)),
            )
            .children(self.render_foot(sheet, &t))
            .children(self.foot.clone().map(|foot| {
                div()
                    .id("lines-remark")
                    .debug_selector(|| "lines-remark".into())
                    .role(Role::Note)
                    .aria_label(foot.clone())
                    .border_t_1()
                    .border_color(c.line)
                    .px(Theme::space(3))
                    .py(px(6.0))
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .children(foot.split('\n').map(|line| div().child(line.to_owned())))
            }))
            .children(self.render_told());
        // The menu isn't cut off where the box ends.
        div()
            .relative()
            .w_full()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, press, window, cx| {
                    this.menu.right_clicked((), press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.menu.keyed((), window, cx);
                cx.notify();
            }))
            .child(all)
            .children(menu)
            .into_any_element()
    }
}

/// What a screen reader says of `line`: its number and mark before its words.
fn said(line: &Line) -> SharedString {
    let mark = line.mark.and_then(|mark| {
        Some(match mark {
            LineMark::Here => "look here",
            LineMark::Added => "added",
            LineMark::Removed => "removed",
            LineMark::Bad => "something's wrong",
            LineMark::Fine => "fine",
            LineMark::Unknown => return None,
        })
    });
    let before: Vec<String> = (line.n.map(|n| format!("Line {n}")).into_iter())
        .chain(mark.map(str::to_owned))
        .collect();
    let words = line.words();
    let words = match words.trim() {
        "" => "empty",
        words => words,
    };
    match before.is_empty() {
        true => words.to_owned().into(),
        false => format!("{}: {words}", before.join(", ")).into(),
    }
}

/// A block of lines on the open panel, and what's heard from it.
pub(super) struct LinesOn {
    view: Entity<LinesBox>,
    _heard: Subscription,
}

impl Shell {
    /// Call before `content` is drawn, as [`Shell::settle_rows`].
    pub(super) fn settle_lines(
        &mut self,
        content: &[WidgetNode],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.panels.open else {
            return;
        };
        let now = (content.iter().enumerate()).filter_map(|(i, node)| match node {
            WidgetNode::Lines { sheets } => Some((sheets, foot(node, content.get(i + 1)))),
            _ => None,
        });
        let mut count = 0;
        for (sheets, foot) in now {
            if open.lines.len() == count {
                let view = cx.new(|cx| LinesBox::new(cx));
                let heard = cx.subscribe_in(&view, window, Self::lines_say);
                open.lines.push(LinesOn {
                    view,
                    _heard: heard,
                });
            }
            open.lines[count]
                .view
                .update(cx, |view, _| view.set(sheets, foot));
            count += 1;
        }
        let gone = open.lines.split_off(count);
        let held = |on: &LinesOn| on.view.read(cx).has_keys(window);
        if gone.iter().any(held) {
            window.focus(&self.panels.page, cx);
        }
        self.settle_live_lines(window, cx);
    }

    fn lines_say(
        &mut self,
        _: &Entity<LinesBox>,
        event: &LinesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            LinesEvent::Copied => self.show_toast("Copied", None, cx),
            LinesEvent::Left => drop(self.focus_panel(window, cx)),
            LinesEvent::Watch(on) => self.watch_lines(*on, cx),
            LinesEvent::LetWatch {
                sheet,
                title,
                everyone,
            } => self.let_watch(sheet.clone(), title.clone(), *everyone, window, cx),
        }
    }

    /// The `n`th block of lines on the open panel.
    pub(super) fn render_lines(&self, n: usize) -> AnyElement {
        let on = self.panels.open.as_ref().and_then(|open| open.lines.get(n));
        match on {
            Some(on) => in_view(("panel-lines", n), on.view.clone()).into_any_element(),
            None => div().into_any_element(),
        }
    }
}
