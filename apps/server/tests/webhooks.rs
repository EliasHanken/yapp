//! Incoming webhooks (`webhooks.v1`, docs/plans/2026-12-19-webhooks.md): a workspace's
//! owner and admins make a secret URL for a channel; whatever is posted to it appears
//! there from the webhook's bot. GitHub deliveries must carry GitHub's signature.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
mod support;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use hmac::{KeyInit as _, Mac as _};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code, next_matching};
use yapp_domain::{ChannelId, WebhookId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, HistoryResponse, MessageDto};
use yapp_protocol::webhooks::{WebhookCreatedResponse, WebhookDto, WebhooksResponse};
use yapp_server::app::Config;

impl Ctx {
    async fn create_webhook(
        &self,
        token: &str,
        ws: WorkspaceId,
        channel: ChannelId,
        name: &str,
    ) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/workspaces/{ws}/webhooks"),
            &json!({ "name": name, "channel_id": channel, "proof": { "password": support::PW } }),
        )
        .await
    }

    async fn webhook(
        &self,
        token: &str,
        ws: WorkspaceId,
        channel: ChannelId,
        name: &str,
    ) -> WebhookCreatedResponse {
        let r = self.create_webhook(token, ws, channel, name).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn webhooks(&self, token: &str, ws: WorkspaceId) -> Vec<WebhookDto> {
        let r = self
            .get(token, &format!("/v1/workspaces/{ws}/webhooks"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<WebhooksResponse>().await.unwrap().webhooks
    }

    async fn regenerate(&self, token: &str, id: WebhookId) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/webhooks/{id}/regenerate"),
            &json!({ "proof": { "password": support::PW } }),
        )
        .await
    }

    /// Post `body` as JSON to a hook `path`, with no session.
    async fn hook(&self, path: &str, body: &Value) -> reqwest::Response {
        self.http
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    /// A GitHub delivery of `event` to `path`'s GitHub route, signed with `secret` if
    /// given.
    async fn github(
        &self,
        path: &str,
        event: &str,
        delivery: &str,
        body: &[u8],
        secret: Option<&str>,
    ) -> reqwest::Response {
        let mut req = self
            .http
            .post(self.url(&format!("{path}/github")))
            .header("content-type", "application/json")
            .header("x-github-event", event)
            .header("x-github-delivery", delivery)
            .body(body.to_vec());
        if let Some(secret) = secret {
            req = req.header("x-hub-signature-256", sign(secret, body));
        }
        req.send().await.unwrap()
    }

    async fn latest(&self, token: &str, channel: ChannelId) -> Vec<MessageDto> {
        let r = self
            .get(token, &format!("/v1/channels/{channel}/messages"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<HistoryResponse>().await.unwrap().messages
    }

    async fn audit(&self, token: &str, ws: WorkspaceId) -> AuditLogResponse {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/audit")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }
}

fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

const DELIVERY: &str = "72d3162e-cc78-11e3-81ab-4c9367dc0958";

fn pull_request_opened() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "action": "opened",
        "number": 12,
        "pull_request": {
            "number": 12,
            "title": "Add webhooks, cc @bob",
            "html_url": "https://github.com/yapp/yapp/pull/12",
            "merged": false
        },
        "repository": {
            "full_name": "yapp/yapp",
            "html_url": "https://github.com/yapp/yapp"
        },
        "sender": { "login": "octocat" }
    }))
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn only_owners_and_admins_manage_webhooks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let (_, moderator) = c.joined("mona", ws, "moderator").await;
    let (_, admin) = c.joined("adam", ws, "admin").await;
    let general = c.s.a_general;

    for (who, token) in [("a member", &bob), ("a moderator", &moderator)] {
        let r = c.create_webhook(token, ws, general, "CI").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{who} makes one");
        let r = c.get(token, &format!("/v1/workspaces/{ws}/webhooks")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{who} lists them");
    }
    // Outside the workspace none of it exists.
    let r = c.create_webhook(&carol, ws, general, "CI").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    // An admin may, and so may the owner.
    let made = c.webhook(&admin, ws, general, "CI").await;
    assert_eq!(made.webhook.name, "CI");
    assert_eq!(made.webhook.channel_id, general);
    assert!(made.webhook.bot.bot, "posts with the Bot badge");
    assert_eq!(made.webhook.bot.display_name, "CI");
    assert!(made.webhook.last_used_at.is_none());
    let id = made.webhook.id;
    assert!(
        made.secrets
            .path
            .starts_with(&format!("/v1/hooks/{id}/yapp_wh_")),
        "the URL names the webhook and carries its token"
    );
    assert!(made.secrets.github_secret.starts_with("yapp_whsig_"));
    let listed = c.webhooks(&alice, ws).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(
        listed[0].created_by.as_ref().map(|u| u.username.as_str()),
        Some("adam")
    );

    // Members, moderators and outsiders can't renew or delete it.
    for token in [&bob, &moderator] {
        assert_eq!(
            c.regenerate(token, id).await.status(),
            StatusCode::FORBIDDEN
        );
        let r = c.delete(token, &format!("/v1/webhooks/{id}")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(
        c.regenerate(&carol, id).await.status(),
        StatusCode::NOT_FOUND
    );
    let r = c.delete(&carol, &format!("/v1/webhooks/{id}")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Carol's own workspace doesn't see it either.
    let r = c.create_webhook(&carol, c.s.ws_b, general, "CI").await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "a channel of another workspace"
    );
    assert!(c.webhooks(&carol, c.s.ws_b).await.is_empty());

    assert_eq!(c.regenerate(&alice, id).await.status(), StatusCode::OK);
    let r = c.delete(&alice, &format!("/v1/webhooks/{id}")).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.webhooks(&alice, ws).await.is_empty());
}

/// A new address may let its bot in, or keep it out: it's kept out with whoever holds it.
#[sqlx::test(migrations = "./migrations")]
async fn a_renewed_webhook_has_open_apps_ask_who_is_there(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let id = (c.webhook(&alice, c.s.ws_a, c.s.a_general, "CI").await)
        .webhook
        .id;
    let mut bob = c.gateway_with(&bob, &["directory.v1"]).await;
    let renewed = c.regenerate(&alice, id).await;
    assert_eq!(renewed.status(), StatusCode::OK);
    next_matching(&mut bob, "the lists again", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_needs_a_channel_its_maker_can_read_and_a_proper_name(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (_, admin) = c.joined("adam", ws, "admin").await;
    // Adam isn't in the private channel.
    let r = c.create_webhook(&admin, ws, c.s.a_private, "CI").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    for bad in ["", "   ", "a\u{202e}b", "line\nbreak", &"x".repeat(65)] {
        let r = c.create_webhook(&admin, ws, c.s.a_general, bad).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_outside_a_private_channel_cant_see_renew_or_delete_its_webhooks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (_, admin) = c.joined("adam", ws, "admin").await;
    let private = c.webhook(&alice, ws, c.s.a_private, "Private").await;
    let public = c.webhook(&alice, ws, c.s.a_general, "Public").await;
    let id = private.webhook.id;

    // Adam isn't in the private channel: renewing would hand him a URL that posts there.
    assert_eq!(
        c.regenerate(&admin, id).await.status(),
        StatusCode::NOT_FOUND
    );
    let r = c.delete(&admin, &format!("/v1/webhooks/{id}")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // The list doesn't name a channel he can't read.
    let listed = c.webhooks(&admin, ws).await;
    assert_eq!(
        listed.iter().map(|w| w.id).collect::<Vec<_>>(),
        vec![public.webhook.id]
    );
    // The old URL still works: nothing changed.
    let r = c
        .hook(&private.secrets.path, &json!({ "text": "still here" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    // Alice, who reads it, sees both.
    assert_eq!(c.webhooks(&alice, ws).await.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_posts_as_its_bot(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let made = c.webhook(&alice, ws, c.s.a_general, "Deploys").await;

    let r = c
        .hook(
            &made.secrets.path,
            &json!({ "text": "Deployed **v1.2**", "username": "Alice", "avatar_url": "https://evil.example/a.png" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let messages = c.latest(&bob, c.s.a_general).await;
    let last = messages.last().unwrap();
    assert_eq!(last.body, "Deployed **v1.2**");
    assert_eq!(last.author.id, made.webhook.bot.id);
    assert!(last.author.bot);
    assert_eq!(
        last.author.display_name, "Deploys",
        "never the name it sent"
    );
    assert!(last.author.avatar.is_none());

    let listed = c.webhooks(&alice, ws).await;
    assert!(listed[0].last_used_at.is_some(), "last used is shown");

    // Into a private channel: its bot is in that channel, and only its readers see it.
    let private = c.webhook(&alice, ws, c.s.a_private, "Private").await;
    let r = c
        .hook(&private.secrets.path, &json!({ "text": "psst" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.latest(&alice, c.s.a_private).await.last().unwrap().body,
        "psst"
    );
    let r = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_private))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn every_wrong_url_is_the_same_404(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let one = c.webhook(&alice, c.s.ws_a, c.s.a_general, "One").await;
    let two = c.webhook(&alice, c.s.ws_a, c.s.a_general, "Two").await;
    let token_of = |path: &str| path.rsplit('/').next().unwrap().to_owned();
    let (one_id, two_token) = (one.webhook.id, token_of(&two.secrets.path));
    let body = json!({ "text": "hi" });
    let mut answers = Vec::new();
    for path in [
        format!("/v1/hooks/{one_id}/yapp_wh_wrong"),
        // Another webhook's token doesn't open this one.
        format!("/v1/hooks/{one_id}/{two_token}"),
        format!("/v1/hooks/{}/{two_token}", WebhookId::new()),
        format!("/v1/hooks/not-an-id/{two_token}"),
    ] {
        let r = c.hook(&path, &body).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "a wrong URL");
        answers.push(r.text().await.unwrap());
    }
    assert!(answers.windows(2).all(|w| w[0] == w[1]), "{answers:?}");
    assert!(c.latest(&alice, c.s.a_general).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_url_stops_the_old_one_and_its_secret(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let old = c.webhook(&alice, c.s.ws_a, c.s.a_general, "GitHub").await;
    let r = c.regenerate(&alice, old.webhook.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let new: WebhookCreatedResponse = r.json().await.unwrap();
    assert_eq!(new.webhook.id, old.webhook.id);
    assert_eq!(new.webhook.bot.id, old.webhook.bot.id, "the same bot");
    // Plain `assert!`s: a failure never prints a secret.
    assert!(new.secrets.path != old.secrets.path);
    assert!(new.secrets.github_secret != old.secrets.github_secret);

    let r = c.hook(&old.secrets.path, &json!({ "text": "old" })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let body = pull_request_opened();
    let r = c
        .github(
            &new.secrets.path,
            "pull_request",
            DELIVERY,
            &body,
            Some(&old.secrets.github_secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "the old secret");
    let r = c.hook(&new.secrets.path, &json!({ "text": "new" })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_stops_the_url_and_keeps_its_messages(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "CI").await;
    let r = c
        .hook(&made.secrets.path, &json!({ "text": "green" }))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .delete(&alice, &format!("/v1/webhooks/{}", made.webhook.id))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let r = c
        .hook(&made.secrets.path, &json!({ "text": "again" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let messages = c.latest(&alice, c.s.a_general).await;
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].author.display_name, "CI",
        "its messages keep their author"
    );
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(c.s.ws_a.as_uuid())
    .bind(made.webhook.bot.id.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert!(!member, "its bot left the workspace");
    let r = c
        .delete(&alice, &format!("/v1/webhooks/{}", made.webhook.id))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_channel_takes_its_webhooks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let channel = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "builds", "public").await;
    let made = c.webhook(&alice, c.s.ws_a, channel, "CI").await;
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.hook(&made.secrets.path, &json!({ "text": "hi" })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(c.webhooks(&alice, c.s.ws_a).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn github_deliveries_need_their_signature(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "GitHub").await;
    let (path, secret) = (&made.secrets.path, made.secrets.github_secret.as_str());
    let body = pull_request_opened();

    let r = c.github(path, "pull_request", DELIVERY, &body, None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "missing");
    let r = c
        .github(
            path,
            "pull_request",
            DELIVERY,
            &body,
            Some("yapp_whsig_not-it"),
        )
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "wrong");
    let token = path.rsplit('/').next().unwrap();
    let r = c
        .github(path, "pull_request", DELIVERY, &body, Some(token))
        .await;
    assert_eq!(
        r.status(),
        StatusCode::UNAUTHORIZED,
        "the URL's token isn't the secret"
    );
    // A body changed after signing.
    let mut changed = body.clone();
    changed.extend_from_slice(b" ");
    let r = c
        .http
        .post(c.url(&format!("{path}/github")))
        .header("content-type", "application/json")
        .header("x-github-event", "pull_request")
        .header("x-hub-signature-256", sign(secret, &body))
        .body(changed)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "changed");
    assert!(c.latest(&alice, c.s.a_general).await.is_empty());

    let r = c
        .github(path, "pull_request", DELIVERY, &body, Some(secret))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let messages = c.latest(&alice, c.s.a_general).await;
    assert_eq!(messages.len(), 1);
    let text = &messages[0].body;
    assert!(text.contains("**octocat** opened"), "{text}");
    assert!(
        text.contains("[#12 Add webhooks, cc ＠bob](https://github.com/yapp/yapp/pull/12)"),
        "{text}"
    );
    assert!(
        !yapp_domain::mentions(text, "bob"),
        "GitHub's @bob isn't ours"
    );

    // GitHub redelivering the same delivery doesn't post twice.
    let r = c
        .github(path, "pull_request", DELIVERY, &body, Some(secret))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.latest(&alice, c.s.a_general).await.len(), 1);

    // A ping, and events we don't show, post nothing.
    let ping = serde_json::to_vec(&json!({ "zen": "Keep it logically awesome." })).unwrap();
    let r = c
        .github(
            path,
            "ping",
            "a4f0f0f0-0000-0000-0000-000000000001",
            &ping,
            Some(secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let star = serde_json::to_vec(&json!({ "action": "created" })).unwrap();
    let r = c
        .github(
            path,
            "star",
            "a4f0f0f0-0000-0000-0000-000000000002",
            &star,
            Some(secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.latest(&alice, c.s.a_general).await.len(), 1);

    // GitHub's form encoding is refused with words on what to choose.
    let form = b"payload=%7B%7D".to_vec();
    let r = c
        .http
        .post(c.url(&format!("{path}/github")))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-github-event", "pull_request")
        .header("x-hub-signature-256", sign(secret, &form))
        .body(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let v: Value = r.json().await.unwrap();
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("application/json"),
        "{v}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn bodies_are_bounded(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "CI").await;
    let path = &made.secrets.path;
    let r = c
        .hook(path, &json!({ "text": "x".repeat(40 * 1024) }))
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    for bad in [
        json!({ "text": "" }),
        json!({ "text": "y".repeat(4001) }),
        json!({}),
    ] {
        let r = c.hook(path, &bad).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    let r = c
        .http
        .post(c.url(path))
        .header("content-type", "text/plain")
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let huge = vec![b' '; 1024 * 1024 + 1];
    let r = c
        .github(
            path,
            "push",
            DELIVERY,
            &huge,
            Some(&made.secrets.github_secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // Big GitHub deliveries under the limit are fine.
    let mut big: Value = serde_json::from_slice(&pull_request_opened()).unwrap();
    big["pull_request"]["body"] = json!("z".repeat(300 * 1024));
    let big = serde_json::to_vec(&big).unwrap();
    let r = c
        .github(
            path,
            "pull_request",
            DELIVERY,
            &big,
            Some(&made.secrets.github_secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.latest(&alice, c.s.a_general).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn posts_are_limited_per_webhook_and_per_workspace(pool: PgPool) {
    let config = Config {
        webhook_posts: (2, Duration::from_secs(60)),
        webhook_posts_per_workspace: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let one = c.webhook(&alice, c.s.ws_a, c.s.a_general, "One").await;
    let two = c.webhook(&alice, c.s.ws_a, c.s.a_general, "Two").await;
    // Wrong tokens count against nobody's budget.
    for _ in 0..5 {
        let r = c
            .hook(
                &format!("/v1/hooks/{}/yapp_wh_wrong", one.webhook.id),
                &json!({ "text": "x" }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    let body = json!({ "text": "build" });
    for _ in 0..2 {
        assert_eq!(
            c.hook(&one.secrets.path, &body).await.status(),
            StatusCode::NO_CONTENT
        );
    }
    let r = c.hook(&one.secrets.path, &body).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "per webhook");
    assert!(r.headers().get("retry-after").is_some());
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["limit"], "webhooks", "{v}");
    // The other webhook has its own budget, until the workspace's runs out.
    assert_eq!(
        c.hook(&two.secrets.path, &body).await.status(),
        StatusCode::NO_CONTENT
    );
    let r = c.hook(&two.secrets.path, &body).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "per workspace");
    assert_eq!(c.latest(&alice, c.s.a_general).await.len(), 3);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_can_switch_webhooks_off(pool: PgPool) {
    let config = Config {
        incoming_webhooks: false,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "CI").await;
    let r = c.hook(&made.secrets.path, &json!({ "text": "hi" })).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = pull_request_opened();
    let r = c
        .github(
            &made.secrets.path,
            "pull_request",
            DELIVERY,
            &body,
            Some(&made.secrets.github_secret),
        )
        .await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(c.latest(&alice, c.s.a_general).await.is_empty());
    // Managing them still works, so they can be deleted.
    let r = c
        .delete(&alice, &format!("/v1/webhooks/{}", made.webhook.id))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_has_at_most_fifty(pool: PgPool) {
    // Each asks for the password, and those are counted.
    let config = Config {
        login_attempts: (1000, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    for n in 0..yapp_protocol::webhooks::MAX_WEBHOOKS_PER_WORKSPACE {
        c.webhook(&alice, c.s.ws_a, c.s.a_general, &format!("Hook {n}"))
            .await;
    }
    let r = c
        .create_webhook(&alice, c.s.ws_a, c.s.a_general, "One too many")
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_names_the_webhook_and_never_its_secrets(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "GitHub").await;
    let r = c.regenerate(&alice, made.webhook.id).await;
    let renewed: WebhookCreatedResponse = r.json().await.unwrap();
    let r = c
        .delete(&alice, &format!("/v1/webhooks/{}", made.webhook.id))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let log = c.audit(&alice, c.s.ws_a).await;
    let ours: Vec<_> = log
        .entries
        .iter()
        .filter(|e| {
            matches!(
                e.action,
                AuditAction::WebhookCreated
                    | AuditAction::WebhookRegenerated
                    | AuditAction::WebhookDeleted
            )
        })
        .collect();
    assert_eq!(
        ours.iter().map(|e| e.action).collect::<Vec<_>>(),
        [
            AuditAction::WebhookDeleted,
            AuditAction::WebhookRegenerated,
            AuditAction::WebhookCreated
        ]
    );
    for e in &ours {
        assert_eq!(e.actor.as_ref().unwrap().id, c.s.alice);
        assert_eq!(e.target.as_ref().unwrap().id, made.webhook.bot.id);
        assert_eq!(e.detail, "GitHub in #general");
    }
    let raw = serde_json::to_string(&log).unwrap();
    for secrets in [&made.secrets, &renewed.secrets] {
        let token = secrets.path.rsplit('/').next().unwrap();
        assert!(!raw.contains(token), "a token in the audit log");
        assert!(
            !raw.contains(secrets.github_secret.as_str()),
            "a secret in the audit log"
        );
    }
}

/// Moderators read the log too, and one says where it posts.
#[sqlx::test(migrations = "./migrations")]
async fn the_log_names_a_private_channel_only_to_those_in_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (ws, alice) = (c.s.ws_a, c.login("alice").await);
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let (_, adam) = c.joined("adam", ws, "admin").await;
    for channel in [c.s.a_private, c.s.a_general] {
        let made = c.webhook(&alice, ws, channel, "GitHub").await.webhook.id;
        assert_eq!(c.regenerate(&alice, made).await.status(), StatusCode::OK);
        let r = c.delete(&alice, &format!("/v1/webhooks/{made}")).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let named = async |who: &str| {
        let entries = c.audit(who, ws).await.entries;
        let of = |channel: &str| {
            entries
                .iter()
                .filter(|e| e.detail.ends_with(channel))
                .count()
        };
        (of("#private"), of("#general"))
    };
    assert_eq!(named(&mira).await, (0, 3));
    assert_eq!(named(&adam).await, (3, 3));
    // Entries from before they said which channel: for admins only, as nobody can tell.
    sqlx::query("UPDATE audit_log SET channel_id = NULL")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(named(&mira).await, (0, 0));
    assert_eq!(named(&adam).await, (3, 3));
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything this test binary logs, from every thread (see tests/two_factor.rs).
fn all_logs() -> &'static Buf {
    static LOGS: OnceLock<Buf> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("the only global subscriber");
        buf
    })
}

#[sqlx::test(migrations = "./migrations")]
async fn tokens_secrets_and_bodies_are_never_logged(pool: PgPool) {
    let buf = all_logs();
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let made = c.webhook(&alice, c.s.ws_a, c.s.a_general, "GitHub").await;
    let path = made.secrets.path.clone();
    let token = path.rsplit('/').next().unwrap().to_owned();
    let secret = made.secrets.github_secret.clone();
    let text = "a-body-nobody-logs-7d1f";
    c.hook(&path, &json!({ "text": text })).await;
    c.hook(
        &format!("/v1/hooks/{}/{token}x", made.webhook.id),
        &json!({ "text": text }),
    )
    .await;
    let body = pull_request_opened();
    c.github(&path, "pull_request", DELIVERY, &body, Some(&secret))
        .await;
    c.github(&path, "pull_request", DELIVERY, &body, Some("wrong"))
        .await;
    let renewed: WebhookCreatedResponse = c
        .regenerate(&alice, made.webhook.id)
        .await
        .json()
        .await
        .unwrap();

    let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let new_token = renewed.secrets.path.rsplit('/').next().unwrap().to_owned();
    for (what, s) in [
        ("the token", token.as_str()),
        ("the GitHub secret", secret.as_str()),
        ("the new token", new_token.as_str()),
        (
            "the new GitHub secret",
            renewed.secrets.github_secret.as_str(),
        ),
        ("a body", text),
        ("a GitHub title", "Add webhooks"),
    ] {
        assert!(!logs.contains(s), "{what} was logged");
    }
}
