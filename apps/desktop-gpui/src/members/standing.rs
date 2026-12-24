//! Which sections the panel has, by where you stand in the workspace: as it opens, and
//! when that changes while it's open.

use gpui::{AppContext as _, Context};
use yapp_client_core::ClientError;
use yapp_domain::Power;

use super::{MembersPanel, event_settings, peace, room_settings, welcome_editor};
use crate::remote::Remote;

/// Have `section` if you `may`: one that's there already keeps what it shows.
fn offer<T>(section: &mut Option<Remote<T>>, may: bool) {
    if section.is_some() != may {
        *section = may.then_some(Remote::Loading);
    }
}

/// Put what was `fetched` in `section`, unless it's no longer yours to see.
pub(super) fn fill<T>(section: &mut Option<Remote<T>>, fetched: Option<Result<T, ClientError>>) {
    if let (Some(section), Some(fetched)) = (section, fetched) {
        *section = Remote::from_result(Ok(fetched));
    }
}

impl MembersPanel {
    pub(super) fn follow_standing(&mut self, cx: &mut Context<Self>) {
        let all = self.client.workspaces().unwrap_or_default();
        let here = all.iter().find(|w| w.id == self.target.workspace);
        let Some(now) = here.map(|w| w.standing) else {
            return;
        };
        if now == self.target.standing {
            return;
        }
        self.target.standing = now;
        self.invite_form.set_level(now.level());
        self.offer_what_you_may(cx);
        self.load(cx);
        cx.notify();
    }

    pub(super) fn offer_what_you_may(&mut self, cx: &mut Context<Self>) {
        let standing = self.target.standing;
        let may = |power| standing.may(power);
        let moderation = self.client.server_has_moderation();
        offer(&mut self.invites, may(Power::ManageInvites));
        offer(&mut self.bans, may(Power::BanMember));
        offer(&mut self.log, may(Power::ReadAudit));
        offer(&mut self.reports, moderation && may(Power::WorkReports));
        offer(&mut self.emoji, may(Power::ManageEmoji));
        let powers = peace::PeacePowers::of(standing, moderation);
        offer(&mut self.peace.timeouts, powers.time_out);
        offer(&mut self.peace.held, powers.held);
        offer(&mut self.peace.filter, powers.filter);

        let (theme, ws) = (self.theme, self.target.workspace);
        let settings = may(Power::ManageSettings);
        if !(settings && self.welcome) {
            self.welcome_editor = None;
        } else if self.welcome_editor.is_none() {
            let (rt, client) = (self.rt.clone(), self.client.clone());
            let editor = cx.new(|cx| welcome_editor::WelcomeEditor::new(rt, client, theme, ws, cx));
            self.welcome_editor = Some(editor);
        }
        if !(settings && self.client.server_has_rooms()) {
            self.room_settings = None;
        } else if self.room_settings.is_none() {
            let (rt, client) = (self.rt.clone(), self.client.clone());
            let page = cx.new(|cx| room_settings::RoomSettings::new(rt, client, theme, ws, cx));
            self.room_settings = Some(page);
        }
        if !(settings && self.client.server_has_events()) {
            self.event_settings = None;
        } else if self.event_settings.is_none() {
            let (rt, client) = (self.rt.clone(), self.client.clone());
            let page = cx.new(|cx| event_settings::EventSettings::new(rt, client, theme, ws, cx));
            self.event_settings = Some(page);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui::TestAppContext;
    use yapp_domain::{Role, Standing, WorkspaceId};
    use yapp_protocol::http::{ListWorkspacesResponse, WorkspaceDto};

    use super::*;
    use crate::members::MembersTarget;
    use crate::theme::Theme;

    /// A workspace of yours, where you have the built-in `role`.
    pub(crate) fn listed(id: WorkspaceId, role: Role) -> ListWorkspacesResponse {
        ListWorkspacesResponse {
            workspaces: vec![WorkspaceDto {
                id,
                name: "Gamers".into(),
                role,
                sign_up_allowed: false,
                channels: Vec::new(),
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                may_start_rooms: true,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                everyone_moves: false,
                link_cards_off: false,
                kept_out: Vec::new(),
                sections: Vec::new(),
                tone: Default::default(),
                standing: None,
            }],
            direct: Vec::new(),
        }
    }

    /// Made an admin, and a member again, with the panel open.
    #[gpui::test]
    fn the_sections_follow_where_you_stand(cx: &mut TestAppContext) {
        let (rt, client, _dir) = crate::form::testing::offline_client();
        let workspace = WorkspaceId::new();
        let target = MembersTarget {
            workspace,
            workspace_name: "Gamers".into(),
            standing: Standing::before_roles(Role::Member),
            private_channel: None,
            landing: None,
        };
        let (handle, shown) = (rt.handle().clone(), client.clone());
        let (panel, cx) = cx.add_window_view(|_, cx| {
            MembersPanel::new(handle, shown, Theme::load(false), target, cx)
        });
        let sections = |p: &MembersPanel, _: &gpui::App| {
            let there = [p.invites.is_some(), p.emoji.is_some()];
            (there, [p.bans.is_some(), p.log.is_some()])
        };
        let all = |has| ([has; 2], [has; 2]);
        assert_eq!(panel.read_with(cx, sections), all(false));
        for (role, has) in [(Role::Admin, true), (Role::Member, false)] {
            rt.block_on(client.list_for_tests(listed(workspace, role)))
                .unwrap();
            panel.update(cx, |p, cx| p.channels_changed(cx));
            assert_eq!(panel.read_with(cx, sections), all(has), "{role:?}");
        }
        // Asked for while it was still theirs, it comes too late.
        panel.update(cx, |p, _| {
            fill(&mut p.bans, Some(Ok(Vec::new())));
            assert!(p.bans.is_none());
        });
    }
}
