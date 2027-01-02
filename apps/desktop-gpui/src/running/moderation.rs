//! Moderation (M1 slice 9): banning and blocking, and for those
//! whose role allows (beta slice 5a), the people banned from the workspace and the log
//! of what moderators did, which can show one kind of thing at a time.

use std::borrow::Cow;

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};
use yapp_domain::{Power, UserId};
use yapp_protocol::http::{AuditAction, AuditEntryDto, AuditLogResponse, UserDto};
use yapp_protocol::rooms::A_PRIVATE_ROOM;

use super::{After, RunPanel, entry_id, person_row, standing};
use crate::blocking::shown_name;
use crate::confirm::asks;
use crate::errors;
use crate::form;
use crate::message_list::moment_label;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::in_view::in_view;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::waiting::loading;

/// Which kinds of the log are shown, by [`LOG_KINDS`]' index.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogKinds(pub(super) usize);

/// The log's views: a label, and the actions it shows (none: all of them).
pub const LOG_KINDS: [(&str, &[AuditAction]); 5] = [
    ("All", &[]),
    (
        "Bans",
        &[
            AuditAction::MemberBanned,
            AuditAction::MemberUnbanned,
            AuditAction::MemberRemoved,
            AuditAction::ChannelBanAdded,
            AuditAction::ChannelBanLifted,
        ],
    ),
    (
        "Deleted",
        &[AuditAction::MessageDeleted, AuditAction::DocCommentDeleted],
    ),
    (
        "Roles",
        &[
            AuditAction::RoleChanged,
            AuditAction::RoleGiven,
            AuditAction::RoleTaken,
            AuditAction::RoleCreated,
            AuditAction::RoleEdited,
            AuditAction::RoleDeleted,
        ],
    ),
    ("Reports", &[AuditAction::ReportResolved]),
];

impl LogKinds {
    /// The actions to ask for. A server from before `channel_bans`, or before comments on docs
    /// (`doc_comments`), would refuse to look for one it doesn't know.
    pub fn actions(self, channel_bans: bool, doc_comments: bool) -> Vec<AuditAction> {
        use AuditAction::{ChannelBanAdded, ChannelBanLifted, DocCommentDeleted};
        let kinds = LOG_KINDS.get(self.0).map_or(&[][..], |(_, a)| a);
        let known = |a: &&AuditAction| match a {
            ChannelBanAdded | ChannelBanLifted => channel_bans,
            DocCommentDeleted => doc_comments,
            _ => true,
        };
        kinds.iter().filter(known).copied().collect()
    }
}

/// What an older page of the log was asked for: its view, and the entry it's older than.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPage {
    kinds: LogKinds,
    before: i64,
}

impl LogPage {
    /// Whether the page still belongs in `log`, shown as `shown`: the same view, and still
    /// older than the list's last entry. Otherwise it's from before another view was picked
    /// (or the log reloaded), and is dropped.
    pub fn fits(self, shown: LogKinds, log: Option<&Remote<AuditLogResponse>>) -> bool {
        self.kinds == shown
            && matches!(
                log,
                Some(Remote::Loaded(l)) if l.entries.last().map(|e| e.id) == Some(self.before)
            )
    }
}

impl RunPanel {
    /// Fetch what your role lets you see of the workspace's moderation: its bans, its
    /// log (the kinds picked) and its open reports.
    pub(super) fn load_moderation(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        let (bans, log, reports) = (
            self.bans.is_some(),
            self.log.is_some(),
            self.reports.is_some(),
        );
        self.moderation_asks += 1;
        self.log_asks += 1;
        let (this_ask, log_ask) = (self.moderation_asks, self.log_asks);
        let kinds = self.asked_for(self.log_kinds);
        let job = self.rt.spawn(async move {
            (
                match bans {
                    true => Some(client.bans(ws).await),
                    false => None,
                },
                match log {
                    true => Some(client.audit_log(ws, None, &kinds).await),
                    false => None,
                },
                match reports {
                    true => Some(client.reports(ws, true).await),
                    false => None,
                },
            )
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_ask != this.moderation_asks {
                    return;
                }
                match result {
                    Ok((bans, log, reports)) => {
                        standing::fill(&mut this.bans, bans);
                        // Not if another view of it was picked meanwhile.
                        if log_ask == this.log_asks {
                            standing::fill(&mut this.log, log);
                        }
                        standing::fill(&mut this.reports, reports);
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// The actions of `kinds` that this server knows.
    fn asked_for(&self, kinds: LogKinds) -> Vec<AuditAction> {
        let client = &self.client;
        kinds.actions(
            client.server_has_channel_bans(),
            client.server_has_doc_comments(),
        )
    }

    /// Show the log's `kinds` view.
    pub(super) fn pick_log_kinds(&mut self, kinds: LogKinds, cx: &mut Context<Self>) {
        if kinds == self.log_kinds {
            return;
        }
        self.log_kinds = kinds;
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.log_asks += 1;
        let this_ask = self.log_asks;
        let actions = self.asked_for(kinds);
        self.log = Some(Remote::Loading);
        let job = self
            .rt
            .spawn(async move { client.audit_log(ws, None, &actions).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_ask == this.log_asks {
                    this.log = Some(Remote::from_result(result));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Remove `user` and keep them out, once you've said yes.
    pub(super) fn ban(&mut self, user: &UserDto, cx: &mut Context<Self>) {
        let ask = asks::ban(shown_name(user), &self.target.workspace_name);
        let user = user.id;
        self.ask(ask, cx, move |this, _, cx| {
            let (client, ws) = (this.client.clone(), this.target.workspace);
            this.act(
                async move { client.ban(ws, user, "").await },
                After::Reload,
                cx,
            );
        });
    }

    fn unban(&mut self, user: UserId, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.act(
            async move { client.unban(ws, user).await },
            After::Reload,
            cx,
        );
    }

    /// Unblock `user` at once, or block them once you've said yes.
    pub(super) fn toggle_block(&mut self, user: &UserDto, cx: &mut Context<Self>) {
        if self.client.is_blocked(user.id) {
            return self.set_blocked(user.id, false, cx);
        }
        let ask = asks::block(shown_name(user));
        let user = user.id;
        self.ask(ask, cx, move |this, _, cx| this.set_blocked(user, true, cx));
    }

    fn set_blocked(&mut self, user: UserId, block: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.act(
            async move {
                match block {
                    true => client.block(user).await,
                    false => client.unblock(user).await,
                }
            },
            After::Stay,
            cx,
        );
    }

    /// Fetch the next page of the log, older than what's shown.
    fn show_older(&mut self, cx: &mut Context<Self>) {
        let Some(Remote::Loaded(log)) = &self.log else {
            return;
        };
        let Some(before) = log.entries.last().map(|e| e.id) else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let (client, ws) = (self.client.clone(), self.target.workspace);
        let asked = LogPage {
            kinds: self.log_kinds,
            before,
        };
        let kinds = self.asked_for(asked.kinds);
        let job = self
            .rt
            .spawn(async move { client.audit_log(ws, Some(before), &kinds).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let page = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                // Dropped if another view was picked (or the log reloaded) meanwhile.
                if !asked.fits(this.log_kinds, this.log.as_ref()) {
                    return cx.notify();
                }
                match (page, &mut this.log) {
                    (Ok(Ok(page)), Some(Remote::Loaded(log))) => {
                        log.entries.extend(page.entries);
                        log.has_more = page.has_more;
                    }
                    (Ok(Err(e)), _) => this.error = Some(errors::user_message(&e, "the server")),
                    (Err(e), _) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn render_bans(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let bans = self.bans.as_ref()?;
        let lifts = self.target.standing.may(Power::LiftBan);
        let t = self.theme;
        let c = t.colors;
        let body = match bans {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => div().child(note("No one is banned.", &t)),
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .map(|ban| {
                        let id = ban.user.id;
                        let why = match (&ban.banned_by, ban.reason.is_empty()) {
                            (Some(by), true) => format!("by {}", by.display_name),
                            (Some(by), false) => format!("by {}: {}", by.display_name, ban.reason),
                            (None, false) => ban.reason.clone(),
                            (None, true) => String::new(),
                        };
                        let row = div()
                            .flex()
                            .flex_col()
                            .gap(Theme::space(1))
                            .child(
                                person_row(
                                    &ban.user,
                                    self.client.is_agent(id),
                                    None,
                                    Some(self.client.status_of(id)),
                                    &self.images,
                                    false,
                                    &t,
                                )
                                // Moderators see who's banned; lifting it is for admins.
                                .when(lifts, |row| {
                                    row.child(
                                        form::link(
                                            entry_id("unban", id),
                                            "Unban",
                                            c.accent_text,
                                            &t,
                                        )
                                        .aria_label(format!("Unban {}", shown_name(&ban.user)))
                                        .debug_selector(|| "unban".to_owned())
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.unban(id, cx)),
                                        ),
                                    )
                                }),
                            )
                            .when(!why.is_empty(), |d| {
                                d.child(
                                    note(why, &t)
                                        .id(entry_id("ban-why", id))
                                        .pl(Theme::space(8)),
                                )
                            });
                        in_view(entry_id("ban-part", id), row).into_any_element()
                    })
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        Some(body)
    }

    pub(super) fn render_log(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let log = self.log.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let body = match log {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(log) if log.entries.is_empty() => div().child(note(
                "Nothing yet. Removals, bans, role changes, deleted messages and join links show \
                 up here.",
                &t,
            )),
            Remote::Loaded(log) => {
                let rows: Vec<_> = log
                    .entries
                    .iter()
                    .map(|e| {
                        let when = moment_label(e.at.unix_timestamp() * 1000, &self.tz);
                        div()
                            .flex()
                            .justify_between()
                            .gap(Theme::space(3))
                            .child(div().flex_1().min_w_0().child(describe(e)))
                            .child(div().flex_none().text_color(c.muted).child(when))
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(rows)
                    .when(log.has_more, |d| {
                        let older = form::link("log-older", "Show older", c.accent_text, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.show_older(cx)));
                        d.child(in_view("log-older-part", older))
                    })
            }
        };
        // Servers before beta slice 5a can't filter it.
        let kinds = self.client.server_has_moderation().then(|| {
            let chosen = self.log_kinds;
            segmented("log-kinds", "Show", &t).children(LOG_KINDS.iter().enumerate().map(
                |(i, (label, _))| {
                    segment(("log-kind", i), *label, chosen == LogKinds(i), &t)
                        .debug_selector(move || format!("log-kind-{label}"))
                        // Five of them: in a small window a longer word gets more of the room.
                        .flex_auto()
                        .px(Theme::space(2))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.pick_log_kinds(LogKinds(i), cx)),
                        )
                },
            ))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(kinds.map(|kinds| in_view("log-kinds-part", kinds)))
                .child(div().font_weight(FontWeight::NORMAL).child(body)),
        )
    }
}

/// One log entry as a sentence.
pub fn describe(entry: &AuditEntryDto) -> String {
    let actor = name(entry.actor.as_ref());
    let target = name(entry.target.as_ref());
    let same = entry.actor.as_ref().map(|u| u.id) == entry.target.as_ref().map(|u| u.id);
    match entry.action {
        AuditAction::MemberRemoved => format!("{actor} removed {target}"),
        AuditAction::MemberBanned if entry.detail.is_empty() => format!("{actor} banned {target}"),
        AuditAction::MemberBanned => format!("{actor} banned {target}: “{}”", entry.detail),
        AuditAction::MemberUnbanned => format!("{actor} lifted {target}'s ban"),
        // The detail says where, for how long and why: "#general for 1 hour: spam".
        AuditAction::ChannelBanAdded => format!("{actor} kept {target} out of {}", entry.detail),
        AuditAction::ChannelBanLifted => {
            format!("{actor} let {target} back into {}", entry.detail)
        }
        AuditAction::TimedOut => {
            format!("{actor} timed {target} out for {}", how_long(&entry.detail))
        }
        AuditAction::TimeoutLifted => format!("{actor} lifted {target}'s time-out"),
        AuditAction::SlowModeChanged => format!("{actor} set slow mode to {}", entry.detail),
        AuditAction::LockdownStarted => format!("{actor} locked the workspace down"),
        AuditAction::LockdownLifted => format!("{actor} lifted the lockdown"),
        AuditAction::WordFilterChanged => format!("{actor} {} in the word filter", entry.detail),
        AuditAction::MessageHeld => format!(
            "The word filter held {target}'s message in {}",
            entry.detail
        ),
        AuditAction::MessageReleased => format!(
            "{actor} released {target}'s held message in {}",
            entry.detail
        ),
        AuditAction::WelcomeChanged => {
            format!("{actor} changed the welcome page: {}", entry.detail)
        }
        // Incoming webhooks: the detail is "<name> in #<channel>".
        AuditAction::WebhookCreated => format!("{actor} made the webhook {}", entry.detail),
        AuditAction::WebhookRegenerated => {
            format!("{actor} gave the webhook {} a new URL", entry.detail)
        }
        AuditAction::WebhookDeleted => format!("{actor} deleted the webhook {}", entry.detail),
        // Neither has an actor where an update ended it, for a ban from before.
        AuditAction::WebhookEnded if entry.actor.is_none() => format!(
            "The address of the webhook {} ended, as whoever made it is banned: it needs a new one",
            entry.detail
        ),
        AuditAction::WebhookEnded => format!(
            "{actor} ended the address of the webhook {}: it needs a new one",
            entry.detail
        ),
        // Voice: the detail of a move is "out of <room>" or "into <room>".
        AuditAction::VoiceMoved => format!("{actor} moved {target} {}", entry.detail),
        AuditAction::VoiceDisconnected => {
            format!("{actor} disconnected {target} from {}", entry.detail)
        }
        AuditAction::VoiceMuted => {
            format!(
                "{actor} muted {target} for everyone in voice ({})",
                how_long(&entry.detail)
            )
        }
        AuditAction::VoiceUnmuted => format!("{actor} lifted {target}'s mute in voice"),
        AuditAction::VoiceSettingsChanged => {
            format!("{actor} changed voice settings: {}", entry.detail)
        }
        // AI tools (ADR-0020): the target owns the token, the detail is its name.
        AuditAction::AiToolsEnabled => format!("{actor} turned AI tools on"),
        AuditAction::AiToolsDisabled => {
            format!("{actor} turned AI tools off, ending every AI token here")
        }
        // Link cards: the detail of one taken off is where the message is.
        AuditAction::LinkCardsEnabled => format!("{actor} turned GitHub cards on"),
        AuditAction::LinkCardsDisabled => format!("{actor} turned GitHub cards off"),
        AuditAction::LinkCardsHidden => format!(
            "{actor} took the card off a message by {target} in {}",
            entry.detail
        ),
        // Which channel and which repository, "#dev to acme/app".
        AuditAction::ChannelRepositoryChanged => {
            format!("{actor} set the GitHub repository of {}", entry.detail)
        }
        AuditAction::GamesEnabled => format!("{actor} turned games in channels on"),
        AuditAction::GamesDisabled => format!("{actor} turned games in channels off"),
        // The soundboard: the detail is the sound's name, or on or off.
        AuditAction::SoundAdded => format!("{actor} added the sound “{}”", entry.detail),
        AuditAction::SoundRenamed => format!("{actor} renamed a sound: {}", entry.detail),
        AuditAction::SoundRemoved => format!("{actor} removed the sound “{}”", entry.detail),
        AuditAction::SoundboardChanged => {
            format!("{actor} turned the soundboard {}", entry.detail)
        }
        AuditAction::DocAdded => format!("{actor} made the doc “{}”", entry.detail),
        AuditAction::DocChanged => format!("{actor} changed the doc “{}”", entry.detail),
        AuditAction::DocDeleted => format!("{actor} deleted the doc “{}”", entry.detail),
        AuditAction::DocRestored => format!("{actor} restored the doc “{}”", entry.detail),
        AuditAction::DocMoved => format!("{actor} moved the doc “{}”", entry.detail),
        AuditAction::DocCommentDeleted => {
            // Its author may have deleted their account before.
            let by = entry.target.as_ref().map(|_| target);
            let by = by.unwrap_or_else(|| "a deleted account".into());
            let title = &entry.detail;
            format!("{actor} deleted a comment by {by} on the doc “{title}”")
        }
        AuditAction::DocAccessChanged => {
            format!(
                "{actor} changed who can see or change a doc: {}",
                entry.detail
            )
        }
        // Agents: the detail is what it's called, and which page.
        AuditAction::AgentAdded => format!("{actor} added the agent {}", entry.detail),
        AuditAction::AgentLetIn => format!("{actor} let an agent into a doc: {}", entry.detail),
        AuditAction::AgentTakenOut => {
            format!("{actor} took an agent out of a doc: {}", entry.detail)
        }
        AuditAction::AgentsStopped => format!("{actor} stopped all agents"),
        AuditAction::AgentsTurnedOn => format!("{actor} turned the agents on again"),
        // Custom roles: the detail is the role, and what was turned on or off.
        AuditAction::RoleCreated => format!("{actor} made the role {}", entry.detail),
        AuditAction::RoleEdited => format!("{actor} changed the role {}", entry.detail),
        AuditAction::RoleDeleted => format!("{actor} deleted the role {}", entry.detail),
        AuditAction::RoleGiven => format!("{actor} gave {target} the role {}", entry.detail),
        AuditAction::RoleTaken => format!("{actor} took the role {} from {target}", entry.detail),
        AuditAction::AiTokenCreated => format!("{actor} made the AI token “{}”", entry.detail),
        AuditAction::AiTokenRevoked if same => {
            format!("{actor} revoked their AI token “{}”", entry.detail)
        }
        AuditAction::AiTokenRevoked => {
            format!("{actor} revoked {target}'s AI token “{}”", entry.detail)
        }
        AuditAction::RoomSettingsChanged => {
            format!("{actor} set who makes voice rooms: {}", entry.detail)
        }
        AuditAction::EventSettingsChanged => {
            format!("{actor} set who makes events: {}", entry.detail)
        }
        // Events: the detail is where, never what they're called.
        AuditAction::EventChanged => {
            format!("{actor} changed an event by {target} in {}", entry.detail)
        }
        AuditAction::EventCancelled => {
            format!("{actor} cancelled an event by {target} in {}", entry.detail)
        }
        AuditAction::RoomEnded if entry.detail == A_PRIVATE_ROOM => {
            format!("{actor} ended {target}'s private voice room")
        }
        AuditAction::RoomEnded => {
            format!("{actor} ended {target}'s voice room {}", entry.detail)
        }
        // Sections: the detail of a move is "#<channel> to <section>" or "… out of <section>".
        AuditAction::SectionCreated => format!("{actor} made the section {}", entry.detail),
        AuditAction::SectionRenamed => format!("{actor} renamed the section {}", entry.detail),
        AuditAction::SectionDeleted => format!("{actor} deleted the section {}", entry.detail),
        AuditAction::ChannelMoved => format!("{actor} moved {}", entry.detail),
        // The detail is "the icon and the colour", or "the look back to the one before".
        AuditAction::LookChanged => format!("{actor} changed {}", entry.detail),
        AuditAction::LookRemoved => {
            "The server's admins took the icon and banner away. Nobody can choose new ones until \
             they allow it"
                .to_owned()
        }
        AuditAction::LookAllowed => {
            "The server's admins allow a new icon, banner and name again".to_owned()
        }
        AuditAction::WorkspaceRenamed => {
            format!("{actor} renamed the workspace {}", entry.detail)
        }
        AuditAction::NameRemoved => format!(
            "The server's admins named the workspace {}. Nobody can change that until they allow it",
            entry.detail
        ),
        // The detail is "#<channel>: seen by …", and what's limited there.
        AuditAction::ChannelAccessChanged => {
            format!("{actor} changed who can use {}", entry.detail)
        }
        AuditAction::ChannelClosed => format!("{actor} closed {}", entry.detail),
        // Panels: the target is the bot, the detail "Scores in #games", maybe "…, to try".
        AuditAction::PanelAdded => {
            format!("{actor} added {target}'s panel {}", entry.detail)
        }
        AuditAction::PanelShown => {
            format!("{actor} showed everyone {target}'s panel {}", entry.detail)
        }
        AuditAction::PanelRemoved => {
            format!("{actor} removed {target}'s panel {}", entry.detail)
        }
        // The detail: "\"Game log\" on Scores in #games".
        AuditAction::PanelLinesOpened => format!(
            "{actor} let everyone follow {}, a panel of {target}",
            entry.detail
        ),
        AuditAction::PanelLinesClosed => format!(
            "{actor} let only those who manage channels follow {}, a panel of {target}",
            entry.detail
        ),
        AuditAction::RoleChanged => {
            let role = match entry.detail.as_str() {
                "admin" => "an admin",
                "moderator" => "a moderator",
                "owner" => "the owner",
                _ => "a member",
            };
            format!("{actor} made {target} {role}")
        }
        AuditAction::MessageDeleted => {
            format!("{actor} deleted a message by {target} in {}", entry.detail)
        }
        // Their account is gone, or they run the server, which the log doesn't say.
        AuditAction::InviteCreated if entry.actor.is_none() => "Someone made a join link".into(),
        AuditAction::InviteCreated => format!("{actor} made a join link"),
        AuditAction::EmojiAdded => format!("{actor} added the emoji {}", entry.detail),
        AuditAction::EmojiRemoved => format!("{actor} removed the emoji {}", entry.detail),
        AuditAction::StickerAdded => format!("{actor} added the sticker “{}”", entry.detail),
        AuditAction::StickerRemoved => format!("{actor} removed the sticker “{}”", entry.detail),
        AuditAction::InviteRevoked => match (entry.detail.as_str(), &entry.target) {
            ("demoted", _) => {
                format!(
                    "{target}'s join links stopped working when {actor} took away their admin role"
                )
            }
            ("removed", _) => {
                format!("{target}'s join links stopped working when {actor} removed them")
            }
            (_, None) => format!("{actor} revoked a join link"),
            _ if same => format!("{actor} revoked their join link"),
            _ => format!("{actor} revoked {target}'s join link"),
        },
        // Apps (M3, ADR-0016). The target is the app's bot; the detail names the app and,
        // for versions, its scopes. Updates and requests have no actor.
        AuditAction::AppInstalled => format!("{actor} installed {}", entry.detail),
        AuditAction::AppUpgraded => format!("{target} was updated ({})", entry.detail),
        AuditAction::AppUpgradeRequested => {
            format!(
                "A new version of {target} waits for approval ({})",
                entry.detail
            )
        }
        AuditAction::AppUpgradeApproved => format!("{actor} approved {}", entry.detail),
        AuditAction::AppDisabled => format!("{actor} disabled {target}"),
        AuditAction::AppEnabled => format!("{actor} enabled {target}"),
        AuditAction::AppTokenRotated => format!("{actor} gave {target} a new token"),
        AuditAction::AppTokenEnded if entry.actor.is_none() => format!(
            "{target}'s token ended, as whoever made it is banned: it's silent until it has a new one"
        ),
        AuditAction::AppTokenEnded if same => {
            format!("{target} gave up its token: it's silent until it has a new one")
        }
        AuditAction::AppTokenEnded => {
            format!("{actor} ended {target}'s token: it's silent until it has a new one")
        }
        AuditAction::AppLinked => format!("{actor} linked {target} to a computer"),
        AuditAction::AppUninstalled => format!("{actor} uninstalled {target}"),
        AuditAction::AppKilled => format!("{actor} switched {target} off on this server"),
        AuditAction::AppUnkilled => format!("{actor} let {target} run on this server again"),
        AuditAction::AppVoiceAllowed => {
            format!("{actor} let {target} play sound in {}", entry.detail)
        }
        AuditAction::AppVoiceStopped => {
            format!(
                "{actor} stopped letting {target} play sound in {}",
                entry.detail
            )
        }
        AuditAction::AskAnswered => format!("{actor} answered {target}: {}", entry.detail),
        AuditAction::AppPaused => format!("{target} was paused by its developer"),
        AuditAction::AppResumed => format!("{target} was resumed by its developer"),
        AuditAction::ReportResolved => match entry.detail.as_str() {
            "message_deleted" => format!("{actor} deleted {target}'s reported message"),
            "removed" => format!("{actor} removed {target} after a report"),
            "banned" => format!("{actor} banned {target} after a report"),
            _ => format!("{actor} dismissed a report about {target}"),
        },
        AuditAction::Unknown => format!("{actor} did something this version of YAPP can't show"),
    }
}

/// `detail`, which starts with a length as the server writes it ("1440 min: spam"), with that
/// as people say it: "1 day: spam".
fn how_long(detail: &str) -> Cow<'_, str> {
    let (length, why) = match detail.find(':') {
        Some(at) => detail.split_at(at),
        None => (detail, ""),
    };
    let minutes = length.strip_suffix(" min").and_then(|n| n.parse().ok());
    match minutes {
        Some(minutes @ 1u32..) => format!("{}{why}", length_of(minutes)).into(),
        _ => detail.into(),
    }
}

/// `minutes` in the largest unit it comes out even in.
fn length_of(minutes: u32) -> String {
    let (count, unit) = match minutes {
        m if m % (7 * 24 * 60) == 0 => (m / (7 * 24 * 60), "week"),
        m if m % (24 * 60) == 0 => (m / (24 * 60), "day"),
        m if m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

fn name(user: Option<&UserDto>) -> String {
    match user {
        Some(u) if !u.display_name.is_empty() => u.display_name.clone(),
        Some(u) => u.username.clone(),
        None => "A deleted account".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;
    use yapp_domain::UserId;

    fn user(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    fn entry(action: AuditAction, target: Option<&str>, detail: &str) -> AuditEntryDto {
        AuditEntryDto {
            id: 1,
            action,
            actor: Some(user("Alice")),
            target: target.map(user),
            detail: detail.into(),
            at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    /// An update ended them, for a ban from before: nobody is named, a deleted account least of
    /// all.
    #[test]
    fn what_an_update_ended_names_nobody() {
        let ended = |action, target, detail| AuditEntryDto {
            actor: None,
            ..entry(action, Some(target), detail)
        };
        let token = ended(AuditAction::AppTokenEnded, "Poll", "Poll");
        assert_eq!(
            describe(&token),
            "Poll's token ended, as whoever made it is banned: it's silent until it has a new one"
        );
        let by_itself = AuditEntryDto {
            actor: token.target.clone(),
            ..token.clone()
        };
        assert_eq!(
            describe(&by_itself),
            "Poll gave up its token: it's silent until it has a new one"
        );
        let hook = ended(AuditAction::WebhookEnded, "Builds", "Builds in #general");
        assert_eq!(
            describe(&hook),
            "The address of the webhook Builds in #general ended, as whoever made it is banned: \
             it needs a new one"
        );
    }

    #[test]
    fn a_time_out_or_a_mute_is_as_long_as_its_card_says() {
        for (minutes, label) in super::super::peace::TIME_OUT_FOR {
            let e = entry(
                AuditAction::TimedOut,
                Some("Bob"),
                &format!("{minutes} min"),
            );
            assert_eq!(describe(&e), format!("Alice timed Bob out for {label}"));
        }
        for minutes in yapp_protocol::voice_host::VOICE_MUTE_MINUTES {
            let e = entry(
                AuditAction::VoiceMuted,
                Some("Bob"),
                &format!("{minutes} min"),
            );
            let label = crate::voice_host::mute_length(minutes);
            let want = format!("Alice muted Bob for everyone in voice ({label})");
            assert_eq!(describe(&e), want);
        }
        // How long it was is all that's put in other words, whatever the reason says.
        let cases = [
            ("1440 min: 60 min of spam", "1 day: 60 min of spam"),
            ("90 min", "90 minutes"),
            ("120 min", "2 hours"),
            ("until noon", "until noon"),
            ("60 minutes", "60 minutes"),
            ("0 min", "0 min"),
        ];
        for (detail, want) in cases {
            let e = entry(AuditAction::TimedOut, Some("Bob"), detail);
            assert_eq!(describe(&e), format!("Alice timed Bob out for {want}"));
        }
    }

    #[test]
    fn each_entry_reads_as_a_sentence() {
        use AuditAction::*;
        let cases = [
            (entry(MemberRemoved, Some("Bob"), ""), "Alice removed Bob"),
            (
                entry(MemberBanned, Some("Bob"), "spam"),
                "Alice banned Bob: “spam”",
            ),
            (entry(MemberBanned, Some("Bob"), ""), "Alice banned Bob"),
            (
                entry(MemberUnbanned, Some("Bob"), ""),
                "Alice lifted Bob's ban",
            ),
            (
                entry(ChannelBanAdded, Some("Bob"), "#general for 1 hour: spam"),
                "Alice kept Bob out of #general for 1 hour: spam",
            ),
            (
                entry(ChannelBanLifted, Some("Bob"), "#general"),
                "Alice let Bob back into #general",
            ),
            (
                entry(RoleChanged, Some("Bob"), "admin"),
                "Alice made Bob an admin",
            ),
            (
                entry(RoleChanged, Some("Bob"), "member"),
                "Alice made Bob a member",
            ),
            (
                entry(RoleChanged, Some("Bob"), "moderator"),
                "Alice made Bob a moderator",
            ),
            (
                entry(ReportResolved, Some("Bob"), "dismissed"),
                "Alice dismissed a report about Bob",
            ),
            (
                entry(ReportResolved, Some("Bob"), "message_deleted"),
                "Alice deleted Bob's reported message",
            ),
            (
                entry(ReportResolved, Some("Bob"), "removed"),
                "Alice removed Bob after a report",
            ),
            (
                entry(ReportResolved, Some("Bob"), "banned"),
                "Alice banned Bob after a report",
            ),
            (
                entry(MessageDeleted, Some("Bob"), "#general"),
                "Alice deleted a message by Bob in #general",
            ),
            (
                entry(MessageDeleted, Some("Bob"), A_PRIVATE_ROOM),
                "Alice deleted a message by Bob in a private room",
            ),
            (
                entry(DocCommentDeleted, Some("Bob"), "House rules"),
                "Alice deleted a comment by Bob on the doc “House rules”",
            ),
            (
                entry(DocCommentDeleted, None, "House rules"),
                "Alice deleted a comment by a deleted account on the doc “House rules”",
            ),
            (
                entry(RoomEnded, Some("Bob"), "bobs-room"),
                "Alice ended Bob's voice room bobs-room",
            ),
            (
                entry(RoomEnded, Some("Bob"), A_PRIVATE_ROOM),
                "Alice ended Bob's private voice room",
            ),
            (
                entry(SectionRenamed, None, "Work to Projects"),
                "Alice renamed the section Work to Projects",
            ),
            (
                entry(ChannelMoved, None, "#design to Work"),
                "Alice moved #design to Work",
            ),
            (
                entry(LookChanged, None, "the icon and the colour"),
                "Alice changed the icon and the colour",
            ),
            (
                entry(LookChanged, None, "the look back to the one before"),
                "Alice changed the look back to the one before",
            ),
            (
                entry(WorkspaceRenamed, None, "Owls to Night Owls"),
                "Alice renamed the workspace Owls to Night Owls",
            ),
            (
                entry(NameRemoved, None, "Workspace"),
                "The server's admins named the workspace Workspace. Nobody can change that until \
                 they allow it",
            ),
            (
                entry(ChannelAccessChanged, None, "#design: seen by everyone"),
                "Alice changed who can use #design: seen by everyone",
            ),
            (
                entry(ChannelClosed, None, "#design: seen by 1 person added"),
                "Alice closed #design: seen by 1 person added",
            ),
            (entry(InviteCreated, None, ""), "Alice made a join link"),
            (
                entry(InviteRevoked, Some("Bob"), ""),
                "Alice revoked Bob's join link",
            ),
            (entry(InviteRevoked, None, ""), "Alice revoked a join link"),
            (
                entry(InviteRevoked, Some("Bob"), "demoted"),
                "Bob's join links stopped working when Alice took away their admin role",
            ),
            (
                entry(InviteRevoked, Some("Bob"), "removed"),
                "Bob's join links stopped working when Alice removed them",
            ),
            (
                entry(Unknown, None, ""),
                "Alice did something this version of YAPP can't show",
            ),
        ];
        for (e, want) in cases {
            assert_eq!(describe(&e), want, "{:?}", e.action);
        }
        let apps = [
            (
                entry(AppInstalled, Some("Poll"), "Poll 1.0.0: commands"),
                "Alice installed Poll 1.0.0: commands",
            ),
            (
                entry(AppDisabled, Some("Poll"), "Poll"),
                "Alice disabled Poll",
            ),
            (
                entry(AppTokenRotated, Some("Poll"), "Poll"),
                "Alice gave Poll a new token",
            ),
            (
                entry(AppLinked, Some("Poll"), "Poll"),
                "Alice linked Poll to a computer",
            ),
            (
                entry(AppKilled, Some("Poll"), "com.example.poll"),
                "Alice switched Poll off on this server",
            ),
            (
                entry(AppVoiceAllowed, Some("Poll"), "lounge"),
                "Alice let Poll play sound in lounge",
            ),
            (
                entry(AppVoiceStopped, Some("Poll"), "lounge"),
                "Alice stopped letting Poll play sound in lounge",
            ),
            (
                entry(AskAnswered, Some("Poll"), "yes: Send an order (0f1e)"),
                "Alice answered Poll: yes: Send an order (0f1e)",
            ),
        ];
        for (e, want) in apps {
            assert_eq!(describe(&e), want, "{:?}", e.action);
        }
        let mut waiting = entry(
            AppUpgradeRequested,
            Some("Poll"),
            "Poll 2.0.0: members:read",
        );
        waiting.actor = None;
        assert_eq!(
            describe(&waiting),
            "A new version of Poll waits for approval (Poll 2.0.0: members:read)"
        );
        let mut own = entry(InviteRevoked, None, "");
        own.target = own.actor.clone();
        assert_eq!(describe(&own), "Alice revoked their join link");
        let mut gone = entry(MemberRemoved, Some("Bob"), "");
        gone.actor = None;
        assert_eq!(describe(&gone), "A deleted account removed Bob");
        // Or whoever runs the server: the log doesn't say that it's them.
        let mut untold = entry(InviteCreated, None, "");
        untold.actor = None;
        assert_eq!(describe(&untold), "Someone made a join link");
    }

    #[test]
    fn whats_deleted_is_asked_for_by_what_the_server_knows() {
        use AuditAction::{DocCommentDeleted, MessageDeleted};
        let deleted = LOG_KINDS.iter().position(|(label, _)| *label == "Deleted");
        let deleted = LogKinds(deleted.unwrap());
        assert_eq!(deleted.actions(true, false), [MessageDeleted]);
        let both = [MessageDeleted, DocCommentDeleted];
        assert_eq!(deleted.actions(false, true), both);
    }

    /// #274 review: a page that arrives after you picked another view is dropped, not
    /// shown under the wrong one.
    #[test]
    fn a_log_page_lands_only_in_the_view_it_was_asked_for() {
        let (all, bans) = (LogKinds(0), LogKinds(1));
        let mut shown = AuditLogResponse {
            entries: vec![entry(AuditAction::MemberBanned, Some("Bob"), "")],
            has_more: true,
        };
        shown.entries[0].id = 7;
        let loaded = Some(Remote::Loaded(shown));
        let older = |kinds, before| LogPage { kinds, before };
        assert!(older(all, 7).fits(all, loaded.as_ref()));
        assert!(
            !older(bans, 7).fits(all, loaded.as_ref()),
            "picked another view since"
        );
        assert!(
            !older(all, 3).fits(all, loaded.as_ref()),
            "older than what no longer ends the list"
        );
        assert!(
            !older(all, 7).fits(all, Some(&Remote::Loading)),
            "the view is loading afresh"
        );
    }
}
