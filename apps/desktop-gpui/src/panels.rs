//! The panels bots keep in a channel (`panels.v1`, docs/plans/2026-12-23-app-panels.md), on
//! tabs beside its chat: which there are, the one that's open, and its page, fetched while
//! you look at it. A channel opens on its chat, and nothing in the chat is read while a panel
//! is over it. Pages are held only for the open channel, and only in memory.

mod adding;
mod buttons;
mod chart;
mod doing;
mod drawing;
#[cfg(feature = "drawing-bench")]
mod for_bench;
mod in_chat;
mod jobs;
pub(crate) mod lines;
mod looks;
mod managing;
mod moving;
mod presses;
mod rows;
#[cfg(test)]
mod tests;
mod work;

pub(crate) use drawing::{gives_way, soft_ends};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, Context, FocusHandle, Pixels, ScrollHandle, Task, Window, actions};
use time::OffsetDateTime;
use yapp_client_core::panels::{PanelKey, PanelShows, a_moment};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, ChannelMedium, InstallationId, UserId};
use yapp_protocol::panels::{PanelAnswer, PanelDto, PanelGone, PanelState, PanelWent};

use self::buttons::Buttons;
pub(crate) use self::chart::KEY_CONTEXT as CHART_CONTEXT;
pub(crate) use self::chart::{ChartAt, ChartOn, ChartStop, settle_stops};
pub(crate) use self::chart::{FirstStep, LastStep, StepAfter, StepBefore};
use self::lines::LinesOn;
use self::looks::Look;
use self::managing::Act;
use self::moving::Tick;
use self::presses::{Going, Press, Pressing};
pub(crate) use self::rows::BUTTON_CONTEXT;
use self::rows::RowList;
use crate::beside_chat::Card;
use crate::composer::ComposeTarget;
use crate::errors;
use crate::search::PanelEntry;
use crate::shell::Shell;
use crate::ui::in_view::KeptInView;
use crate::ui::menu::ContextMenu;
use crate::ui::tabs::Tabs;

actions!(yapp_panels, [NextTab, PreviousTab]);

/// How often an open panel's page is asked for again. What changes meanwhile is told of
/// (`panel.changed`), so this is for what wasn't heard.
const ASK_EVERY: Duration = Duration::from_secs(60);
/// A page that takes longer to come shows that it's on its way.
const SOON: Duration = Duration::from_millis(300);

pub(crate) struct Panels {
    /// The panels in each channel opened, as last fetched.
    lists: HashMap<ChannelId, Vec<PanelDto>>,
    /// Counts the times a list was asked for, and which of those each is from: an older
    /// answer doesn't win.
    lists_asked: u64,
    listed: HashMap<ChannelId, u64>,
    /// The open channel's list changed: it's asked for in a moment.
    list_told: Option<Task<()>>,
    /// What you last did to a channel's panels.
    act: Option<Act>,
    /// The bots you let into a private channel, to try a panel there.
    let_in: HashSet<(ChannelId, InstallationId)>,
    /// The one you're showing to everyone, until the server has answered.
    showing: Option<PanelKey>,
    /// The button that does.
    show: FocusHandle,
    /// What those looked at in the open channel showed last.
    held: HashMap<PanelKey, PanelShows>,
    /// The open channel's panel that's in its chat's place.
    open: Option<OpenPanel>,
    /// The one that was beside the chat, until it's back in its card.
    leaves: Option<OpenPanel>,
    /// Counts the times a page was asked for, so only the newest answer counts.
    asked: u64,
    tabs: Tabs,
    /// The row of tabs, in a window too narrow for it.
    tabs_scroll: ScrollHandle,
    /// The open tab, and how much room there was when it was last scrolled into sight.
    tab_in_sight: Cell<Option<(usize, Pixels)>>,
    /// How wide the row of tabs was drawn: as wide as the channel.
    room: Rc<Cell<Pixels>>,
    page: FocusHandle,
    menu: ContextMenu<PanelKey>,
    /// The agents that may make tabs, in Details.
    agents: jobs::TabAgents,
    /// Whether you watch live lines on this device, once it's been read.
    watches: Cell<Option<bool>>,
    /// The work of agents that's drawn in the chat.
    in_chat: in_chat::InChat,
}

struct OpenPanel {
    key: PanelKey,
    /// Opened from a card in the chat, in this row, it's beside the chat and not in its place.
    beside: Option<i64>,
    scroll: ScrollHandle,
    kept_in_view: KeptInView,
    /// Its lists of rows, first to last.
    rows: Vec<RowList>,
    /// Its blocks of lines, the same way.
    lines: Vec<LinesOn>,
    /// Its charts.
    charts: Vec<ChartStop>,
    /// Its page is asked for, the `n`th time one is.
    asking: Option<u64>,
    /// Something happened since: ask once more after the answer.
    again: bool,
    /// Its page takes longer than [`SOON`].
    slow: bool,
    /// Why its page couldn't be fetched the last time.
    failed: Option<String>,
    /// The page it shows is from before it was opened, the connection was lost or asking failed:
    /// it may not be so any more.
    old: bool,
    /// It was on screen in an active window at the last draw.
    in_sight: bool,
    /// Asks every [`ASK_EVERY`], and first says when it takes long.
    _clock: Task<()>,
    /// It was told that the page changed, and waits a moment before asking.
    told: Option<Task<()>>,
    /// Where its buttons are drawn.
    buttons: Buttons,
    /// The mouse is down on one of them.
    pressing: Option<Pressing>,
    pressed: Option<Press>,
    going: Option<Going>,
    /// What's unfolded of an agent's job, and what changed on it.
    work: work::Kept,
    /// How it's looked at while you try it.
    look: Look,
    /// When it's drawn again for what moves by itself.
    tick: Option<Tick>,
}

impl Panels {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        Panels {
            lists: HashMap::new(),
            lists_asked: 0,
            listed: HashMap::new(),
            list_told: None,
            act: None,
            let_in: HashSet::new(),
            showing: None,
            show: cx.focus_handle(),
            held: HashMap::new(),
            open: None,
            leaves: None,
            asked: 0,
            tabs: Tabs::new(cx),
            tabs_scroll: ScrollHandle::new(),
            tab_in_sight: Cell::default(),
            room: Rc::default(),
            page: cx.focus_handle(),
            menu: ContextMenu::new(cx),
            agents: jobs::TabAgents::default(),
            watches: Cell::default(),
            in_chat: in_chat::InChat::default(),
        }
    }

    /// The channel is left: its pages go with it.
    pub(crate) fn leave(&mut self) {
        self.agents.may_be_old();
        self.open = None;
        self.list_told = None;
        self.held.clear();
        self.menu.dismiss();
    }

    /// Who is in the open channel may have changed, agents too.
    pub(crate) fn readers_may_differ(&mut self) {
        self.agents.may_be_old();
    }

    /// Events were lost: what other channels have may be old.
    pub(crate) fn keep_only(&mut self, channel: Option<ChannelId>) {
        self.lists.retain(|id, _| Some(*id) == channel);
    }
}

/// Whether `panel` has no page for `me`, who sees its tab because they may take it out.
fn closed(panel: &PanelDto, me: UserId) -> bool {
    panel.why.is_some() || (panel.state == PanelState::Trying && panel.added_by != Some(me))
}

/// What to say of a `panel` that isn't there any more.
fn went(panel: &PanelDto, why: PanelGone) -> String {
    let bot = yapp_client_core::cards::name(&panel.bot);
    match why {
        PanelGone::Removed => format!("{} was removed", panel.title),
        PanelGone::Stopped => format!("{bot} was stopped"),
        PanelGone::BotLeft => format!("{bot} can't see this channel any more"),
        PanelGone::Unknown => format!("{} isn't here any more", panel.title),
    }
}

impl OpenPanel {
    fn card(&self) -> Option<Card> {
        Some(Card::Job(self.key.clone(), self.beside?))
    }
}

impl Shell {
    /// The open channel's panels, in the order of their tabs.
    pub(crate) fn panels_here(&self) -> &[PanelDto] {
        let panels = self.channel.and_then(|ch| self.panels.lists.get(&ch));
        panels.map_or(&[], Vec::as_slice)
    }

    /// Whether it's known which panels `channel` has: until then there may be some.
    pub(crate) fn knows_panels_of(&self, channel: ChannelId) -> bool {
        self.panels.lists.contains_key(&channel)
    }

    /// The open channel's panels, for the search.
    pub(crate) fn panel_entries(&self) -> Vec<PanelEntry> {
        let place = self.channel.and_then(|here| self.panel_place(here));
        let place = place.unwrap_or_default();
        let entry = |panel: &PanelDto| PanelEntry {
            key: panel.into(),
            title: panel.title.clone(),
            place: place.clone(),
        };
        self.panels_here().iter().map(entry).collect()
    }

    pub(crate) fn panel_here(&self, key: &PanelKey) -> Option<&PanelDto> {
        let mut here = self.panels_here().iter();
        here.find(|panel| PanelKey::from(*panel) == *key)
    }

    /// The panel that's open, in the chat's place or beside it.
    pub(crate) fn open_panel(&self) -> Option<&PanelDto> {
        self.panel_here(&self.panels.open.as_ref()?.key)
    }

    /// Whether a panel is in the chat's place, by its tab.
    pub(crate) fn panel_over_the_chat(&self) -> bool {
        self.open_panel().is_some() && self.panel_beside_the_chat().is_none()
    }

    /// The panel that's open beside the chat.
    pub(crate) fn panel_beside_the_chat(&self) -> Option<&PanelDto> {
        let is_beside = self
            .panels
            .open
            .as_ref()
            .is_some_and(|open| open.beside.is_some());
        self.open_panel().filter(|_| is_beside)
    }

    /// Draws the panel that was beside the chat and goes back into its card, as it was.
    pub(crate) fn render_leaving_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.panels.open.is_some() {
            return None;
        }
        self.panels.open = Some(self.panels.leaves.take()?);
        let drawn = self.render_panel(window, cx);
        self.panels.leaves = self.panels.open.take();
        drawn
    }

    /// The panel that goes back into its card.
    pub(crate) fn panel_that_leaves(&self) -> Option<Card> {
        self.panels.leaves.as_ref()?.card()
    }

    /// What the panel beside the chat was opened from.
    pub(crate) fn panel_card(&self) -> Option<Card> {
        self.panel_beside_the_chat()?;
        self.panels.open.as_ref()?.card()
    }

    pub(crate) fn forget_leaving_panel(&mut self) {
        self.panels.leaves = None;
    }

    /// The panel beside the chat goes to where its tab opens it.
    pub(crate) fn panel_takes_the_chats_place(&mut self) {
        if let Some(open) = &mut self.panels.open {
            open.beside = None;
        }
    }

    /// Whether something is where the chat would be, a page or a panel, or you want only the
    /// call.
    pub(crate) fn chat_put_away(&self) -> bool {
        self.page_open() || self.panel_over_the_chat() || self.only_the_call()
    }

    /// Fetch which panels `channel` has. The last fetched show meanwhile.
    pub(crate) fn load_panels(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let shows_tabs = (self.channel_summary(channel))
            .is_some_and(|summary| summary.medium == ChannelMedium::Text);
        if self.fixture || !shows_tabs {
            return;
        }
        if !self.client.server_has_panels() {
            // It may have had them before it went back to an older version.
            if self.channel == Some(channel) {
                self.leave_panel(cx);
            }
            self.panels.lists.remove(&channel);
            return;
        }
        let ask = self.next_panels_ask();
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.panels(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(panels)) => this.list_answered(channel, ask, panels, cx),
                Ok(Err(e)) => log::warn!("loading a channel's panels: {e}"),
                Err(e) => log::warn!("loading a channel's panels: {e}"),
            });
        })
        .detach();
    }

    /// Counts one more ask for a list of panels: which one it is.
    pub(crate) fn next_panels_ask(&mut self) -> u64 {
        self.panels.lists_asked += 1;
        self.panels.lists_asked
    }

    /// The answer to the `ask`th ask for a list, `channel`'s, came.
    pub(crate) fn list_answered(
        &mut self,
        channel: ChannelId,
        ask: u64,
        panels: Vec<PanelDto>,
        cx: &mut Context<Self>,
    ) {
        let newest = self.panels.listed.entry(channel).or_default();
        if ask > *newest {
            *newest = ask;
            self.panels_listed(channel, panels, cx);
        }
    }

    /// `channel` has these `panels` now. The open one may have gone, or stopped.
    pub(crate) fn panels_listed(
        &mut self,
        channel: ChannelId,
        panels: Vec<PanelDto>,
        cx: &mut Context<Self>,
    ) {
        if self.channel == Some(channel)
            && let Some(open) = self.open_panel()
        {
            let key = PanelKey::from(open);
            let now = panels.iter().find(|panel| PanelKey::from(*panel) == key);
            let why = match now {
                None => Some(PanelGone::Unknown),
                Some(now) => now.why.filter(|_| open.why.is_none()),
            };
            if let Some(why) = why {
                self.panel_went(why, cx);
            }
        }
        if self.panels.lists.get(&channel) != Some(&panels) {
            self.panels.lists.insert(channel, panels);
            cx.notify();
        }
    }

    /// The server says that `channel`'s panels changed, and which of them `went`.
    pub(crate) fn panels_changed(
        &mut self,
        channel: ChannelId,
        went: &[PanelWent],
        cx: &mut Context<Self>,
    ) {
        if self.channel != Some(channel) {
            self.panels.lists.remove(&channel);
            return;
        }
        self.panels.agents.may_be_old();
        let open = self.open_panel().map(PanelKey::from);
        let gone = went.iter().find(|gone| {
            open.as_ref().is_some_and(|open| {
                open.installation == gone.installation_id && open.panel == gone.panel_id
            })
        });
        let open = self.panels.open.as_ref();
        let yours = (open.and_then(|open| open.pressed.as_ref())).is_some_and(Press::counts)
            || (self.panels.act.as_ref()).is_some_and(|act| act.counts(channel));
        if let Some(gone) = gone {
            self.panel_went(gone.why, cx);
        }
        if yours {
            return self.load_panels(channel, cx);
        }
        if self.panels.list_told.is_some() {
            return;
        }
        // Everyone in the channel is told at once.
        self.panels.list_told = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(a_moment()).await;
            let _ = this.update(cx, |this, cx| {
                this.panels.list_told = None;
                if this.channel == Some(channel) {
                    this.load_panels(channel, cx);
                }
            });
        }));
    }

    /// The open panel isn't there any more: back to the chat, and say why.
    fn panel_went(&mut self, why: PanelGone, cx: &mut Context<Self>) {
        let Some(line) = self.open_panel().map(|panel| went(panel, why)) else {
            return;
        };
        self.leave_panel(cx);
        self.show_toast(line, None, cx);
    }

    /// The server says that `panel` in `channel` has page `rev` now.
    pub(crate) fn panel_changed(
        &mut self,
        channel: ChannelId,
        panel: &PanelKey,
        rev: u64,
        cx: &mut Context<Self>,
    ) {
        let held = self.panels.held.get(panel).and_then(PanelShows::page);
        if self.channel != Some(channel) || held.is_some_and(|page| page.rev == rev) {
            return;
        }
        if self.panels.open.is_none() {
            return self.job_changed(panel, cx);
        }
        // Out of sight it's asked for once it's back.
        let open = self.panels.open.as_mut();
        let Some(open) = open.filter(|open| open.key == *panel && open.in_sight) else {
            return;
        };
        if open.pressed.as_ref().is_some_and(Press::counts) {
            return self.ask_for_page(false, cx);
        }
        if open.told.is_some() {
            return;
        }
        // Everyone who looks at it is told at once.
        open.told = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(a_moment()).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = &mut this.panels.open {
                    open.told = None;
                }
                this.ask_for_page(false, cx);
            });
        }));
    }

    /// Have panel `key` of the open channel in its chat's place.
    pub(crate) fn show_panel(&mut self, key: PanelKey, cx: &mut Context<Self>) {
        self.put_panel(key, None, cx);
    }

    /// Have panel `key` of the open channel beside its chat, from its card in `row`, with the keys on its page. With a
    /// call in view there's no room for that, and it's in the chat's place.
    pub(crate) fn open_panel_beside(
        &mut self,
        key: PanelKey,
        row: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beside = self.chat_is().is_none().then_some(row);
        self.put_panel(key, beside, cx);
        self.focus_panel(window, cx);
    }

    fn put_panel(&mut self, key: PanelKey, beside: Option<i64>, cx: &mut Context<Self>) {
        self.close_pages(cx);
        if let Some(open) = self.panels.open.as_mut().filter(|open| open.key == key) {
            open.beside = beside;
        }
        let open_now = self.panels.open.as_ref().map(|open| &open.key);
        if self.panel_here(&key).is_none() || open_now == Some(&key) {
            return cx.notify();
        }
        self.leave_thread(cx);
        self.doc_beside_leaves(cx);
        self.let_boxes_rest();
        self.close_menus();
        self.panels.menu.dismiss();
        let clock = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SOON).await;
            let slow = this.update(cx, |this, cx| {
                if let Some(open) = &mut this.panels.open {
                    open.slow = true;
                    cx.notify();
                }
            });
            if slow.is_err() {
                return;
            }
            loop {
                cx.background_executor().timer(ASK_EVERY).await;
                let asked = this.update(cx, |this, cx| {
                    if this.panels.open.as_ref().is_some_and(|open| open.in_sight) {
                        this.ask_for_page(false, cx);
                    }
                });
                if asked.is_err() {
                    return;
                }
            }
        });
        self.panels.open = Some(OpenPanel {
            key,
            beside,
            scroll: ScrollHandle::new(),
            kept_in_view: KeptInView::default(),
            rows: Vec::new(),
            lines: Vec::new(),
            charts: Vec::new(),
            asking: None,
            again: false,
            slow: false,
            failed: None,
            old: true,
            in_sight: self.window_active,
            _clock: clock,
            told: None,
            buttons: Buttons::default(),
            pressing: None,
            pressed: None,
            going: None,
            work: work::Kept::default(),
            look: Look::default(),
            tick: None,
        });
        self.ask_for_page(false, cx);
        cx.notify();
    }

    /// Back to the chat, if a panel is over it.
    pub(crate) fn leave_panel(&mut self, cx: &mut Context<Self>) {
        let was_open = self.open_panel().is_some();
        self.panels.leaves = self.panels.open.take().filter(|open| open.beside.is_some());
        self.panels.menu.dismiss();
        self.panels.in_chat.may_be_old();
        if was_open {
            self.show_what_came_meanwhile(cx);
        }
    }

    /// The messages are in sight again, with a line over those that came meanwhile.
    pub(crate) fn show_what_came_meanwhile(&mut self, cx: &mut Context<Self>) {
        if let Some(channel) = self.channel
            && self.unread_of(channel) > 0
        {
            self.note_new_after(channel);
        }
        self.mark_seen_if_watching(cx);
        cx.notify();
    }

    /// Open panel `key` with the keys on its page.
    pub(crate) fn go_to_panel(
        &mut self,
        key: PanelKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_panel(key, cx);
        self.focus_panel(window, cx);
    }

    /// Go to panel `key` of `channel`, once it's known which it has. What's open over it goes.
    pub(crate) fn open_panel_in(
        &mut self,
        channel: ChannelId,
        key: PanelKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        while self.has_modal() {
            self.close_modal(window, cx);
        }
        if self.channel != Some(channel) {
            self.select_channel(channel, cx);
        }
        if self.panel_here(&key).is_some() {
            return self.go_to_panel(key, window, cx);
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.panels(channel).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(panels)) = job.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.channel == Some(channel) {
                    this.panels_listed(channel, panels, cx);
                    this.go_to_panel(key, window, cx);
                }
            });
        })
        .detach();
    }

    /// Give the open panel's page the keys. Says whether one is open.
    pub(crate) fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.open_panel().is_some();
        if open {
            window.focus(&self.panels.page, cx);
        }
        open
    }

    /// Back to the chat with the caret in its message box.
    pub(crate) fn go_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_panel(cx);
        self.bring_chat_back(cx);
        self.focus_composer_of(ComposeTarget::Channel, window, cx);
    }

    /// Which tab is chosen: 0 is Chat.
    fn tab_at(&self) -> usize {
        let over = self.open_panel().filter(|_| self.panel_over_the_chat());
        let open = over.map(PanelKey::from);
        let mut here = self.panels_here().iter();
        let at = open.and_then(|open| here.position(|panel| PanelKey::from(panel) == open));
        at.map_or(0, |at| at + 1)
    }

    /// Choose tab `at`, 0 being Chat, and leave the keys on the tabs.
    fn turn_to_tab(&mut self, at: usize, cx: &mut Context<Self>) {
        let panel = at.checked_sub(1).and_then(|at| self.panels_here().get(at));
        match panel.map(PanelKey::from) {
            Some(key) => self.show_panel(key, cx),
            None => {
                self.leave_panel(cx);
                self.bring_chat_back(cx);
            }
        }
    }

    /// Choose tab `at` with the keys where you'd use them: on its page, or in the message
    /// box.
    fn go_to_tab(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let panel = at.checked_sub(1).and_then(|at| self.panels_here().get(at));
        match panel.map(PanelKey::from) {
            Some(key) => self.go_to_panel(key, window, cx),
            None => self.go_to_chat(window, cx),
        }
    }

    /// The next tab, or the one before, round and round. Elsewhere the key does what it did.
    pub(crate) fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.page_open() || self.window_covered() || self.gone.is_some();
        if covered || self.panels_here().is_empty() {
            return cx.propagate();
        }
        let tabs = self.panels_here().len() as isize + 1;
        let next = (self.tab_at() as isize + by).rem_euclid(tabs);
        self.go_to_tab(next as usize, window, cx);
    }

    /// Call with each draw: a panel that came in sight is asked for its page.
    pub(crate) fn look_at_panel(&mut self, cx: &mut Context<Self>) {
        let in_sight =
            self.window_active && !self.page_open() && self.gone.is_none() && !self.fixture;
        let Some(open) = &mut self.panels.open else {
            return;
        };
        let came = in_sight && !open.in_sight;
        open.in_sight = in_sight;
        if came {
            self.ask_for_page(false, cx);
        }
    }

    /// The menu of a panel that's gone, or no longer open, closes.
    pub(crate) fn settle_panel_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.panels.open.as_ref().map(|open| &open.key);
        if self
            .panels
            .menu
            .target()
            .is_some_and(|key| open != Some(key))
        {
            self.panels.menu.dismiss();
        }
        self.panels.menu.settle(window, cx);
    }

    /// The connection is back: what was missed meanwhile isn't told of again.
    pub(crate) fn panels_after_reconnect(&mut self, cx: &mut Context<Self>) {
        self.panels.keep_only(self.channel);
        self.panels.in_chat.may_be_old();
        if let Some(channel) = self.channel {
            self.load_panels(channel, cx);
        }
        if let Some(open) = &mut self.panels.open {
            open.old = true;
        }
        self.ask_for_page(true, cx);
    }

    /// Ask for the open panel's page: all of it (`whole`), or only if it's another than the
    /// one held.
    fn ask_for_page(&mut self, whole: bool, cx: &mut Context<Self>) {
        let me = self.client.user_id();
        let has_page = self.open_panel().is_some_and(|p| !closed(p, me));
        let online = self.client.connection() == ConnectionState::Online;
        let (Some(channel), true, true) = (self.channel, has_page, online) else {
            return;
        };
        let Some(open) = &mut self.panels.open else {
            return;
        };
        if open.asking.is_some() && !whole {
            open.again = true;
            return;
        }
        self.panels.asked += 1;
        let ask = self.panels.asked;
        (open.asking, open.again) = (Some(ask), false);
        let held = self.panels.held.get(&open.key).and_then(PanelShows::page);
        let rev = held.filter(|_| !whole).map(|page| page.rev);
        let (client, key) = (self.client.clone(), open.key.clone());
        let job = (self.rt).spawn(async move { client.panel(channel, &key, rev).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| this.page_answered(ask, answer, cx));
        })
        .detach();
    }

    /// The answer to the `ask`th ask for a page came.
    fn page_answered(
        &mut self,
        ask: u64,
        answer: Result<PanelAnswer, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let open = self.panels.open.as_mut();
        let Some(open) = open.filter(|open| open.asking == Some(ask)) else {
            return;
        };
        open.asking = None;
        let mut again = std::mem::take(&mut open.again);
        open.old = answer.is_err();
        match answer {
            Ok(answer) => {
                open.failed = None;
                let before = self.panels.held.remove(&open.key);
                let had_one = before.is_some();
                match PanelShows::after(answer, before, OffsetDateTime::now_utc()) {
                    Some(shows) => {
                        self.panels.held.insert(open.key.clone(), shows);
                    }
                    None if had_one => again = true,
                    // "As it was", to someone who has nothing: asking again won't help.
                    None => open.failed = Some("The server's answer made no sense.".to_owned()),
                }
            }
            Err(e) => {
                open.failed = Some(errors::user_message(&e, "the server"));
                // The list says whether it's gone.
                if let (ClientError::NotFound, Some(channel)) = (&e, self.channel) {
                    self.load_panels(channel, cx);
                }
            }
        }
        if again {
            self.ask_for_page(false, cx);
        }
        cx.notify();
    }

    /// Try again was pressed.
    fn retry_page(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.panels.open {
            open.failed = None;
        }
        self.ask_for_page(true, cx);
        cx.notify();
    }
}
