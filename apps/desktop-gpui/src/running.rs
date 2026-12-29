//! The page that runs a workspace: a list on the left, as Settings has, with what your
//! switches open there and nothing else ([`pages`]). Someone with none has the people
//! here, and what's anyone's to do with them.
//!
//! What a person's menu offers is in `person`: right-click their row, or its ⋯ button.
//! Removing, banning, blocking, leaving, revoking a link and deleting an emoji ask first,
//! in the confirm dialog the shell shows (#143). Apps' bots are listed apart, after the
//! people, with no status and no role or remove buttons: an app is managed on Apps.

use std::collections::HashMap;
use std::future::Future;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    Role as AriaRole, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Task,
    Window, div, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::cache::RememberedPeople;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{
    ChannelId, Level, Power, ProfileColour, Role, Standing, Status, UserId, WorkspaceId,
};
use yapp_protocol::http::{AuditLogResponse, BanDto, InviteDto, MemberDto, UserDto};
use yapp_protocol::reports::ReportGroupDto;
use yapp_protocol::roles::RoleDto;

use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::confirm::{Ask, Confirmation, asks};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::keeping_out::known::{KeptOutHere, Term};
use crate::message_list::now_ms;
use crate::paged::find::Findable as _;
use crate::paged::{self, Frame, Paged, SaveChanges, Shown, Tab as _, TabGroup};
use crate::person_roles::{PersonRoles, lowered_line};
use crate::remote::Remote;
use crate::role_look::{self, RoleLook, held, held_when_seen};
use crate::status;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::{IconButton, danger_icon_button};
use crate::ui::in_view::in_view;
use crate::ui::problem::{outcome, problem};
use crate::ui::section_label::section_label;
use crate::ui::waiting::waiting;
use crate::workspace_apps::WorkspaceApps;

/// Said when the channel a link was to open in is gone.
const LANDING_GONE: &str =
    "The channel the link was to open in is gone. Pick another, or leave the app's default.";

pub(crate) mod apps;
mod channels;
mod emoji;
mod event_settings;
mod game_settings;
mod github;
mod invite_form;
pub(crate) mod look;
mod moderation;
pub(crate) mod pages;
mod peace;
mod people;
mod person;
mod reports;
pub(crate) mod roles;
mod roles_of;
mod room_settings;
mod saved_on_press;
mod setup;
mod sounds;
pub(crate) mod standing;
#[cfg(test)]
pub(crate) mod tests;
mod webhooks;
mod welcome_editor;

pub(crate) use pages::RunPage;

/// Which workspace, and where in it to begin.
#[derive(Clone)]
pub struct RunTarget {
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    /// Where you stand there.
    pub standing: Standing,
    /// The open channel, when it is private: its people can be managed too.
    pub private_channel: Option<(ChannelId, String)>,
    /// The channel the next invite link opens in, picked already ("Invite people" in a
    /// channel's menu); a public text channel.
    pub landing: Option<ChannelId>,
    /// The channel open behind the page, as it's said, if you may keep people out of it:
    /// someone kept out of it can be let back in from here.
    pub open_channel: Option<(ChannelId, String)>,
    /// The page to begin on; People if it isn't yours to see.
    pub page: RunPage,
}

pub enum RunEvent {
    Dismiss,
    /// You left the workspace or the channel.
    Left,
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
    /// Show this one-to-one conversation (Message, from a person's menu).
    OpenDirect(ChannelId),
    /// Open their profile card in this workspace, at this point in the window (from a
    /// person's menu).
    ViewProfile(WorkspaceId, UserDto, gpui::Point<gpui::Pixels>),
    /// Open the report sheet for this (Report…, from a person's menu).
    Report(crate::report_sheet::ReportSubject),
    /// Show this workspace's welcome page (beta slice 6).
    OpenWelcome(WorkspaceId),
    /// Call them (from a person's menu).
    Call(UserDto),
    /// Do this about a friendship with them (from a person's menu).
    Friend(crate::friends::FriendAction, yapp_protocol::http::UserDto),
    /// See the app as someone with only this role would (Roles).
    TryOut(crate::trying_out::Trial),
    /// An app was added to the workspace, removed or changed (Apps).
    AppsChanged,
    /// Go to this panel in this channel (Apps).
    OpenPanel(ChannelId, yapp_client_core::panels::PanelKey),
    /// Open the editor of this channel.
    EditChannel(ChannelId),
    /// Make a channel here.
    NewChannel(WorkspaceId),
    /// Let them back into this channel.
    LetBackIn(UserDto, (ChannelId, String)),
    /// Ask how long they're kept out of it from now on. The term is what holds now.
    KeepOutFor(UserDto, (ChannelId, String), Term),
}

impl EventEmitter<RunEvent> for RunPanel {}

/// What follows a successful action.
enum After {
    Reload,
    /// Nothing to fetch: what changed is read while rendering.
    Stay,
    Left,
}

pub struct RunPanel {
    /// The window: which page is shown, and the field that finds one.
    frame: Frame<RunPage>,
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    me: UserId,
    target: RunTarget,
    /// Counts the times everything here was asked for ([`Self::load`]), so an older answer
    /// never replaces a newer one. Those below that end in `asks` count what's also asked for
    /// by itself, likewise.
    loads: u64,
    members: Remote<Vec<MemberDto>>,
    /// Who was here when this was last open, to show until `members` are: nothing is done to
    /// anyone from it.
    seen: Option<SeenPeople>,
    /// Why the list couldn't be asked for again, while the one from before shows.
    not_refreshed: Option<String>,
    channel_members: Option<Remote<Vec<UserDto>>>,
    channel_asks: u64,
    people_asks: u64,
    /// The workspace's roles, on a server that has custom ones.
    roles: Vec<RoleDto>,
    /// Each one's roles as their row shows them, worked out as they arrive.
    looks: HashMap<UserId, Vec<RoleLook>>,
    /// What people are looked for by.
    finding: people::Finding,
    /// Whose roles are being set, in a card of its own.
    roles_of: Option<gpui::Entity<PersonRoles>>,
    /// Open join links, for those who invite people.
    invites: Option<Remote<Vec<InviteDto>>>,
    /// What happened to the last link made or revoked.
    invite_note: Option<Result<String, String>>,
    /// What the next link will be.
    invite_form: invite_form::InviteForm,
    /// Where the next link opens: "the app's default", then each choice.
    landing_picker: gpui::Entity<Dropdown>,
    landing_choices: Vec<(ChannelId, String)>,
    /// Who is banned, for those who may ban; the moderation log and which of it is
    /// shown, for those who may read it.
    bans: Option<Remote<Vec<BanDto>>>,
    log: Option<Remote<AuditLogResponse>>,
    log_kinds: moderation::LogKinds,
    log_asks: u64,
    /// The open reports shown to you, for those who work them.
    reports: Option<Remote<Vec<ReportGroupDto>>>,
    /// Bans, the log and reports together.
    moderation_asks: u64,
    /// Time-outs, the lockdown, held messages and the word filter (beta slice 5b).
    peace: peace::PeaceState,
    /// The workspace's custom emoji, for the owner and admins.
    emoji: Option<Remote<Vec<emoji::Listed>>>,
    /// The name for the next emoji added.
    emoji_name: gpui::Entity<TextInput>,
    /// The welcome page's editor, for those who manage the workspace.
    welcome_editor: Option<gpui::Entity<welcome_editor::WelcomeEditor>>,
    /// Who may make temporary voice rooms, for owners and admins.
    room_settings: Option<gpui::Entity<room_settings::RoomSettings>>,
    event_settings: Option<gpui::Entity<event_settings::EventSettings>>,
    game_settings: Option<gpui::Entity<game_settings::GameSettings>>,
    /// The pages that are views of their own.
    setup: setup::Setup,
    tz: TimeZone,
    busy: bool,
    error: Option<String>,
    images: ProfileImages,
    /// Which of the bots are YAPP's own.
    apps: WorkspaceApps,
    /// Who is kept out of the channel behind the page.
    kept_out: KeptOutHere,
    /// The person menu (#144): whose it is, where it opened, its highlight and keys.
    person_menu: crate::ui::menu::ContextMenu<MemberDto>,
    _tasks: Vec<Task<()>>,
}

/// A person's picture in a row, in points.
const ROW_AVATAR: f32 = crate::ui::avatar::AvatarSize::Message.px();
/// Roles shown in a row before the rest is counted.
const ROW_ROLES: usize = 3;
/// The place of the people when none were ever seen here.
const PEOPLE_PLACE: (f32, f32) = (420.0, 160.0);

/// People as they were last seen, and their roles to draw.
struct SeenPeople {
    members: Vec<MemberDto>,
    looks: HashMap<UserId, Vec<RoleLook>>,
}

impl SeenPeople {
    fn of(people: RememberedPeople) -> SeenPeople {
        let RememberedPeople { members, roles } = people;
        let looks = |m: &MemberDto| (m.user.id, held_when_seen(m, &roles));
        SeenPeople {
            looks: members.iter().map(looks).collect(),
            members,
        }
    }
}

/// Everyone in `workspace`, and its roles; without those the built-in ones show as they
/// always did.
async fn people_and_roles(
    client: ClientHandle,
    workspace: WorkspaceId,
) -> (Result<Vec<MemberDto>, ClientError>, Vec<RoleDto>) {
    let members = client.members(workspace).await;
    let roles = match client.server_has_roles() {
        true => client.roles(workspace).await.unwrap_or_else(|e| {
            log::warn!("loading the workspace's roles: {e}");
            Vec::new()
        }),
        false => Vec::new(),
    };
    (members, roles)
}

impl RunPanel {
    /// Start fetching the pictures of everyone listed, so rows can show them.
    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let mut ids: Vec<_> = Vec::new();
        let seen = self.seen.as_ref().map(|seen| &seen.members);
        if let Some(list) = self.members.loaded().or(seen) {
            ids.extend(list.iter().filter_map(|m| m.user.avatar));
        }
        if let Some(Remote::Loaded(list)) = &self.channel_members {
            ids.extend(list.iter().filter_map(|u| u.avatar));
        }
        if let Some(Remote::Loaded(list)) = &self.bans {
            ids.extend(list.iter().filter_map(|b| b.user.avatar));
        }
        for id in ids {
            self.images
                .picture(id, ROW_AVATAR, &self.client, &self.rt, cx, |p| {
                    &mut p.images
                });
        }
    }

    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        target: RunTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = crate::shell::input_colors(&theme);
        let emoji_name = cx.new(|cx| TextInput::new("Name, like party_parrot", colors, cx));
        let landing_picker = cx.new(|cx| Dropdown::new("invite-landing", "Opens in", theme, cx));
        cx.subscribe(
            &landing_picker,
            |this: &mut Self, _, Picked(i): &Picked, cx| {
                let landing = i
                    .checked_sub(1)
                    .and_then(|i| this.landing_choices.get(i))
                    .map(|(id, _)| *id);
                this.invite_form.set_landing(landing);
                cx.notify();
            },
        )
        .detach();
        let peace = peace::PeaceState::new(colors, cx);
        let finding = people::Finding::new(colors, theme, cx);
        let seen = client
            .remembered_people(target.workspace)
            .map(SeenPeople::of);
        let mut panel = RunPanel {
            frame: Frame::new::<Self>(RunPage::People, &theme, window, cx),
            theme,
            rt,
            me: client.user_id(),
            client,
            channel_members: target.private_channel.as_ref().map(|_| Remote::Loading),
            channel_asks: 0,
            people_asks: 0,
            invites: None,
            invite_note: None,
            invite_form: {
                let mut form = invite_form::InviteForm::new(target.standing.level());
                form.set_landing(target.landing);
                form
            },
            landing_picker,
            landing_choices: Vec::new(),
            bans: None,
            log: None,
            log_kinds: moderation::LogKinds::default(),
            log_asks: 0,
            reports: None,
            moderation_asks: 0,
            peace,
            emoji: None,
            emoji_name,
            welcome_editor: None,
            room_settings: None,
            event_settings: None,
            game_settings: None,
            setup: setup::Setup::default(),
            tz: TimeZone::system(),
            target,
            loads: 0,
            members: Remote::Loading,
            seen,
            not_refreshed: None,
            roles: Vec::new(),
            looks: HashMap::new(),
            finding,
            roles_of: None,
            busy: false,
            error: None,
            images: ProfileImages::default(),
            apps: WorkspaceApps::default(),
            kept_out: KeptOutHere::default(),
            person_menu: crate::ui::menu::ContextMenu::new(cx),
            _tasks: Vec::new(),
        };
        panel.offer_what_you_may(cx);
        panel.load(cx);
        let first = panel.target.page;
        if panel.offers(first, cx) {
            panel.select_tab(first, cx);
        }
        panel
    }

    /// Draw in `theme` from now on: the appearance changed while it's open.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = crate::shell::input_colors(&theme);
        self.frame.finder.set_theme(&theme, cx);
        self.emoji_name.update(cx, |i, cx| i.set_colors(colors, cx));
        self.landing_picker
            .update(cx, |d, cx| d.set_theme(theme, cx));
        self.peace.set_colors(colors, cx);
        self.finding.set_look(colors, theme, cx);
        if let Some(editor) = &self.welcome_editor {
            editor.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        if let Some(rooms) = &self.room_settings {
            rooms.update(cx, |r, cx| r.set_theme(theme, cx));
        }
        if let Some(events) = &self.event_settings {
            events.update(cx, |e, cx| e.set_theme(theme, cx));
        }
        if let Some(games) = &self.game_settings {
            games.update(cx, |g, cx| g.set_theme(theme, cx));
        }
        if let Some(roles) = &self.roles_of {
            roles.update(cx, |r, cx| r.set_theme(theme, cx));
        }
        self.retheme_setup(theme, cx);
        cx.notify();
    }

    /// Connected: only now is it known what the server has, and what changed meanwhile.
    pub fn connected(&mut self, cx: &mut Context<Self>) {
        self.offer_what_you_may(cx);
        self.load(cx);
        if let Some(page) = &self.setup.look {
            page.update(cx, |page, cx| page.reload(cx));
        }
        self.sounds_changed(cx);
        cx.notify();
    }

    /// Someone came to give the workspace's icon a picture.
    pub(crate) fn add_icon_picture(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(page) = &self.setup.look {
            page.update(cx, |page, cx| page.add_picture(window, cx));
        }
    }

    /// Shown again after being put aside, as it was left. Nothing reached it meanwhile.
    pub fn came_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.frame.page, cx);
        self.follow_standing(cx);
        self.connected(cx);
        if let Some(page) = &self.setup.roles {
            page.update(cx, |page, cx| page.reload(cx));
        }
    }

    pub(crate) fn workspace(&self) -> WorkspaceId {
        self.target.workspace
    }

    /// The channel open behind the page now ([`RunTarget::open_channel`]).
    pub(crate) fn set_open_channel(&mut self, open: Option<(ChannelId, String)>) {
        self.target.open_channel = open;
    }

    pub(crate) fn workspace_name(&self) -> &str {
        &self.target.workspace_name
    }

    /// Where you stood there when it was last told.
    pub(crate) fn standing(&self) -> Standing {
        self.target.standing
    }

    /// Whether it's open for `workspace`, and for that private channel and landing if any are
    /// asked for.
    pub(crate) fn is_for(
        &self,
        workspace: WorkspaceId,
        private_channel: Option<&(ChannelId, String)>,
        landing: Option<ChannelId>,
    ) -> bool {
        let private = self.target.private_channel.as_ref().map(|(id, _)| *id);
        self.target.workspace == workspace
            && private_channel.is_none_or(|(id, _)| private == Some(*id))
            && landing.is_none_or(|landing| self.target.landing == Some(landing))
    }

    /// Turn to `page`, or to People if that isn't yours to see.
    pub(crate) fn turn_to(&mut self, page: RunPage, cx: &mut Context<Self>) {
        let page = match self.offers(page, cx) {
            true => page,
            false => RunPage::People,
        };
        self.go_to(page, cx);
    }

    /// Whether what's called `name` ([`pages`]) is here for you.
    fn has(&self, name: &str) -> bool {
        self.frame.tab.has(name, self.target.standing, &self.client)
    }

    /// Channels were added, renamed or removed, or where you stand changed: offer what's
    /// there now, and yours to do.
    pub fn channels_changed(&mut self, cx: &mut Context<Self>) {
        self.follow_standing(cx);
        self.refresh_people(cx);
        self.refresh_channel_members(cx);
        if self.target.standing.may(Power::ManageInvites) {
            self.refresh_landing_choices(cx);
            cx.notify();
        }
    }

    /// Someone may have come or gone: ask again who is here, with those from before shown
    /// until then.
    fn refresh_people(&mut self, cx: &mut Context<Self>) {
        self.people_asks += 1;
        let this_ask = self.people_asks;
        let job = (self.rt).spawn(people_and_roles(self.client.clone(), self.target.workspace));
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (members, roles) = match job.await {
                Ok((members, roles)) => (Remote::from_result(Ok(members)), roles),
                Err(e) => (Remote::Failed(e.to_string()), Vec::new()),
            };
            let _ = this.update(cx, |this, cx| {
                this.people_answered(this_ask, members, roles, cx)
            });
        }));
    }

    /// The answer to `ask`: nothing if something newer was asked, or if it failed and those
    /// from before are here.
    fn people_answered(
        &mut self,
        ask: u64,
        members: Remote<Vec<MemberDto>>,
        roles: Vec<RoleDto>,
        cx: &mut Context<Self>,
    ) {
        if ask == self.people_asks {
            self.people_arrived(members, roles, cx);
            cx.notify();
        }
    }

    /// Who is in the private channel may have changed: ask again, with those from before
    /// shown until then.
    fn refresh_channel_members(&mut self, cx: &mut Context<Self>) {
        let Some((channel, _)) = self.target.private_channel else {
            return;
        };
        self.channel_asks += 1;
        let this_ask = self.channel_asks;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.channel_members(channel).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let people = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                if this_ask == this.channel_asks && people.loaded().is_some() {
                    this.channel_members = Some(people);
                    cx.notify();
                }
            });
        }));
    }

    /// The landing picker's options, from the channels held here. If the picked channel
    /// is gone, the pick goes back to the default and the form says so: then false.
    fn refresh_landing_choices(&mut self, cx: &mut Context<Self>) -> bool {
        let mut channels = self
            .client
            .workspaces()
            .ok()
            .and_then(|all| all.into_iter().find(|w| w.id == self.target.workspace))
            .map(|w| w.channels)
            .unwrap_or_default();
        // An invite outlives a temporary room.
        channels.retain(|c| self.client.room(c.id).is_none());
        self.landing_choices = invite_form::landing_choices(&channels);
        let kept = self.invite_form.keep_landing_among(&self.landing_choices);
        if !kept {
            self.invite_note = Some(Err(LANDING_GONE.to_owned()));
        }
        let options: Vec<DropdownOption> =
            std::iter::once(DropdownOption::new("The app's default"))
                .chain(
                    self.landing_choices
                        .iter()
                        .map(|(_, name)| DropdownOption::new(format!("#{name}"))),
                )
                .collect();
        let selected = self
            .invite_form
            .landing()
            .and_then(|l| self.landing_choices.iter().position(|(id, _)| *id == l))
            .map_or(0, |i| i + 1);
        self.landing_picker
            .update(cx, |d, cx| d.set_options(options, Some(selected), cx));
        kept
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = self.target.workspace;
        let channel = self.target.private_channel.as_ref().map(|(id, _)| *id);
        self.loads += 1;
        self.channel_asks += 1;
        self.people_asks += 1;
        let (this_load, channel_ask, people_ask) =
            (self.loads, self.channel_asks, self.people_asks);
        let (invites, emoji) = (
            self.target.standing.may(Power::ManageInvites),
            self.target.standing.may(Power::ManageEmoji),
        );
        let owner = self.target.standing.level() == Level::Owner;
        if invites {
            self.refresh_landing_choices(cx);
        }
        if client.server_has_official_apps() {
            self.apps.forget();
            let (rt, client) = (self.rt.clone(), client.clone());
            self.apps
                .get(workspace, &client, &rt, cx, |panel| &mut panel.apps);
        }
        let job = self.rt.spawn(async move {
            let (members, roles) = people_and_roles(client.clone(), workspace).await;
            let in_channel = match channel {
                Some(ch) => Some(client.channel_members(ch).await),
                None => None,
            };
            let invites = match invites {
                true => Some(client.workspace_invites(workspace).await),
                false => None,
            };
            let emoji = match emoji {
                true => Some(emoji::load(&client, workspace).await),
                false => None,
            };
            let sign_up = match owner {
                // Not offered when the server can't say: making one would fail.
                true => client
                    .may_make_sign_up_links(workspace)
                    .await
                    .inspect_err(|e| log::warn!("asking about sign-up links: {e}"))
                    .unwrap_or(false),
                false => false,
            };
            (members, roles, in_channel, invites, emoji, sign_up)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_load != this.loads {
                    return;
                }
                match result {
                    Ok((members, roles, in_channel, invites, emoji, sign_up)) => {
                        if people_ask == this.people_asks {
                            this.people_arrived(Remote::from_result(Ok(members)), roles, cx);
                        }
                        if channel_ask == this.channel_asks {
                            this.channel_members = in_channel.map(|r| Remote::from_result(Ok(r)));
                        }
                        this.invite_form.set_allowed(sign_up);
                        standing::fill(&mut this.invites, invites);
                        standing::fill(&mut this.emoji, emoji);
                    }
                    Err(e) if this.members.loaded().is_some() => {
                        this.not_refreshed = Some(e.to_string())
                    }
                    Err(e) => this.members.fail_if_loading(&e.to_string()),
                }
                cx.notify();
            });
        }));
        self.load_moderation(cx);
        self.load_peace(cx);
        self.load_kept_out(cx);
    }

    fn people_arrived(
        &mut self,
        members: Remote<Vec<MemberDto>>,
        roles: Vec<RoleDto>,
        cx: &mut Context<Self>,
    ) {
        if members.loaded().is_some() {
            (self.seen, self.not_refreshed) = (None, None);
        } else if self.members.loaded().is_some() {
            // Those from before stay, and it says so.
            if let Remote::Failed(why) = members {
                self.not_refreshed = Some(why);
            }
            return;
        }
        let people = members.loaded().into_iter().flatten();
        self.looks = people.map(|m| (m.user.id, held(m, &roles))).collect();
        (self.members, self.roles) = (members, roles);
        let ordered: Vec<_> = self.roles.iter().map(|r| r.name.clone()).collect();
        let names = people::role_names(self.looks.values().flatten(), &ordered);
        self.finding.set_roles(names, cx);
        self.tell_makers(cx);
        self.tell_sounds(cx);
        self.refresh_roles_of(cx);
    }

    /// Run a change on the server, then reload or report having left.
    fn act<F>(&mut self, job: F, after: After, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), ClientError>> + Send + 'static,
    {
        let done = move |this: &mut Self, (), cx: &mut Context<Self>| match after {
            After::Reload => this.load(cx),
            After::Stay => {}
            After::Left => cx.emit(RunEvent::Left),
        };
        self.act_then(job, done, cx);
    }

    /// Run `job`, one at a time, and `done` with what it answers; a failure is shown on top.
    fn act_then<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let job = self.rt.spawn(job);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(value)) => done(this, value, cx),
                    Ok(Err(e)) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Ask `ask` (the shell shows it), and on yes run `yes` here.
    fn ask(
        &self,
        ask: Ask,
        cx: &mut Context<Self>,
        yes: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.emit(RunEvent::Confirm(Confirmation::new(ask, cx, yes)));
    }

    /// Give `user` the built-in `role`. When custom roles went with it, their card opens and
    /// says so: one can be given back there.
    fn set_role(&mut self, user: &UserDto, role: Role, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        let (id, who) = (user.id, shown_name(user).to_owned());
        self.act_then(
            async move { client.set_role(ws, id, role).await },
            move |this, went, cx| {
                if let Some(said) = lowered_line(&who, role, &went) {
                    this.show_roles_of(id, Some(said), cx);
                }
                this.load(cx);
            },
            cx,
        );
    }

    fn remove(&mut self, user: &UserDto, cx: &mut Context<Self>) {
        let ask = asks::remove_member(shown_name(user), &self.target.workspace_name);
        let user = user.id;
        self.ask(ask, cx, move |this, _, cx| {
            let (client, ws) = (this.client.clone(), this.target.workspace);
            this.act(
                async move { client.remove_member(ws, user).await },
                After::Reload,
                cx,
            );
        });
    }

    fn leave_workspace(&mut self, cx: &mut Context<Self>) {
        let ask = asks::leave_workspace(&self.target.workspace_name);
        self.ask(ask, cx, |this, _, cx| {
            let (client, ws, me) = (this.client.clone(), this.target.workspace, this.me);
            this.act(
                async move { client.remove_member(ws, me).await },
                After::Left,
                cx,
            );
        });
    }

    fn add_to_channel(&mut self, channel: ChannelId, user: UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.act(
            async move { client.add_channel_member(channel, user).await },
            After::Reload,
            cx,
        );
    }

    /// Take `user` out of the private channel `channel` (called `name`); you, to leave.
    fn remove_from_channel(
        &mut self,
        (channel, name): (ChannelId, &str),
        user: &UserDto,
        cx: &mut Context<Self>,
    ) {
        let leaving = user.id == self.me;
        let ask = if leaving {
            asks::leave_channel(name)
        } else {
            asks::remove_from_channel(shown_name(user), name)
        };
        let user = user.id;
        self.ask(ask, cx, move |this, _, cx| {
            let client = this.client.clone();
            let after = if leaving { After::Left } else { After::Reload };
            this.act(
                async move { client.remove_channel_member(channel, user).await },
                after,
                cx,
            );
        });
    }

    /// Make the link the form describes and put it on the clipboard (it is never shown
    /// or kept).
    fn copy_invite_link(&mut self, cx: &mut Context<Self>) {
        // The channel may have gone since it was picked: never make a link to nowhere.
        if !self.refresh_landing_choices(cx) {
            cx.notify();
            return;
        }
        let (client, ws) = (self.client.clone(), self.target.workspace);
        let invite = self.invite_form.request();
        let note = invite_form::copied_note(&invite);
        let job = self
            .rt
            .spawn(async move { client.create_workspace_invite(ws, &invite).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let created = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_note = Some(match created {
                    Ok(Ok(created)) => {
                        let local = crate::settings::local_link_note(&created.link);
                        cx.write_to_clipboard(ClipboardItem::new_string(created.link));
                        Ok(format!("{note}{local}"))
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load(cx);
                cx.notify();
            });
        }));
    }

    /// Whether you may undo what `maker` made here: yours, or that of someone below you or
    /// whose account is gone.
    fn may_undo(&self, maker: Option<UserId>) -> bool {
        let Some(maker) = maker else {
            return true;
        };
        let Remote::Loaded(members) = &self.members else {
            return maker == self.me;
        };
        let level = (members.iter().find(|m| m.user.id == maker)).map(|m| m.stands_at());
        may_undo(self.target.standing, maker == self.me, level)
    }

    fn revoke_link(&mut self, invite: &InviteDto, cx: &mut Context<Self>) {
        let ask = asks::revoke_invite(
            Some(&self.target.workspace_name),
            invite.uses,
            invite.max_uses,
        );
        let id = invite.id;
        self.ask(ask, cx, move |this, _, cx| {
            let (client, ws) = (this.client.clone(), this.target.workspace);
            this.invite_note = None;
            this.act(
                async move { client.revoke_workspace_invite(ws, id).await },
                After::Reload,
                cx,
            );
        });
    }

    fn render_invites(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let invites = self.invites.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let now_s = now_ms() / 1000;
        let list = match invites {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => {
                div().text_color(c.muted).child("No open links.")
            }
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, inv)| {
                        let invite = inv.clone();
                        let kind = if inv.creates_accounts {
                            "Account invite"
                        } else {
                            "Join link"
                        };
                        let maker = inv
                            .created_by
                            .as_ref()
                            .map(|u| format!(" · by {}", u.display_name))
                            .unwrap_or_default();
                        let detail = format!(
                            "{}/{} used · {}{maker}",
                            inv.uses,
                            inv.max_uses,
                            expires_label(inv.expires_at.unix_timestamp() - now_s)
                        );
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .gap(Theme::space(2))
                                    .child(div().font_weight(FontWeight::MEDIUM).child(kind))
                                    .child(div().text_color(c.muted).child(detail)),
                            )
                            .children(self.may_undo(inv.created_by.as_ref().map(|u| u.id)).then(
                                || {
                                    danger_icon_button(
                                        ("revoke-link", i),
                                        Icon::Delete,
                                        "Revoke",
                                        &t,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.revoke_link(&invite, cx),
                                    ))
                                },
                            ))
                            .into_any_element()
                    })
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        let note = self.invite_note.clone().map(|r| outcome(r, &t));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .when(self.invite_form.offers_sign_up(), |d| {
                    d.child(self.sign_up_switch(cx))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(div().text_color(c.muted).child("Opens in"))
                        .child(self.landing_picker.clone()),
                )
                .child(
                    div().flex().child(
                        button::primary_button("copy-join-link", "Copy invite link", true, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_invite_link(cx))),
                    ),
                )
                .children(note)
                .child(list),
        )
    }

    /// "Let people without an account sign up": the owner's, where the server allows it.
    fn sign_up_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        check_row(
            "invite-sign-up",
            "Let people without an account sign up",
            "Anyone with the link can make an account on this server.",
            self.invite_form.sign_up(),
            &self.theme,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.invite_form.toggle_sign_up();
            cx.notify();
        }))
    }

    fn render_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        // Until they're here, as they were last seen.
        let (here, seen) = (self.members.loaded(), self.seen.as_ref());
        let shown = here.map(|list| (list, &self.looks));
        let shown = shown.or(seen.map(|seen| (&seen.members, &seen.looks)));
        let why = match &self.members {
            Remote::Failed(e) => Some(problem(e.clone(), &t)),
            _ => (self.not_refreshed.as_ref())
                .map(|why| problem(format!("This list may be old. {why}"), &t)),
        };
        let body = match shown {
            None if why.is_some() => div(),
            None => div().child(waiting(
                SharedString::from(format!("people-coming-{}", self.target.workspace)),
                "Loading people…",
                PEOPLE_PLACE,
                &t,
            )),
            Some((list, looks_of)) => {
                let people = people_and_apps(list).0;
                let bar = self.finding.bar(people.len(), &t);
                let looks = |m: &MemberDto| looks_of.get(&m.user.id).map_or(&[][..], Vec::as_slice);
                let asked_for =
                    |m: &MemberDto| bar.is_none() || self.finding.takes(m, looks(m), cx);
                let shown: Vec<_> = people.into_iter().filter(|(_, m)| asked_for(m)).collect();
                let none = shown.is_empty();
                let rows: Vec<_> = (shown.into_iter())
                    .map(|(i, m)| match here {
                        Some(_) => self.member_row(i, m, cx),
                        None => self.seen_row(i, m, looks(m)),
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(bar.map(|bar| in_view("people-finding", bar)))
                    .children(rows)
                    .when(none, |d| {
                        d.child(div().text_color(c.muted).child("Nobody like that here."))
                    })
            }
        };
        section(format!("People in {}", self.target.workspace_name), &t)
            .children(self.render_time_out(None, cx))
            .children(why)
            .child(body)
            .when(self.target.standing.level() != Level::Owner, |d| {
                let leave = form::link("leave-workspace", "Leave workspace", c.danger, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.leave_workspace(cx)));
                d.child(in_view("leave-part", leave))
            })
    }

    /// "Apps in …": the bots of the apps installed here, after the people; nothing when
    /// there are none.
    fn render_workspace_apps(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let Remote::Loaded(list) = &self.members else {
            return None;
        };
        let apps = people_and_apps(list).1;
        if apps.is_empty() {
            return None;
        }
        let rows: Vec<_> = apps
            .into_iter()
            .map(|(i, m)| self.member_row(i, m, cx))
            .collect();
        Some(
            section(
                format!("Apps in {}", self.target.workspace_name),
                &self.theme,
            )
            .child(div().flex().flex_col().gap(Theme::space(2)).children(rows)),
        )
    }

    /// Someone as they were last seen: what you may do to them comes with the newest, and
    /// its button's place is kept.
    fn seen_row(&self, i: usize, m: &MemberDto, looks: &[RoleLook]) -> gpui::AnyElement {
        let (t, id) = (self.theme, m.user.id);
        let roles = role_look::tags(("member-roles", i), looks, ROW_ROLES, &t);
        let roles = roles.map(IntoElement::into_any_element);
        let shown = (!m.user.bot).then(|| self.client.status_of(id));
        let colour = avatar::chosen_colour(&self.client, id);
        let official = self.apps.official(id);
        person_row(&m.user, colour, roles, shown, &self.images, official, &t)
            .child(div().flex_none().size(px(t.layout.icon_button)))
            .into_any_element()
    }

    /// One member's row with what you may do to them; an app's bot has no status (bots
    /// aren't online or away) and is managed on Apps.
    fn member_row(&self, i: usize, m: &MemberDto, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = self.theme;
        let id = m.user.id;
        let (for_click, for_button, for_keys) = (m.clone(), m.clone(), m.clone());
        let label = format!("Actions for {}", shown_name(&m.user));
        let shown = Some(self.client.status_of(id));
        let official = self.apps.official(id);
        let looks = self.looks.get(&id).map_or(&[][..], Vec::as_slice);
        let roles = role_look::tags(("member-roles", i), looks, ROW_ROLES, &t);
        let roles = roles.map(IntoElement::into_any_element);
        let colour = avatar::chosen_colour(&self.client, id);
        let row = person_row(&m.user, colour, roles, shown, &self.images, official, &t)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.person_right_clicked(&for_click, press, window, cx)
                }),
            )
            // The Menu key or ⇧F10 while the row's ⋯ button has the keys.
            .on_action(
                cx.listener(move |this, _: &crate::ui::menu::ShowMenu, window, cx| {
                    this.person_keyed(&for_keys, window, cx)
                }),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        IconButton::new(("member-more", i), Icon::More, label)
                            .build(&t)
                            .on_click(cx.listener(move |this, click, window, cx| {
                                this.person_button_clicked(&for_button, click, window, cx)
                            })),
                    )
                    .children(self.render_person_menu(id, cx)),
            );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(in_view(entry_id("member-part", id), row))
            .children(self.render_time_out(Some(id), cx))
            .children(self.render_roles_of(id, cx))
            .into_any_element()
    }

    fn render_channel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (channel, name) = self.target.private_channel.clone()?;
        let in_channel = self.channel_members.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        // Its maker takes people out of a room, as those who manage channels do.
        let room = self.client.room(channel);
        let manages = self.target.standing.may(Power::ManageChannels)
            || room.is_some_and(|r| r.made_by == Some(self.me));
        let body = match in_channel {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .map(|u| {
                        let (id, me) = (u.id, u.id == self.me);
                        let (glyph, label) = if me {
                            (Icon::SignOut, "Leave the channel".to_owned())
                        } else {
                            let label = format!("Remove {} from #{name}", shown_name(u));
                            (Icon::RemovePerson, label)
                        };
                        let (user, name) = (u.clone(), name.clone());
                        let row = person_row(
                            u,
                            avatar::chosen_colour(&self.client, u.id),
                            None,
                            Some(self.client.status_of(id)),
                            &self.images,
                            false,
                            &t,
                        )
                        .when(me || manages, |d| {
                            d.child(
                                danger_icon_button(
                                    entry_id("channel-remove", id),
                                    glyph,
                                    label,
                                    &t,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.remove_from_channel((channel, &name), &user, cx)
                                    },
                                )),
                            )
                        });
                        in_view(entry_id("channel-part", id), row).into_any_element()
                    })
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        // Workspace members not yet in the channel, to add.
        let addable: Vec<UserDto> = match (&self.members, in_channel) {
            (Remote::Loaded(all), Remote::Loaded(inside)) => all
                .iter()
                .filter(|m| inside.iter().all(|u| u.id != m.user.id))
                .map(|m| m.user.clone())
                .collect(),
            _ => Vec::new(),
        };
        let add_rows: Vec<_> = addable
            .iter()
            .map(|u| {
                let id = u.id;
                let row = person_row(
                    u,
                    None,
                    None,
                    Some(self.client.status_of(id)),
                    &self.images,
                    false,
                    &t,
                )
                .child(
                    form::link(entry_id("channel-add", id), "Add", c.accent_text, &t)
                        .aria_label(format!("Add {} to #{name}", shown_name(u)))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.add_to_channel(channel, id, cx)),
                        ),
                );
                in_view(entry_id("channel-add-part", id), row).into_any_element()
            })
            .collect();
        Some(section(format!("People in #{name}"), &t).child(body).when(
            !add_rows.is_empty(),
            |d| {
                d.child(
                    div()
                        .pt(Theme::space(2))
                        .text_size(px(t.size.caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.muted)
                        .child("Add from the workspace"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Theme::space(2))
                        .children(add_rows),
                )
            },
        ))
    }
}

/// What `viewer` (who has `standing` there) may do to one member, as menu items.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemberActions {
    /// The roles they may be given, in the order offered.
    pub roles: Vec<Role>,
    pub remove: bool,
    pub ban: bool,
}

/// `moderation`: the server has moderators (`moderation.v1`), so the role is offered.
pub fn actions_for(
    viewer: UserId,
    standing: Standing,
    member: &MemberDto,
    moderation: bool,
) -> MemberActions {
    // An app's bot is installed and uninstalled on Apps, never promoted.
    if member.user.id == viewer || member.user.bot {
        return MemberActions::default();
    }
    let theirs = Some(member.stands_at());
    // A built-in role is an admin's or the owner's to give, below their own. On a server
    // before custom roles an admin manages none.
    let gives = standing.may(Power::ManageRoles)
        && standing.level().is_at_least(Level::Admin)
        && standing.level().outranks(theirs);
    let roles = match gives {
        true => [Role::Admin, Role::Moderator, Role::Member]
            .into_iter()
            .filter(|r| *r != member.role && standing.level().above(r.level()))
            .filter(|r| moderation || *r != Role::Moderator)
            .collect(),
        false => Vec::new(),
    };
    MemberActions {
        roles,
        remove: standing.may_on(Power::RemoveMember, theirs),
        ban: standing.may_on(Power::BanMember, theirs),
    }
}

/// Whether what someone made is yours to undo: `mine`, or by someone below you (at `maker`;
/// `None` if they left).
fn may_undo(standing: Standing, mine: bool, maker: Option<Level>) -> bool {
    mine || standing.level().outranks(maker)
}

/// How long an invite still works, from its remaining seconds.
pub fn expires_label(remaining_s: i64) -> String {
    let plural = |n: i64, unit: &str| {
        if n == 1 {
            format!("expires in 1 {unit}")
        } else {
            format!("expires in {n} {unit}s")
        }
    };
    match remaining_s {
        s if s <= 0 => "expired".into(),
        s if s >= 86_400 => plural(s / 86_400, "day"),
        s if s >= 3_600 => plural(s / 3_600, "hour"),
        _ => "expires in under an hour".into(),
    }
}

/// Members, each with its place in the list they came from.
type Placed<'a> = Vec<(usize, &'a MemberDto)>;

/// `list` as people, then apps' bots.
pub fn people_and_apps(list: &[MemberDto]) -> (Placed<'_>, Placed<'_>) {
    list.iter().enumerate().partition(|(_, m)| !m.user.bot)
}

/// The id of `what` for the entry `id` of a list. Not by its place there: as one goes, the
/// next would take over its keys, and a second Enter would do the same to that one.
fn entry_id(what: &str, id: impl std::fmt::Display) -> gpui::ElementId {
    gpui::ElementId::Name(format!("{what}-{id}").into())
}

/// A titled card on a page, which typing `title` finds.
fn card(title: &'static str, t: &Theme) -> Stateful<Div> {
    crate::settings::section(t, title)
}

fn section(title: String, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .child(section_label(title, t))
}

/// A person or bot (`official`: one of YAPP's own), on the `colour` they chose if that's
/// known, with their roles if shown and their status, which bots have none of; actions are added as further children.
pub(crate) fn person_row(
    user: &UserDto,
    colour: Option<ProfileColour>,
    roles: Option<gpui::AnyElement>,
    shown: Option<Status>,
    images: &ProfileImages,
    official: bool,
    t: &Theme,
) -> gpui::Div {
    let c = t.colors;
    let shown = shown.filter(|_| !user.bot);
    let picture = user
        .avatar
        .and_then(|id| images.ready_picture(id, ROW_AVATAR));
    let picture = avatar::avatar_in(user, picture, ROW_AVATAR, colour);
    div().flex().items_center().gap(Theme::space(3)).child(
        div()
            .flex_1()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(match shown {
                Some(shown) => status::with_status(picture, ROW_AVATAR, shown, c.bg, t),
                None => picture,
            })
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(user.display_name.clone()),
            )
            .when(user.bot, |d| d.child(crate::ui::pill::bot_tag(official, t)))
            .child(
                div()
                    .text_color(c.muted)
                    .child(format!("@{}", user.username)),
            )
            .children(roles),
    )
}

/// A check box with what it does under its name; the caller adds the click.
fn check_row(
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    on: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(AriaRole::CheckBox)
        .aria_label(format!("{label}: {detail}"))
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .focusable()
        .tab_stop(true)
        .flex()
        .items_start()
        .gap(Theme::space(3))
        .px(Theme::space(2))
        .py(px(6.0))
        .rounded(px(t.radius.sm))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.bg(c.hover))
        .child(crate::ui::check_box::check_box(t, on).mt(px(2.0)))
        .child(
            // As wide as what's left beside the box, so long words wrap.
            div()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "check-row-words".to_owned())
                .flex()
                .flex_col()
                .child(div().child(label))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(detail),
                ),
        )
        .takes_found_keys()
}

impl RunPanel {
    /// "Tone": how lively it is here, for those who manage the workspace.
    fn render_tone(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.has(pages::TONE) {
            return None;
        }
        let ws = self.target.workspace;
        let t = self.theme;
        let now = self.client.workspace_tone(ws);
        let choices = crate::tone::segments("workspace-tone-choice", Some(now), &t);
        let choices = choices.map(|(tone, segment)| {
            segment.on_click(cx.listener(move |this, _, _, cx| {
                let client = this.client.clone();
                let job = async move { client.set_workspace_tone(ws, tone).await };
                this.act(job, After::Stay, cx);
            }))
        });
        let strip = crate::segmented::segmented("workspace-tone", "Tone", &t).children(choices);
        Some(
            card(pages::TONE, &t)
                .child(strip)
                .child(crate::tone::what_it_does(now, &t))
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(t.colors.muted)
                        .child("For everyone here who hasn't chosen their own in Settings."),
                )
                .into_any_element(),
        )
    }

    /// What `page` holds, in order.
    fn sections(&self, page: RunPage, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let sections = match page {
            RunPage::Reports => vec![self.render_reports(cx).map(IntoElement::into_any_element)],
            RunPage::Held => vec![self.render_held(cx), self.render_word_filter(cx)],
            RunPage::People => vec![
                self.render_keep_the_peace(cx),
                self.render_channel(cx).map(IntoElement::into_any_element),
                Some(self.render_workspace(cx).into_any_element()),
                self.render_workspace_apps(cx)
                    .map(IntoElement::into_any_element),
            ],
            RunPage::Channels => vec![
                self.render_channels(cx),
                self.render_voice(cx),
                (self.room_settings.clone()).map(IntoElement::into_any_element),
                (self.event_settings.clone()).map(IntoElement::into_any_element),
                (self.game_settings.clone()).map(IntoElement::into_any_element),
            ],
            RunPage::Invites => vec![self.render_invites(cx).map(IntoElement::into_any_element)],
            RunPage::Welcome => vec![self.render_welcome(cx), self.render_tone(cx)],
            RunPage::Emoji => vec![self.render_emoji(cx).map(IntoElement::into_any_element)],
            RunPage::Bans => vec![self.render_bans(cx).map(IntoElement::into_any_element)],
            RunPage::Log => vec![self.render_log(cx).map(IntoElement::into_any_element)],
            RunPage::Roles
            | RunPage::Look
            | RunPage::Apps
            | RunPage::Webhooks
            | RunPage::AiTools
            | RunPage::GitHub
            | RunPage::Sounds => vec![self.setup_page(page)],
        };
        sections.into_iter().flatten().collect()
    }

    /// How many wait on `page`; none on those where nothing does.
    fn waiting(&self, page: RunPage) -> usize {
        match page {
            RunPage::Reports => match &self.reports {
                Some(Remote::Loaded(list)) => list.len(),
                _ => self.client.open_reports(self.target.workspace) as usize,
            },
            RunPage::Held => (self.peace.held.as_ref())
                .and_then(Remote::loaded)
                .map_or(0, Vec::len),
            _ => 0,
        }
    }
}

impl RunPanel {
    /// "Welcome page": a way to it, and its editor (beta slice 6). Someone who doesn't
    /// manage the workspace opens it from the workspace's menu.
    fn render_welcome(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.has(pages::WELCOME_PAGE) {
            return None;
        }
        let t = self.theme;
        Some(
            card(pages::WELCOME_PAGE, &t)
                .child(div().flex().child(
                    button::secondary_button("open-welcome", "Show the welcome page", &t).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.emit(RunEvent::OpenWelcome(this.target.workspace))
                        }),
                    ),
                ))
                .children(self.welcome_editor.clone())
                .into_any_element(),
        )
    }
}

impl Focusable for RunPanel {
    /// The page: Tab goes to the first thing on it, and Shift+Tab to the list.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.frame.page.clone()
    }
}

impl Paged for RunPanel {
    type Tab = RunPage;
    const NAME: &'static str = "run";
    const FIND: &'static str = "Find a page";
    const NONE_FOUND: &'static str = "Nothing by that name here.";

    fn frame(&self) -> &Frame<RunPage> {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame<RunPage> {
        &mut self.frame
    }

    fn theme(&self) -> Theme {
        self.theme
    }

    fn menu(&self, cx: &App) -> Vec<TabGroup<RunPage>> {
        pages::groups(|page| self.offers(page, cx))
    }

    fn is_there(&self, tab: RunPage, name: &str, _: &App) -> bool {
        tab.has(name, self.target.standing, &self.client)
    }

    fn select_tab(&mut self, tab: RunPage, cx: &mut Context<Self>) {
        let left = std::mem::replace(&mut self.frame.tab, tab);
        if left != tab {
            self.frame.turn_to(tab);
            self.error = None;
        }
        self.setup_turned(left, tab, cx);
        cx.notify();
    }

    fn dismiss(cx: &mut Context<Self>) {
        cx.emit(RunEvent::Dismiss);
    }

    fn search(&self) -> Option<&gpui::Entity<TextInput>> {
        Some(&self.finding.typed)
    }

    fn inner_page(&self, cx: &App) -> Option<SharedString> {
        match self.frame.tab {
            RunPage::Roles => self.setup.roles.as_ref()?.read(cx).inner_page(),
            RunPage::Sounds => self.setup.sounds.as_ref()?.read(cx).inner_page(cx),
            RunPage::Apps => self.setup.apps.as_ref()?.read(cx).inner_page(cx),
            _ => None,
        }
    }

    fn leave_inner_page(&mut self, cx: &mut Context<Self>) {
        let setup = &self.setup;
        match self.frame.tab {
            RunPage::Sounds => {
                (setup.sounds.iter()).for_each(|p| p.update(cx, |p, cx| p.go_back(cx)))
            }
            RunPage::Apps => (setup.apps.iter()).for_each(|p| p.update(cx, |p, cx| p.go_back(cx))),
            _ => (setup.roles.iter()).for_each(|p| p.update(cx, |p, cx| p.go_back(cx))),
        }
    }

    fn has_uncopied(&self, cx: &App) -> bool {
        let (apps, webhooks) = (&self.setup.apps, &self.setup.webhooks);
        match self.frame.tab {
            RunPage::Apps => (apps.as_ref()).is_some_and(|page| page.read(cx).has_uncopied()),
            RunPage::Webhooks => {
                (webhooks.as_ref()).is_some_and(|page| page.read(cx).has_uncopied())
            }
            _ => false,
        }
    }

    fn loses(&self, cx: &App) -> Option<(Ask, &'static str)> {
        if let (RunPage::Sounds, Some(sounds)) = (self.frame.tab, &self.setup.sounds) {
            return sounds.read(cx).loses(cx);
        }
        (self.has_uncopied(cx)).then(crate::paged::uncopied)
    }

    fn asked_to_leave(&mut self, cx: &mut Context<Self>) {
        if let Some(sounds) = &self.setup.sounds {
            sounds.update(cx, |page, cx| page.asked_to_leave(cx));
        }
    }

    fn forget_uncopied(&mut self, cx: &mut Context<Self>) {
        if let Some(apps) = &self.setup.apps {
            apps.update(cx, |page, cx| page.forget_handover(cx));
        }
        if let Some(webhooks) = &self.setup.webhooks {
            webhooks.update(cx, |page, cx| page.forget_shown(cx));
        }
        if self.frame.tab == RunPage::Sounds {
            self.leave_inner_page(cx);
        }
    }

    fn ask(confirmation: Confirmation, cx: &mut Context<Self>) {
        cx.emit(RunEvent::Confirm(confirmation));
    }

    fn name_of(&self, tab: RunPage) -> SharedString {
        match self.waiting(tab) {
            0 => tab.label().into(),
            n => format!("{}, {n} waiting", tab.label()).into(),
        }
    }

    fn beside(&self, tab: RunPage, _: &App) -> Option<gpui::AnyElement> {
        let waiting = u32::try_from(self.waiting(tab)).unwrap_or(u32::MAX);
        let t = &self.theme;
        crate::unread::badge(waiting).map(|n| {
            div()
                .ml_auto()
                .px(px(5.0))
                .rounded_full()
                .bg(t.colors.danger)
                .text_color(t.colors.bg)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(n)
                .into_any_element()
        })
    }
}

impl Render for RunPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        self.fetch_pictures(cx);
        // Where you stand changed, and the page went with it.
        if !self.offers(self.frame.tab, cx) {
            self.select_tab(RunPage::People, cx);
        }
        let t = self.theme;
        let page = div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .children(self.sections(self.frame.tab, cx));
        // Under the page, so it's seen from wherever on it the button was.
        let failed = (self.error.clone()).map(|why| {
            problem(why, &t)
                .font_weight(FontWeight::MEDIUM)
                .into_any_element()
        });
        let below: Vec<_> = failed.into_iter().chain(self.save_bar(cx)).collect();
        let footer = (!below.is_empty()).then(|| {
            let below = div().flex().flex_col().gap(Theme::space(2)).children(below);
            below.into_any_element()
        });
        let name = format!("Run {}", self.target.workspace_name);
        let name = match pages::helps_run(self.target.standing, &self.client) {
            true => name,
            false => self.target.workspace_name.clone(),
        };
        let shown = Shown {
            name: name.into(),
            page: page.into_any_element(),
            pinned: self.pinned(cx),
            footer,
            foot: None,
        };
        paged::window(self, shown, window, cx)
            .on_action(cx.listener(|this, _: &SaveChanges, window, cx| this.save_page(window, cx)))
    }
}
