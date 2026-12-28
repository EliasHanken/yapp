//! The apps at work in the open channel's workspace, as any member sees them (M3): the
//! Details panel lists their bots under Apps, and pressing one opens its app card.
//! With them come the bots that are YAPP's own, those since removed too, for the
//! Official badge on what they wrote. They're fetched the
//! first time they're asked for, and again after channels or people change; what's here
//! stays until then, so a badge doesn't flicker.

use std::collections::HashSet;

use gpui::Context;
use yapp_client_core::ClientHandle;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::apps::{WorkspaceAppDto, WorkspaceAppsResponse};
use yapp_protocol::http::UserDto;

use crate::remote::Remote;
use crate::shell::Shell;

/// One workspace's apps, as far as they're here.
pub struct WorkspaceApps {
    workspace: Option<WorkspaceId>,
    /// What's here is from before a change: the next ask fetches again.
    stale: bool,
    /// Counts the asks, so an older answer never replaces a newer one.
    asked: u64,
    /// The newest ask that was answered.
    answered: u64,
    /// Bots that weren't in the answer, asked about once each.
    wondered: HashSet<UserId>,
    apps: Remote<Vec<WorkspaceAppDto>>,
    /// The bots of YAPP's own apps, those switched off or removed too.
    official_bots: HashSet<UserId>,
}

impl Default for WorkspaceApps {
    fn default() -> Self {
        WorkspaceApps {
            workspace: None,
            stale: false,
            asked: 0,
            answered: 0,
            wondered: HashSet::new(),
            apps: Remote::Loading,
            official_bots: HashSet::new(),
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
        rt: &crate::job::Jobs,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut WorkspaceApps,
    ) -> &Remote<Vec<WorkspaceAppDto>> {
        let another = self.workspace != Some(workspace);
        if another || self.stale {
            self.workspace = Some(workspace);
            self.stale = false;
            self.asked += 1;
            let ask = self.asked;
            if another {
                self.official_bots.clear();
                self.wondered.clear();
            }
            if another || !matches!(self.apps, Remote::Loaded(_)) {
                self.apps = Remote::Loading;
            }
            let client = client.clone();
            let job = rt.spawn(async move { client.workspace_apps(workspace).await });
            cx.spawn(async move |this, cx| {
                let result = Remote::from_result(job.await);
                let _ = this.update(cx, |view, cx| {
                    slot(view).came(ask, result);
                    cx.notify();
                });
            })
            .detach();
        }
        &self.apps
    }

    /// `bot` is shown. If what's here doesn't have it, it may have been added since: ask
    /// again, once for each bot (a webhook's is in no app, and never will be).
    pub fn shows(&mut self, bot: UserId) {
        let unknown = matches!(self.apps, Remote::Loaded(_))
            && self.of_bot(bot).is_none()
            && !self.official_bots.contains(&bot);
        // An answer on its way says it of all that are shown.
        if unknown && self.wondered.insert(bot) && self.asked == self.answered {
            self.stale = true;
        }
    }

    /// The answer to the `ask`th ask.
    pub(crate) fn came(&mut self, ask: u64, result: Remote<WorkspaceAppsResponse>) {
        // A newer ask, maybe for another workspace, owns what's here.
        if ask != self.asked {
            return;
        }
        self.answered = ask;
        match result {
            Remote::Loaded(new) => {
                self.apps = Remote::Loaded(new.apps);
                self.official_bots = new.official_bots.into_iter().collect();
            }
            // What we had is worth more than why there's nothing newer.
            _ if matches!(self.apps, Remote::Loaded(_)) => {}
            Remote::Failed(why) => self.apps = Remote::Failed(why),
            Remote::Loading => {}
        }
    }

    /// The app whose bot is `bot`, if it's here and at work.
    pub fn of_bot(&self, bot: UserId) -> Option<&WorkspaceAppDto> {
        match &self.apps {
            Remote::Loaded(apps) => apps.iter().find(|a| a.bot.id == bot),
            _ => None,
        }
    }

    /// Whether `bot` is one of YAPP's own, or was, as far as it's known.
    pub fn official(&self, bot: UserId) -> bool {
        // A server from before it told of those that are gone says it on the app alone.
        self.official_bots.contains(&bot) || self.of_bot(bot).is_some_and(|app| app.official)
    }
}

impl Shell {
    /// These apps are at work in the open channel's workspace, as if the server had said so.
    #[cfg(test)]
    pub(crate) fn pretend_workspace_apps(
        &mut self,
        apps: Vec<WorkspaceAppDto>,
        cx: &mut Context<Self>,
    ) {
        self.workspace_apps = WorkspaceApps {
            workspace: self.channel.and_then(|open| self.workspace_of(open)),
            apps: Remote::Loaded(apps),
            ..WorkspaceApps::default()
        };
        cx.notify();
    }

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
        self.workspace_apps.shows(author.id);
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
            app_id: None,
            bot: bot.clone(),
            name: bot.display_name.clone(),
            description: None,
            added_by: None,
            added_at: datetime!(2026-12-22 10:00 UTC),
            commands: Vec::new(),
            scopes: Vec::new(),
            official,
            made_by_you: false,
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
                ..WorkspaceApps::default()
            };
            cx.notify();
        });
        assert!(badged(&mut o, "from ours"));
        assert!(!badged(&mut o, "from the copycat"));
    }

    fn official_bot() -> UserDto {
        UserDto {
            bot: true,
            ..person("Who's in?")
        }
    }

    fn answer(
        apps: Vec<WorkspaceAppDto>,
        official_bots: Vec<UserId>,
    ) -> Remote<WorkspaceAppsResponse> {
        Remote::Loaded(WorkspaceAppsResponse {
            apps,
            official_bots,
        })
    }

    /// #general with a message from each of `bots`, `known` being the apps the server
    /// told of when it opened.
    fn general<'a>(
        cx: &'a mut TestAppContext,
        bots: &[&UserDto],
        known: Vec<WorkspaceAppDto>,
    ) -> Opened<'a> {
        let mut acme = workspace("Acme", Role::Member, &["general"]);
        let (id, general) = (acme.id, acme.channels[0].id);
        let said: Vec<_> = (1..)
            .zip(bots)
            .map(|(n, bot)| message(general, n, bot, &format!("message {n}")))
            .collect();
        acme.channels[0].latest_seq = seq(i64::try_from(bots.len()).expect("few"));
        let mut o = open(cx, vec![acme], said);
        o.shell(|s, _, cx| {
            s.client.pretend_server_has_official_apps(true);
            s.workspace_apps = WorkspaceApps {
                workspace: Some(id),
                apps: Remote::Loaded(known),
                ..WorkspaceApps::default()
            };
            cx.notify();
        });
        o
    }

    fn asked(o: &mut Opened<'_>) -> u64 {
        o.shell(|s, _, cx| {
            cx.notify();
            s.workspace_apps.asked
        })
    }

    fn came(o: &mut Opened<'_>, ask: u64, said: Remote<WorkspaceAppsResponse>) {
        o.shell(|s, _, cx| {
            s.workspace_apps.came(ask, said);
            cx.notify();
        });
    }

    /// Someone else removed YAPP's bot and added it again, which made a new one. Told
    /// that something changed, the app asks again and what's on screen follows: the new
    /// bot's message is Official, and the old one's still is.
    #[gpui::test]
    fn messages_on_screen_follow_when_the_bot_is_added_again(cx: &mut TestAppContext) {
        let (old, new) = (official_bot(), official_bot());
        let mut o = general(cx, &[&old, &new], vec![app(&old, true)]);
        assert!(badged(&mut o, "message 1"));
        assert!(!badged(&mut o, "message 2"), "not known yet");
        let before = asked(&mut o);
        let changed = yapp_client_core::ClientEvent::ChannelsChanged;
        o.shell(|s, _, cx| s.on_event(Some(changed), cx));
        assert_eq!(asked(&mut o), before + 1);
        assert!(badged(&mut o, "message 1"), "no flicker meanwhile");
        let now = answer(vec![app(&new, true)], vec![new.id, old.id]);
        came(&mut o, before + 1, now);
        // An answer from before that, late.
        came(&mut o, before, answer(vec![], vec![]));
        assert!(badged(&mut o, "message 2"));
        assert!(badged(&mut o, "message 1"), "it was");
    }

    /// Nothing told the app of it: a bot it doesn't know is reason enough to ask, once.
    #[gpui::test]
    fn an_unknown_bot_is_asked_about_once(cx: &mut TestAppContext) {
        let (ours, webhook) = (official_bot(), official_bot());
        let mut o = general(cx, &[&ours, &webhook], vec![]);
        asked(&mut o);
        assert_eq!(asked(&mut o), 1, "one ask for both");
        came(&mut o, 1, answer(vec![app(&ours, true)], vec![ours.id]));
        assert!(badged(&mut o, "message 1"));
        assert!(!badged(&mut o, "message 2"));
        assert_eq!(asked(&mut o), 1, "a webhook's bot is in no app");
    }
}
