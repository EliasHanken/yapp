//! Drawing a channel's panels: the tabs under its header, our own line over a page (whose it
//! is, and how old), and the page, or why there's none.

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Div, Font, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseUpEvent, ParentElement as _, Pixels,
    Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _, px, relative, size,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::cards;
use yapp_client_core::panels::{PanelKey, PanelPage, PanelShows};
use yapp_domain::ChannelId;
use yapp_protocol::panels::{PanelDto, PanelState};
use yapp_protocol::widgets::WidgetNode;

use super::doing::doing;
use super::looks::{Look, narrowest_page};
use super::rows::ListOn;
use super::work::Work;
use super::{ChartAt, ChartOn, closed};
use crate::app_commands::working_line;
use crate::app_nodes::Place;
use crate::ball::{Pattern, ball};
use crate::icons::{Icon, icon};
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{secondary_button, secondary_button_if};
use crate::ui::empty_state::{drawn_empty_state, moves_row};
use crate::ui::focus::keeps_focus;
use crate::ui::gliding::{self, here_under, words};
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::menu::{Menu, MenuEvent, MenuItem};
use crate::ui::pill::{self, Count, agent_tag, bot_tag, spoken, spoken_agent};
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui_font::{ui_font, width_of};
use crate::unread::{RowBadge, row_badge};

/// The row of tabs, its line included.
const TABS_HEIGHT: f32 = 36.0;
/// The longest a tab's name gets before it's cut.
const TAB_NAME: f32 = 160.0;
/// The widest a page gets.
const PAGE_WIDTH: f32 = 720.0;
/// A page narrower than this is a narrow one.
const NARROW_PAGE: f32 = 480.0;
/// A remark beside buttons has at least so much room.
const REMARK: f32 = 200.0;
/// How far a row of tabs fades where it goes on.
const SOFT_END: f32 = 20.0;
/// Our line's height, and what the bot keeps of it: its picture and tag, without its name.
const LINE_HEIGHT: f32 = 24.0;
const BOT_WIDTH: f32 = 66.0;
const AGENT_WIDTH: f32 = 80.0;
const OFFICIAL_WIDTH: f32 = 100.0;
/// The bot's picture in our line.
const PICTURE: f32 = 18.0;
/// An agent's ball in its place.
const BALL: f32 = 20.0;

/// What ⋯ on an open panel offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelAction {
    ShowToEveryone,
    LookAtIt(Look),
    CopyText,
    About,
    /// A job's: whether it's to stay.
    Keep(bool),
    Remove,
}

/// What there is to draw under our line.
enum Shown {
    /// A page, which may be empty.
    Page(PanelPage),
    /// Only words: a line, and maybe a hint under it.
    Words(Icon, String, Option<SharedString>),
    /// It couldn't be fetched, and why.
    Failed(String),
    /// It's on its way; grey lines once that takes long.
    Coming { slow: bool },
}

impl Shell {
    /// The tabs under the header of a channel with panels: its chat, then each panel. None
    /// for a channel without.
    pub(crate) fn render_panel_tabs(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panels = self.panels_here();
        if panels.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let at = self.tab_at();
        let summary = self.current_channel();
        let (unread, mentions, muted) =
            summary.map_or((0, 0, false), |s| (s.unread, s.mentions, s.muted));
        // In the chat itself they're counted as you read.
        let badge = row_badge(unread, mentions, muted).filter(|_| at > 0);
        let chat = match unread {
            n if at > 0 && n > 0 => format!("Chat, {n} unread"),
            _ => "Chat".to_owned(),
        };
        let names =
            std::iter::once(("Chat".to_owned(), chat, false)).chain(panels.iter().map(|panel| {
                let said = match self.seen_by(panel) {
                    Some(who) => format!("{}. {who}", panel.title),
                    None => panel.title.clone(),
                };
                (panel.title.clone(), said, panel.state == PanelState::Trying)
            }));
        // A new tab, or a window that got narrower: the open one is brought into sight.
        let shown = Some((at, self.panels.room.get()));
        if self.panels.tab_in_sight.replace(shown) != shown {
            self.panels.tabs_scroll.scroll_to_item(gliding::child(at));
        }
        let tabs: Vec<AnyElement> = names
            .enumerate()
            .map(|(i, (name, said, trying))| {
                let chosen = i == at;
                let badge = badge.as_ref().filter(|_| i == 0).map(|badge| match badge {
                    RowBadge::Mentions(n) => pill::count(n.clone(), Count::ForYou, &t),
                    RowBadge::Unread(n) => pill::count(n.clone(), Count::Unread, &t),
                });
                // As wide as when it's chosen, so the others stay where they are.
                let bold = Font {
                    weight: FontWeight::SEMIBOLD,
                    ..ui_font()
                };
                let width = width_of(window.text_system(), &name, t.size.body, bold);
                let width = width.min(px(TAB_NAME));
                let tab = div()
                    .id(("panel-tab", i))
                    .debug_selector(move || format!("panel-tab-{i}"))
                    .aria_label(SharedString::from(said));
                self.panels
                    .tabs
                    .tab(tab, chosen, window, &t)
                    .relative()
                    .flex_none()
                    .h_full()
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(if chosen { c.text } else { c.muted })
                    .when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .hover(|s| s.text_color(c.text))
                    // Not everyone sees it.
                    .when(trying, |d| d.child(icon(Icon::Hide, 14.0, c.muted)))
                    .child(div().w(width).child(words(name, chosen, [c.muted, c.text])))
                    .children(badge)
                    .when(chosen, |d| d.child(here_under(px(9.0))))
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to_tab(i, window, cx)))
                    .into_any_element()
            })
            .collect();
        let count = tabs.len();
        let shell = cx.entity().downgrade();
        // Another channel's is another row: its line doesn't glide there from this one's.
        let row = match self.channel {
            Some(here) => div().id(SharedString::from(format!("panel-tabs-{here}"))),
            None => div().id("panel-tabs"),
        };
        let row = row.role(Role::TabList);
        let row = self
            .panels
            .tabs
            .row(row, at, count, window, move |i, _, cx| {
                let _ = shell.update(cx, |this, cx| this.turn_to_tab(i, cx));
            })
            .aria_label("Chat and panels")
            .debug_selector(|| "panel-tabs".into())
            .h_full()
            .px(Theme::space(2))
            .flex()
            .gap(px(4.0))
            .overflow_x_scroll()
            .track_scroll(&self.panels.tabs_scroll)
            .child(gliding::pill(gliding::Look::new(c.text, 0.0)))
            .children(tabs);
        let add = (self.channel.is_some_and(|here| self.manages_panels(here)))
            .then(|| self.render_add_panel(cx).mr(Theme::space(2)));
        let around = div().relative().flex_none().h(px(TABS_HEIGHT));
        Some(
            around
                .flex()
                .items_center()
                .child(self.measure_room())
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(row)
                        .child(soft_ends(&self.panels.tabs_scroll, &t)),
                )
                .children(add)
                .child(div().absolute().bottom_0().w_full().h(px(1.0)).bg(c.line))
                .into_any_element(),
        )
    }

    /// The + in the header of a channel without panels, which has no tabs to hold it. Not
    /// before it's known that there are none, so it doesn't come and go.
    pub(crate) fn render_add_first_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.offers_first_panel()).then(|| self.render_add_panel(cx).into_any_element())
    }

    pub(crate) fn offers_first_panel(&self) -> bool {
        self.channel.is_some_and(|here| {
            let none = self.panels.lists.get(&here).is_some_and(Vec::is_empty);
            none && self.manages_panels(here)
        })
    }

    fn render_add_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        icon_button("panel-add", Icon::Add, "Add a panel", &self.theme)
            .debug_selector(|| "panel-add".into())
            .on_click(cx.listener(|this, _, window, cx| this.add_panel_here(window, cx)))
    }

    /// Finds out how wide the channel is drawn, and draws again if that changed.
    fn measure_room(&self) -> impl IntoElement + use<> {
        let room = self.panels.room.clone();
        let measure = move |at: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            if room.replace(at.size.width) != at.size.width {
                let view = window.current_view();
                cx.defer(move |cx| cx.notify(view));
            }
        };
        canvas(
            move |at, window, cx| measure(at, window, cx),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The widest the open panel's page gets.
    fn page_width(&self) -> f32 {
        match self.look() {
            Look::Narrow => narrowest_page(&self.theme),
            _ => PAGE_WIDTH,
        }
    }

    /// How wide a page's column is, by what was drawn last.
    pub(super) fn page_room(&self) -> f32 {
        let beside = self
            .panel_beside_the_chat()
            .and(self.width_beside_the_chat());
        if let Some(beside) = beside {
            return (beside - crate::ui::sheet::AROUND).min(self.page_width())
                - 2.0 * f32::from(Theme::space(4));
        }
        let room = match f32::from(self.panels.room.get()) {
            0.0 => self.room_of_the_channel(),
            room => room,
        };
        room.min(self.page_width()) - 2.0 * f32::from(Theme::space(4))
    }

    /// Whether a page's column is a narrow one, which gives a row's button its own line.
    pub(super) fn little_room(&self) -> bool {
        self.page_room() < NARROW_PAGE
    }

    /// The open panel in the chat's place: our line, and its page or why there's none.
    pub(crate) fn render_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let channel = self.channel?;
        let panel = self.open_panel()?.clone();
        let t = self.theme;
        let c = t.colors;
        let online = *self.shown_connection() == ConnectionState::Online;
        let open = self.panels.open.as_ref()?;
        let (scroll, failed) = (open.scroll.clone(), open.failed.clone());
        let kept_in_view = open.kept_in_view.clone();
        let shown = self.shown(&panel, online)?;
        // Why a page may not be as things are. Ours, so it's over the page and not in it,
        // where a bot could write the same.
        let page = match &shown {
            Shown::Page(page) => Some(page),
            _ => None,
        };
        let over = panel.job.as_ref().map(|job| job.over);
        let work = over.zip(page);
        let work = work.and_then(|(over, page)| Work::of(page, over));
        let files_open = open.work.files_open;
        let of_work = work.as_ref().map(|work| work.blocks(files_open));
        let blocks = match (&of_work, page) {
            (Some(blocks), _) => blocks.as_slice(),
            (None, page) => page.map_or(&[][..], |page| page.content.as_slice()),
        };
        self.settle_rows(blocks, window, cx);
        self.settle_lines(blocks, window, cx);
        self.settle_charts(blocks, window, cx);
        if let Some(open) = &self.panels.open {
            open.buttons.begin();
        }
        let quiet = page.and_then(|page| page.quiet_since);
        let words = match (page, online, failed, quiet) {
            (None, ..) => None,
            (_, false, ..) => Some((Icon::Offline, "You're offline".to_owned(), false)),
            (_, _, Some(why), _) => {
                Some((Icon::Failed, format!("Couldn't load it again. {why}"), true))
            }
            (_, _, _, Some(since)) => {
                let since = self.node_reader(channel).since(since);
                let line = format!("Not heard from since {since}. This is what was true then.");
                Some((Icon::Pending, line, false))
            }
            _ => None,
        };
        let over = words.map(|(glyph, line, retry)| {
            let retry = retry.then(|| {
                retry_button("panel-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_page(cx)))
            });
            note("panel-note", glyph, line, retry, &t)
        });
        let trial = self
            .tries(&panel)
            .then(|| self.render_trial(channel, &panel, cx));
        let width = self.page_width();
        let page_area = div().on_children_prepainted(kept_in_view.follow(&scroll, px(0.0)));
        let line = self.render_panel_line(channel, &panel, page, work.is_some(), cx);
        let key = PanelKey::from(&panel);
        // Where the answer to you comes then.
        let working = (self.client.working_on(&key))
            .map(|bot| note("panel-working", Icon::Pending, working_line(&bot), None, &t))
            // Off what's scrolled under it.
            .map(|line| line.pb(Theme::space(2)));
        let answers = self.render_answers_on(&key, cx);
        let answers = answers.map(|cards| {
            let beside = div().flex_none().max_w(px(PAGE_WIDTH));
            beside.px(Theme::space(4)).pt(Theme::space(2)).child(cards)
        });
        let body = match shown {
            Shown::Page(page) => match &work {
                Some(work) => self.render_job(channel, &panel, &page, work, window, cx),
                None => self.render_page(channel, &panel, &page, !online, window, cx),
            },
            Shown::Words(glyph, line, hint) => {
                let nothing = self.panels.held.get(&PanelKey::from(&panel));
                let starts = matches!(nothing, Some(PanelShows::Nothing))
                    && self.starts_it(channel, &panel, cx);
                let start = starts.then(|| {
                    let panel = panel.clone();
                    secondary_button("panel-start", "How to start it", &t)
                        .debug_selector(|| "panel-start".into())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.how_to_start(channel, &panel, window, cx)
                        }))
                });
                let said = [
                    Some(line.clone()),
                    hint.as_ref().map(|hint| hint.to_string()),
                ];
                drawn_empty_state(glyph, line, hint, &t)
                    .id("panel-words")
                    .role(Role::Status)
                    .aria_label(said.into_iter().flatten().collect::<Vec<_>>().join(" "))
                    .children(moves_row(start))
                    .into_any_element()
            }
            Shown::Failed(why) => {
                let retry = retry_button("panel-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_page(cx)));
                load_failed(why, retry, &t).into_any_element()
            }
            Shown::Coming { slow } => grey_lines(slow, &t),
        };
        let bot = cards::name(&panel.bot);
        let official = self.workspace_apps.official(panel.bot.id);
        let kind = match (official, panel.job.is_some()) {
            (true, _) => "an Official bot",
            (false, true) => "an agent",
            (false, false) => "a bot",
        };
        let region = SharedString::from(format!("{}, from {bot}, {kind}", panel.title));
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(line)
                .children(trial)
                .children(over)
                // What's under this line is the bot's.
                .child(div().flex_none().h(px(1.0)).mt(Theme::space(2)).bg(c.line))
                .children(working)
                .children(answers)
                .child(
                    scrolls(keeps_focus(page_area.id("panel-page")), &scroll)
                        .capture_any_mouse_down(cx.listener(|this, _, _, _| this.press_ends()))
                        // A key held down is one press, on what it went down on.
                        .capture_key_down(|key, window, _| {
                            if key.is_held && matches!(&*key.keystroke.key, "enter" | "space") {
                                window.prevent_default();
                            }
                        })
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, up: &MouseUpEvent, _, cx| {
                                this.press_let_go(up.position, cx);
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, up: &MouseUpEvent, _, cx| {
                                this.press_let_go(up.position, cx);
                            }),
                        )
                        .key_context(scroll_keys::KEY_CONTEXT)
                        .debug_selector(|| "panel-page".into())
                        .role(Role::Region)
                        .aria_label(region)
                        .track_focus(&self.panels.page.clone().tab_stop(true))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(|s| s.border_color(c.focus_ring))
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .debug_selector(|| "panel-content".into())
                                .flex_none()
                                .w_full()
                                .max_w(px(width))
                                .when(width < PAGE_WIDTH, |d| d.border_r_1().border_color(c.line))
                                .px(Theme::space(4))
                                .pt(px(14.0))
                                .pb(px(20.0))
                                .flex()
                                .flex_col()
                                .gap(Theme::space(4))
                                .child(body),
                        )
                        .scrolls_with(&scroll, &t),
                )
                .into_any_element(),
        )
    }

    /// What there is to show of the open panel, `panel`.
    fn shown(&self, panel: &PanelDto, online: bool) -> Option<Shown> {
        let open = self.panels.open.as_ref()?;
        let me = self.client.user_id();
        if closed(panel, me) {
            let hint = match panel.why {
                Some(_) => "Others don't see this tab any more. You can remove it with ⋯.",
                None => "You see the tab because you manage channels. You can remove it with ⋯.",
            };
            let why = self.seen_by(panel).unwrap_or_default();
            let hint = self.may_remove_panel(panel).then(|| hint.into());
            return Some(Shown::Words(Icon::Hide, why, hint));
        }
        let bot = cards::name(&panel.bot);
        Some(match self.panels.held.get(&open.key) {
            Some(PanelShows::Page(page)) => {
                let reader = self.node_reader(self.channel?);
                let page = self.look().of(page.clone(), &reader);
                match page.content.is_empty() {
                    true => Shown::Words(Icon::Apps, "Nothing here right now.".to_owned(), None),
                    false => Shown::Page(page),
                }
            }
            Some(PanelShows::Nothing) => Shown::Words(
                Icon::Apps,
                format!("{bot} hasn't put anything here yet."),
                (panel.added_by == Some(me)).then(|| "Is its program running?".into()),
            ),
            Some(PanelShows::NeedsNewer) => {
                Shown::Words(Icon::Download, NEEDS_NEWER.to_owned(), None)
            }
            None if !online => Shown::Words(
                Icon::Offline,
                "You're offline".to_owned(),
                Some("It shows here once you're back.".into()),
            ),
            None => match &open.failed {
                Some(why) => Shown::Failed(why.clone()),
                None => Shown::Coming { slow: open.slow },
            },
        })
    }

    /// Over the page of a panel you're trying: that nobody else sees it, and the way to change
    /// that.
    fn render_trial(
        &self,
        channel: ChannelId,
        panel: &PanelDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        if let Some(line) = self.look().line() {
            let back = secondary_button("panel-look-back", "Back to how it is", &t)
                .debug_selector(|| "panel-look-back".into())
                .on_click(cx.listener(|this, _, window, cx| this.look_no_more(window, cx)));
            return note("panel-look", Icon::Info, line.to_owned(), Some(back), &t);
        }
        let key = PanelKey::from(panel);
        let showing = self.panels.showing.as_ref() == Some(&key);
        let (line, show) = match self.manages_panels(channel) {
            true => {
                let label = if showing {
                    "Showing…"
                } else {
                    "Show to everyone"
                };
                let show = secondary_button_if(!showing, "panel-show", label, &t)
                    .debug_selector(|| "panel-show".into())
                    .track_focus(&self.panels.show.clone().tab_stop(true))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_panel_to_everyone(key.clone(), window, cx)
                    }));
                ("Only you see this while you try it.", Some(show))
            }
            false => (
                "Only you see this. To show it to everyone you have to manage channels.",
                None,
            ),
        };
        note("panel-trial", Icon::Hide, line.to_owned(), show, &t)
    }

    /// Our own line over whatever the bot shows: what it is, whose, when it changed, and ⋯.
    fn render_panel_line(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        page: Option<&PanelPage>,
        ball_below: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let official = self.is_official(&panel.bot, cx);
        let picture = match panel.job {
            // The agent is on its page.
            Some(_) if ball_below => None,
            Some(_) => {
                // Of what came before the connection was lost, nobody knows whether it's so.
                let online = self.connection == ConnectionState::Online;
                let is_true = online && self.panels.open.as_ref().is_some_and(|open| !open.old);
                let yours = self.is_your_job(panel);
                let now = time::OffsetDateTime::now_utc();
                let doing = doing(panel, page.filter(|_| is_true), yours, now);
                let id = format!("job-ball-{}-{}", panel.installation_id, panel.panel_id);
                let pattern = Pattern::of(panel.bot.id);
                Some(ball(SharedString::from(id), pattern, doing, BALL, &c).into_any_element())
            }
            None => Some(self.render_avatar(&panel.bot, PICTURE, cx)),
        };
        let name = cards::name(&panel.bot).to_owned();
        let changed = page.map(|page| {
            self.keep_times_fresh(cx);
            let reader = self.node_reader(channel);
            let (what, at) = page.age();
            match self.little_room() {
                true => reader.ago_short(at),
                false => match (what, reader.ago(at)) {
                    ("heard", ago) if ago.ends_with("ago") => format!("heard from {ago}"),
                    (what, ago) => format!("{what} {ago}"),
                },
            }
        });
        let bot = panel.bot.clone();
        let key = PanelKey::from(panel);
        let menu = self.render_panel_menu(&key, cx);
        let title = div()
            .id("panel-title")
            .debug_selector(|| "panel-title".into())
            .role(Role::Heading)
            .aria_label(SharedString::from(panel.title.clone()))
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c.text)
            .child(panel.title.clone());
        // Only an agent has jobs.
        let (tag, tagged) = match panel.job {
            Some(_) => (agent_tag(official, &t), spoken_agent(official)),
            None => (bot_tag(official, &t), spoken(official)),
        };
        let least = match (official, &panel.job) {
            (true, _) => OFFICIAL_WIDTH,
            (false, Some(_)) => AGENT_WIDTH,
            (false, None) => BOT_WIDTH,
        };
        let by = div()
            .id("panel-bot")
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{name} {tagged}, about this app"
            )))
            .map(crate::ui::focus::reachable)
            .min_w(px(least))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .hover(|s| s.text_color(c.text))
            .focus_visible(|s| s.bg(c.hover).text_color(c.text))
            .on_click(cx.listener(move |this, click, window, cx| {
                let opener = Opener::Mention;
                match this.workspace_apps.of_bot(bot.id).cloned() {
                    Some(app) => this.toggle_app_card(app, opener, click, window, cx),
                    None => this.toggle_profile_card(bot.clone(), opener, click, window, cx),
                }
            }))
            .children(picture)
            .child(div().min_w_0().truncate().child(name))
            .child(tag);
        let line = |d: gpui::Div| d.h(px(LINE_HEIGHT)).flex().items_center();
        let names = line(div())
            .max_w_full()
            .min_w_0()
            .gap(Theme::space(2))
            .child(title)
            .child(gives_way(by));
        let changed = changed.map(|changed| {
            let changed = line(div()).flex_none().child(changed);
            changed.debug_selector(|| "panel-changed".into())
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .pt(px(8.0))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .children(self.panel_beside_the_chat().is_some().then(|| {
                icon_button("panel-back", Icon::Previous, "Back to the chat", &t)
                    .debug_selector(|| "panel-back".into())
                    .on_click(cx.listener(|this, _, window, cx| this.close_page_beside(window, cx)))
            }))
            .child(
                // Without room for the time on this line, it's on the next, which isn't seen.
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(LINE_HEIGHT))
                    .overflow_hidden()
                    .flex()
                    .flex_wrap()
                    .gap_x(Theme::space(2))
                    .child(names)
                    .children(changed),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        icon_button("panel-more", Icon::More, "More", &t).on_click(cx.listener(
                            move |this, click, window, cx| {
                                this.panels
                                    .menu
                                    .button_clicked(key.clone(), click, window, cx);
                                cx.notify();
                            },
                        )),
                    )
                    .children(menu),
            )
    }

    fn render_panel_menu(&self, key: &PanelKey, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.panels.menu.target() != Some(key) {
            return None;
        }
        let has_text = (self.panels.held.get(key).and_then(PanelShows::page))
            .is_some_and(|page| !page.content.is_empty());
        let panel = self.panel_here(key)?;
        let shows = self.tries(panel) && self.channel.is_some_and(|here| self.manages_panels(here));
        let menu = Menu::new("panel-menu", "Panel");
        let menu = match shows {
            true => menu.item(
                MenuItem::new(PanelAction::ShowToEveryone, "Show to everyone").icon(Icon::Show),
            ),
            false => menu,
        };
        let menu = match self.tries(panel) {
            true => menu.item(
                MenuItem::new(PanelAction::LookAtIt(self.look()), "See how it looks")
                    .icon(Icon::Appearance)
                    .submenu(self.looks_menu(PanelAction::LookAtIt))
                    .enabled(has_text),
            ),
            false => menu,
        };
        let menu = menu
            .item(
                MenuItem::new(PanelAction::CopyText, "Copy as text")
                    .icon(Icon::Copy)
                    .enabled(has_text),
            )
            .item(MenuItem::new(PanelAction::About, "About this app").icon(Icon::Info));
        let menu = match panel.job.as_ref().filter(|_| self.may_keep(panel)) {
            Some(job) if job.kept => {
                menu.item(MenuItem::new(PanelAction::Keep(false), "Don't keep").icon(Icon::Pin))
            }
            Some(_) => menu.item(MenuItem::new(PanelAction::Keep(true), "Keep").icon(Icon::Pin)),
            None => menu,
        };
        let menu = match self.may_remove_panel(panel) {
            true => menu.separator().item(
                MenuItem::new(PanelAction::Remove, "Remove from this channel…")
                    .icon(Icon::Delete)
                    .danger(),
            ),
            false => menu,
        };
        self.panels.menu.render(
            menu,
            |this: &mut Self| &mut this.panels.menu,
            |this, event, window, cx| this.panel_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }

    fn panel_menu_chose(
        &mut self,
        event: MenuEvent<PanelAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its submenu opened: it stays.
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        let at = self.panels.menu.point();
        let key = self.panels.menu.close(window, cx);
        if let (MenuEvent::Chose(action), Some(key)) = (event, key) {
            match action {
                PanelAction::ShowToEveryone => self.show_panel_to_everyone(key, window, cx),
                PanelAction::LookAtIt(look) => self.look_at_it(look, cx),
                PanelAction::Keep(kept) => self.keep_tab(key, kept, window, cx),
                PanelAction::Remove => self.ask_to_remove_panel(key, window, cx),
                PanelAction::CopyText => self.copy_panel(&key, cx),
                PanelAction::About => {
                    let bot = self.panel_here(&key).map(|panel| panel.bot.id);
                    let app = bot.and_then(|bot| self.workspace_apps.of_bot(bot).cloned());
                    if let (Some(app), Some(at)) = (app, at) {
                        self.open_app_card(app, Opener::DetailsPanel, at, window, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn copy_panel(&mut self, key: &PanelKey, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let page = self.panels.held.get(key).and_then(PanelShows::page);
        let Some(text) = page.map(|page| self.node_reader(channel).written(&page.content)) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast("Copied", None, cx);
    }

    /// The page of an agent's job, and under it what isn't known as part of one.
    fn render_job(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        page: &PanelPage,
        work: &Work,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let off = self.connection != ConnectionState::Online;
        let on = ListOn {
            channel,
            panel,
            off,
            n: work.files_list(),
        };
        let job = self.render_work(on, work, window, cx);
        let rest = (!work.rest.is_empty()).then(|| {
            let rest = PanelPage {
                content: work.rest.clone(),
                ..page.clone()
            };
            self.render_page(channel, panel, &rest, off, window, cx)
        });
        let parts = div().flex().flex_col().gap(Theme::space(4));
        parts.children(job).children(rest).into_any_element()
    }

    /// The blocks of `page`, `off`line or not.
    fn render_page(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        page: &PanelPage,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let place = Place::Panel { panel, off };
        let mut keys = 0;
        let mut parts = Vec::new();
        // Buttons after one another share a line, with a remark after them. A remark after
        // lines is in their box, and what this app doesn't know is said once.
        let runs = page.content.chunk_by(|a, b| {
            use WidgetNode::{Button, Text, Unknown};
            matches!(
                (a, b),
                (Button { .. }, Button { .. } | Text { small: true, .. })
                    | (Unknown(_), Unknown(_))
            ) || foot(a, Some(b)).is_some()
        });
        let (mut lists, mut buttons) = (0usize, 0usize);
        let mut boxes = 0..;
        let mut charts = 0usize;
        for (i, run) in runs.enumerate() {
            let part = div().id(("panel-part", i));
            if let [WidgetNode::Unknown(_), ..] = run {
                let part = part.role(Role::Note).aria_label(NEEDS_NEWER);
                let part = part.text_size(px(t.size.small));
                let part = part.text_color(t.colors.muted).child(NEEDS_NEWER);
                parts.push(part.into_any_element());
                continue;
            }
            if let [WidgetNode::Rows { rows }] = run {
                let on = ListOn {
                    channel,
                    panel,
                    off,
                    n: lists,
                };
                parts.push(self.render_rows(on, rows, window, cx));
                lists += 1;
                continue;
            }
            if let [WidgetNode::Lines { .. }, ..] = run {
                parts.push(self.render_lines(boxes.next().unwrap_or_default()));
                continue;
            }
            if let [WidgetNode::Chart(chart)] = run {
                let on = ChartOn {
                    at: ChartAt::Page(charts),
                    room: self.page_room(),
                    ground: t.colors.bg,
                    reachable: true,
                };
                let chart = self.render_chart(channel, on, chart, window, cx);
                parts.push(in_view(("panel-chart-part", charts), chart).into_any_element());
                charts += 1;
                continue;
            }
            let (run, remark) = match run {
                [buttons @ .., remark @ WidgetNode::Text { .. }] if !buttons.is_empty() => {
                    (buttons, Some(remark))
                }
                _ => (run, None),
            };
            let said = self.node_reader(channel).spoken(run);
            let nodes = self.render_nodes(channel, place, &mut keys, run, cx);
            parts.push(match run {
                // Not in anything named for its place on the page: the keys stay on a button
                // when something comes above it.
                [WidgetNode::Button { .. }, ..] => {
                    let nodes = nodes.into_iter().map(|button| {
                        buttons += 1;
                        in_view(("panel-button-part", buttons), button)
                    });
                    let line = div().flex().flex_wrap().items_center().gap(Theme::space(2));
                    let line = line.children(nodes);
                    // Beside them if there's room for some words, else under them.
                    let remark = remark.map(|remark| {
                        let remark = std::slice::from_ref(remark);
                        let part = part.role(Role::Group);
                        let part = part.aria_label(self.node_reader(channel).spoken(remark));
                        let part = part.debug_selector(|| "panel-remark".into());
                        part.min_w(px(REMARK))
                            .flex_1()
                            .children(self.render_nodes(channel, place, &mut keys, remark, cx))
                    });
                    line.children(remark).into_any_element()
                }
                [WidgetNode::Heading { .. }] => {
                    let part = part.role(Role::Heading).aria_label(said);
                    part.mb(px(-8.0)).children(nodes).into_any_element()
                }
                // People and channels on it can have the keys.
                _ => {
                    let part =
                        part.when(!said.is_empty(), |d| d.role(Role::Group).aria_label(said));
                    in_view(("panel-part-seen", i), part.children(nodes)).into_any_element()
                }
            });
        }
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .when(page.quiet_since.is_some(), |d| d.opacity(0.6))
            .children(parts)
            .into_any_element()
    }
}

/// The remark at the foot of the box of `lines`, if that's what comes `next`. Under lines that
/// come live there's none: YAPP's own words are there, and a bot's could pass for them.
pub(super) fn foot<'a>(lines: &WidgetNode, next: Option<&'a WidgetNode>) -> Option<&'a String> {
    match (lines, next) {
        (
            WidgetNode::Lines { sheets },
            Some(WidgetNode::Text {
                text, small: true, ..
            }),
        ) => (!sheets.iter().any(|sheet| sheet.live)).then_some(text),
        _ => None,
    }
}

pub(super) const NEEDS_NEWER: &str = "This part needs a newer YAPP";

/// A line of ours over a page, with a button if there's something to do.
fn note(
    id: &'static str,
    glyph: Icon,
    line: String,
    button: Option<Stateful<gpui::Div>>,
    t: &Theme,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Status)
        .aria_label(line.clone())
        .flex_none()
        .px(Theme::space(4))
        .pt(Theme::space(2))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(Theme::space(2))
        .text_size(px(t.size.small))
        .text_color(c.soft)
        .child(icon(glyph, 14.0, c.muted))
        .child(div().min_w_0().child(line))
        .children(button)
}

/// Where a page will be, once it's clear that it takes a while.
fn grey_lines(slow: bool, t: &Theme) -> AnyElement {
    if !slow {
        return div().into_any_element();
    }
    let line = |width: f32| {
        div()
            .h(px(10.0))
            .w(relative(width))
            .rounded(px(5.0))
            .bg(t.colors.hover)
    };
    div()
        .id("panel-coming")
        .debug_selector(|| "panel-coming".into())
        .role(Role::Status)
        .aria_label("Loading")
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .children([0.35, 0.8, 0.6, 0.7].map(line))
        .into_any_element()
}

/// `el` gets narrower long before what stands beside it does.
pub(crate) fn gives_way<E: gpui::Styled>(mut el: E) -> E {
    el.style().flex_shrink = Some(1000.0);
    el
}

/// A soft edge at each end of what scrolls sideways, where it goes on.
pub(crate) fn soft_ends(scroll: &ScrollHandle, t: &Theme) -> impl IntoElement + use<> {
    let (scroll, ground) = (scroll.clone(), t.colors.bg);
    let paint = move |at: Bounds<Pixels>, window: &mut Window| {
        let gone = -scroll.offset().x;
        let left = scroll.max_offset().x - gone;
        let end = size(px(SOFT_END), at.size.height);
        let soft = |angle| {
            let clear = linear_color_stop(ground.opacity(0.0), 0.0);
            linear_gradient(angle, clear, linear_color_stop(ground, 1.0))
        };
        if left > px(1.0) {
            let from = point(at.right() - end.width, at.top());
            window.paint_quad(fill(Bounds::new(from, end), soft(90.0)));
        }
        if gone > px(1.0) {
            window.paint_quad(fill(Bounds::new(at.origin, end), soft(270.0)));
        }
    };
    canvas(|_, _, _| {}, move |at, _, window, _| paint(at, window))
        .absolute()
        .inset_0()
}
