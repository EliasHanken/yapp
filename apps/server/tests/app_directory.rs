//! What every member sees of a workspace's apps (M3): `GET /v1/workspaces/{id}/apps/summary`
//! lists the apps at work there, each with its bot, name, description, who added it and
//! when, its commands and what it may do. It never carries how an app is run (its
//! manifest, webhook, tokens, secrets, pending upgrade or switch-off), and leaves out
//! apps that are disabled or switched off.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws};
use yapp_protocol::apps::{AppCommandDto, InstallAppResponse, WorkspaceAppsResponse};
use yapp_protocol::gateway::ServerFrame;

const WEBHOOK: &str = "https://bot.example.com/never-shown-to-members";

/// A poll app with a description, a command and a webhook, installed by alice.
async fn poll_app(c: &Ctx, alice: &str) -> InstallAppResponse {
    let installed = c
        .bot_app(
            alice,
            "com.example.poll",
            &["commands", "messages:write"],
            "description = \"Quick polls for the channel\"\n\
             [[commands]]\nname = \"poll\"\ndescription = \"Start a poll\"\n\
             usage = \"<question>\"\n",
        )
        .await;
    let r = c
        .http
        .put(c.url(&format!(
            "/v1/apps/{}/webhook",
            installed.installation.app_id
        )))
        .bearer_auth(alice)
        .json(&json!({ "url": WEBHOOK, "proof": { "password": support::PW } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    installed
}

impl Ctx {
    async fn summary(&self, token: &str) -> reqwest::Response {
        self.get(
            token,
            &format!("/v1/workspaces/{}/apps/summary", self.s.ws_a),
        )
        .await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_members_see_a_workspace_s_apps(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    poll_app(&c, &alice).await;

    // carol is in another workspace only: to her it isn't there, as for its members.
    let carol = c.login("carol").await;
    let r = c.summary(&carol).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let members = c
        .get(&carol, &format!("/v1/workspaces/{}/members", c.s.ws_a))
        .await;
    assert_eq!(
        members.status(),
        StatusCode::NOT_FOUND,
        "the same as elsewhere"
    );
    let r = c
        .http
        .get(c.url(&format!("/v1/workspaces/{}/apps/summary", c.s.ws_a)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_sees_what_an_app_is_and_may_do_never_how_it_is_run(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let installed = poll_app(&c, &alice).await;

    // bob is a plain member.
    let bob = c.login("bob").await;
    let r = c.summary(&bob).await;
    assert_eq!(r.status(), StatusCode::OK);
    let body = r.text().await.unwrap();
    let listed: WorkspaceAppsResponse = serde_json::from_str(&body).unwrap();
    let [app] = listed.apps.as_slice() else {
        panic!("one app: {body}")
    };
    assert_eq!(app.app_id, Some(installed.installation.app_id));
    assert_eq!(app.bot, installed.installation.bot);
    assert!(app.bot.bot);
    assert_eq!(app.name, "Poll");
    assert_eq!(
        app.description.as_deref(),
        Some("Quick polls for the channel")
    );
    let added_by = app.added_by.as_ref().expect("who added it");
    assert_eq!(added_by.id, c.s.alice);
    assert_eq!(app.added_at, installed.installation.installed_at);
    assert_eq!(
        app.commands,
        vec![AppCommandDto {
            name: "poll".into(),
            description: "Start a poll".into(),
            options: vec![],
        }]
    );
    assert_eq!(app.scopes, vec!["commands", "messages:write"]);

    // Nothing about how it's run, in any field.
    let json: Value = serde_json::from_str(&body).unwrap();
    // Sorted: serde_json may keep the order they were written in.
    let mut keys: Vec<&str> = json["apps"][0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "added_at",
            "added_by",
            "app_id",
            "bot",
            "commands",
            "description",
            "name",
            "scopes"
        ]
    );
    for never in [
        WEBHOOK,
        "webhook",
        "manifest",
        "com.example.poll",
        "token",
        "secret",
        "yapp_b_",
        "yapp_whsec_",
        "pending",
        "killed",
        "enabled",
        "installation",
        "usage",
        "host_api",
        &installed.token,
    ] {
        assert!(!body.contains(never), "{never:?} in {body}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn disabled_and_switched_off_apps_are_left_out(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = poll_app(&c, &alice).await;
    let other = c
        .bot_app(&alice, "com.example.other", &["messages:read"], "")
        .await;
    let names =
        |r: WorkspaceAppsResponse| -> Vec<String> { r.apps.into_iter().map(|a| a.name).collect() };
    let listed = c.summary(&bob).await.json().await.unwrap();
    assert_eq!(names(listed).len(), 2);

    let r = c.act(&alice, poll.installation.id, "disable").await;
    assert!(r.status().is_success());
    let listed: WorkspaceAppsResponse = c.summary(&bob).await.json().await.unwrap();
    assert_eq!(
        listed.apps.iter().map(|a| a.bot.id).collect::<Vec<_>>(),
        vec![other.installation.bot.id],
        "disabled is left out"
    );

    c.make_instance_admin("carol").await;
    let carol = c.login("carol").await;
    let r = c.set_killed(&carol, other.installation.app_id, true).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let listed: WorkspaceAppsResponse = c.summary(&bob).await.json().await.unwrap();
    assert!(
        listed.apps.is_empty(),
        "switched off is left out: {listed:?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn installs_from_before_know_who_added_them_from_the_audit_log(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    poll_app(&c, &alice).await;
    sqlx::query("UPDATE app_installations SET installed_by = NULL")
        .execute(&c.pool)
        .await
        .unwrap();
    // The migration's fill-in, run again on an install that has lost its installer.
    let migration = include_str!("../migrations/0038_app_installed_by.sql");
    let fill_in = &migration[migration.find("UPDATE").unwrap()..];
    sqlx::raw_sql(fill_in).execute(&c.pool).await.unwrap();

    let listed: WorkspaceAppsResponse = c.summary(&alice).await.json().await.unwrap();
    assert_eq!(
        listed.apps[0].added_by.as_ref().map(|u| u.id),
        Some(c.s.alice)
    );
}

/// How many times `ws` was told to fetch what it can see again, until it's been quiet
/// for `quiet`.
async fn told(ws: &mut Ws, quiet: Duration) -> usize {
    use futures_util::StreamExt as _;
    use tokio_tungstenite::tungstenite::Message;
    let mut times = 0;
    while let Ok(frame) = tokio::time::timeout(quiet, ws.next()).await {
        match frame {
            Some(Ok(Message::Text(t))) => {
                let frame = ServerFrame::decode(&t).unwrap();
                times += usize::from(matches!(frame, Some(ServerFrame::DirectoryChanged)));
            }
            Some(Ok(_)) => {}
            closed => panic!("the connection closed: {closed:?}"),
        }
    }
    times
}

/// Whoever has the workspace open learns that its apps changed, once a change and
/// without losing the connection. Nobody else does.
#[sqlx::test(migrations = "./migrations")]
async fn members_hear_when_an_app_comes_goes_or_is_switched(pool: PgPool) {
    const QUIET: Duration = Duration::from_millis(1500);
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    let mut bobs = c.gateway_with(&bob, &["resume.v1", "directory.v1"]).await;
    let mut carols = c.gateway_with(&carol, &["resume.v1", "directory.v1"]).await;

    let id = poll_app(&c, &alice).await.installation.id;
    assert_eq!(told(&mut bobs, QUIET).await, 1, "installed");
    for (what, times) in [("disable", 1), ("disable", 0), ("enable", 1), ("enable", 0)] {
        assert_eq!(c.act(&alice, id, what).await.status(), StatusCode::OK);
        assert_eq!(told(&mut bobs, QUIET).await, times, "{what}");
    }
    // Bob may do none of it, and trying tells nobody.
    assert!(!c.act(&bob, id, "disable").await.status().is_success());
    assert_eq!(told(&mut bobs, QUIET).await, 0, "refused");
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{id}")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(told(&mut bobs, QUIET).await, 1, "uninstalled");
    // carol is in another workspace.
    assert_eq!(told(&mut carols, QUIET).await, 0);
}
