//! The members panel's Reports (beta slice 5a): for those who work them, the open
//! reports shown to them, one group per message or person, with what the message said
//! when it was first reported and who reported it why. Each group is resolved at once:
//! dismissed, or its message deleted, or its person removed or banned (those three ask
//! first). The server checks each action as if it were taken anywhere else.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _,
};
use yapp_domain::{ChannelId, Power, ReportId, Standing, UserId};
use yapp_protocol::reports::{
    ReportEntryDto, ReportGroupDto, ReportReason, ReportSnapshotDto, ResolveAction,
};

use super::{MembersPanel, section};
use crate::blocking::shown_name;
use crate::confirm::{Ask, asks};
use crate::member_roles::LevelHere;
use crate::remote::Remote;
use crate::report_sheet::REASONS;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::problem::problem;

/// Whether the sheet leads with Reports: only while some are open, since the red
/// count on Members is what brought a moderator here. Loading, failed or empty, the
/// section keeps its quiet place after the workspace's settings.
pub(super) fn reports_go_first(reports: Option<&Remote<Vec<ReportGroupDto>>>) -> bool {
    matches!(reports, Some(Remote::Loaded(list)) if !list.is_empty())
}

/// What resolving one group may do, for someone who stands at `me`: `them` is how high the
/// reported person stands here. Closing it at all needs being above them, as the server
/// checks, so nothing is offered until that's known, nor to those who aren't.
pub fn resolutions(group: &ReportGroupDto, me: Standing, them: LevelHere) -> Vec<ResolveAction> {
    let LevelHere::Known(them) = them else {
        return Vec::new();
    };
    if !me.level().outranks(them) {
        return Vec::new();
    }
    let mut can = vec![ResolveAction::Dismiss];
    let deleted = group.snapshot.as_ref().is_some_and(|s| s.deleted_since);
    if group.message_id.is_some() && !deleted && me.may_on(Power::DeleteOthersMessages, them) {
        can.push(ResolveAction::DeleteMessage);
    }
    if group.target.is_some() {
        if them.is_some() && me.may_on(Power::RemoveMember, them) {
            can.push(ResolveAction::Remove);
        }
        if me.may_on(Power::BanMember, them) {
            can.push(ResolveAction::Ban);
        }
    }
    can
}

/// One report, as a line: who, why, and their note.
pub fn report_line(entry: &ReportEntryDto) -> String {
    let who = entry
        .reporter
        .as_ref()
        .map_or("Someone who deleted their account", shown_name);
    let why = reason_label(entry.reason);
    match entry.note.trim() {
        "" => format!("{who}: {why}"),
        note => format!("{who}: {why}. “{note}”"),
    }
}

pub fn reason_label(reason: ReportReason) -> &'static str {
    REASONS
        .iter()
        .find(|(r, _)| *r == reason)
        .map_or("Something else", |(_, label)| *label)
}

/// What the group is about, as a heading.
pub fn about(group: &ReportGroupDto) -> String {
    let name = group.target.as_ref().map(shown_name);
    match (group.message_id, name) {
        (Some(_), Some(name)) => format!("A message by {name}"),
        (Some(_), None) => "A message by a deleted account".into(),
        (None, Some(name)) => name.to_owned(),
        (None, None) => "A deleted account".into(),
    }
}

impl MembersPanel {
    /// `workspace`'s reports changed on the server: fetch them again, if shown.
    pub fn reports_changed(&mut self, workspace: yapp_domain::WorkspaceId, cx: &mut Context<Self>) {
        if self.reports.is_some() && workspace == self.target.workspace {
            self.load_moderation(cx);
        }
    }

    /// The reported person's role here, from the member list, once loaded. A deleted
    /// account is in no workspace.
    fn target_level(&self, group: &ReportGroupDto) -> LevelHere {
        let Some(target) = &group.target else {
            return LevelHere::Known(None);
        };
        match &self.members {
            Remote::Loaded(list) => LevelHere::Known(
                list.iter()
                    .find(|m| m.user.id == target.id)
                    .map(|m| m.stands_at()),
            ),
            _ => LevelHere::Unknown,
        }
    }

    /// Who and what the reported message's card named, as far as this moderator may know:
    /// from the workspace's members and their own channels.
    fn named_on_card(&self, snapshot: &ReportSnapshotDto) -> Vec<String> {
        let mut lines = Vec::new();
        if let (false, Remote::Loaded(members)) = (snapshot.people.is_empty(), &self.members) {
            let known = |id: &UserId| {
                let member = members.iter().find(|m| m.user.id == *id)?;
                Some(shown_name(&member.user).to_owned())
            };
            let named = listed(&snapshot.people, known, "not in this workspace");
            lines.push(format!("People on its card: {named}"));
        }
        if !snapshot.channels.is_empty() {
            let mine = (self.client.workspaces().unwrap_or_default().into_iter())
                .find(|w| w.id == self.target.workspace)
                .map(|w| w.channels)
                .unwrap_or_default();
            let known = |id: &ChannelId| {
                let channel = mine.iter().find(|c| c.id == *id)?;
                Some(channel.name.clone())
            };
            let named = listed(&snapshot.channels, known, "you can't see");
            lines.push(format!("Channels on its card: {named}"));
        }
        lines
    }

    /// Resolve `group` with `action`, asking first unless it's dismissing it.
    fn resolve(&mut self, group: &ReportGroupDto, action: ResolveAction, cx: &mut Context<Self>) {
        let Some(id) = group.reports.first().map(|r| r.id) else {
            return;
        };
        let ws_name = self.target.workspace_name.clone();
        let name = group.target.as_ref().map_or("them", shown_name).to_owned();
        let ask: Option<Ask> = match action {
            ResolveAction::Dismiss | ResolveAction::Unknown => None,
            ResolveAction::DeleteMessage => Some(asks::delete_message(
                group.snapshot.as_ref().map_or("", |s| s.body.as_str()),
            )),
            ResolveAction::Remove => Some(asks::remove_member(&name, &ws_name)),
            ResolveAction::Ban => Some(asks::ban(&name, &ws_name)),
        };
        match ask {
            None => self.resolve_now(id, action, cx),
            Some(ask) => self.ask(ask, cx, move |this, _, cx| this.resolve_now(id, action, cx)),
        }
    }

    fn resolve_now(&mut self, id: ReportId, action: ResolveAction, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.act(
            async move { client.resolve_report(id, action, "").await },
            super::After::Reload,
            cx,
        );
    }

    pub(super) fn render_reports(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let reports = self.reports.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let mut title = "Reports".to_owned();
        let body = match reports {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), &t)),
            Remote::Loaded(list) if list.is_empty() => div()
                .text_color(c.muted)
                .child("Nothing to look at. Reported messages and people show up here."),
            Remote::Loaded(list) => {
                title = format!("Reports ({})", list.len());
                let groups: Vec<_> = list
                    .iter()
                    .enumerate()
                    .map(|(i, g)| self.render_group(i, g, cx))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .children(groups)
            }
        };
        Some(section(title, &t).child(body))
    }

    fn render_group(
        &self,
        i: usize,
        group: &ReportGroupDto,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = self.theme;
        let c = t.colors;
        let them = self.target_level(group);
        let actions = resolutions(group, self.target.standing, them);
        // Known, but not someone you outrank: say why there's nothing to press.
        let above_you = actions.is_empty() && them != LevelHere::Unknown;
        let snapshot = group.snapshot.as_ref().map(|s| {
            let files = s
                .files
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .p(Theme::space(2))
                .rounded(gpui::px(t.radius.sm))
                .bg(c.sidebar)
                .child(div().child(if s.body.trim().is_empty() {
                    "(no text)".to_owned()
                } else {
                    s.body.clone()
                }))
                .children(
                    self.named_on_card(s)
                        .into_iter()
                        .map(|line| div().text_color(c.muted).child(line)),
                )
                .when(!files.is_empty(), |d| {
                    d.child(div().text_color(c.muted).child(format!("Files: {files}")))
                })
                .when(s.deleted_since, |d| {
                    d.child(div().text_color(c.muted).child("Deleted since."))
                })
        });
        let buttons = actions.into_iter().map(|action| {
            let g = group.clone();
            let label = match action {
                ResolveAction::Dismiss | ResolveAction::Unknown => "Dismiss",
                ResolveAction::DeleteMessage => "Delete message",
                ResolveAction::Remove => "Remove",
                ResolveAction::Ban => "Ban",
            };
            let id = gpui::ElementId::Name(format!("report-{i}-{label}").into());
            let b = match action {
                ResolveAction::Dismiss | ResolveAction::Unknown => {
                    button::secondary_button(id, label, &t)
                }
                _ => button::danger_button(id, label, &t),
            };
            b.on_click(cx.listener(move |this, _, _, cx| this.resolve(&g, action, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(div().font_weight(FontWeight::MEDIUM).child(about(group)))
            .children(snapshot)
            .children(
                group
                    .reports
                    .iter()
                    .map(|r| div().text_color(c.muted).child(report_line(r))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(Theme::space(2))
                    .children(buttons),
            )
            .when(above_you, |d| {
                d.child(
                    div()
                        .text_color(c.muted)
                        .child("Only someone above them can close this."),
                )
            })
            .into_any_element()
    }
}

/// The names of those of `ids` that are `known`, then how many aren't: "Bob, 1
/// not in this workspace".
fn listed<T>(ids: &[T], known: impl Fn(&T) -> Option<String>, others: &str) -> String {
    let mut names: Vec<String> = ids.iter().filter_map(known).collect();
    let unknown = ids.len() - names.len();
    if unknown > 0 {
        names.push(format!("{unknown} {others}"));
    }
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;
    use yapp_domain::{Level, MessageId, Role, WorkspaceId};
    use yapp_protocol::http::UserDto;
    use yapp_protocol::reports::ReportStatus;

    use super::*;

    fn user(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    fn entry(reason: ReportReason, note: &str) -> ReportEntryDto {
        ReportEntryDto {
            id: ReportId::new(),
            reporter: Some(user("Bob")),
            reason,
            note: note.into(),
            at: OffsetDateTime::UNIX_EPOCH,
            friend_request_sent_at: None,
        }
    }

    fn message_group(deleted_since: bool) -> ReportGroupDto {
        ReportGroupDto {
            workspace_id: Some(WorkspaceId::new()),
            channel_id: Some(ChannelId::new()),
            message_id: Some(MessageId::new()),
            target: Some(user("Carol")),
            status: ReportStatus::Open,
            reports: vec![entry(ReportReason::Spam, "")],
            snapshot: Some(ReportSnapshotDto {
                author: Some(user("Carol")),
                body: "buy now".into(),
                files: Vec::new(),
                people: Vec::new(),
                channels: Vec::new(),
                sent_at: OffsetDateTime::UNIX_EPOCH,
                deleted_since,
            }),
        }
    }

    #[test]
    fn a_cards_ids_are_named_only_if_the_moderator_has_them() {
        let (bob, stranger) = (user("Bob"), UserId::new());
        let known = |id: &UserId| (*id == bob.id).then(|| bob.display_name.clone());
        let say = |ids: &[UserId]| listed(ids, known, "not in this workspace");
        assert_eq!(say(&[bob.id]), "Bob");
        assert_eq!(say(&[stranger, bob.id]), "Bob, 1 not in this workspace");
        assert_eq!(say(&[stranger]), "1 not in this workspace");
    }

    #[test]
    fn the_sheet_leads_with_reports_only_while_some_are_open() {
        let open = Remote::Loaded(vec![message_group(false)]);
        assert!(reports_go_first(Some(&open)));
        assert!(!reports_go_first(Some(&Remote::Loaded(Vec::new()))));
        assert!(!reports_go_first(Some(&Remote::Loading)));
        assert!(!reports_go_first(Some(&Remote::Failed("offline".into()))));
        assert!(
            !reports_go_first(None),
            "nor for those who don't work reports"
        );
    }

    #[test]
    fn a_moderator_may_act_on_a_member_s_message_but_not_on_an_admin_s() {
        use ResolveAction::*;
        let g = message_group(false);
        let known = |l: Level| LevelHere::Known(Some(l));
        assert_eq!(
            resolutions(
                &g,
                Standing::before_roles(Role::Moderator),
                known(Level::Member)
            ),
            [Dismiss, DeleteMessage, Remove, Ban]
        );
        assert_eq!(
            resolutions(
                &g,
                Standing::before_roles(Role::Moderator),
                known(Level::Admin)
            ),
            [],
            "not even Dismiss: closing it needs outranking them"
        );
        assert_eq!(
            resolutions(&g, Standing::before_roles(Role::Admin), known(Level::Admin)),
            []
        );
        assert_eq!(
            resolutions(
                &message_group(true),
                Standing::before_roles(Role::Admin),
                known(Level::Member)
            ),
            [Dismiss, Remove, Ban],
            "a message deleted since isn't deleted again"
        );
        assert_eq!(
            resolutions(
                &g,
                Standing::before_roles(Role::Admin),
                LevelHere::Known(None)
            ),
            [Dismiss, DeleteMessage, Ban],
            "someone who's left can't be removed, but can be banned"
        );
    }

    #[test]
    fn nothing_is_offered_until_their_role_is_known() {
        let g = message_group(false);
        assert_eq!(
            resolutions(&g, Standing::before_roles(Role::Owner), LevelHere::Unknown),
            []
        );
    }

    #[test]
    fn reports_read_as_who_and_why() {
        assert_eq!(report_line(&entry(ReportReason::Spam, "")), "Bob: Spam");
        assert_eq!(
            report_line(&entry(ReportReason::SelfHarm, " worried ")),
            "Bob: Self-harm. “worried”"
        );
        assert_eq!(reason_label(ReportReason::Unknown), "Something else");
        let mut g = message_group(false);
        assert_eq!(about(&g), "A message by Carol");
        g.message_id = None;
        assert_eq!(about(&g), "Carol");
        g.target = None;
        assert_eq!(about(&g), "A deleted account");
    }
}
