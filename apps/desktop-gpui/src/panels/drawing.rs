//! Drawing a channel's panels: the tabs under its header, our own line over a page (whose it
//! is, and how old), and the page, or why there's none.

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::cards;
use yapp_client_core::panels::{PanelKey, PanelPage, PanelShows};
use yapp_domain::ChannelId;
use yapp_protocol::panels::{PanelDto, PanelState};
use yapp_protocol::widgets::WidgetNode;

use super::closed;
use crate::app_nodes::Place;
use crate::icons::{Icon, icon};
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::empty_state::empty_state;
use crate::ui::focus::keeps_focus;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::menu::{Menu, MenuEvent, MenuItem};
use crate::ui::pill::{self, Count, bot_tag, spoken};
use crate::ui::scroll_keys::{self, scrolls};
use crate::unread::{RowBadge, row_badge};

/// The row of tabs, its line included.
const TABS_HEIGHT: f32 = 36.0;
/// The longest a tab's name gets before it's cut.
const TAB_NAME: f32 = 160.0;
/// The widest a page gets.
const PAGE_WIDTH: f32 = 720.0;
/// The bot's picture in our line.
const PICTURE: f32 = 18.0;

/// What ⋯ on an open panel offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelAction {
    CopyText,
    About,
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
        let names = std::iter::once(("Chat".to_owned(), chat)).chain(
            panels
                .iter()
                .map(|panel| (panel.title.clone(), panel.title.clone())),
        );
        let tabs: Vec<AnyElement> = names
            .enumerate()
            .map(|(i, (name, said))| {
                let chosen = i == at;
                let badge = badge.as_ref().filter(|_| i == 0).map(|badge| match badge {
                    RowBadge::Mentions(n) => pill::count(n.clone(), Count::Mentions, &t),
                    RowBadge::Unread(n) => pill::count(n.clone(), Count::Unread, &t),
                });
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
                    .child(div().max_w(px(TAB_NAME)).truncate().child(name))
                    .children(badge)
                    .when(chosen, |d| {
                        let under = div().absolute().bottom_0().left(px(9.0)).right(px(9.0));
                        d.child(under.h(px(2.0)).bg(c.accent))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to_tab(i, window, cx)))
                    .into_any_element()
            })
            .collect();
        let count = tabs.len();
        let shell = cx.entity().downgrade();
        let row = div().id("panel-tabs").role(Role::TabList);
        Some(
            self.panels
                .tabs
                .row(row, at, count, window, move |i, _, cx| {
                    let _ = shell.update(cx, |this, cx| this.turn_to_tab(i, cx));
                })
                .aria_label("Chat and panels")
                .debug_selector(|| "panel-tabs".into())
                .flex_none()
                .h(px(TABS_HEIGHT))
                .px(Theme::space(2))
                .flex()
                .gap(px(4.0))
                .border_b_1()
                .border_color(c.line)
                .overflow_x_scroll()
                .track_scroll(&self.panels.tabs_scroll)
                .children(tabs)
                .into_any_element(),
        )
    }

    /// The open panel in the chat's place: our line, and its page or why there's none.
    pub(crate) fn render_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
            div()
                .flex_none()
                .px(Theme::space(4))
                .pt(Theme::space(2))
                .id("panel-note")
                .debug_selector(|| "panel-note".into())
                .role(Role::Status)
                .aria_label(line.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(c.soft)
                .child(icon(glyph, 14.0, c.muted))
                .child(div().min_w_0().child(line))
                .when(retry, |d| {
                    d.child(
                        retry_button("panel-retry", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.retry_page(cx))),
                    )
                })
        });
        let page_area = div().on_children_prepainted(kept_in_view.follow(&scroll, px(0.0)));
        let line = self.render_panel_line(channel, &panel, page, cx);
        let answers = self.render_answers_on(&PanelKey::from(&panel), cx);
        let answers = answers.map(|cards| {
            let beside = div().flex_none().max_w(px(PAGE_WIDTH));
            beside.px(Theme::space(4)).pt(Theme::space(2)).child(cards)
        });
        let body = match shown {
            Shown::Page(page) => self.render_page(channel, &panel, &page, !online, cx),
            Shown::Words(glyph, line, hint) => {
                empty_state(glyph, line, hint, &t).into_any_element()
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
        let kind = if official { "an Official bot" } else { "a bot" };
        let region = SharedString::from(format!("{}, from {bot}, {kind}", panel.title));
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(line)
                .children(over)
                // What's under this line is the bot's.
                .child(div().flex_none().h(px(1.0)).mt(Theme::space(2)).bg(c.line))
                .children(answers)
                .child(
                    scrolls(keeps_focus(page_area.id("panel-page")), &scroll)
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
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .debug_selector(|| "panel-content".into())
                                .flex_none()
                                .w_full()
                                .max_w(px(PAGE_WIDTH))
                                .px(Theme::space(4))
                                .pt(px(14.0))
                                .pb(px(20.0))
                                .flex()
                                .flex_col()
                                .gap(Theme::space(4))
                                .child(body),
                        ),
                )
                .into_any_element(),
        )
    }

    /// What there is to show of the open panel, `panel`.
    fn shown(&self, panel: &PanelDto, online: bool) -> Option<Shown> {
        let open = self.panels.open.as_ref()?;
        let me = self.client.user_id();
        if let Some(why) = closed(panel, me) {
            return Some(Shown::Words(Icon::Hide, why, None));
        }
        let bot = cards::name(&panel.bot);
        Some(match self.panels.held.get(&open.key) {
            Some(PanelShows::Page(page)) if page.content.is_empty() => {
                Shown::Words(Icon::Apps, "Nothing here right now.".to_owned(), None)
            }
            Some(PanelShows::Page(page)) => Shown::Page(page.clone()),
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

    /// The words in the open panel's place, when there's no page.
    #[cfg(test)]
    pub(super) fn panel_words(&self) -> Option<String> {
        match self.shown(self.open_panel()?, true)? {
            Shown::Words(_, line, hint) => {
                Some([line].into_iter().chain(hint.map(String::from)).collect())
            }
            _ => None,
        }
    }

    /// Our own line over whatever the bot shows: what it is, whose, when it changed, and ⋯.
    fn render_panel_line(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        page: Option<&PanelPage>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let official = self.is_official(&panel.bot, cx);
        let picture = self.render_avatar(&panel.bot, PICTURE, cx);
        let name = cards::name(&panel.bot).to_owned();
        let changed = page.map(|page| {
            self.keep_times_fresh(cx);
            format!("changed {}", self.node_reader(channel).ago(page.changed_at))
        });
        let only_you =
            panel.state == PanelState::Trying && panel.added_by == Some(self.client.user_id());
        let bot = panel.bot.clone();
        let key = PanelKey::from(panel);
        let menu = self.render_panel_menu(&key, cx);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .pt(px(8.0))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(
                div()
                    .id("panel-title")
                    .role(Role::Heading)
                    .aria_label(SharedString::from(panel.title.clone()))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(panel.title.clone()),
            )
            .child(
                div()
                    .id("panel-bot")
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{name} {}, about this app",
                        spoken(official)
                    )))
                    .map(crate::ui::focus::reachable)
                    .min_w_0()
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
                            None => {
                                this.toggle_profile_card(bot.clone(), opener, click, window, cx)
                            }
                        }
                    }))
                    .child(picture)
                    .child(div().min_w_0().truncate().child(name))
                    .child(bot_tag(official, &t)),
            )
            .when(only_you, |d| d.child(pill::tag("Only you see this", &t)))
            .children(changed.map(|changed| div().min_w_0().truncate().child(changed)))
            .child(div().flex_1())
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
        let menu = Menu::new("panel-menu", "Panel")
            .item(
                MenuItem::new(PanelAction::CopyText, "Copy as text")
                    .icon(Icon::Copy)
                    .enabled(has_text),
            )
            .item(MenuItem::new(PanelAction::About, "About this app").icon(Icon::Info));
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
        let at = self.panels.menu.point();
        let key = self.panels.menu.close(window, cx);
        if let (MenuEvent::Chose(action), Some(key)) = (event, key) {
            match action {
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

    /// The blocks of `page`, `off`line or not.
    fn render_page(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        page: &PanelPage,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let place = Place::Panel { panel, off };
        let mut keys = 0;
        let mut parts = Vec::new();
        // Buttons after one another share a line, and what this app doesn't know is said
        // once.
        let runs = page.content.chunk_by(|a, b| {
            use WidgetNode::{Button, Unknown};
            matches!(
                (a, b),
                (Button { .. }, Button { .. }) | (Unknown(_), Unknown(_))
            )
        });
        let (mut lists, mut buttons) = (0usize, 0usize);
        for (i, run) in runs.enumerate() {
            let part = div().id(("panel-part", i));
            if let [WidgetNode::Unknown(_), ..] = run {
                let part = part.role(Role::Note).aria_label(NEEDS_NEWER);
                let part = part.text_size(px(t.size.small));
                let part = part.text_color(t.colors.muted).child(NEEDS_NEWER);
                parts.push(part.into_any_element());
                continue;
            }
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
                    let line = div().flex().flex_wrap().gap(Theme::space(2));
                    line.children(nodes).into_any_element()
                }
                // Each row says itself.
                [WidgetNode::Rows { .. }] => {
                    lists += 1;
                    let part = div().id(("panel-list", lists));
                    part.children(nodes).into_any_element()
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

const NEEDS_NEWER: &str = "This part needs a newer YAPP";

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
