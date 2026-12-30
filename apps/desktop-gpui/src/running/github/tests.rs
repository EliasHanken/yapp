//! The part of the GitHub page about channels' repositories, as assistive technology gets
//! it, and which parts of the page are whose.

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_domain::{ChannelId, Level, Repository, Role, Switch, Switches};

use super::*;
use crate::a11y_tree;
use crate::form::testing::offline_client;

struct Page<'a> {
    view: Entity<GitHubPage>,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    _kept: (tokio::runtime::Runtime, tempfile::TempDir),
}

/// The page for someone with only `switches`, with #deploys and #general there.
fn page<'a>(
    cx: &'a mut TestAppContext,
    switches: &[Switch],
    channels: &[(ChannelId, &str)],
) -> Page<'a> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let me = Standing::said(Role::Member, Level::Staff, Switches::of(switches));
    let workspace = WorkspaceId::new();
    client.pretend_all_to_run(workspace, me);
    let (jobs, theirs) = (crate::job::Jobs::on(rt.handle()), client.clone());
    let ws = (workspace, "Gamers".to_owned());
    let (view, cx) =
        cx.add_window_view(|_, cx| GitHubPage::new(jobs, theirs, Theme::load(false), ws, me, cx));
    let channels = channels.iter().map(|(id, name)| (*id, (*name).to_owned()));
    let channels = channels.collect();
    view.update(cx, |p, cx| {
        p.repositories
            .update(cx, |r, cx| r.pretend_channels(channels, cx))
    });
    cx.run_until_parked();
    Page {
        view,
        cx,
        client,
        _kept: (rt, dir),
    }
}

impl Page<'_> {
    fn labels(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        tree.nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    fn says(&mut self, words: &str) -> bool {
        self.labels().iter().any(|l| l.contains(words))
    }
}

#[gpui::test]
fn each_part_is_there_for_who_may_use_it(cx: &mut TestAppContext) {
    let deploys = ChannelId::new();
    let mut p = page(cx, &[Switch::ManageApps], &[(deploys, "deploys")]);
    assert!(p.says(repositories::WHAT_IT_DOES));
    assert!(!p.says("Show cards for GitHub links"), "not theirs");
    p.view.update(p.cx, |p, cx| {
        let switches = Switches::of(&[Switch::ManageWorkspace]);
        p.set_standing(Standing::said(Role::Member, Level::Staff, switches), cx)
    });
    p.cx.run_until_parked();
    assert!(!p.says(repositories::WHAT_IT_DOES));
    assert!(p.says("Show cards for GitHub links"));
}

#[gpui::test]
fn the_channels_that_have_a_repository_are_listed_to_take_it_away(cx: &mut TestAppContext) {
    let (deploys, general) = (ChannelId::new(), ChannelId::new());
    let channels = [(deploys, "deploys"), (general, "general")];
    let mut p = page(cx, &[Switch::ManageApps], &channels);
    let list = "Channels with a repository";
    assert!(!p.says(list), "none has one");
    let app = Repository::parse("acme/app").expect("a name");
    p.client.pretend_repository(deploys, Some(&app));
    p.view
        .update(p.cx, |p, cx| p.repositories.update(cx, |_, cx| cx.notify()));
    p.cx.run_until_parked();
    let tree = a11y_tree::tree(p.cx);
    tree.labelled(list);
    tree.labelled("#deploys: acme/app");
    let remove = tree.labelled("Remove acme/app from #deploys");
    assert!(remove.accepts("Click"));
    assert!(!p.says("#general:"), "it has none");
}

#[gpui::test]
fn what_is_no_repository_is_said_before_anything_is_sent(cx: &mut TestAppContext) {
    let deploys = ChannelId::new();
    let mut p = page(cx, &[Switch::ManageApps], &[(deploys, "deploys")]);
    let repositories = p.view.read_with(p.cx, |p, _| p.repositories.clone());
    repositories.update(p.cx, |r, cx| r.pretend_written("just-a-name", cx));
    p.cx.run_until_parked();
    repositories.update(p.cx, |r, cx| r.set(cx));
    p.cx.run_until_parked();
    assert!(p.says("That isn't a repository on GitHub. Write it as owner/name"));
}

#[gpui::test]
fn without_a_text_channel_there_is_nothing_to_set(cx: &mut TestAppContext) {
    let mut p = page(cx, &[Switch::ManageApps], &[]);
    assert!(!p.says("Set repository"));
}
