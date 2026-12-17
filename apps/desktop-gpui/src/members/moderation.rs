//! The members panel's moderation (M1 slice 9): banning and blocking, and for the owner
//! and admins, the people banned from the workspace and the log of what moderators did.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _,
};
use yapp_domain::UserId;
use yapp_protocol::http::{AuditAction, AuditEntryDto, UserDto};

use super::{After, MembersPanel, person_row, section};
use crate::blocking::shown_name;
use crate::confirm::asks;
use crate::errors;
use crate::form;
use crate::message_list::moment_label;
use crate::remote::Remote;
use crate::theme::Theme;

impl MembersPanel {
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
        let job = self
            .rt
            .spawn(async move { client.audit_log(ws, Some(before)).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let page = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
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
        let t = self.theme;
        let c = t.colors;
        let body = match bans {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
            Remote::Loaded(list) if list.is_empty() => {
                div().text_color(c.muted).child("No one is banned.")
            }
            Remote::Loaded(list) => {
                let rows: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, ban)| {
                        let id = ban.user.id;
                        let why = match (&ban.banned_by, ban.reason.is_empty()) {
                            (Some(by), true) => format!("by {}", by.display_name),
                            (Some(by), false) => format!("by {}: {}", by.display_name, ban.reason),
                            (None, false) => ban.reason.clone(),
                            (None, true) => String::new(),
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(Theme::space(1))
                            .child(
                                person_row(
                                    &ban.user,
                                    None,
                                    Some(self.client.status_of(id)),
                                    &self.images,
                                    &t,
                                )
                                .child(
                                    form::link(("unban", i), "Unban", c.accent_text, &t).on_click(
                                        cx.listener(move |this, _, _, cx| this.unban(id, cx)),
                                    ),
                                ),
                            )
                            .when(!why.is_empty(), |d| {
                                d.child(div().pl(Theme::space(8)).text_color(c.muted).child(why))
                            })
                            .into_any_element()
                    })
                    .collect();
                div().flex().flex_col().gap(Theme::space(2)).children(rows)
            }
        };
        Some(section("Banned".into(), &t).child(body))
    }

    pub(super) fn render_log(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let log = self.log.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let body = match log {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
            Remote::Loaded(log) if log.entries.is_empty() => div()
                .text_color(c.muted)
                .child("Nothing yet. Removals, bans, role changes, deleted messages and join links show up here."),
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
                            .child(div().flex_1().child(describe(e)))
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
                        d.child(
                            form::link("log-older", "Show older", c.accent_text, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.show_older(cx))),
                        )
                    })
            }
        };
        Some(
            section("Moderation log".into(), &t)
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
        AuditAction::AppUninstalled => format!("{actor} uninstalled {target}"),
        AuditAction::AppKilled => format!("{actor} switched {target} off on this server"),
        AuditAction::AppUnkilled => format!("{actor} let {target} run on this server again"),
        AuditAction::ReportResolved => match entry.detail.as_str() {
            "message_deleted" => format!("{actor} deleted {target}'s reported message"),
            "removed" => format!("{actor} removed {target} after a report"),
            "banned" => format!("{actor} banned {target} after a report"),
            _ => format!("{actor} dismissed a report about {target}"),
        },
        AuditAction::Unknown => format!("{actor} did something this version of YAPP can't show"),
    }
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
                entry(AppKilled, Some("Poll"), "com.example.poll"),
                "Alice switched Poll off on this server",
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
    }
}
