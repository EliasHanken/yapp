//! "Apps · N" in the details panel, below the people: the bots of the apps that can read
//! the open channel. A bot has no status (bots aren't online or away), so there's no
//! dot and no dimming. Pressing one opens its app card, or its profile card while the
//! workspace's apps aren't here (or it's in no workspace).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_domain::WorkspaceId;
use yapp_protocol::http::UserDto;

use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::focus::reachable;
use crate::ui::pill::{bot_tag, spoken};
use crate::ui::section_label::section_label;

impl Shell {
    /// The workspace the open channel is in; `None` in a conversation.
    pub(crate) fn open_channel_workspace(&self) -> Option<WorkspaceId> {
        let channel = self.channel?;
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.id)
    }

    /// "Apps · N" and a row for each of `bots`; nothing when there are none.
    pub(super) fn render_apps(
        &mut self,
        mut bots: Vec<UserDto>,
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
        let c = t.colors;
        let size = AvatarSize::List;
        let rows: Vec<AnyElement> = bots
            .iter()
            .enumerate()
            .map(|(ix, bot)| {
                let picture = self.render_avatar(bot, size.px(), cx).into_any_element();
                let pressed = bot.clone();
                let official = self.workspace_apps.official(bot.id);
                div()
                    .id(("details-app", ix))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!(
                        "{} {}, app. What it can do",
                        bot.display_name,
                        spoken(official)
                    )))
                    .map(reachable)
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .py(px(2.0))
                    .px(Theme::space(1))
                    .mx(-Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .text_color(c.soft)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover).text_color(c.text))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        let opener = Opener::DetailsPanel;
                        match this.workspace_apps.of_bot(pressed.id).cloned() {
                            Some(app) => this.toggle_app_card(app, opener, click, window, cx),
                            None => {
                                this.toggle_profile_card(pressed.clone(), opener, click, window, cx)
                            }
                        }
                    }))
                    .child(picture)
                    .child(div().min_w_0().truncate().child(bot.display_name.clone()))
                    .child(bot_tag(official, &t))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("details-apps")
                .role(Role::List)
                .aria_label("Apps")
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_label(format!("Apps · {}", bots.len()), &t))
                .children(rows)
                .into_any_element(),
        )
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
            labels.find(|l| l.ends_with("app. What it can do"))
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
