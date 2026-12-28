//! A sheet whose lines come live (`Sheet::live`): followed for as long as it can be seen, and
//! kept nowhere (`yapp_client_core::live_lines`).
//!
//! - Those who watch see each other, also who's invisible or blocked. So nothing is asked for
//!   before you've read that and pressed Watch, once on this device; "Stop watching" takes it
//!   back.
//! - It stays at its end until you go up a line or scroll away. What's new then waits under
//!   "New lines", and End goes there.
//! - Who may manage the channel opens a sheet to everyone in it, or closes it again.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, point, px,
};
use yapp_client_core::cards;
use yapp_client_core::live_lines::{FollowState, Following, LinesNow, LinesPlace, LiveRow};
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::lines::{Ink, Line, LineMark, Run};

use super::super::closed;
use super::super::drawing::NEEDS_NEWER;
use super::super::managing::{Act, Came, came_of, why};
use super::looks::Measured;
use super::{LinesBox, LinesEvent, Open, PAD, ROW, ROWS};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::job::Jobs;
use crate::keys;
use crate::shell::Shell;
use crate::terminal_screen::skipped;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::empty_state::{drawn_empty_state, moves_row};
use crate::ui::menu::{Menu, MenuEvent, MenuItem};
use crate::ui::problem::alert;

/// Lines that say something's wrong are told to a screen reader once in so long.
const TOLD_APART: Duration = Duration::from_secs(30);

/// The first lines take a moment, as nothing is held while nobody watches: for so long it isn't
/// said that there are none.
const FIRST_LINES: Duration = Duration::from_secs(2);

/// What you're told before you're seen watching.
const BEFORE: &str = "Those who watch see each other's names, also anyone who's invisible or \
                      blocked. Nothing here is kept. The server sees the lines on their way.";

/// Whose sheets these are.
#[derive(Clone)]
pub(crate) struct LiveIn {
    client: ClientHandle,
    rt: Jobs,
    channel: ChannelId,
    panel: PanelKey,
}

impl LiveIn {
    pub(crate) fn new(client: ClientHandle, rt: Jobs, channel: ChannelId, panel: PanelKey) -> Self {
        LiveIn {
            client,
            rt,
            channel,
            panel,
        }
    }
}

/// What's true of them now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LiveFacts {
    /// You know who sees that you watch, and said yes.
    pub watches: bool,
    /// They're on screen, in a window that can be seen.
    pub in_sight: bool,
    /// You may open them to everyone here.
    pub manages: bool,
    /// Those that are.
    pub open: Vec<String>,
}

/// Where you read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// At the end, wherever that goes.
    End,
    /// On the line you went to.
    Line,
    /// Scrolled away from the end. Scrolling back goes on with it.
    Away,
}

/// A sheet that's followed, as it was last drawn.
pub(super) struct Follow {
    on: Following,
    now: Now,
    reading: Reading,
    /// Lines came since you left the end.
    unseen: bool,
    /// Ends the wait for the first lines ([`FIRST_LINES`]). None once it's over.
    waits: Option<Task<()>>,
}

/// What's drawn of [`LinesNow`] besides its rows.
struct Now {
    changes: u64,
    state: FollowState,
    trouble: bool,
    run: u64,
    gone: u64,
    watching: Vec<UserId>,
}

impl Now {
    fn of(now: LinesNow) -> (Now, Vec<LiveRow>) {
        let LinesNow {
            changes,
            state,
            trouble,
            run,
            gone,
            rows,
            watching,
        } = now;
        let now = Now {
            changes,
            state,
            trouble,
            run,
            gone,
            watching,
        };
        (now, rows)
    }
}

/// What's new on a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    Nothing,
    Lines,
    /// One of them says that something's wrong.
    Bad,
}

impl Follow {
    fn new(on: Following, waits: Task<()>) -> Self {
        let (now, _) = Now::of(on.now());
        Follow {
            on,
            now: Now {
                // Whatever is there already is read by the first [`Open::catch_up`].
                changes: u64::MAX,
                ..now
            },
            reading: Reading::End,
            unseen: false,
            waits: Some(waits),
        }
    }

    /// You went to a line by yourself: to the last one on purpose (`end`), or not.
    pub(super) fn went(&mut self, end: bool) {
        self.reading = if end { Reading::End } else { Reading::Line };
        self.unseen &= !end;
    }
}

/// What to say in the lines' place.
struct Instead {
    icon: Icon,
    title: &'static str,
    hint: Option<&'static str>,
}

impl Instead {
    fn new(icon: Icon, title: &'static str) -> Self {
        Instead {
            icon,
            title,
            hint: None,
        }
    }

    fn hint(self, hint: &'static str) -> Self {
        Instead {
            hint: Some(hint),
            ..self
        }
    }

    /// `waits`: the first lines may be on their way.
    fn of(now: &Now, waits: bool) -> Instead {
        match now.state {
            FollowState::Asking if now.trouble => {
                Instead::new(Icon::Offline, "No answer yet").hint("It's asked again by itself.")
            }
            FollowState::Asking => Instead::new(Icon::Terminal, "One moment…"),
            FollowState::Live if waits => {
                Instead::new(Icon::Terminal, "Waiting for the first lines…")
            }
            FollowState::Live => Instead::new(Icon::Terminal, "Nothing yet")
                .hint("New lines come here as they're written."),
            FollowState::NotForYou => Instead::new(
                Icon::PrivateChannel,
                "Only those who look after this channel can watch",
            ),
            FollowState::Full => Instead::new(Icon::Members, "As many people watch as can at once")
                .hint("It comes by itself when there's room."),
            FollowState::Gone => Instead::new(Icon::Terminal, "This isn't here any more"),
            FollowState::NeedsNewer => Instead::new(Icon::Info, NEEDS_NEWER),
        }
    }
}

/// `count` lines, as one that says that they're gone.
fn gap(count: u64) -> Line {
    let words = format!("· {} ·", skipped(count));
    Line {
        text: vec![Run::inked(words, Ink::Soft)],
        ..Line::default()
    }
}

impl Open {
    /// Take over what came since. `None` if nothing did.
    fn catch_up(&mut self) -> Option<News> {
        let follow = self.follow.as_mut()?;
        if follow.on.changes() == follow.now.changes {
            return None;
        }
        let (now, rows) = Now::of(follow.on.now());
        let before = &follow.now;
        let anew = now.run != before.run || now.gone < before.gone || self.lines.is_empty();
        let end = self.scroll.is_scrolled_to_end();
        follow.reading = match follow.reading {
            _ if anew => Reading::End,
            Reading::End if end == Some(false) => Reading::Away,
            Reading::Away if end == Some(true) => Reading::End,
            reading => reading,
        };
        let had = before.gone + self.lines.len() as u64;
        let fresh = (now.gone + rows.len() as u64).saturating_sub(had);
        let news = rows
            .iter()
            .rev()
            .take(fresh.try_into().unwrap_or(usize::MAX));
        let bad =
            |row: &LiveRow| matches!(row, LiveRow::Line(line) if line.mark == Some(LineMark::Bad));
        let news = match fresh {
            0 => News::Nothing,
            // What was there before you came isn't news.
            _ if !anew && news.into_iter().any(bad) => News::Bad,
            _ => News::Lines,
        };
        let trimmed = match anew {
            true => 0,
            false => usize::try_from(now.gone - before.gone).unwrap_or(usize::MAX),
        };
        let row = |row: LiveRow| match row {
            LiveRow::Line(line) => Line::clone(&line),
            LiveRow::Skipped(count) => gap(count),
        };
        self.lines = rows.into_iter().map(row).collect::<Rc<[Line]>>();
        if anew {
            self.measured = Measured::default();
        }
        self.measured = std::mem::take(&mut self.measured).now(&self.lines);
        follow.now = now;
        if follow.reading == Reading::End {
            self.at = self.lines.len().saturating_sub(1);
            (self.from, follow.unseen) = (None, false);
            self.scroll.scroll_to_bottom();
        } else {
            // The lines you read stay where they are, though older ones went.
            self.at = self.at.saturating_sub(trimmed);
            self.from = self.from.map(|from| from.saturating_sub(trimmed));
            follow.unseen |= fresh > 0;
            if trimmed > 0 {
                let handle = self.scroll.0.borrow().base_handle.clone();
                let at = handle.offset();
                let up = (at.y + px(ROW * trimmed as f32)).min(px(0.0));
                handle.set_offset(point(at.x, up));
            }
        }
        Some(news)
    }

    /// Nothing of it is here any more.
    fn let_go(&mut self) {
        self.follow = None;
        self.lines = Rc::default();
        self.measured = Measured::default();
        (self.at, self.from) = (0, None);
    }

    fn is_live(&self) -> bool {
        self.live && self.follow.is_some()
    }
}

/// What the menu of a box of lines offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinesAction {
    Copy,
    CopyAll,
    Newest,
    Watch(bool),
    /// Everyone here may watch, or only those who look after the channel.
    LetWatch(bool),
}

impl LinesBox {
    /// Its live sheets are of `whose` panel, and `facts` are so now. Call with each draw.
    pub(crate) fn live_in(&mut self, whose: LiveIn, facts: LiveFacts, cx: &mut Context<Self>) {
        if self.whose.is_none() || self.facts != facts {
            (self.whose, self.facts) = (Some(whose), facts);
            cx.notify();
        }
        self.follow_whats_shown(cx);
    }

    /// Follow the sheet that's shown if you may be seen doing it, and no other.
    pub(super) fn follow_whats_shown(&mut self, cx: &mut Context<Self>) {
        let watches = self.facts.watches && self.facts.in_sight;
        for (i, sheet) in self.sheets.iter_mut().enumerate() {
            let wanted = sheet.live && watches && i == self.on;
            match (&self.whose, wanted == sheet.follow.is_some()) {
                (_, true) => {}
                (Some(whose), false) if wanted => {
                    let place = LinesPlace {
                        channel: whose.channel,
                        panel: whose.panel.clone(),
                        sheet: sheet.id.clone(),
                    };
                    let _in = whose.rt.enter();
                    let waits = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(FIRST_LINES).await;
                        let _ = this.update(cx, |this, cx| this.waited(cx));
                    });
                    sheet.follow = Some(Follow::new(whose.client.follow_lines(place), waits));
                    sheet.catch_up();
                    cx.notify();
                }
                _ => {
                    sheet.let_go();
                    cx.notify();
                }
            }
        }
    }

    /// The first lines had their time to come. Only one sheet is followed at a time.
    fn waited(&mut self, cx: &mut Context<Self>) {
        for follow in self
            .sheets
            .iter_mut()
            .filter_map(|sheet| sheet.follow.as_mut())
        {
            follow.waits = None;
        }
        cx.notify();
    }

    /// Something of `at` changed. Whether it's here.
    pub(crate) fn heard(&mut self, at: &LinesPlace, cx: &mut Context<Self>) -> bool {
        let of = |sheet: &&mut Open| (sheet.follow.as_ref()).is_some_and(|f| f.on.place() == at);
        let Some(sheet) = self.sheets.iter_mut().find(of) else {
            return false;
        };
        let apart = (self.told.as_ref()).is_none_or(|(_, at)| at.elapsed() > TOLD_APART);
        if let Some(news) = sheet.catch_up() {
            if news == News::Bad && apart {
                let words = format!("Something's wrong in {}", sheet.title);
                self.told = Some((words.into(), Instant::now()));
            }
            cx.notify();
        }
        true
    }

    /// Your role or the channel changed: the server may answer otherwise now.
    pub(crate) fn rights_changed(&self) {
        for follow in self.sheets.iter().filter_map(|sheet| sheet.follow.as_ref()) {
            follow.on.ask_again();
        }
    }

    fn go_to_the_newest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get_mut(self.on) else {
            return;
        };
        sheet.go(usize::MAX, false);
        sheet.scroll.scroll_to_bottom();
        if let Some(follow) = &mut sheet.follow {
            follow.went(true);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn watch(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        // What was pressed goes: the keys are on what comes.
        window.focus(&self.focus, cx);
        cx.emit(LinesEvent::Watch(on));
    }

    /// In a live sheet's header: that it is, or that it isn't just now.
    pub(super) fn live_sign(&self, sheet: &Open, t: &Theme) -> Option<AnyElement> {
        let now = &sheet.follow.as_ref().filter(|_| sheet.live)?.now;
        let c = t.colors;
        let (dot, ink, words): (Hsla, Hsla, &str) = match now.state {
            FollowState::Live if !now.trouble => (c.success, c.success, "Live"),
            FollowState::Live | FollowState::Asking if !sheet.lines.is_empty() => {
                (c.muted, c.muted, "Not live just now")
            }
            _ => return None,
        };
        Some(
            div()
                .id("lines-live")
                .debug_selector(|| "lines-live".into())
                .role(Role::Status)
                .aria_label(words)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_color(ink)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(div().size(px(7.0)).rounded_full().bg(dot))
                .child(words)
                .into_any_element(),
        )
    }

    /// What stands in place of a live `sheet`'s lines, if anything does.
    pub(super) fn render_no_lines(
        &self,
        sheet: &Open,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let follow = sheet.follow.as_ref();
        if follow.is_some() && !sheet.lines.is_empty() {
            return None;
        }
        let place = div()
            .id("lines-instead")
            .debug_selector(|| "lines-instead".into())
            .role(Role::Group)
            // As high as the lines are, with the frame that says that they have the keys.
            .h(px(ROW * ROWS as f32 + PAD * 2.0 + 2.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus_visible(|s| s.border_color(t.colors.focus_ring))
            .flex();
        let Some(follow) = follow else {
            let watch = primary_button("lines-watch", "Watch", true, t)
                .debug_selector(|| "lines-watch".into())
                .on_click(cx.listener(|this, _, window, cx| this.watch(true, window, cx)));
            let title = "Lines as they're written";
            return Some(
                place
                    .aria_label(format!("{title}. {BEFORE}"))
                    .track_focus(&self.focus.clone().tab_stop(false))
                    .child(
                        drawn_empty_state(Icon::Terminal, title, Some(BEFORE.into()), t)
                            .children(moves_row([watch])),
                    )
                    .into_any_element(),
            );
        };
        let Instead { icon, title, hint } = Instead::of(&follow.now, follow.waits.is_some());
        let words = match hint {
            Some(hint) => format!("{title}. {hint}"),
            None => title.to_owned(),
        };
        Some(
            place
                .aria_label(words)
                .track_focus(&self.focus.clone().tab_stop(true))
                .key_context(super::KEY_CONTEXT)
                .on_action(cx.listener(|_, _: &super::Leave, _, cx| cx.emit(LinesEvent::Left)))
                .child(drawn_empty_state(icon, title, hint.map(Into::into), t))
                .into_any_element(),
        )
    }

    /// Over the last lines, once there are newer ones than you read.
    pub(super) fn render_newer(
        &self,
        sheet: &Open,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        sheet.follow.as_ref().filter(|follow| follow.unseen)?;
        let button = secondary_button("lines-newer", "New lines", t)
            .debug_selector(|| "lines-newer".into())
            .bg(t.colors.bg)
            .rounded_full()
            .py(px(3.0))
            .text_size(px(t.size.small))
            .on_click(cx.listener(|this, _, window, cx| this.go_to_the_newest(window, cx)));
        Some(
            div()
                .absolute()
                .bottom(px(PAD))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(button)
                .into_any_element(),
        )
    }

    /// Who watches with you.
    pub(super) fn render_foot(&self, sheet: &Open, t: &Theme) -> Option<AnyElement> {
        let now = &sheet.follow.as_ref().filter(|_| sheet.is_live())?.now;
        if now.state != FollowState::Live {
            return None;
        }
        let client = &self.whose.as_ref()?.client;
        let me = client.user_id();
        let others = now.watching.iter().filter(|who| **who != me);
        let names: Vec<String> = others
            .map(|who| match client.known_user(*who) {
                Some(who) => shown_name(&who).to_owned(),
                None => "Someone".to_owned(),
            })
            .collect();
        let words = format!("{} Nothing here is kept.", watched_by(&names));
        let c = t.colors;
        Some(
            div()
                .id("lines-foot")
                .debug_selector(|| "lines-foot".into())
                .role(Role::Status)
                .aria_label(words.clone())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(6.0))
                .bg(c.bg)
                .border_t_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(icon(Icon::Members, 13.0, c.muted))
                .child(div().min_w_0().child(words))
                .into_any_element(),
        )
    }

    /// For a screen reader alone: a line said that something's wrong.
    pub(super) fn render_told(&self) -> Option<AnyElement> {
        let (words, at) = self.told.as_ref()?;
        let nth = at.duration_since(self.began).as_millis() as usize;
        Some(
            alert(words.clone())
                .id(("lines-bad", nth))
                .into_any_element(),
        )
    }

    /// Everything the box does, in words: under ⋯, on a right-click, and by the Menu key.
    pub(super) fn render_menu(
        &self,
        sheet: &Open,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.menu.target()?;
        let some = !sheet.lines.is_empty();
        let marked = sheet.marked().is_some_and(|marked| marked.count() > 1);
        let copy = match marked {
            true => "Copy these lines",
            false => "Copy this line",
        };
        let mut menu = Menu::new("lines-menu", "Lines")
            .item(
                MenuItem::new(LinesAction::Copy, copy)
                    .icon(Icon::Copy)
                    .shortcut(keys::COPY_LINES.shown())
                    .enabled(some),
            )
            .item(MenuItem::new(LinesAction::CopyAll, "Copy all lines").enabled(some));
        if sheet.live {
            let follow = sheet.follow.as_ref();
            if some && follow.is_some_and(|follow| follow.reading != Reading::End) {
                menu = menu.item(
                    MenuItem::new(LinesAction::Newest, "Go to the newest")
                        .icon(Icon::Unfold)
                        .shortcut(keys::LAST_LINE.shown()),
                );
            }
            menu = menu.separator().item(match follow {
                Some(_) => MenuItem::new(LinesAction::Watch(false), "Stop watching")
                    .icon(Icon::StopWatching),
                None => MenuItem::new(LinesAction::Watch(true), "Watch").icon(Icon::Show),
            });
            if self.facts.manages {
                let words = match self.facts.open.contains(&sheet.id) {
                    true => (
                        false,
                        "Only let those who manage it watch",
                        Icon::PrivateChannel,
                    ),
                    false => (true, "Let everyone here watch…", Icon::Members),
                };
                let (everyone, words, glyph) = words;
                menu = menu.item(MenuItem::new(LinesAction::LetWatch(everyone), words).icon(glyph));
            }
        }
        self.menu.render(
            menu,
            |this: &mut Self| &mut this.menu,
            |this, event, window, cx| this.menu_chose(event, window, cx),
            t,
            cx,
        )
    }

    fn menu_chose(
        &mut self,
        event: MenuEvent<LinesAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        self.menu.close(window, cx);
        cx.notify();
        let MenuEvent::Chose(action) = event else {
            return;
        };
        match action {
            LinesAction::Copy => self.copy(cx),
            LinesAction::CopyAll => self.copy_all(cx),
            LinesAction::Newest => self.go_to_the_newest(window, cx),
            LinesAction::Watch(on) => self.watch(on, window, cx),
            LinesAction::LetWatch(everyone) => {
                if let Some(sheet) = self.sheets.get(self.on) {
                    cx.emit(LinesEvent::LetWatch {
                        sheet: sheet.id.clone(),
                        title: sheet.title.clone(),
                        everyone,
                    });
                }
            }
        }
    }
}

/// "You, Ada and Mira are watching." Everyone by name, however many: you should know who does.
fn watched_by(others: &[String]) -> String {
    match others {
        [] => "Only you are watching.".to_owned(),
        [first @ .., last] => {
            let you = std::iter::once("You").chain(first.iter().map(String::as_str));
            let first: Vec<&str> = you.collect();
            format!("{} and {last} are watching.", first.join(", "))
        }
    }
}

impl Shell {
    /// Call with each draw, and when the window goes out of sight, where nothing is drawn: the
    /// open panel's live sheets are followed only while they can be seen.
    pub(crate) fn settle_live_lines(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Some(channel), Some(open)) = (self.channel, self.panels.open.as_ref()) else {
            return;
        };
        if open.lines.is_empty() {
            return;
        }
        let panel = self.open_panel();
        let me = self.client.user_id();
        let facts = LiveFacts {
            watches: self.watches_lines(),
            in_sight: window.is_visible()
                && panel.is_some_and(|panel| !closed(panel, me))
                && !self.page_open()
                && self.gone.is_none()
                && !self.fixture,
            manages: self.manages_panels(channel),
            open: panel.map_or_else(Vec::new, |panel| panel.open_sheets.clone()),
        };
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let whose = LiveIn::new(client, rt, channel, open.key.clone());
        let views: Vec<_> = open.lines.iter().map(|on| on.view.clone()).collect();
        for view in views {
            view.update(cx, |view, cx| {
                view.live_in(whose.clone(), facts.clone(), cx)
            });
        }
    }

    /// Whether you said on this device that you'll watch.
    fn watches_lines(&self) -> bool {
        let known = &self.panels.watches;
        known.get().unwrap_or_else(|| {
            let watches = self.client.watches_lines();
            known.set(Some(watches));
            watches
        })
    }

    pub(super) fn watch_lines(&mut self, on: bool, cx: &mut Context<Self>) {
        self.panels.watches.set(Some(on));
        let client = self.client.clone();
        self.rt.spawn(async move {
            if let Err(e) = client.set_watches_lines(on).await {
                log::warn!("couldn't keep whether live lines are watched: {e}");
            }
        });
        cx.notify();
    }

    /// There's more on a live sheet: only its box is drawn again.
    pub(crate) fn live_lines_changed(&mut self, at: &LinesPlace, cx: &mut Context<Self>) {
        let boxes = self.panels.open.iter().flat_map(|open| &open.lines);
        let views: Vec<_> = boxes.map(|on| on.view.clone()).collect();
        for view in views {
            if view.update(cx, |view, cx| view.heard(at, cx)) {
                return;
            }
        }
    }

    /// Your role changed, or the channel: whether you may watch may have.
    pub(crate) fn ask_live_lines_again(&self, cx: &gpui::App) {
        let boxes = self.panels.open.iter().flat_map(|open| &open.lines);
        boxes.for_each(|on| on.view.read(cx).rights_changed());
    }

    /// Have everyone here watch the open panel's live sheet `title`, once you've said yes, or
    /// at once only those who manage the channel.
    pub(super) fn let_watch(
        &mut self,
        sheet: String,
        title: SharedString,
        everyone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(panel)) = (self.channel, self.open_panel()) else {
            return;
        };
        if !self.manages_panels(channel) {
            return;
        }
        let place = LinesPlace {
            channel,
            panel: PanelKey::from(panel),
            sheet,
        };
        if !everyone {
            return self.set_who_watches(place, title, false, window, cx);
        }
        let here = self.panel_place(channel).unwrap_or_default();
        let bot = cards::name(&panel.bot);
        let ask = asks::let_everyone_watch(&title, &here, bot);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            this.set_who_watches(place.clone(), title.clone(), true, window, cx);
        });
        self.ask(confirmation, window, cx);
    }

    fn set_who_watches(
        &mut self,
        at: LinesPlace,
        title: SharedString,
        everyone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let channel = at.channel;
        let here = self.panel_place(channel).unwrap_or_default();
        self.panels.act = Some(Act::on(channel));
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            let set = client.open_lines(&at, everyone).await;
            came_of(&client, channel, set).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let came = (job.await).unwrap_or(Came::Unclear(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                let line = match came {
                    Came::Done(now) => {
                        this.panel_shown(channel, now, window, cx);
                        match everyone {
                            true => format!("Everyone in {here} can watch {title} now"),
                            false => format!("Only those who manage {here} watch {title} now"),
                        }
                    }
                    Came::Gone => format!("{title} isn't in {here} any more"),
                    Came::Lost => format!("You can't see {here} any more"),
                    Came::No(e) => format!("Nothing changed. {}", why(&e)),
                    Came::Unclear(e) => {
                        format!("It isn't clear who can watch {title} now. {}", why(&e))
                    }
                };
                this.load_panels(channel, cx);
                this.show_toast(line, None, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::super::looks::Looks;
    use super::*;
    use crate::theme::Theme;

    #[gpui::test]
    fn the_first_line_with_a_mark_moves_none(cx: &mut TestAppContext) {
        let t = Theme::load(true);
        let cx = cx.add_empty_window();
        let plain = vec![Line::plain("ready")];
        let mut marked = plain.clone();
        marked.push(Line {
            mark: Some(LineMark::Bad),
            ..Line::plain("full")
        });
        cx.update(|window, _| {
            let wide = |lines: &[Line]| {
                let lines = Measured::default().now(lines);
                Looks::of(&lines, &t, window).that_grow().width
            };
            assert_eq!(wide(&plain), wide(&marked));
        });
    }

    #[test]
    fn everyone_who_watches_is_named() {
        let by = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            watched_by(&names)
        };
        assert_eq!(by(&[]), "Only you are watching.");
        assert_eq!(by(&["Mira"]), "You and Mira are watching.");
        assert_eq!(by(&["Mira", "Bo"]), "You, Mira and Bo are watching.");
    }
}
