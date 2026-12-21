//! The Apps page as assistive technology gets it: an installed app's card with its
//! state and actions, and a review naming what's approved.

use gpui::TestAppContext;
use time::macros::datetime;
use yapp_client_core::ClientHandle;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::{DeliveryDto, InstallationDto, PendingUpgradeDto};
use yapp_protocol::http::UserDto;

use super::AppsPage;
use super::review::Review;
use crate::a11y_tree;
use crate::remote::Remote;
use crate::theme::Theme;

pub(super) fn poll() -> InstallationDto {
    InstallationDto {
        id: InstallationId::new(),
        app_id: AppId::new(),
        workspace_id: WorkspaceId::new(),
        bot: UserDto {
            id: UserId::new(),
            username: "poll-bot".into(),
            display_name: "Poll".into(),
            avatar: None,
            bot: true,
        },
        manifest: serde_json::json!({"manifest": 1, "id": "com.example.poll",
            "name": "Poll", "version": "1.0.0", "host_api": "^1", "scopes": ["commands"]}),
        version: "1.0.0".into(),
        scopes: vec!["commands".into()],
        enabled: true,
        killed: false,
        paused: false,
        pending_upgrade: Some(PendingUpgradeDto {
            version: "1.2.0".into(),
            scopes: vec!["commands".into(), "members:read".into()],
        }),
        installed_at: datetime!(2026-12-16 10:00:00 UTC),
        last_delivery: Some(DeliveryDto {
            at: datetime!(2026-12-16 11:00:00 UTC),
            error: Some("HTTP 500".into()),
        }),
        needs_newer_server: false,
    }
}

#[gpui::test]
fn an_installed_app_shows_its_state_and_actions_and_its_upgrade_review(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("c.sqlite3"),
            UserId::new(),
        ))
        .unwrap();
    let installed = poll();
    let page = {
        let (rt, installed) = (rt.handle().clone(), installed.clone());
        move |_: &mut gpui::Window, _: &mut gpui::Context<AppsPage>| {
            let mut p = AppsPage::new(
                rt,
                client,
                Theme::load(false),
                (WorkspaceId::new(), "Friends".into()),
            );
            p.installations = Remote::Loaded(vec![installed]);
            p
        }
    };
    let (view, cx) = cx.add_window_view(page);

    let tree = a11y_tree::tree(cx);
    tree.labelled("Poll (bot), version 1.0.0, Running");
    for action in ["Disable", "New token", "Uninstall", "Review"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    tree.labelled("Choose a manifest…");
    tree.labelled("Paste a manifest");

    cx.update(|_, cx| {
        view.update(cx, |p, cx| {
            p.review = Review::upgrade(&installed);
            cx.notify();
        })
    });
    let tree = a11y_tree::tree(cx);
    tree.labelled("Upgrade Poll to 1.2.0?");
    assert_eq!(tree.labelled("Approve upgrade").role, "Button");
    assert!(
        tree.nodes
            .iter()
            .all(|n| n.label.as_deref() != Some("Choose a manifest…")),
        "the review takes Install's place"
    );
}
