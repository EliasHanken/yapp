//! "Apps, N" in the details panel, below the people: the bots of the apps that can read
//! the open channel. A bot has no status (bots aren't online or away), so there's no
//! dot and no dimming. Pressing one opens its app card, or its profile card while the
//! workspace's apps aren't here (or it's in no workspace).
//!
//! Whoever manages apps also has "Voice rooms for Music" there, for an app that plays sound:
//! it leads to the rooms it may play in ([`crate::voice_rooms`]), on the page for apps.

use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{Power, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;

use super::listed;
use crate::icons::{Icon, icon};
use crate::profile_card::Opener;
use crate::running::RunPage;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::focus::reachable;
use crate::ui::in_view::{follow, in_view};
use crate::ui::list::{Asked, PeopleKey, Person};
use crate::ui::section_label::section_label;
use crate::voice_rooms::{self, speaks};

impl Shell {
    /// The workspace the open channel is in; `None` in a conversation.
    pub(crate) fn open_channel_workspace(&self) -> Option<WorkspaceId> {
        let channel = self.channel?;
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.id)
    }

    /// "Apps, N" and a row for each of `bots`; nothing when there are none.
    pub(super) fn render_apps(
        &mut self,
        mut bots: Vec<UserDto>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if bots.is_empty() {
            return None;
        }
        // What the cards say, fetched as soon as there are apps to press.
        if let Some(workspace) = self.open_channel_workspace() {
            let (client, rt) = (self.client.clone(), self.rt.clone());
            for bot in &bots {
                self.workspace_apps.shows(bot.id);
            }
            self.workspace_apps
                .get(workspace, &client, &rt, cx, |s| &mut s.workspace_apps);
        }
        bots.sort_by_cached_key(|u| u.display_name.to_lowercase());
        let t = self.theme;
        let bots: Rc<[UserDto]> = bots.into();
        let ids = bots.iter().map(|bot| bot.id).collect();
        self.details_apps.tells_apart(bots.iter());
        self.details_apps.show(ids, &self.focus, window, cx);
        let apps = self.details_apps.clone();
        let rows: Vec<AnyElement> = (bots.iter().enumerate())
            .map(|(at, bot)| {
                let app = Person::new(bot).official(self.workspace_apps.official(bot.id));
                let id = SharedString::from(format!("details-app-{}", bot.id));
                let row = apps.row(at, id, app, window, &t, |app| {
                    app.picture(
                        self.render_avatar(bot, AvatarSize::Beside.px(), cx)
                            .into_any_element(),
                    )
                    .face(AvatarSize::Beside)
                    .chosen(self.profile_card.is_of(bot.id))
                });
                let pressed = bot.clone();
                row.aria_description("What it can do")
                    .on_click(cx.listener(move |this, click, window, cx| {
                        this.listed_app_pressed(pressed.clone(), click, window, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let shown = bots.clone();
        let hears =
            move |this: &mut Self, key: PeopleKey, window: &mut Window, cx: &mut Context<Self>| {
                // An app has no menu.
                if let Some(Asked::Press(id, click)) = this.details_apps.hears(key, window, cx)
                    && let Some(bot) = shown.iter().find(|bot| bot.id == id)
                {
                    this.listed_app_pressed(bot.clone(), &click, window, cx);
                }
            };
        let rows = apps
            .frame("details-apps", "Apps", window, cx, hears)
            .children(rows);
        let title = section_label(format!("Apps, {}", bots.len()), &t);
        let playing = self.render_voice_rooms(&bots, cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(listed(title, rows))
                .children(playing)
                .into_any_element(),
        )
    }

    /// For each of `bots` that plays sound, the way to the voice rooms it may play in. Only for
    /// whoever manages apps, on a server where bots can play.
    fn render_voice_rooms(&self, bots: &[UserDto], cx: &mut Context<Self>) -> Option<AnyElement> {
        let manages = (self.standing_here()).is_some_and(|me| me.may(Power::ManageApps));
        if !manages || !self.client.server_has_bot_voice() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let apps = bots.iter().filter_map(|b| self.workspace_apps.of_bot(b.id));
        let ways: Vec<_> = apps
            .filter(|app| speaks(&app.scopes))
            .map(|app| {
                let (bot, name) = (app.bot.id, app.bot.display_name.clone());
                let label = SharedString::from(voice_rooms::title(&name));
                let way = div()
                    .id(SharedString::from(format!("details-voice-rooms-{bot}")))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .map(reachable)
                    .debug_selector(|| "details-voice-rooms".into())
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(2))
                    .py(px(6.0))
                    // Its words line up with what's around it.
                    .mx(-Theme::space(2))
                    .rounded(px(t.radius.md))
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.bg(c.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_voice_rooms(bot, name.clone(), window, cx)
                    }))
                    .child(icon(Icon::Voice, 16.0, c.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .child(icon(Icon::Disclose, 14.0, c.muted));
                in_view(
                    SharedString::from(format!("details-voice-rooms-part-{bot}")),
                    way,
                )
            })
            .collect();
        if ways.is_empty() {
            return None;
        }
        let follow = follow(&self.details_scroll);
        let ways = div()
            // Tab may come to one below what's seen of Details. What others ask to have in
            // view, such as where you're writing, isn't in here.
            .on_children_prepainted(move |parts, window, cx| {
                let Some(asked) = window.take_autoscroll() else {
                    return;
                };
                window.request_autoscroll(asked);
                if parts.iter().any(|part| part.intersects(&asked)) {
                    follow(parts, window, cx);
                }
            })
            .flex()
            .flex_col()
            .children(ways);
        Some(ways.into_any_element())
    }

    /// The voice rooms the app `name`, whose bot is `bot`, may play in.
    fn open_voice_rooms(
        &mut self,
        bot: UserId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.open_channel_workspace();
        let Some(at) = self.workspaces.iter().position(|w| Some(w.id) == here) else {
            return;
        };
        if let Some(run) = self.open_run(at, RunPage::Apps, window, cx) {
            run.update(cx, |run, cx| run.show_voice_rooms(bot, name, cx));
        }
    }

    pub(super) fn listed_app_pressed(
        &mut self,
        bot: UserDto,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opener = Opener::DetailsPanel;
        match self.workspace_apps.of_bot(bot.id).cloned() {
            Some(app) => self.toggle_app_card(app, opener, click, window, cx),
            None => self.toggle_profile_card(bot, opener, click, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_domain::Role;
    use yapp_protocol::apps::WorkspaceAppsResponse;

    use super::*;
    use crate::a11y_tree;
    use crate::remote::Remote;
    use crate::shell_fixture::{open, person, workspace};
    use crate::ui::pill::spoken;

    /// Someone else adds YAPP's bot while the channel is open: Details lists it, and
    /// says it's Official without a restart.
    #[gpui::test]
    fn an_official_app_someone_else_adds_is_official_here(cx: &mut TestAppContext) {
        let bot = UserDto {
            bot: true,
            ..person("Who's in?")
        };
        let acme = workspace("Acme", Role::Member, &["general"]);
        let mut o = open(cx, vec![acme], vec![]);
        let nothing = || WorkspaceAppsResponse {
            apps: vec![],
            official_bots: vec![],
        };
        let general = o.shell(|s, _, cx| {
            s.client.pretend_server_has_official_apps(true);
            s.left_at.details_open = true;
            let (client, rt) = (s.client.clone(), s.rt.clone());
            let here = s.open_channel_workspace().expect("a workspace");
            s.workspace_apps
                .get(here, &client, &rt, cx, |s| &mut s.workspace_apps);
            s.workspace_apps.came(1, Remote::Loaded(nothing()));
            s.channel.expect("a channel")
        });
        // The people are fetched again, and the bot is among them.
        o.shell(|s, _, cx| {
            s.channel_members.channel = Some(general);
            s.channel_members.members = crate::remote::Known::Here(vec![bot.clone()]);
            cx.notify();
        });
        let row = |o: &mut crate::shell_fixture::Opened<'_>| {
            let tree = a11y_tree::tree(o.cx);
            let mut labels = tree.nodes.iter().filter_map(|n| n.label.clone());
            labels.find(|l| l.starts_with("Who's in? "))
        };
        assert!(row(&mut o).is_some_and(|l| !l.contains(&spoken(true))));
        o.shell(|s, _, cx| {
            let known = WorkspaceAppsResponse {
                official_bots: vec![bot.id],
                ..nothing()
            };
            s.workspace_apps.came(2, Remote::Loaded(known));
            cx.notify();
        });
        assert!(row(&mut o).is_some_and(|l| l.contains(&spoken(true))));
    }
}
