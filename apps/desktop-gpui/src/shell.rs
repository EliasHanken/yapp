//! The window's root view: rail, sidebar, header, message list, composer, optional
//! inspector and the search overlay (docs/design/README.md, "Shell anatomy").

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, actions, div,
    list, prelude::FluentBuilder, px, relative,
};
use jiff::tz::TimeZone;
use tokio::sync::broadcast::error::RecvError;
use yapp_client_core::cache::{ChannelSummary, ChannelView, DeliveryState, WorkspaceView};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;

use crate::bench::{self, PaintProbe};
use crate::bridge::{self, Opened, Source};
use crate::message_list::{MessageList, Refreshed, layout_for, time_label};
use crate::search::{ChannelEntry, SearchEvent, SearchOverlay};
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::selection::{TextPoint, TextSelection};
use crate::text_input::{InputColors, Submit, TextInput};
use crate::theme::Theme;

actions!(
    yapp,
    [
        ToggleSearch,
        NextChannel,
        PrevChannel,
        ToggleInspector,
        CopyMessage,
        Quit
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = yapp, no_json)]
pub struct SwitchWorkspace {
    pub index: usize,
}

/// Below this window width the inspector collapses.
const INSPECTOR_MIN_WINDOW: f32 = 900.0;
/// Start loading older history when the first visible row is this close to the top.
const LOAD_OLDER_WITHIN: usize = 10;

enum Status {
    Loading,
    SignedOut(String),
    Error(String),
    Ready,
}

pub fn input_colors(t: &Theme) -> InputColors {
    let mut selection = t.colors.accent;
    selection.a = 0.25;
    InputColors {
        text: t.colors.ink,
        placeholder: t.colors.ink_muted,
        cursor: t.colors.accent,
        selection,
    }
}

pub struct Shell {
    pub(crate) theme: Theme,
    pub(crate) rt: tokio::runtime::Handle,
    status: Status,
    pub(crate) client: Option<ClientHandle>,
    fixture: bool,
    workspaces: Vec<WorkspaceView>,
    ws_ix: usize,
    pub(crate) channel: Option<ChannelId>,
    pub(crate) list: Option<MessageList>,
    list_error: Option<String>,
    /// Message jumped to from search, highlighted until the next click.
    highlighted: Option<i64>,
    /// Text selected by mouse, possibly across several messages.
    text_selection: Option<TextSelection>,
    pub(crate) composer: Entity<TextInput>,
    pub(crate) composer_error: Option<String>,
    search: Option<(Entity<SearchOverlay>, Subscription)>,
    connection: ConnectionState,
    inspector: bool,
    focus: FocusHandle,
    list_focus: FocusHandle,
    tz: TimeZone,
    loading_older: bool,
    history_complete: HashSet<ChannelId>,
    /// Views of channels visited before, kept across switches (see `views.rs`).
    views: HashMap<ChannelId, ChannelView>,
    bench: Option<bench::Mode>,
    pub(crate) probe: Rc<Cell<Option<Instant>>>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Shell {
    pub fn new(
        rt: tokio::runtime::Handle,
        source: Source,
        bench: Option<bench::Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = Theme::for_appearance(window.appearance());
        let composer =
            cx.new(|cx| TextInput::new("Message", input_colors(&theme), cx).multiline(10));
        let subs = vec![
            cx.observe_window_appearance(window, |this, window, cx| {
                this.theme = Theme::for_appearance(window.appearance());
                let colors = input_colors(&this.theme);
                this.composer.update(cx, |c, cx| c.set_colors(colors, cx));
                cx.notify();
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
        ];
        let fixture = matches!(source, Source::Fixture { .. });
        let opening = rt.spawn(bridge::open(source));
        let open_task = cx.spawn_in(window, async move |this, cx| {
            let result = match opening.await {
                Ok(r) => r,
                Err(e) => Err(format!("startup task failed: {e}")),
            };
            let _ = this.update_in(cx, |this, window, cx| this.opened(result, window, cx));
        });
        let probe: Rc<Cell<Option<Instant>>> = Rc::default();
        let shell = Shell {
            theme,
            rt,
            status: Status::Loading,
            client: None,
            fixture,
            workspaces: Vec::new(),
            ws_ix: 0,
            channel: None,
            list: None,
            list_error: None,
            highlighted: None,
            text_selection: None,
            composer,
            composer_error: None,
            search: None,
            connection: ConnectionState::Connecting,
            inspector: true,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            tz: TimeZone::system(),
            loading_older: false,
            history_complete: HashSet::new(),
            views: HashMap::new(),
            bench,
            probe: probe.clone(),
            _subs: subs,
            _tasks: vec![open_task],
        };
        window.focus(&shell.focus, cx);
        when_painted(window, probe, Instant::now(), |at, _, _| {
            mark_at("first_frame", at)
        });
        shell
    }

    fn opened(
        &mut self,
        result: Result<Opened, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Err(e) => self.status = Status::Error(e),
            Ok(Opened::SignedOut { server }) => self.status = Status::SignedOut(server),
            Ok(Opened::Ready(client)) => {
                self.connection = client.connection();
                self.listen(&client, window, cx);
                self.client = Some(client);
                self.status = Status::Ready;
                self.reload_workspaces();
                let initial = self.initial_channel();
                if let Some((ws, ch)) = initial {
                    self.ws_ix = ws;
                    self.select_channel(ch, cx);
                }
                self.focus_composer(window, cx);
                let bench = self.bench;
                let this = cx.entity().downgrade();
                when_painted(
                    window,
                    self.probe.clone(),
                    Instant::now(),
                    move |at, window, cx| {
                        mark_at("interactive", at);
                        if let Some(mode) = bench {
                            let _ = this.update(cx, |s, cx| s.start_bench(mode, window, cx));
                        }
                    },
                );
            }
        }
        cx.notify();
    }

    /// Forward client events to the view. tokio's broadcast channel works on any
    /// executor, so this runs on GPUI's foreground executor.
    fn listen(&mut self, client: &ClientHandle, window: &mut Window, cx: &mut Context<Self>) {
        let mut rx = client.events();
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                let ev = match rx.recv().await {
                    Ok(ev) => Some(ev),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                if this.update(cx, |s, cx| s.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        self._tasks.push(task);
    }

    /// `None`: events were dropped; refresh everything.
    fn on_event(&mut self, ev: Option<ClientEvent>, cx: &mut Context<Self>) {
        match ev {
            Some(ClientEvent::MessagesChanged { channel_id }) => {
                if self.channel == Some(channel_id) {
                    self.refresh_list();
                }
            }
            Some(ClientEvent::Connection(state)) => self.connection = state,
            Some(ClientEvent::ChannelsChanged) | None => {
                self.reload_workspaces();
                // Drop kept views of channels that are gone (their cache rows are purged).
                let workspaces = &self.workspaces;
                self.views.retain(|id, _| {
                    workspaces
                        .iter()
                        .any(|w| w.channels.iter().any(|c| c.id == *id))
                });
                let still_there = self.channel.is_some_and(|ch| {
                    self.workspaces
                        .iter()
                        .any(|w| w.channels.iter().any(|c| c.id == ch))
                });
                if still_there {
                    self.refresh_list();
                } else if let Some((ws, ch)) = self.initial_channel() {
                    self.ws_ix = ws;
                    self.list = None; // the vanished channel's view is not kept
                    self.select_channel(ch, cx);
                } else {
                    self.channel = None;
                    self.list = None;
                }
            }
        }
        cx.notify();
    }

    fn reload_workspaces(&mut self) {
        let Some(client) = &self.client else { return };
        match client.workspaces() {
            Ok(ws) => {
                self.workspaces = ws;
                self.ws_ix = self.ws_ix.min(self.workspaces.len().saturating_sub(1));
            }
            Err(e) => self.status = Status::Error(format!("Reading workspaces failed: {e}")),
        }
    }

    /// Benchmarks and fixtures open `general`; otherwise the first channel.
    fn initial_channel(&self) -> Option<(usize, ChannelId)> {
        let all = || {
            self.workspaces
                .iter()
                .enumerate()
                .flat_map(|(i, w)| w.channels.iter().map(move |c| (i, c)))
        };
        all()
            .find(|(_, c)| c.name == "general")
            .or_else(|| all().next())
            .map(|(i, c)| (i, c.id))
    }

    pub(crate) fn select_channel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        if let Some(ws) = self
            .workspaces
            .iter()
            .position(|w| w.channels.iter().any(|c| c.id == channel))
        {
            self.ws_ix = ws;
        }
        self.text_selection = None;
        // Keep the view being left, so a revisit refreshes instead of rebuilding.
        if let (Some(prev), Some(list)) = (self.channel, self.list.take()) {
            self.views.insert(prev, list.view);
        }
        self.channel = Some(channel);
        self.highlighted = None;
        self.loading_older = false;
        match crate::views::take_or_open(
            &mut self.views,
            channel,
            || client.open_channel(channel),
            ChannelView::refresh,
        ) {
            Ok(view) => {
                let list = MessageList::new(view);
                let this = cx.entity().downgrade();
                list.state.set_scroll_handler(move |ev, _, cx| {
                    if ev.visible_range.start <= LOAD_OLDER_WITHIN {
                        let _ = this.update(cx, |s, cx| s.load_older(cx));
                    }
                });
                self.list = Some(list);
                self.list_error = None;
            }
            Err(e) => {
                self.list = None;
                self.list_error = Some(format!("Could not open this channel: {e}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_list(&mut self) {
        let Some(list) = &mut self.list else { return };
        match list.refresh() {
            Ok(Refreshed::Kept { prepended }) => {
                if let Some(sel) = &mut self.text_selection {
                    sel.shift_rows(prepended);
                }
            }
            Ok(Refreshed::Reset) => self.text_selection = None,
            Err(e) => self.list_error = Some(format!("Could not refresh messages: {e}")),
        }
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(client), Some(channel)) = (self.client.clone(), self.channel) else {
            return;
        };
        if self.loading_older
            || self.history_complete.contains(&channel)
            || client.connection() != ConnectionState::Online
        {
            return;
        }
        self.loading_older = true;
        let job = self
            .rt
            .spawn(async move { client.load_older(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.channel != Some(channel) {
                    return;
                }
                s.loading_older = false;
                match result {
                    Ok(Ok(0)) => {
                        s.history_complete.insert(channel);
                    }
                    Ok(Ok(_)) => s.refresh_list(),
                    Ok(Err(e)) => log::warn!("loading older messages: {e}"),
                    Err(e) => log::warn!("loading older messages: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn channels_in_workspace(&self) -> &[ChannelSummary] {
        self.workspaces
            .get(self.ws_ix)
            .map_or(&[], |w| w.channels.as_slice())
    }

    fn step_channel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let chans = self.channels_in_workspace();
        if chans.is_empty() {
            return;
        }
        let cur = self
            .channel
            .and_then(|id| chans.iter().position(|c| c.id == id))
            .unwrap_or(0);
        let n = chans.len() as isize;
        let next = chans[((cur as isize + delta).rem_euclid(n)) as usize].id;
        self.select_channel(next, cx);
    }

    fn switch_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.workspaces.len() && index != self.ws_ix {
            self.ws_ix = index;
            if let Some(first) = self.channels_in_workspace().first().map(|c| c.id) {
                self.select_channel(first, cx);
            }
        }
    }

    pub(crate) fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.composer.focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.focus_composer(window, cx);
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let channels: Vec<ChannelEntry> = self
            .workspaces
            .iter()
            .flat_map(|w| {
                w.channels.iter().map(|c| ChannelEntry {
                    id: c.id,
                    name: c.name.clone(),
                    workspace: w.name.clone(),
                })
            })
            .collect();
        let theme = self.theme;
        let overlay = cx.new(|cx| SearchOverlay::new(client, channels, theme, window, cx));
        let sub = cx.subscribe_in(&overlay, window, |this, _, ev: &SearchEvent, window, cx| {
            if let SearchEvent::Open { channel, local_id } = ev {
                this.select_channel(*channel, cx);
                if let (Some(id), Some(list)) = (local_id, &this.list)
                    && let Ok(Some(ix)) = list.view.position_of(*id)
                {
                    list.state.scroll_to_reveal_item(ix);
                    this.highlighted = Some(*id);
                }
            }
            this.search = None;
            this.focus_composer(window, cx);
            cx.notify();
        });
        let handle = overlay.focus_handle(cx);
        window.focus(&handle, cx);
        self.search = Some((overlay, sub));
        cx.notify();
    }

    /// ⌘C: the text selected in the message list.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let (Some(sel), Some(list)) = (&self.text_selection, &mut self.list) else {
            return;
        };
        if let Some(text) = sel.copied(|row| list.row(row).map(|r| r.body)) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_select(&mut self, row: usize, event: SelectEvent, cx: &mut Context<Self>) {
        match (event, &mut self.text_selection) {
            (SelectEvent::Start(offset), _) => {
                self.text_selection = Some(TextSelection::start(TextPoint { row, offset }));
                self.highlighted = None;
            }
            (SelectEvent::Select(range), _) => {
                self.text_selection = Some(TextSelection::range(row, range));
            }
            (SelectEvent::Extend(offset), Some(sel)) if sel.dragging => {
                sel.extend(TextPoint { row, offset })
            }
            (SelectEvent::Finish, Some(sel)) if sel.dragging => sel.finish(),
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn retry(&mut self, local_id: i64, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let job = self.rt.spawn(async move { client.retry(local_id).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => s.refresh_list(),
                    Ok(Err(e)) => s.composer_error = Some(format!("Retry failed: {e}")),
                    Err(e) => s.composer_error = Some(format!("Retry failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(list) = self.list.as_mut() else {
            return div().into_any_element();
        };
        let Some(row) = list.row(ix) else {
            return div().h(px(t.size.body * 1.45)).into_any_element();
        };
        let prev = ix.checked_sub(1).and_then(|p| list.row(p));
        let layout = layout_for(prev.as_ref(), &row, &self.tz);
        let highlighted = self.highlighted == Some(row.local_id);
        let time = time_label(row.created_at_ms, &self.tz);
        let name: SharedString = if row.author.display_name.is_empty() {
            row.author.username.clone().into()
        } else {
            row.author.display_name.clone().into()
        };
        let label: String = format!(
            "{name}, {time}: {}",
            row.body.chars().take(280).collect::<String>()
        );
        let body_color = match row.state {
            DeliveryState::Sent => c.ink,
            DeliveryState::Pending => c.pending,
            DeliveryState::Failed { .. } => c.danger,
        };
        let local_id = row.local_id;
        let selection = self.text_selection.as_ref();
        let highlight = selection.and_then(|sel| sel.range_in_row(ix, row.body.len()));
        let drag_active = selection.is_some_and(|sel| sel.dragging);
        let avatar = t.layout.avatar_size;
        let initials: String = name.chars().take(2).collect::<String>().to_uppercase();
        div()
            .id(("msg", local_id as u64 as usize))
            .w_full()
            .flex()
            .flex_col()
            .when_some(layout.day_separator, |d, day| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(3))
                        .px(Theme::space(4))
                        .pt(Theme::space(4))
                        .pb(Theme::space(1))
                        .child(div().flex_1().h(px(1.0)).bg(c.line))
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.ink_muted)
                                .child(day),
                        )
                        .child(div().flex_1().h(px(1.0)).bg(c.line)),
                )
            })
            .child(
                div()
                    .id(("msg-body", local_id as u64 as usize))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(label))
                    .flex()
                    .gap(Theme::space(3))
                    .px(Theme::space(4))
                    .pt(if layout.header {
                        px(t.layout.message_group_gap / 2.0)
                    } else {
                        px(1.0)
                    })
                    .pb(px(1.0))
                    .when(highlighted, |d| d.bg(c.surface_hover))
                    .hover(|s| s.bg(c.surface_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.highlighted = None;
                        window.focus(&this.list_focus, cx);
                        cx.notify();
                    }))
                    .child(if layout.header {
                        div()
                            .flex_none()
                            .size(px(avatar))
                            .rounded(px(t.radius.md))
                            .bg(c.surface_hover)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.ink_muted)
                            .child(initials)
                    } else {
                        div().flex_none().w(px(avatar))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(layout.header, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(Theme::space(2))
                                        .child(
                                            div()
                                                .text_size(px(t.size.body))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(t.size.caption))
                                                .text_color(c.ink_muted)
                                                .child(time.clone()),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(t.size.body))
                                    .line_height(relative(1.45))
                                    .child(
                                        SelectableText::new(row.body.clone(), body_color, {
                                            let shell = cx.entity().downgrade();
                                            move |event, _, cx| {
                                                let _ = shell
                                                    .update(cx, |s, cx| s.on_select(ix, event, cx));
                                            }
                                        })
                                        .highlight(highlight, input_colors(&t).selection)
                                        .drag_active(drag_active),
                                    ),
                            )
                            .map(|d| match &row.state {
                                DeliveryState::Sent => d,
                                DeliveryState::Pending => d.child(
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.pending)
                                        .child("◷ Sending…"),
                                ),
                                DeliveryState::Failed { reason } => d.child(
                                    div()
                                        .flex()
                                        .gap(Theme::space(2))
                                        .text_size(px(t.size.caption))
                                        .text_color(c.danger)
                                        .child(format!("Not sent: {reason}"))
                                        .child(
                                            div()
                                                .id(("retry", local_id as u64 as usize))
                                                .role(Role::Button)
                                                .aria_label("Retry sending")
                                                .tab_stop(true)
                                                .underline()
                                                .cursor_pointer()
                                                .focus_visible(|s| {
                                                    s.border_1().border_color(c.focus_ring)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.retry(local_id, cx)
                                                }))
                                                .child("Retry"),
                                        ),
                                ),
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        div()
            .id("rail")
            .role(Role::Navigation)
            .aria_label("Workspaces")
            .flex_none()
            .w(px(t.layout.rail_width))
            .h_full()
            .bg(c.surface_rail)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .items_center()
            .gap(Theme::space(2))
            .pt(Theme::space(4))
            .children(self.workspaces.iter().enumerate().map(|(i, w)| {
                let active = i == self.ws_ix;
                let initials: String = w
                    .name
                    .split_whitespace()
                    .filter_map(|p| p.chars().next())
                    .take(2)
                    .collect();
                div()
                    .id(("ws", i))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Workspace {}", w.name)))
                    .tab_stop(true)
                    .size(px(40.0))
                    .rounded(px(t.radius.md))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(if active {
                        c.surface_base
                    } else {
                        c.surface_hover
                    })
                    .border_2()
                    .border_color(if active { c.accent } else { c.surface_rail })
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_workspace(i, cx)))
                    .child(initials)
            }))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let ws = self.workspaces.get(self.ws_ix);
        let (status, status_color) = match (&self.connection, self.fixture) {
            (_, true) => ("Offline fixture".to_string(), c.ink_muted),
            (ConnectionState::Online, _) => ("Online".to_string(), c.ink_muted),
            (ConnectionState::Connecting, _) => ("Connecting…".to_string(), c.ink_muted),
            (ConnectionState::Offline { retry_in_ms }, _) => (
                format!("Offline · retrying in {} s", retry_in_ms.div_ceil(1000)),
                c.warning,
            ),
            (ConnectionState::AuthExpired, _) => ("Session expired".to_string(), c.danger),
        };
        let me = self
            .client
            .as_ref()
            .map(|cl| cl.user().display_name.clone())
            .unwrap_or_default();
        div()
            .flex_none()
            .w(px(t.layout.sidebar_width))
            .h_full()
            .bg(c.surface_side)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(t.layout.header_height))
                    .flex()
                    .items_center()
                    .px(Theme::space(4))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ws.map(|w| w.name.clone()).unwrap_or_default()),
            )
            .child(
                div()
                    .id("channels")
                    .role(Role::List)
                    .aria_label("Channels")
                    .flex_1()
                    .overflow_y_scroll()
                    .p(Theme::space(2))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(
                        ws.into_iter()
                            .flat_map(|w| w.channels.iter())
                            .enumerate()
                            .map(|(i, ch)| {
                                let active = self.channel == Some(ch.id);
                                let id = ch.id;
                                div()
                                    .id(("channel", i))
                                    .role(Role::ListItem)
                                    .aria_label(SharedString::from(format!("Channel {}", ch.name)))
                                    .tab_stop(true)
                                    .px(Theme::space(3))
                                    .py(px(6.0))
                                    .rounded(px(t.radius.sm))
                                    .text_size(px(t.size.body))
                                    .border_1()
                                    .border_color(c.surface_side)
                                    .text_color(if active { c.ink } else { c.ink_muted })
                                    .when(active, |d| {
                                        d.bg(c.surface_hover).font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .hover(|s| s.bg(c.surface_hover))
                                    .focus_visible(|s| s.border_color(c.focus_ring))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_channel(id, cx)
                                    }))
                                    .child(format!("# {}", ch.name))
                            }),
                    ),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(c.line)
                    .px(Theme::space(4))
                    .py(Theme::space(3))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(me),
                    )
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(status_color)
                            .child(status),
                    ),
            )
    }

    fn current_channel(&self) -> Option<&ChannelSummary> {
        let id = self.channel?;
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter())
            .find(|c| c.id == id)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let name = self
            .current_channel()
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let count = self.list.as_ref().map_or(0, MessageList::len);
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .id("channel-title")
                    .role(Role::Heading)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("# {name}")),
            )
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.ink_muted)
                    .child(format!("{count} cached messages")),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("open-search")
                    .role(Role::Button)
                    .aria_label("Search (Command K)")
                    .tab_stop(true)
                    .px(Theme::space(3))
                    .py(px(6.0))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(c.line)
                    .text_size(px(t.size.small))
                    .text_color(c.ink_muted)
                    .hover(|s| s.bg(c.surface_hover))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx)))
                    .child(if cfg!(target_os = "macos") {
                        "Search  ⌘K"
                    } else {
                        "Search  Ctrl+K"
                    }),
            )
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let notice = |text: String| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(Theme::space(6))
                .text_size(px(t.size.body))
                .text_color(c.ink_muted)
                .child(text)
                .into_any_element()
        };
        if let Some(e) = &self.list_error {
            return notice(e.clone());
        }
        match &self.list {
            None => notice("No channel selected".into()),
            Some(l) if l.len() == 0 => notice(format!(
                "No messages in #{} yet",
                self.current_channel()
                    .map(|c| c.name.clone())
                    .unwrap_or_default()
            )),
            Some(l) => {
                let state = l.state.clone();
                div()
                    .id("messages")
                    .key_context("MessageList")
                    .track_focus(&self.list_focus)
                    .on_action(cx.listener(|this, _: &CopyMessage, _, cx| this.copy_selection(cx)))
                    .role(Role::List)
                    .aria_label("Messages")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        list(
                            state,
                            cx.processor(|this, ix, _window, cx| this.render_row(ix, cx)),
                        )
                        .flex_1()
                        .pb(Theme::space(2)),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_inspector(&self) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let ch = self.current_channel();
        let row = |k: &str, v: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(k.to_string()),
                )
                .child(div().text_size(px(t.size.small)).child(v))
        };
        div()
            .id("inspector")
            .role(Role::Complementary)
            .aria_label("Channel details")
            .flex_none()
            .w(px(t.layout.inspector_width))
            .h_full()
            .bg(c.surface_side)
            .border_l_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(t.layout.header_height))
                    .flex()
                    .items_center()
                    .px(Theme::space(4))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Details"),
            )
            .child(
                div()
                    .p(Theme::space(4))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .when_some(ch, |d, ch| {
                        d.child(row("Channel", format!("# {}", ch.name)))
                            .child(row("Type", format!("{:?}", ch.kind)))
                            .child(row("Newest message", format!("#{}", ch.latest_seq.get())))
                            .child(row(
                                "Cached",
                                format!(
                                    "{} messages",
                                    self.list.as_ref().map_or(0, MessageList::len)
                                ),
                            ))
                    })
                    .child(row(
                        "Members",
                        "Member lists are not in the M0 protocol".into(),
                    )),
            )
    }

    fn render_banner(&self) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let c = t.colors;
        let text = if self.fixture {
            "Offline fixture: nothing is sent; new messages stay pending.".to_string()
        } else {
            match &self.connection {
                ConnectionState::Offline { .. } => {
                    "You're offline. Showing cached messages; sends will go out when reconnected."
                        .to_string()
                }
                ConnectionState::AuthExpired => {
                    "Your session expired. Run `yapp-cli login` and reopen YAPP.".to_string()
                }
                _ => return None,
            }
        };
        Some(
            div()
                .id("banner")
                .role(Role::Status)
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.surface_side)
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .text_color(c.ink_muted)
                .child(text),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let root = div()
            .key_context("Shell")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &ToggleSearch, window, cx| this.toggle_search(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextChannel, _, cx| this.step_channel(1, cx)))
            .on_action(cx.listener(|this, _: &PrevChannel, _, cx| this.step_channel(-1, cx)))
            .on_action(
                cx.listener(|this, a: &SwitchWorkspace, _, cx| this.switch_workspace(a.index, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| {
                this.inspector = !this.inspector;
                cx.notify();
            }))
            .size_full()
            .relative()
            .flex()
            .bg(c.surface_base)
            .text_color(c.ink)
            .font_family(".SystemUIFont")
            .text_size(px(t.size.body));

        let root = match &self.status {
            Status::Loading => root.child(centered(&t, "Opening cache…".into())),
            Status::SignedOut(server) => root.child(centered(
                &t,
                format!("Not signed in to {server}. Run `yapp-cli login`, then reopen YAPP."),
            )),
            Status::Error(e) => root.child(centered(&t, e.clone())),
            Status::Ready => {
                let wide = window.viewport_size().width >= px(INSPECTOR_MIN_WINDOW);
                let banner = self.render_banner();
                let header = self.render_header(cx);
                let body = self.render_body(cx);
                let composer = self.render_composer(window, cx);
                root.child(self.render_rail(cx))
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .id("main")
                            .role(Role::Main)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(header)
                            .children(banner)
                            .child(body)
                            .child(composer),
                    )
                    .when(self.inspector && wide, |d| d.child(self.render_inspector()))
            }
        };
        root.when_some(self.search.as_ref(), |d, (overlay, _)| {
            let mut scrim = c.ink;
            scrim.a = 0.18;
            d.child(
                div()
                    .id("search-scrim")
                    .absolute()
                    .inset_0()
                    .bg(scrim)
                    .flex()
                    .justify_center()
                    .pt(px(96.0))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.search = None;
                            this.focus_composer(window, cx);
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("search-panel")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(overlay.clone()),
                    ),
            )
        })
        .child(PaintProbe(self.probe.clone()))
    }
}

fn centered(t: &Theme, text: String) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(Theme::space(6))
        .text_size(px(t.size.body))
        .text_color(t.colors.ink_muted)
        .child(text)
}

/// Print a mark for a moment in the past (e.g. when a frame finished painting).
pub fn mark_at(name: &str, at: Instant) {
    let since_start = yapp_marks::since_process_start().saturating_sub(at.elapsed());
    println!("{}", yapp_marks::format_mark(name, since_start));
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
}

/// Call `f` with the paint time of the first frame painted after `after`, as seen at
/// the start of the next frame (frame callbacks run before that frame draws).
pub fn when_painted(
    window: &mut Window,
    probe: Rc<Cell<Option<Instant>>>,
    after: Instant,
    f: impl FnOnce(Instant, &mut Window, &mut App) + 'static,
) {
    window.on_next_frame(move |window, cx| match probe.get() {
        Some(at) if at > after => f(at, window, cx),
        _ => when_painted(window, probe, after, f),
    });
}
