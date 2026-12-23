//! The members panel: who is in a workspace (and in the open private channel), with the
//! actions your role allows: the owner sets roles, the owner and admins remove or ban
//! people, anyone but the owner may leave, and anyone may block anyone else. These live
//! in each person's menu (right-click the row, or its ⋯ button; `person`). Removing,
//! banning, blocking, leaving, revoking a link and deleting an emoji ask first, in the
//! confirm dialog the shell shows (#143). The owner and admins also make invite
//! links that existing accounts use to join, naming the channel they open in; the owner,
//! where the server allows it, links that also make accounts (`invite_form`). They see
//! who is banned and the moderation log (`moderation`). Apps' bots are listed apart, after the people, with no status
//! and no role or remove buttons: an app is managed in Settings → Apps.

use std::collections::HashMap;
use std::future::Future;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    Role as AriaRole, Stateful, StatefulInteractiveElement as _, Styled, Task, Window, div,
    prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, Level, Power, Role, Standing, Status, UserId, WorkspaceId};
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
use crate::message_list::now_ms;
use crate::person_roles::{PersonRoles, lowered_line};
use crate::remote::Remote;
use crate::role_look::{self, RoleLook, held};
use crate::status;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::{IconButton, danger_icon_button, icon_button};
use crate::ui::problem::{outcome, problem};
use crate::ui::section_label::section_label;
use crate::workspace_apps::WorkspaceApps;

/// Said when the channel a link was to open in is gone.
const LANDING_GONE: &str =
    "The channel the link was to open in is gone. Pick another, or leave the app's default.";

mod emoji;
mod event_settings;
mod invite_form;
mod moderation;
mod peace;
mod person;
mod reports;
mod roles_of;
mod room_settings;
mod saved_on_press;
pub(crate) mod standing;
mod welcome_editor;

/// Whose members the panel shows.
#[derive(Clone)]
pub struct MembersTarget {
    pub workspace: WorkspaceId,
    pub workspace_name: String,
    /// Where you stand there.
    pub standing: Standing,
    /// The open channel, when it is private: its people can be managed too.
    pub private_channel: Option<(ChannelId, String)>,
    /// The channel the next invite link opens in, picked already ("Invite people" in a
    /// channel's menu); a public text channel.
    pub landing: Option<ChannelId>,
}

pub enum MembersEvent {
    Dismiss,
    /// You left the workspace or the channel.
    Left,
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
    /// Show this one-to-one conversation (Message, from a person's menu).
    OpenDirect(ChannelId),
    /// Open the report sheet for this (Report…, from a person's menu).
    Report(crate::report_sheet::ReportSubject),
    /// Show the workspace's welcome page (beta slice 6).
    OpenWelcome,
    /// Do this about a friendship with them (from a person's menu).
    Friend(crate::friends::FriendAction, yapp_protocol::http::UserDto),
}

impl EventEmitter<MembersEvent> for MembersPanel {}

/// What follows a successful action.
enum After {
    Reload,
    /// Nothing to fetch: what changed is read while rendering.
    Stay,
    Left,
}

pub struct MembersPanel {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    me: UserId,
    target: MembersTarget,
    members: Remote<Vec<MemberDto>>,
    channel_members: Option<Remote<Vec<UserDto>>>,
    /// Counts the times they were asked for, so an older answer never replaces a newer one.
    channel_asks: u64,
    /// The workspace's roles, on a server that has custom ones.
    roles: Vec<RoleDto>,
    /// Each one's roles as their row shows them, worked out as they arrive.
    looks: HashMap<UserId, Vec<RoleLook>>,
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
    /// The open reports shown to you, for those who work them.
    reports: Option<Remote<Vec<ReportGroupDto>>>,
    /// Time-outs, the lockdown, held messages and the word filter (beta slice 5b).
    peace: peace::PeaceState,
    /// The workspace's custom emoji, for the owner and admins.
    emoji: Option<Remote<Vec<emoji::Listed>>>,
    /// The name for the next emoji added.
    emoji_name: gpui::Entity<crate::text_input::TextInput>,
    /// Whether the server has welcome pages, and their editor for owners and admins.
    welcome: bool,
    welcome_editor: Option<gpui::Entity<welcome_editor::WelcomeEditor>>,
    /// Who may make temporary voice rooms, for owners and admins.
    room_settings: Option<gpui::Entity<room_settings::RoomSettings>>,
    event_settings: Option<gpui::Entity<event_settings::EventSettings>>,
    tz: TimeZone,
    busy: bool,
    error: Option<String>,
    images: ProfileImages,
    /// Which of the bots are YAPP's own.
    apps: WorkspaceApps,
    focus: FocusHandle,
    /// The person menu (#144): whose it is, where it opened, its highlight and keys.
    person_menu: crate::ui::menu::ContextMenu<MemberDto>,
    _tasks: Vec<Task<()>>,
}

/// A person's picture in a row, in points.
const ROW_AVATAR: f32 = crate::ui::avatar::AvatarSize::Message.px();
/// Roles shown in a row before the rest is counted.
const ROW_ROLES: usize = 3;

impl MembersPanel {
    /// Start fetching the pictures of everyone listed, so rows can show them.
    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let mut ids: Vec<_> = Vec::new();
        if let Remote::Loaded(list) = &self.members {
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
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        target: MembersTarget,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = crate::shell::input_colors(&theme);
        let emoji_name =
            cx.new(|cx| crate::text_input::TextInput::new("Name, like party_parrot", colors, cx));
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
        let welcome = client.server_has_welcome();
        let mut panel = MembersPanel {
            theme,
            rt,
            me: client.user_id(),
            client,
            channel_members: target.private_channel.as_ref().map(|_| Remote::Loading),
            channel_asks: 0,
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
            reports: None,
            peace,
            emoji: None,
            emoji_name,
            welcome,
            welcome_editor: None,
            room_settings: None,
            event_settings: None,
            tz: TimeZone::system(),
            target,
            members: Remote::Loading,
            roles: Vec::new(),
            looks: HashMap::new(),
            roles_of: None,
            busy: false,
            error: None,
            images: ProfileImages::default(),
            apps: WorkspaceApps::default(),
            focus: cx.focus_handle(),
            person_menu: crate::ui::menu::ContextMenu::new(cx),
            _tasks: Vec::new(),
        };
        panel.offer_what_you_may(cx);
        panel.load(cx);
        panel
    }

    /// Channels were added, renamed or removed, or where you stand changed: offer what's
    /// there now, and yours to do.
    pub fn channels_changed(&mut self, cx: &mut Context<Self>) {
        self.follow_standing(cx);
        self.refresh_channel_members(cx);
        if self.target.standing.may(Power::ManageInvites) {
            self.refresh_landing_choices(cx);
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
        self.channel_asks += 1;
        let this_ask = self.channel_asks;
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
            let members = client.members(workspace).await;
            // Without them the built-in roles show as they always did.
            let roles = match client.server_has_roles() {
                true => client.roles(workspace).await.unwrap_or_else(|e| {
                    log::warn!("loading the workspace's roles: {e}");
                    Vec::new()
                }),
                false => Vec::new(),
            };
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
                match result {
                    Ok((members, roles, in_channel, invites, emoji, sign_up)) => {
                        this.people_arrived(Remote::from_result(Ok(members)), roles, cx);
                        if this_ask == this.channel_asks {
                            this.channel_members = in_channel.map(|r| Remote::from_result(Ok(r)));
                        }
                        this.invite_form.set_allowed(sign_up);
                        standing::fill(&mut this.invites, invites);
                        standing::fill(&mut this.emoji, emoji);
                    }
                    Err(e) => this.members = Remote::Failed(e.to_string()),
                }
                cx.notify();
            });
        }));
        self.load_moderation(cx);
        self.load_peace(cx);
    }

    fn people_arrived(
        &mut self,
        members: Remote<Vec<MemberDto>>,
        roles: Vec<RoleDto>,
        cx: &mut Context<Self>,
    ) {
        let people = members.loaded().into_iter().flatten();
        self.looks = people.map(|m| (m.user.id, held(m, &roles))).collect();
        (self.members, self.roles) = (members, roles);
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
            After::Left => cx.emit(MembersEvent::Left),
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
        cx.emit(MembersEvent::Confirm(Confirmation::new(ask, cx, yes)));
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
            section("Invite people".into(), &t)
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
        let body = match &self.members {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) => {
                let rows: Vec<_> = people_and_apps(list)
                    .0
                    .into_iter()
                    .map(|(i, m)| self.member_row(i, m, cx))
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        section(format!("People in {}", self.target.workspace_name), &t)
            .child(body)
            .when(self.target.standing.level() != Level::Owner, |d| {
                d.child(
                    form::link("leave-workspace", "Leave workspace", c.danger, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.leave_workspace(cx))),
                )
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

    /// One member's row with what you may do to them; an app's bot has no status (bots
    /// aren't online or away) and is managed in Settings → Apps.
    fn member_row(&self, i: usize, m: &MemberDto, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = self.theme;
        let id = m.user.id;
        let (for_click, for_button, for_keys) = (m.clone(), m.clone(), m.clone());
        let label = format!("Actions for {}", shown_name(&m.user));
        let shown = (!m.user.bot).then(|| self.client.status_of(id));
        let official = self.apps.official(id);
        let looks = self.looks.get(&id).map_or(&[][..], Vec::as_slice);
        let roles = role_look::tags(("member-roles", i), looks, ROW_ROLES, &t);
        let roles = roles.map(IntoElement::into_any_element);
        let row = person_row(&m.user, roles, shown, &self.images, official, &t)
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
            .child(row)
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
                    .enumerate()
                    .map(|(i, u)| {
                        let me = u.id == self.me;
                        let (glyph, label) = if me {
                            (Icon::SignOut, "Leave the channel")
                        } else {
                            (Icon::RemovePerson, "Remove from the channel")
                        };
                        let (user, name) = (u.clone(), name.clone());
                        person_row(
                            u,
                            None,
                            Some(self.client.status_of(u.id)),
                            &self.images,
                            false,
                            &t,
                        )
                        .when(me || manages, |d| {
                            d.child(
                                danger_icon_button(("channel-remove", i), glyph, label, &t)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_from_channel((channel, &name), &user, cx)
                                    })),
                            )
                        })
                        .into_any_element()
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
            .enumerate()
            .map(|(i, u)| {
                let id = u.id;
                person_row(
                    u,
                    None,
                    Some(self.client.status_of(u.id)),
                    &self.images,
                    false,
                    &t,
                )
                .child(
                    form::link(("channel-add", i), "Add", c.accent_text, &t).on_click(
                        cx.listener(move |this, _, _, cx| this.add_to_channel(channel, id, cx)),
                    ),
                )
                .into_any_element()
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
    // An app's bot is installed and uninstalled in Settings → Apps, never promoted.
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

fn section(title: String, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .child(section_label(title, t))
}

/// A person or bot (`official`: one of YAPP's own), with their roles if shown and their
/// status if they have one; actions are added as further children.
pub(crate) fn person_row(
    user: &UserDto,
    roles: Option<gpui::AnyElement>,
    shown: Option<Status>,
    images: &ProfileImages,
    official: bool,
    t: &Theme,
) -> gpui::Div {
    let c = t.colors;
    let picture = user
        .avatar
        .and_then(|id| images.ready_picture(id, ROW_AVATAR));
    let picture = avatar::avatar(user, picture, ROW_AVATAR);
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
}

impl MembersPanel {
    /// "Voice": whether everyone here may move people between the voice rooms, for the
    /// owner and admins.
    fn render_voice(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ws = self.target.workspace;
        let mine = self.target.standing.may(yapp_domain::Power::ManageSettings);
        if !mine || !self.client.server_has_voice_host() {
            return None;
        }
        let on = self.client.everyone_moves(ws);
        let row = check_row(
            "everyone-moves",
            "Everyone can move people",
            "Between voice rooms, by dragging or from someone's menu, but nobody above them. Moderators always can.",
            on,
            &self.theme,
        );
        let flip = cx.listener(move |this, _, _, cx| {
            let client = this.client.clone();
            let job = async move { client.set_everyone_moves(ws, !on).await };
            this.act(job, After::Stay, cx);
        });
        Some(
            section("Voice".to_owned(), &self.theme)
                .child(row.on_click(flip))
                .into_any_element(),
        )
    }

    /// "Tone": how lively it is here, for those who manage the workspace.
    fn render_tone(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ws = self.target.workspace;
        let mine = self.target.standing.may(yapp_domain::Power::ManageSettings);
        if !mine || !self.client.server_has_tones() {
            return None;
        }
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
            section("Tone".to_owned(), &t)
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

    /// The sheet's sections in order; Reports leads while some are open
    /// ([`reports::reports_go_first`]).
    fn sections(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let reports = self.render_reports(cx).map(IntoElement::into_any_element);
        let (reports_first, reports_later) = if reports::reports_go_first(self.reports.as_ref()) {
            (reports, None)
        } else {
            (None, reports)
        };
        [
            self.render_time_out(cx),
            reports_first,
            self.render_held(cx),
            self.render_keep_the_peace(cx),
            self.render_channel(cx).map(IntoElement::into_any_element),
            Some(self.render_workspace(cx).into_any_element()),
            self.render_workspace_apps(cx)
                .map(IntoElement::into_any_element),
            self.render_invites(cx).map(IntoElement::into_any_element),
            self.render_emoji(cx).map(IntoElement::into_any_element),
            self.render_word_filter(cx),
            self.render_welcome(cx),
            self.render_tone(cx),
            self.render_voice(cx),
            self.room_settings
                .clone()
                .map(IntoElement::into_any_element),
            self.event_settings
                .clone()
                .map(IntoElement::into_any_element),
            reports_later,
            self.render_bans(cx).map(IntoElement::into_any_element),
            self.render_log(cx).map(IntoElement::into_any_element),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl MembersPanel {
    /// "Welcome page": a way to it for everyone, and its editor for owners and admins
    /// (beta slice 6).
    fn render_welcome(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.welcome {
            return None;
        }
        let t = self.theme;
        Some(
            section("Welcome page".to_owned(), &t)
                .child(
                    div().flex().child(
                        button::secondary_button("open-welcome", "Show the welcome page", &t)
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(MembersEvent::OpenWelcome)),
                            ),
                    ),
                )
                .children(self.welcome_editor.clone())
                .into_any_element(),
        )
    }
}

impl Focusable for MembersPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MembersPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        self.fetch_pictures(cx);
        let t = self.theme;
        let c = t.colors;
        form::trap_focus(div().id("members"), &self.focus)
            .role(AriaRole::Dialog)
            .aria_label("Members")
            .w(px(480.0))
            .max_h(px(620.0))
            .overflow_y_scroll()
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(crate::form::dialog_header(
                "Members",
                None,
                icon_button("members-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(MembersEvent::Dismiss))),
                &t,
            ))
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .children(form::with_dividers(self.sections(cx), &t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::testing::{distinct, offline_client, tab_stops};
    use gpui::TestAppContext;
    use yapp_protocol::http::UserDto;

    impl MembersPanel {
        /// `people` are the workspace's members, as if the server had said so.
        pub(crate) fn pretend_members(&mut self, people: Vec<UserDto>, cx: &mut Context<Self>) {
            let member = |user| MemberDto {
                user,
                role: Role::Member,
                roles: Vec::new(),
                level: None,
                given_by_you: Vec::new(),
            };
            self.members = Remote::Loaded(people.into_iter().map(member).collect());
            cx.notify();
        }
    }

    /// Whether the panel offers "Everyone can move people" to someone who is `role`, on a
    /// server that has it or not.
    fn offers_the_voice_switch(cx: &mut TestAppContext, role: Role, server_has: bool) -> bool {
        let (rt, client, _dir) = offline_client();
        let target = MembersTarget {
            workspace: WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::before_roles(role),
            private_channel: None,
            landing: None,
        };
        if server_has {
            client.pretend_hosting(target.workspace, target.standing, true);
        }
        let handle = rt.handle().clone();
        let (_, cx) = cx.add_window_view(|_, cx| {
            MembersPanel::new(handle, client, Theme::load(true), target, cx)
        });
        let tree = crate::a11y_tree::tree(cx);
        let switch = (tree.with_role("CheckBox").into_iter())
            .find(|n| (n.label.as_deref()).is_some_and(|l| l.starts_with("Everyone can move")));
        if let Some(switch) = switch {
            assert_eq!(
                switch.toggled.as_deref(),
                Some("True"),
                "as the server said"
            );
        }
        switch.is_some()
    }

    #[gpui::test]
    fn who_may_move_people_is_for_the_owner_and_admins_to_say(cx: &mut TestAppContext) {
        assert!(offers_the_voice_switch(cx, Role::Owner, true));
        assert!(offers_the_voice_switch(cx, Role::Admin, true));
        assert!(!offers_the_voice_switch(cx, Role::Moderator, true));
        assert!(
            !offers_the_voice_switch(cx, Role::Owner, false),
            "an older server"
        );
    }

    #[gpui::test]
    fn tab_walks_the_members_dialog_and_wraps_inside_it(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = offline_client();
        let target = MembersTarget {
            workspace: WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::before_roles(Role::Member),
            private_channel: None,
            landing: None,
        };
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(|_, cx| {
            MembersPanel::new(handle, client, Theme::load(true), target, cx)
        });
        // Two members, without asking the (absent) server.
        view.update(cx, |p, cx| {
            p._tasks.clear();
            p.members = Remote::Loaded(vec![member(Role::Owner), member(Role::Member)]);
            cx.notify();
        });
        // Opened as the shell opens it: the dialog itself has focus.
        let dialog = view.read_with(cx, |p, _| p.focus.clone());
        cx.update(|window, cx| window.focus(&dialog, cx));
        cx.run_until_parked();

        let stops = tab_stops(cx, &dialog, 6);
        assert!(!stops.contains(&dialog), "every Tab lands on a control");
        let reached = distinct(&stops);
        assert!(reached >= 2, "Tab reaches more than one control");
        assert_eq!(
            stops[reached], stops[0],
            "and wraps round inside the dialog"
        );
    }

    fn member(role: Role) -> MemberDto {
        MemberDto {
            user: UserDto {
                id: UserId::new(),
                username: "x".into(),
                display_name: "X".into(),
                avatar: None,
                bot: false,
            },
            role,
            roles: Vec::new(),
            level: None,
            given_by_you: Vec::new(),
        }
    }

    #[test]
    fn the_owner_gives_any_role_and_removes_everyone_else() {
        let me = UserId::new();
        let m = actions_for(
            me,
            Standing::before_roles(Role::Owner),
            &member(Role::Member),
            true,
        );
        assert_eq!(
            m,
            MemberActions {
                roles: vec![Role::Admin, Role::Moderator],
                remove: true,
                ban: true,
            }
        );
        let a = actions_for(
            me,
            Standing::before_roles(Role::Owner),
            &member(Role::Admin),
            true,
        );
        assert_eq!(a.roles, [Role::Moderator, Role::Member]);
        let md = actions_for(
            me,
            Standing::before_roles(Role::Owner),
            &member(Role::Moderator),
            true,
        );
        assert_eq!(md.roles, [Role::Admin, Role::Member]);
        let mut myself = member(Role::Owner);
        myself.user.id = me;
        assert_eq!(
            actions_for(me, Standing::before_roles(Role::Owner), &myself, true),
            MemberActions::default()
        );
    }

    /// Beta slice 5a: a server without moderators isn't offered one.
    #[test]
    fn no_moderator_role_on_a_server_without_moderation() {
        let m = actions_for(
            UserId::new(),
            Standing::before_roles(Role::Owner),
            &member(Role::Member),
            false,
        );
        assert_eq!(m.roles, [Role::Admin]);
    }

    /// With custom roles an admin gives the built-in ones below their own; someone who
    /// manages roles without being one gives none of them.
    #[test]
    fn an_admin_gives_the_roles_below_their_own() {
        let on = |standing, theirs| actions_for(UserId::new(), standing, &member(theirs), true);
        let admin = Standing::built_in(Role::Admin);
        assert_eq!(on(admin, Role::Member).roles, [Role::Moderator]);
        assert_eq!(on(admin, Role::Moderator).roles, [Role::Member]);
        assert!(on(admin, Role::Admin).roles.is_empty());
        let has = yapp_domain::Switches::of(&[yapp_domain::Switch::ManageRoles]);
        let manager = Standing::said(Role::Member, Level::Staff, has);
        assert!(on(manager, Role::Member).roles.is_empty());
        // Nor instead of a role this app doesn't know.
        let mut newer = member(Role::Unknown);
        newer.level = Some(Level::Member);
        let done = actions_for(UserId::new(), manager, &newer, true);
        assert!(done.roles.is_empty());
    }

    #[test]
    fn a_join_link_is_its_makers_and_of_those_above_them_to_end() {
        let admin = Standing::built_in(Role::Admin);
        assert!(may_undo(admin, true, Some(Level::Admin)));
        assert!(may_undo(admin, false, Some(Level::Staff)));
        assert!(may_undo(admin, false, None), "they left");
        assert!(!may_undo(admin, false, Some(Level::Owner)));
        assert!(!may_undo(admin, false, Some(Level::Admin)));
    }

    /// Beta slice 5a: each acts only on those below them; only the owner gives roles.
    #[test]
    fn admins_and_moderators_act_on_those_below_them() {
        let me = UserId::new();
        let on =
            |mine, theirs| actions_for(me, Standing::before_roles(mine), &member(theirs), true);
        let acts = MemberActions {
            roles: Vec::new(),
            remove: true,
            ban: true,
        };
        assert_eq!(on(Role::Admin, Role::Member), acts);
        assert_eq!(on(Role::Admin, Role::Moderator), acts);
        assert_eq!(on(Role::Admin, Role::Admin), MemberActions::default());
        assert_eq!(on(Role::Moderator, Role::Member), acts);
        assert_eq!(
            on(Role::Moderator, Role::Moderator),
            MemberActions::default()
        );
        assert_eq!(on(Role::Moderator, Role::Admin), MemberActions::default());
        assert_eq!(on(Role::Member, Role::Member), MemberActions::default());
    }

    #[test]
    fn an_app_s_bot_is_managed_in_settings_not_here() {
        let mut bot = member(Role::Member);
        bot.user.bot = true;
        assert_eq!(
            actions_for(
                UserId::new(),
                Standing::before_roles(Role::Owner),
                &bot,
                true
            ),
            MemberActions::default()
        );
    }

    #[test]
    fn people_and_apps_are_listed_apart_in_their_order() {
        let mut list = vec![
            member(Role::Owner),
            member(Role::Member),
            member(Role::Admin),
        ];
        list[1].user.bot = true;
        let (people, apps) = people_and_apps(&list);
        let ix = |v: &[(usize, &MemberDto)]| v.iter().map(|(i, _)| *i).collect::<Vec<_>>();
        assert_eq!(ix(&people), [0, 2]);
        assert_eq!(ix(&apps), [1]);
    }

    #[test]
    fn invite_expiry_reads_naturally() {
        assert_eq!(expires_label(7 * 86_400), "expires in 7 days");
        assert_eq!(expires_label(86_400 + 5), "expires in 1 day");
        assert_eq!(expires_label(5 * 3_600 + 10), "expires in 5 hours");
        assert_eq!(expires_label(3_600), "expires in 1 hour");
        assert_eq!(expires_label(59 * 60), "expires in under an hour");
        assert_eq!(expires_label(-5), "expired");
    }

    /// A choice in a box as narrow as the sheet can get.
    struct Narrow;

    impl gpui::Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let words = "Between voice rooms, by dragging or from someone's menu.";
            div().flex().flex_col().w(px(240.0)).child(check_row(
                "choice",
                "Everyone can move people",
                words,
                true,
                &Theme::load(true),
            ))
        }
    }

    #[gpui::test]
    fn a_choices_words_wrap_instead_of_running_out(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Narrow);
        let words = cx.debug_bounds("check-row-words").expect("drawn");
        assert!(words.right() <= px(240.0), "{words:?}");
    }
}
