//! A workspace's welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md; warmer
//! since slice 5 of docs/plans/2026-12-23-community-look.md): its icon, what it is, and what
//! to do first ([`things`]), in a sheet with a heading structure. Where rules wait for you,
//! they come first, and end with "I agree to the rules of …", a real button that says what it
//! agrees to; the composer stays closed until then, and in a call there you listen without
//! being heard. The sheet opens by itself once for someone new, if somebody wrote something on
//! it, and once per run while rules wait for you; and from the workspace's menu and the
//! palette at any time. Everything in it is plain text: no links, mentions or formatting.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::welcome::WelcomeDto;

use self::things::{Goes, Thing, heading_of, things};
use crate::avatar::{LookBanners, ProfileImages};
use crate::first_day::ways;
use crate::form;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell, modal_top};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::in_view::{follow, in_view};
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scroll_keys;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::way_back::{self, GoBack, back_button, out_of};
use crate::workspace_banner::{self, Room, WorkspaceBanner};
use crate::workspace_icon::{WorkspaceIcon, picture_of};

#[cfg(test)]
mod tests;
mod things;

/// The workspace's icon at the top, and the round place for a tick.
const ICON: f32 = 44.0;
const TICK: f32 = 18.0;

/// How wide the sheet is, and its line. A window lower than this has no room for a banner.
const WIDE: f32 = 480.0;
const LINE: f32 = 1.0;
const BANNER_FROM: f32 = 640.0;

/// The highest the words get, and what's around them in the sheet.
const WORDS_HIGH: f32 = 420.0;
const AROUND: f32 = 170.0;

/// What the sheet asks of the shell.
pub(crate) enum WelcomeEvent {
    Close,
    /// Open this suggested channel (the sheet closes).
    OpenChannel(ChannelId),
    /// You agreed to the rules: the composer opens.
    Agreed,
    /// Start a voice room in this community (the sheet closes).
    StartRoom,
    /// Open the search (the sheet closes).
    Search,
}

/// Who opened the sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenedBy {
    You,
    /// It waited for someone new. It goes again if there's nothing on it for them.
    Itself,
}

pub(crate) struct WelcomeSheet {
    opened_by: OpenedBy,
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    workspace_name: String,
    /// Its voice rooms, for how to talk there.
    rooms: Vec<ways::Room>,
    page: Remote<WelcomeDto>,
    /// You agreed to the rules while this was open.
    agreed_now: bool,
    /// You're reading the rules again, from the things to do.
    reading: bool,
    busy: bool,
    error: Option<String>,
    /// The icon's picture.
    images: ProfileImages,
    banners: LookBanners,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<WelcomeEvent> for WelcomeSheet {}

impl Focusable for WelcomeSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WelcomeSheet {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        (workspace, workspace_name): (WorkspaceId, String),
        opened_by: OpenedBy,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut sheet = WelcomeSheet {
            opened_by,
            theme,
            rt,
            client,
            workspace,
            workspace_name,
            rooms: Vec::new(),
            page: Remote::Loading,
            agreed_now: false,
            reading: false,
            busy: false,
            error: None,
            images: ProfileImages::default(),
            banners: LookBanners::default(),
            scroll: ScrollHandle::default(),
            focus: cx.focus_handle(),
            _task: None,
        };
        cx.on_release(|sheet, cx| sheet.banners.let_go(cx)).detach();
        sheet.load(cx);
        sheet
    }

    fn with_rooms(mut self, rooms: Vec<ways::Room>) -> Self {
        self.rooms = rooms;
        self
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move { client.welcome(ws).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let page = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.page = page;
                if let Some(page) = this.page.loaded() {
                    this.tell_its_seen();
                    if this.opened_by == OpenedBy::Itself && is_empty(page) {
                        cx.emit(WelcomeEvent::Close);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Someone new has it before them now, so it doesn't open by itself again. If the server
    /// can't be told, it opens once more another time.
    fn tell_its_seen(&self) {
        let (client, ws) = (self.client.clone(), self.workspace);
        if !client.welcome_waits(ws) {
            return;
        }
        self.rt.spawn(async move {
            if let Err(e) = client.welcome_seen(ws).await {
                log::warn!("a welcome page will open once more: {e}");
            }
        });
    }

    /// Agree to the version shown, then go on to what to do first. If it changed meanwhile,
    /// the server says so: the page is read again, with what it said.
    fn agree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Remote::Loaded(page) = &self.page else {
            return;
        };
        if self.busy {
            return;
        }
        let (client, ws, version) = (self.client.clone(), self.workspace, page.rules_version);
        let job = self
            .rt
            .spawn(async move { client.accept_rules(ws, version).await });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match Remote::from_result(result) {
                    Remote::Loaded(()) => this.agreed(window, cx),
                    // Most likely the rules changed meanwhile: show what's current.
                    Remote::Failed(why) => {
                        this.error = Some(why);
                        this.page = Remote::Loading;
                        this.load(cx);
                    }
                    Remote::Loading => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn agreed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(WelcomeEvent::Agreed);
        let Remote::Loaded(page) = &mut self.page else {
            return;
        };
        page.must_accept = false;
        page.accepted_version = page.rules_version;
        self.agreed_now = true;
        match page.suggested.is_empty() {
            true => cx.emit(WelcomeEvent::Close),
            false => self.turned(window, cx),
        }
    }

    /// Read the rules again, or go back from them.
    fn read_rules(&mut self, reading: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = reading;
        self.turned(window, cx);
    }

    /// Something else is shown now: from its top, and the button that led to it is gone.
    fn turned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll.set_offset(Default::default());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.reading {
            true => self.read_rules(false, window, cx),
            false => cx.propagate(),
        }
    }

    #[cfg(test)]
    pub(crate) fn pretend_page(&mut self, page: WelcomeDto, cx: &mut Context<Self>) {
        self._task = None;
        self.page = Remote::Loaded(page);
        cx.notify();
    }
}

/// "I agree to the rules of {workspace}": the button's words and its name.
pub(crate) fn agree_label(workspace: &str) -> String {
    format!("I agree to the rules of {workspace}")
}

/// Whether the rules are what's shown: they come first while they wait for you, and are all
/// there is where nothing is suggested.
fn shows_rules(page: &WelcomeDto, reading: bool) -> bool {
    !page.rules.is_empty() && (page.must_accept || reading || page.suggested.is_empty())
}

/// Whether there's nothing on it for you.
fn is_empty(page: &WelcomeDto) -> bool {
    page.description.is_empty() && page.rules.is_empty() && page.suggested.is_empty()
}

/// When the rules last changed, as "Updated 18 Dec".
fn updated(page: &WelcomeDto) -> Option<String> {
    let at = crate::local_time::wall_clock(page.rules_changed_at?);
    let day = at
        .format(time::macros::format_description!(
            "[day padding:none] [month repr:short]"
        ))
        .ok()?;
    Some(format!("Updated {day}"))
}

/// A heading of `level` (1 for the page's title, 2 for its parts).
fn heading(id: &'static str, text: impl Into<SharedString>, level: usize, t: &Theme) -> AnyElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(level)
        .aria_label(text.clone())
        .text_color(t.colors.text)
        .font_weight(FontWeight::SEMIBOLD)
        .when(level == 1, |d| d.text_size(px(t.size.title)))
        .child(text)
        .into_any_element()
}

/// Plain text, one paragraph per line.
fn paragraphs(id: &'static str, text: &str, t: &Theme) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .text_color(t.colors.text)
        .children(text.lines().enumerate().map(|(ix, line)| {
            let says = (!line.trim().is_empty())
                .then(|| (note(line.to_owned(), t).id((id, ix))).text_color(t.colors.text));
            div().min_h(px(t.size.small)).children(says)
        }))
        .into_any_element()
}

/// The rules, and when they last changed. While you're `reading` them, the top has said already
/// what this is.
fn render_rules(page: &WelcomeDto, reading: bool, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(2))
        .when(!reading, |d| {
            d.child(heading("welcome-rules", "Rules", 2, t))
        })
        .child(paragraphs("welcome-rules-text", &page.rules, t))
        .children(updated(page).map(|updated| note(updated, t).text_size(px(t.size.caption))))
}

impl WelcomeSheet {
    /// The workspace's icon as you see it.
    fn icon(&mut self, cx: &mut Context<Self>) -> WorkspaceIcon {
        let look = self.client.look_for_you(self.workspace);
        let picture = picture_of(&look).and_then(|id| {
            let (client, rt) = (self.client.clone(), self.rt.clone());
            (self.images).picture(id, ICON, &client, &rt, cx, |sheet| &mut sheet.images)
        });
        WorkspaceIcon::of(self.workspace, &self.workspace_name, &look, picture)
    }

    /// What's under its name in the channel list too, across the top of the sheet, if there's
    /// room; nothing is written on it.
    fn banner(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let low = f32::from(window.viewport_size().height) < BANNER_FROM;
        if low || self.reading {
            return None;
        }
        let look = self.client.look_for_you(self.workspace);
        let width = WIDE - 2.0 * LINE;
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let picture = self.banners.show(
            workspace_banner::picture_of(&look),
            (width, workspace_banner::height(width)),
            window.scale_factor(),
            (&client, &rt),
            cx,
            |sheet| &mut sheet.banners,
        );
        let banner = WorkspaceBanner::of(&look, picture)?;
        let icon = WorkspaceIcon::of(self.workspace, &self.workspace_name, &look, None);
        let t = self.theme;
        let room = Room {
            width,
            corner: t.radius.md - LINE,
            into: t.colors.bg,
        };
        Some(
            (banner.render(&icon, room))
                .mx(-Theme::space(5))
                .mt(-Theme::space(5)),
        )
    }

    /// The icon and the title, or the way back from the rules.
    fn render_top(&mut self, title: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if self.reading {
            let key = crate::keys::BACK.here(cx);
            let back = back_button("welcome-back", "Welcome", Some(key), &t);
            let go = cx.listener(|this, _, window, cx| this.read_rules(false, window, cx));
            return div()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .text_size(px(t.size.title))
                .child(out_of(back, "Welcome", go, &t))
                .child(way_back::inside(&t))
                .child(heading("welcome-title", "The rules", 1, &t))
                .into_any_element();
        }
        let icon = self.icon(cx);
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(icon.render(ICON))
            .child(div().flex_1().min_w_0().child(heading(
                "welcome-title",
                title.to_owned(),
                1,
                &t,
            )))
            .into_any_element()
    }

    /// What's under the title: what it is, then the rules or what to do first.
    fn render_page(&self, page: &WelcomeDto, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let mut parts = Vec::new();
        if !page.description.is_empty() && !self.reading {
            parts.push(paragraphs("welcome-description", &page.description, &t));
        }
        if shows_rules(page, self.reading) {
            parts.push(render_rules(page, self.reading, &t).into_any_element());
            if !page.must_accept && !self.reading {
                parts.extend(self.render_new_to_yapp(cx));
            }
            return parts;
        }
        let things = things(page, self.agreed_now);
        if !things.is_empty() {
            let title = heading_of(&things);
            parts.push(heading("welcome-start", title.clone(), 2, &t));
            let rows = things.iter().enumerate();
            let rows = rows.map(|(i, thing)| self.render_thing(i, thing, cx));
            parts.push(
                div()
                    .id("welcome-things")
                    .role(Role::List)
                    .aria_label(title)
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(rows)
                    .into_any_element(),
            );
        }
        parts.extend(self.render_new_to_yapp(cx));
        parts
    }

    /// At the end: how to talk here, and how to find your way in YAPP.
    fn render_new_to_yapp(&self, cx: &mut Context<Self>) -> [AnyElement; 2] {
        const TITLE: &str = "New to YAPP?";
        let t = self.theme;
        let talk = ways::talk(&self.client, self.workspace, &self.rooms).map(|talk| {
            let button = talk.button(&t).on_click(cx.listener({
                let room = talk.room();
                move |_, _, _, cx| {
                    cx.emit(room.map_or(WelcomeEvent::StartRoom, WelcomeEvent::OpenChannel))
                }
            }));
            talk.line(button, &t)
        });
        let search = ways::search_button(&t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::Search)));
        let lines = div()
            .id("welcome-new-to-yapp")
            .role(Role::List)
            .aria_label(TITLE)
            .children(talk)
            .child(ways::find_your_way(search, &t));
        [
            heading("welcome-new", TITLE, 2, &t),
            lines.into_any_element(),
        ]
    }

    /// One thing to do: whether you have, what and where, and the way there.
    fn render_thing(&self, i: usize, thing: &Thing, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let tick = div()
            .flex_none()
            .size(px(TICK))
            .rounded_full()
            .border_1()
            .flex()
            .items_center()
            .justify_center();
        let tick = match thing.done {
            true => tick
                .bg(c.act)
                .border_color(c.act)
                .child(icon(Icon::Check, 11.0, c.on_act)),
            false => tick.border_color(c.muted),
        };
        let (words, goes) = (thing.goes.words(), thing.goes.clone());
        let go = button::secondary_button(("welcome-go", i), words, &t)
            .aria_label(goes.spoken())
            .debug_selector(|| format!("welcome-go-{i}"))
            .flex_none()
            .on_click(cx.listener(move |this, _, window, cx| match &goes {
                Goes::ToRules => this.read_rules(true, window, cx),
                Goes::To { channel, .. } => cx.emit(WelcomeEvent::OpenChannel(*channel)),
            }));
        let row = div()
            .id(("welcome-thing", i))
            .role(Role::ListItem)
            .aria_label(thing.spoken())
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(tick)
            .child(div().flex_1().min_w_0().child(thing.what.clone()).when(
                !thing.about.is_empty(),
                |d| {
                    d.child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(thing.about.clone()),
                    )
                },
            ))
            .child(go);
        in_view(("welcome-thing-part", i), row).into_any_element()
    }
}

impl Render for WelcomeSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title = format!("Welcome to {}", self.workspace_name);
        let banner = self.banner(window, cx);
        let top = self.render_top(&title, cx);
        let body: Vec<AnyElement> = match &self.page {
            Remote::Loading => vec![
                div()
                    .text_color(c.muted)
                    .child("Loading…")
                    .into_any_element(),
            ],
            Remote::Failed(why) => vec![problem(why.clone(), &t).into_any_element()],
            Remote::Loaded(page) => self.render_page(page, cx),
        };
        let must_accept = matches!(&self.page, Remote::Loaded(p) if p.must_accept);
        let agreed = matches!(&self.page, Remote::Loaded(p) if things::agreed(p)
            && shows_rules(p, self.reading));
        let agree = agree_label(&self.workspace_name);
        // In a low window the words scroll: the title and the buttons stay in view.
        let over = banner
            .as_ref()
            .map_or(0.0, |_| workspace_banner::height(WIDE));
        let room = window.viewport_size().height - modal_top(window) - px(AROUND + over);
        let sheet = form::trap_focus(div().id("welcome-page"), &self.focus);
        scroll_keys::scrolls(sheet, &self.scroll)
            .key_context(format!("{} {}", form::KEY_CONTEXT, scroll_keys::KEY_CONTEXT).as_str())
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .debug_selector(|| "welcome-page".into())
            .role(Role::Dialog)
            .aria_label(SharedString::from(title))
            .w(px(WIDE))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .children(banner)
            .child(top)
            .child(
                div()
                    .on_children_prepainted(follow(&self.scroll))
                    .id("welcome-body")
                    .debug_selector(|| "welcome-body".into())
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .max_h(room.clamp(px(80.0), px(WORDS_HIGH)))
                    .children(body)
                    .scrolls_with(&self.scroll, &t),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .when(agreed, |d| {
                        d.child(note("You agreed to these rules.", &t).flex_1())
                    })
                    .child(
                        button::secondary_button(
                            "welcome-close",
                            if must_accept { "Not now" } else { "Close" },
                            &t,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::Close))),
                    )
                    .when(must_accept, |d| {
                        d.child(
                            button::primary_button("welcome-agree", agree, !self.busy, &t)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.agree(window, cx)),
                                ),
                        )
                    }),
            )
    }
}

/// Why something is closed to you while rules wait: `to` is what agreeing opens.
pub(crate) fn rules_line(workspace: &str, to: &str) -> String {
    format!("Agree to the rules of {workspace} to {to}.")
}

/// The button that opens the rules, wherever they hold you back.
const READ_THE_RULES: &str = "Read the rules";

/// Under the voice bar's lines: why you aren't heard, and the way to the rules (`read`).
fn call_rules_note(
    workspace: &str,
    t: &Theme,
    read: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let c = t.colors;
    div()
        .id("call-rules-note")
        .role(Role::Group)
        .aria_label("Rules to agree to")
        .flex()
        .flex_wrap()
        .gap(Theme::space(2))
        .pt(px(2.0))
        .text_size(px(t.size.caption))
        .child(note(rules_line(workspace, "speak"), t).text_color(c.warning))
        .child(form::link("call-read-the-rules", READ_THE_RULES, c.accent_text, t).on_click(read))
        .into_any_element()
}

/// Which workspaces' welcome pages opened by themselves this run.
#[derive(Default)]
pub(crate) struct ShownThisRun(HashSet<WorkspaceId>);

impl ShownThisRun {
    /// You're in `workspaces` now: one you left starts anew if you come back.
    pub(crate) fn keep_only(&mut self, workspaces: &[WorkspaceView]) {
        self.0.retain(|id| workspaces.iter().any(|w| w.id == *id));
    }
}

impl Shell {
    /// The open workspace, its id and name.
    fn open_workspace(&self) -> Option<(WorkspaceId, String)> {
        self.workspaces
            .get(self.ws_ix)
            .map(|w| (w.id, w.name.clone()))
    }

    /// Whether the open channel's workspace has rules waiting for you.
    pub(crate) fn rules_wait_here(&self) -> bool {
        self.channel
            .and_then(|ch| self.workspace_of(ch))
            .is_some_and(|ws| self.client.rules_pending(ws))
    }

    /// The welcome page of the open workspace (its menu, the Welcome page, the palette, the composer).
    pub(crate) fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ws, name)) = self.open_workspace() {
            self.open_welcome_of(ws, name, OpenedBy::You, window, cx);
        }
    }

    /// The welcome page of the workspace at `ix`.
    pub(crate) fn open_welcome_in(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspaces.get(ix) {
            self.open_welcome_of(ws.id, ws.name.clone(), OpenedBy::You, window, cx);
        }
    }

    fn open_welcome_of(
        &mut self,
        ws: WorkspaceId,
        name: String,
        opened_by: OpenedBy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let its = self.workspaces.iter().find(|w| w.id == ws);
        let rooms = its.map(ways::rooms_of).unwrap_or_default();
        let sheet = cx.new(|cx| {
            WelcomeSheet::new(rt, client, theme, (ws, name), opened_by, cx).with_rooms(rooms)
        });
        let sub = cx.subscribe_in(
            &sheet,
            window,
            move |this, _, event: &WelcomeEvent, window, cx| match event {
                WelcomeEvent::StartRoom => {
                    this.close_modal(window, cx);
                    if let Some(ix) = this.workspaces.iter().position(|w| w.id == ws) {
                        this.switch_workspace(ix, cx);
                        this.start_room(false, window, cx);
                    }
                }
                WelcomeEvent::Search => {
                    this.close_modal(window, cx);
                    this.toggle_search(window, cx);
                }
                WelcomeEvent::Close => this.close_modal(window, cx),
                WelcomeEvent::Agreed => cx.notify(),
                WelcomeEvent::OpenChannel(channel) => {
                    this.close_modal(window, cx);
                    this.select_channel(*channel, cx);
                }
            },
        );
        self.open_modal(ModalKind::Welcome, sheet, sub, window, cx);
    }

    /// While drawing: open the welcome page that's due, if there is one.
    pub(crate) fn welcome_when_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.welcome_due().is_none() {
            return;
        }
        cx.defer_in(window, |this, window, cx| {
            // Something may have come before it since.
            if let Some((ws, name)) = this.welcome_due() {
                this.welcome_shown.0.insert(ws);
                this.open_welcome_of(ws, name, OpenedBy::Itself, window, cx);
            }
        });
    }

    /// The open channel's workspace, if you're new there or its rules wait for you, and its
    /// page hasn't opened by itself this run. Not while anything else asks for an answer, nor
    /// over a conversation or a page of your own.
    fn welcome_due(&self) -> Option<(WorkspaceId, String)> {
        if self.window_covered() || !self.client.server_has_welcome() {
            return None;
        }
        let ws = self.channel.and_then(|ch| self.workspace_of(ch))?;
        let waits = self.client.welcome_waits(ws) || self.client.rules_pending(ws);
        if !waits || self.welcome_shown.0.contains(&ws) {
            return None;
        }
        let here = self.workspaces.iter().find(|w| w.id == ws)?;
        Some((ws, here.name.clone()))
    }

    /// In place of the composer while rules wait for you: what to do, and the way there.
    pub(crate) fn render_rules_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.rules_wait_here() {
            return None;
        }
        let (_, name) = self.open_workspace()?;
        let t = self.theme;
        Some(
            div()
                .id("rules-note")
                .role(Role::Group)
                .aria_label("Rules to agree to")
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .px(Theme::space(4))
                .py(Theme::space(3))
                .border_t_1()
                .border_color(t.colors.line)
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(note(rules_line(&name, "post"), &t).flex_1().min_w_0())
                .child(
                    button::primary_button("read-the-rules", READ_THE_RULES, true, &t)
                        .on_click(cx.listener(|this, _, window, cx| this.open_welcome(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Why you can't speak in `call`, if it's that rules wait for you there.
    pub(crate) fn rules_before_speaking(&self, call: ChannelId) -> Option<String> {
        let ws = self.workspace_of(call)?;
        let name = &self.workspaces.iter().find(|w| w.id == ws)?.name;
        (self.client.rules_pending(ws)).then(|| rules_line(name, "speak"))
    }

    /// In the voice bar while rules wait for you in the workspace of the call you're in:
    /// why you're muted, and the way there, whichever workspace is open.
    pub(crate) fn render_call_rules_note(
        &self,
        call: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ws = self.workspace_of(call)?;
        if !self.client.rules_pending(ws) {
            return None;
        }
        let name = self.workspaces.iter().find(|w| w.id == ws)?.name.clone();
        let of = name.clone();
        let read = cx.listener(move |this, _, window, cx| {
            this.open_welcome_of(ws, of.clone(), OpenedBy::You, window, cx);
        });
        Some(call_rules_note(&name, &self.theme, read))
    }
}
