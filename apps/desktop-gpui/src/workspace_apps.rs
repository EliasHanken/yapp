//! The apps at work in the open channel's workspace, as any member sees them (M3): the
//! Details panel lists their bots under Apps, and pressing one opens its app card.
//! They also say which bots are YAPP's own, for the Official badge. They're fetched the
//! first time they're asked for, and again after channels or people change; what's here
//! stays until then, so a badge doesn't flicker.

use gpui::Context;
use yapp_client_core::ClientHandle;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::apps::WorkspaceAppDto;
use yapp_protocol::http::UserDto;

use crate::remote::Remote;
use crate::shell::Shell;

/// One workspace's apps, as far as they're here.
pub struct WorkspaceApps {
    workspace: Option<WorkspaceId>,
    /// What's here is from before a change: the next ask fetches again.
    stale: bool,
    apps: Remote<Vec<WorkspaceAppDto>>,
}

impl Default for WorkspaceApps {
    fn default() -> Self {
        WorkspaceApps {
            workspace: None,
            stale: false,
            apps: Remote::Loading,
        }
    }
}

impl WorkspaceApps {
    /// Something changed: ask again.
    pub fn forget(&mut self) {
        self.stale = true;
    }

    /// `workspace`'s apps as far as they're here; starts fetching them, and redraws the
    /// view (whose cache `slot` finds) when they arrive.
    pub fn get<V: 'static>(
        &mut self,
        workspace: WorkspaceId,
        client: &ClientHandle,
        rt: &tokio::runtime::Handle,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut WorkspaceApps,
    ) -> &Remote<Vec<WorkspaceAppDto>> {
        let another = self.workspace != Some(workspace);
        if another || self.stale {
            self.workspace = Some(workspace);
            self.stale = false;
            if another || !matches!(self.apps, Remote::Loaded(_)) {
                self.apps = Remote::Loading;
            }
            let client = client.clone();
            let job = rt.spawn(async move { client.workspace_apps(workspace).await });
            cx.spawn(async move |this, cx| {
                let result = Remote::from_result(job.await);
                let _ = this.update(cx, |view, cx| {
                    let cache = slot(view);
                    // Another workspace's owns the cache now.
                    if cache.workspace != Some(workspace) {
                        return;
                    }
                    // What we had is worth more than why there's nothing newer.
                    if matches!(
                        (&cache.apps, &result),
                        (Remote::Loaded(_), Remote::Failed(_))
                    ) {
                        return;
                    }
                    cache.apps = result;
                    cx.notify();
                });
            })
            .detach();
        }
        &self.apps
    }

    /// The app whose bot is `bot`, if it's here and at work.
    pub fn of_bot(&self, bot: UserId) -> Option<&WorkspaceAppDto> {
        match &self.apps {
            Remote::Loaded(apps) => apps.iter().find(|a| a.bot.id == bot),
            _ => None,
        }
    }

    /// Whether `bot` is one of YAPP's own, as far as it's known.
    pub fn official(&self, bot: UserId) -> bool {
        self.of_bot(bot).is_some_and(|app| app.official)
    }
}

impl Shell {
    /// Whether `author` is the bot of one of YAPP's own apps in the open channel's
    /// workspace, as far as we know: the server says so, or it isn't. The first bot asked
    /// about fetches the workspace's apps.
    pub(crate) fn is_official(&mut self, author: &UserDto, cx: &mut Context<Self>) -> bool {
        if !author.bot || !self.client.server_has_official_apps() {
            return false;
        }
        let Some(workspace) = self.open_channel_workspace() else {
            return false;
        };
        let (client, rt) = (self.client.clone(), self.rt.clone());
        self.workspace_apps
            .get(workspace, &client, &rt, cx, |s| &mut s.workspace_apps);
        self.workspace_apps.official(author.id)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use time::macros::datetime;
    use yapp_domain::Role;

    use super::*;
    use crate::a11y_tree;
    use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

    fn app(bot: &UserDto, official: bool) -> WorkspaceAppDto {
        WorkspaceAppDto {
            bot: bot.clone(),
            name: bot.display_name.clone(),
            description: None,
            added_by: None,
            added_at: datetime!(2026-12-22 10:00 UTC),
            commands: Vec::new(),
            scopes: Vec::new(),
            official,
        }
    }

    /// Whether the message `text` says its author is one of YAPP's own bots.
    fn badged(o: &mut Opened<'_>, text: &str) -> bool {
        let tree = a11y_tree::tree(o.cx);
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        let row = labels.find(|l| l.ends_with(text));
        row.expect("the message's row").contains("(Official bot)")
    }

    /// In the messages, YAPP's own bot is Official. One with its very name is a bot, and
    /// so is YAPP's until the server says whose it is.
    #[gpui::test]
    fn official_shows_on_yapps_own_bot_and_on_no_copycat(cx: &mut TestAppContext) {
        let bot = || UserDto {
            bot: true,
            ..person("Who's in?")
        };
        let (ours, copycat) = (bot(), bot());
        let mut acme = workspace("Acme", Role::Member, &["general"]);
        acme.channels[0].latest_seq = seq(2);
        let (id, general) = (acme.id, acme.channels[0].id);
        let said = vec![
            message(general, 1, &ours, "from ours"),
            message(general, 2, &copycat, "from the copycat"),
        ];
        let mut o = open(cx, vec![acme], said);
        assert!(!badged(&mut o, "from ours"), "not known yet");
        o.shell(|s, _, cx| {
            s.client.pretend_server_has_official_apps(true);
            s.workspace_apps = WorkspaceApps {
                workspace: Some(id),
                stale: false,
                apps: Remote::Loaded(vec![app(&ours, true), app(&copycat, false)]),
            };
            cx.notify();
        });
        assert!(badged(&mut o, "from ours"));
        assert!(!badged(&mut o, "from the copycat"));
    }
}
