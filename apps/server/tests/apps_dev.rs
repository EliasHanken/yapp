//! The Developer page's server side (Connect slice 2, docs/plans/2026-12-20-connect.md,
//! threats T74 and T75): an app's delivery log, metadata only, for its developer alone;
//! where it's installed; `app.ping` test events through the real path, limited per app
//! and caller and refused while the installation can't act; webhook secrets sealed at
//! rest and rotated with an overlap.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_gateway;
#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::http::StatusCode as AxumStatus;
use hooks::{Hook, MESSAGE_EVENTS, PATIENCE, quick};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use time::OffsetDateTime;
use yapp_domain::{AppId, InstallationId};
use yapp_protocol::apps::{
    AppLogEntryDto, AppLogKind, AppLogOutcome, AppLogResponse, DeveloperInstallationsResponse,
    WebhookSecretResponse,
};
use yapp_protocol::events::Event;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::signing;
use yapp_server::two_factor::Key;

const PING_ONLY: &str = "events = [\"app.installed\"]\n";

impl Ctx {
    async fn log(&self, token: &str, app: AppId, query: &str) -> reqwest::Response {
        self.get(token, &format!("/v1/apps/{app}/log{query}")).await
    }

    async fn log_page(&self, token: &str, app: AppId, query: &str) -> AppLogResponse {
        let r = self.log(token, app, query).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// Wait until `app`'s log, newest first, has an entry `pick` takes.
    async fn logged(
        &self,
        token: &str,
        app: AppId,
        what: &str,
        pick: impl Fn(&AppLogEntryDto) -> bool,
    ) -> AppLogEntryDto {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let page = self.log_page(token, app, "").await;
            if let Some(found) = page.entries.into_iter().find(|e| pick(e)) {
                return found;
            }
            assert!(Instant::now() < deadline, "{what} in the log");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn test_event(&self, token: &str, id: InstallationId) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/installations/{id}/test-event"),
            &json!({}),
        )
        .await
    }

    async fn rotate_secret(&self, token: &str, app: AppId) -> reqwest::Response {
        self.post_json(token, &format!("/v1/apps/{app}/webhook-secret"), &json!({}))
            .await
    }

    async fn end_overlap(&self, token: &str, app: AppId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/apps/{app}/webhook-secret/previous")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn developer_installations(&self, token: &str, app: AppId) -> reqwest::Response {
        self.get(token, &format!("/v1/apps/{app}/installations"))
            .await
    }

    /// Everything stored about `app`'s log, as text.
    async fn stored_log(&self, app: AppId) -> String {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT row_to_json(l)::text FROM app_log l WHERE app_id = $1 ORDER BY id",
        )
        .bind(app.as_uuid())
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.join("\n")
    }
}

/// A port nothing listens on: bound, then let go.
async fn closed_port() -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap()
}

/// A webhook that answers 200 after `wait`.
async fn slow_webhook(wait: Duration) -> SocketAddr {
    let slow = axum::Router::new().route(
        "/hook",
        axum::routing::post(move || async move {
            tokio::time::sleep(wait).await;
            AxumStatus::OK
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, slow).await });
    addr
}

/// The `v1=` signatures a delivery carried, in order.
fn signatures(header: &str) -> Vec<String> {
    header.split(',').map(str::to_owned).collect()
}

/// A config whose sealing key the test keeps, for a second server on the same database.
fn keyed(key: &Key) -> Config {
    Config {
        two_factor_key: key.clone(),
        ..quick()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn webhook_secrets_are_sealed_at_rest(pool: PgPool) {
    let key = Key::random().unwrap();
    let mut c = Ctx::with_config(pool, keyed(&key)).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (app, _) = c
        .hooked_app(&alice, "com.example.sealed", &[], PING_ONLY, Some(addr))
        .await;
    // Nothing of the secret is in the row: no plaintext, and not in the sealed bytes.
    let (plain, sealed): (Option<String>, Vec<u8>) =
        sqlx::query_as("SELECT webhook_secret, webhook_secret_ct FROM apps WHERE id = $1")
            .bind(app.app.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(plain, None);
    let tail = &app.webhook_secret.as_bytes()["yapp_whsec_".len()..];
    assert!(!sealed.windows(tail.len()).any(|w| w == tail));
    // Still signed with it.
    let got = hook.until("app.installed", |g| !g.is_empty()).await;
    let ts: i64 = got[0].header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        got[0].header("YAPP-Signature"),
        signing::signature(&app.webhook_secret, ts, &got[0].body)
    );

    // An app from before sealing: its secret as it was stored. The next start seals it,
    // and events are still signed with it.
    sqlx::query(
        "UPDATE apps SET webhook_secret = 'yapp_whsec_from_before', webhook_secret_ct = NULL, \
         webhook_secret_nonce = NULL WHERE id = $1",
    )
    .bind(app.app.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let restarted = yapp_server::app::spawn(
        yapp_server::app::AppState::with_config(c.pool.clone(), keyed(&key)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    std::mem::replace(&mut c.srv, restarted)
        .shutdown()
        .await
        .unwrap();
    let (plain, sealed): (Option<String>, Option<Vec<u8>>) =
        sqlx::query_as("SELECT webhook_secret, webhook_secret_ct FROM apps WHERE id = $1")
            .bind(app.app.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(plain, None, "sealed at start");
    assert!(sealed.is_some());
    let r = c
        .test_event(&alice, installation_of(&c, app.app.id).await)
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = hook.until("app.ping", |g| g.len() >= 2).await;
    let ts: i64 = got[1].header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        got[1].header("YAPP-Signature"),
        signing::signature("yapp_whsec_from_before", ts, &got[1].body)
    );
}

/// A server restored without its key file makes a new one: no app's secret opens. It
/// says how many at start, and signs nothing: each attempt fails as `no_secret`, and
/// nothing goes out unsigned.
#[sqlx::test(migrations = "./migrations")]
async fn a_secret_that_doesnt_open_signs_nothing(pool: PgPool) {
    let key = Key::random().unwrap();
    let mut c = Ctx::with_config(pool, keyed(&key)).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(0).await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.lost-key", &[], PING_ONLY, Some(addr))
        .await;
    hook.until("app.installed", |g| !g.is_empty()).await;
    assert_eq!(
        yapp_server::apps::secrets::unopenable(&c.pool, &key)
            .await
            .unwrap(),
        0
    );

    let other = Key::random().unwrap();
    let restarted = yapp_server::app::spawn(
        yapp_server::app::AppState::with_config(c.pool.clone(), keyed(&other)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    std::mem::replace(&mut c.srv, restarted)
        .shutdown()
        .await
        .unwrap();
    assert_eq!(
        yapp_server::apps::secrets::unopenable(&c.pool, &other)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        c.test_event(&alice, installed.installation.id)
            .await
            .status(),
        StatusCode::ACCEPTED
    );
    let failed = c
        .logged(&alice, app.app.id, "the failed ping", |e| {
            e.what == "app.ping"
        })
        .await;
    assert_eq!(failed.outcome, AppLogOutcome::Failed);
    assert_eq!(failed.error.as_deref(), Some("no_secret"));
    assert_eq!(hook.received().len(), 1, "nothing sent unsigned");
}

/// The secret before a rotation is deleted once its overlap is over, not just unused.
#[sqlx::test(migrations = "./migrations")]
async fn a_lapsed_previous_secret_is_forgotten(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (lapsed, _) = c
        .hooked_app(&alice, "com.example.lapsed", &[], PING_ONLY, None)
        .await;
    let (live, _) = c
        .hooked_app(&alice, "com.example.overlapping", &[], PING_ONLY, None)
        .await;
    for app in [lapsed.app.id, live.app.id] {
        assert_eq!(c.rotate_secret(&alice, app).await.status(), StatusCode::OK);
    }
    sqlx::query(
        "UPDATE apps SET webhook_previous_until = now() - interval '1 second' WHERE id = $1",
    )
    .bind(lapsed.app.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        yapp_server::apps::secrets::forget_lapsed(&c.pool)
            .await
            .unwrap(),
        1
    );
    let previous = |app: AppId| {
        let pool = c.pool.clone();
        async move {
            sqlx::query_as::<_, (Option<Vec<u8>>, Option<Vec<u8>>, Option<OffsetDateTime>)>(
                "SELECT webhook_previous_ct, webhook_previous_nonce, webhook_previous_until \
                 FROM apps WHERE id = $1",
            )
            .bind(app.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(previous(lapsed.app.id).await, (None, None, None));
    let (ct, nonce, until) = previous(live.app.id).await;
    assert!(
        ct.is_some() && nonce.is_some() && until.is_some(),
        "still overlapping"
    );
}

async fn installation_of(c: &Ctx, app: AppId) -> InstallationId {
    let id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM app_installations WHERE app_id = $1 LIMIT 1")
            .bind(app.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    InstallationId::from_uuid(id)
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_secret_signs_beside_the_old_one_until_the_overlap_ends(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let (hook, addr) = Hook::start(0).await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.rotate", &[], PING_ONLY, Some(addr))
        .await;
    hook.until("app.installed", |g| g.len() == 1).await;

    // Only its developer: anyone else, an instance admin too, finds no such app.
    c.make_instance_admin("carol").await;
    assert_eq!(
        c.rotate_secret(&carol, app.app.id).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.end_overlap(&carol, app.app.id).await,
        StatusCode::NOT_FOUND
    );

    let before = OffsetDateTime::now_utc();
    let r = c.rotate_secret(&alice, app.app.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let rotated: WebhookSecretResponse = r.json().await.unwrap();
    assert!(rotated.webhook_secret.starts_with("yapp_whsec_"));
    assert_ne!(rotated.webhook_secret, app.webhook_secret);
    let overlap = rotated.previous_until - before;
    assert!(
        overlap > time::Duration::hours(23)
            && overlap <= time::Duration::hours(24) + time::Duration::minutes(1),
        "{overlap}"
    );

    // Both sign, the new one first.
    c.test_event(&alice, installed.installation.id).await;
    let got = hook.until("a ping", |g| g.len() == 2).await;
    let ts: i64 = got[1].header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        signatures(got[1].header("YAPP-Signature")),
        [
            signing::signature(&rotated.webhook_secret, ts, &got[1].body),
            signing::signature(&app.webhook_secret, ts, &got[1].body),
        ]
    );

    // Ending the overlap leaves the new one alone.
    assert_eq!(
        c.end_overlap(&alice, app.app.id).await,
        StatusCode::NO_CONTENT
    );
    c.test_event(&alice, installed.installation.id).await;
    let got = hook.until("another ping", |g| g.len() == 3).await;
    let ts: i64 = got[2].header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        got[2].header("YAPP-Signature"),
        signing::signature(&rotated.webhook_secret, ts, &got[2].body)
    );
    let left: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT webhook_previous_ct FROM apps WHERE id = $1")
            .bind(app.app.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(left, None, "the old secret is gone, not just unused");

    // An overlap that ran out signs with the new one only, even before anything tidies.
    let again: WebhookSecretResponse = c
        .rotate_secret(&alice, app.app.id)
        .await
        .json()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE apps SET webhook_previous_until = now() - interval '1 second' WHERE id = $1",
    )
    .bind(app.app.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    c.test_event(&alice, installed.installation.id).await;
    let got = hook.until("a last ping", |g| g.len() == 4).await;
    let ts: i64 = got[3].header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        got[3].header("YAPP-Signature"),
        signing::signature(&again.webhook_secret, ts, &got[3].body)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_developer_reads_the_log(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (app, _) = c
        .hooked_app(&alice, "com.example.mine", &[], PING_ONLY, None)
        .await;
    // Bob is in the workspace that has it; carol runs another and is an instance admin.
    c.make_instance_admin("carol").await;
    for (who, token) in [("bob", &bob), ("carol", &carol)] {
        let r = c.log(token, app.app.id, "").await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{who}'s log");
        let r = c.developer_installations(token, app.app.id).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{who}'s installations");
    }
    let r = c.log(&alice, AppId::new(), "").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "no such app");
    assert_eq!(c.log(&alice, app.app.id, "").await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_log_row_holds_no_text(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(1).await;
    let (app, installed) = c
        .hooked_app(
            &alice,
            "com.example.quiet",
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let said = c
        .says(&alice, c.s.a_general, "rosebud is the password")
        .await;
    hook.until("the retry", |g| {
        g.iter()
            .any(|r| r.answered.is_success() && r.header("YAPP-Event") == "message.created")
    })
    .await;
    // The installed event first (it failed once, as the first request), then the message.
    let delivered = c
        .logged(&alice, app.app.id, "the delivered message", |e| {
            e.what == "message.created" && e.outcome == AppLogOutcome::Delivered
        })
        .await;
    assert_eq!(delivered.kind, AppLogKind::Delivery);
    assert_eq!(delivered.installation_id, installed.installation.id);
    assert_eq!(delivered.workspace_id, c.s.ws_a);
    assert_eq!(delivered.workspace_name.as_deref(), Some("Workspace A"));
    assert!(delivered.latency_ms.is_some());
    assert_eq!(delivered.error, None);
    let failed = c
        .logged(&alice, app.app.id, "the first failure", |e| {
            e.outcome == AppLogOutcome::Failed
        })
        .await;
    assert_eq!(failed.status, Some(500));
    assert_eq!(failed.error.as_deref(), Some("http_5xx"));
    assert_eq!(failed.attempt, Some(1));

    let shown = c.log(&alice, app.app.id, "").await.text().await.unwrap();
    let stored = c.stored_log(app.app.id).await;
    for (what, secret) in [
        ("the message", "rosebud".to_owned()),
        ("the channel", c.s.a_general.to_string()),
        ("the message id", said.to_string()),
        ("the webhook", addr.to_string()),
        ("the webhook secret", app.webhook_secret.clone()),
        ("the bot token", installed.token.clone()),
    ] {
        assert!(!shown.contains(&secret), "{what} in the log's answer");
        assert!(!stored.contains(&secret), "{what} in the log's rows");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_strangers_workspace_is_unnamed_in_the_log(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let (hook, addr) = Hook::start(0).await;
    let (app, ours) = c
        .hooked_app(&alice, "com.example.shared", &[], PING_ONLY, Some(addr))
        .await;
    c.patch_app(&alice, app.app.id, json!({ "shared": true }))
        .await;
    // Carol, who alice shares no workspace with, installs it into hers.
    let r = c.install(&carol, c.s.ws_b, app.app.id, "1.0.0", &[]).await;
    assert_eq!(r.status(), StatusCode::OK);
    hook.until("both installs", |g| g.len() == 2).await;
    let theirs = c
        .logged(&alice, app.app.id, "carol's install", |e| {
            e.workspace_id == c.s.ws_b
        })
        .await;
    assert_eq!(theirs.workspace_name, None);
    let mine = c
        .logged(&alice, app.app.id, "alice's install", |e| {
            e.workspace_id == c.s.ws_a
        })
        .await;
    assert_eq!(mine.workspace_name.as_deref(), Some("Workspace A"));

    let r = c.developer_installations(&alice, app.app.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let raw: Value = r.json().await.unwrap();
    let list: DeveloperInstallationsResponse = serde_json::from_value(raw.clone()).unwrap();
    let names: Vec<_> = list
        .installations
        .iter()
        .map(|i| (i.id == ours.installation.id, i.workspace_name.clone()))
        .collect();
    assert_eq!(
        names,
        [(true, Some("Workspace A".to_owned())), (false, None)]
    );
    assert!(list.installations[1].last_delivery.is_some());
    // No one in either workspace: no bot, no members, no installer.
    let text = raw.to_string();
    for word in [
        "carol",
        "Carol",
        "alice",
        "Alice",
        "bot",
        "member",
        "Workspace B",
    ] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn network_failures_are_logged_in_coarse_words(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            delivery: DeliveryConfig {
                // Windows answers a closed port only after its SYN retries (about 2 s),
                // so the timeout leaves room for that and the slow hook outlasts it.
                timeout: Duration::from_secs(4),
                retry_after: vec![Duration::from_secs(60)],
                ..quick().delivery
            },
            ..Config::default()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (_plain_hook, plain) = Hook::start(0).await;
    for (id, url, word) in [
        (
            "com.example.unreachable",
            format!("http://{}/hook", closed_port().await),
            "unreachable",
        ),
        (
            "com.example.slow",
            format!(
                "http://{}/hook",
                slow_webhook(Duration::from_secs(10)).await
            ),
            "timeout",
        ),
        // A TLS hello to a plain HTTP server.
        ("com.example.tls", format!("https://{plain}/hook"), "tls"),
    ] {
        let (app, _) = c.hooked_app(&alice, id, &[], PING_ONLY, None).await;
        let r = c.set_webhook(&alice, app.app.id, json!(url)).await;
        assert_eq!(r.status(), StatusCode::OK, "{id}");
        c.test_event(&alice, installation_of(&c, app.app.id).await)
            .await;
        let failed = c
            .logged(&alice, app.app.id, id, |e| {
                e.outcome == AppLogOutcome::Failed
            })
            .await;
        assert_eq!(failed.error.as_deref(), Some(word), "{id}");
        assert_eq!(failed.status, None, "{id}");
        let stored = c.stored_log(app.app.id).await;
        assert!(
            !stored.contains("127.0.0.1"),
            "{id}: an address in {stored}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_address_the_guard_refuses_is_logged_as_blocked(pool: PgPool) {
    // Real delivery settings: no development webhooks.
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.inward", &[], PING_ONLY, None)
        .await;
    sqlx::query("UPDATE apps SET webhook_url = 'https://169.254.169.254/latest' WHERE id = $1")
        .bind(app.app.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.test_event(&alice, installed.installation.id).await;
    let failed = c
        .logged(&alice, app.app.id, "the refusal", |e| {
            e.outcome == AppLogOutcome::Failed
        })
        .await;
    assert_eq!(failed.error.as_deref(), Some("blocked"));
    assert!(!c.stored_log(app.app.id).await.contains("169.254"));
}

#[sqlx::test(migrations = "./migrations")]
async fn api_refusals_are_logged_by_route_never_by_id_or_body(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            app_log_api_errors: (3, Duration::from_secs(60)),
            ..quick()
        },
    )
    .await;
    let alice = c.login("alice").await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.reader", &["messages:read"], "", None)
        .await;
    let bot = &installed.token;
    // Posting without messages:write.
    let path = format!("/v1/bot/channels/{}/messages", c.s.a_general);
    let r = c
        .post_json(
            bot,
            &path,
            &json!({ "body": "rosebud", "client_message_id": uuid::Uuid::now_v7() }),
        )
        .await;
    assert_eq!(error_code(r).await, "missing_scope");
    let refused = c
        .logged(&alice, app.app.id, "the refusal", |e| {
            e.kind == AppLogKind::Api
        })
        .await;
    assert_eq!(refused.what, "POST /v1/bot/channels/{id}/messages");
    assert_eq!(refused.outcome, AppLogOutcome::Refused);
    assert_eq!(refused.status, Some(403));
    assert_eq!(refused.error.as_deref(), Some("missing_scope"));
    assert_eq!(refused.detail.as_deref(), Some("messages:write"));
    // A body it can't read: the reason, never the body.
    let r = c
        .http
        .post(c.url(&path))
        .bearer_auth(bot)
        .header("content-type", "application/json")
        .body("{\"body\": \"rosebud\"")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    c.logged(&alice, app.app.id, "the unreadable body", |e| {
        e.error.as_deref() == Some("invalid_request")
    })
    .await;
    // A query string never makes it in.
    let r = c
        .get(
            bot,
            &format!("/v1/bot/channels/{}/messages?before=rosebud", c.s.a_private),
        )
        .await;
    assert!(r.status().is_client_error());
    let stored = c.stored_log(app.app.id).await;
    for secret in [
        "rosebud",
        &c.s.a_general.to_string(),
        &c.s.a_private.to_string(),
        bot,
    ] {
        assert!(!stored.contains(secret), "{secret} in {stored}");
    }
    // A hammering bot writes three rows a minute here, and no more.
    for _ in 0..5 {
        c.post_json(
            bot,
            &path,
            &json!({ "body": "x", "client_message_id": uuid::Uuid::now_v7() }),
        )
        .await;
    }
    let api_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app_log WHERE app_id = $1 AND kind = 'api'")
            .bind(app.app.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(api_rows, 3);
    // Nobody's token, nobody's log.
    let r = c.get("yapp_b_not_a_token", "/v1/bot/me").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn test_events_travel_the_real_path(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    // By webhook, signed, with nothing in it.
    let (hook, addr) = Hook::start(0).await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.pinged", &[], PING_ONLY, Some(addr))
        .await;
    let r = c.test_event(&alice, installed.installation.id).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = hook
        .until("the ping", |g| {
            g.iter().any(|r| r.header("YAPP-Event") == "app.ping")
        })
        .await;
    let ping = got
        .iter()
        .find(|r| r.header("YAPP-Event") == "app.ping")
        .unwrap();
    let envelope = ping.envelope();
    assert!(matches!(envelope.event, Event::AppPing(_)));
    assert_eq!(envelope.installation_id, installed.installation.id);
    let body: Value = serde_json::from_slice(&ping.body).unwrap();
    assert_eq!(body["data"], json!({}));
    let ts: i64 = ping.header("YAPP-Timestamp").parse().unwrap();
    assert_eq!(
        ping.header("YAPP-Signature"),
        signing::signature(&app.webhook_secret, ts, &ping.body)
    );
    c.logged(&alice, app.app.id, "the delivered ping", |e| {
        e.what == "app.ping" && e.outcome == AppLogOutcome::Delivered
    })
    .await;

    // Who may: its developer and the workspace's managers. A member is refused; anyone
    // outside the workspace finds nothing.
    assert_eq!(
        c.test_event(&bob, installed.installation.id).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.test_event(&carol, installed.installation.id)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.test_event(&alice, InstallationId::new()).await.status(),
        StatusCode::NOT_FOUND
    );

    // Over the bot gateway, for an app without a webhook.
    let (_, by_gateway) = c
        .hooked_app(&alice, "com.example.gatewayed", &[], "", None)
        .await;
    let mut ws = bot_gateway::gateway(&c, &by_gateway.token).await;
    let r = c.test_event(&alice, by_gateway.installation.id).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let deadline = Instant::now() + PATIENCE;
    loop {
        let e = bot_gateway::event(&mut ws).await;
        bot_gateway::ack(&mut ws, e.delivery_id).await;
        if matches!(e.event, Event::AppPing(_)) {
            break;
        }
        assert!(Instant::now() < deadline, "the ping over the gateway");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn no_test_event_while_disabled_paused_or_killed(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.stopped", &[], PING_ONLY, None)
        .await;
    let id = installed.installation.id;
    // Carol runs another workspace: to her it isn't there, whatever its state.
    let carol = c.login("carol").await;
    let unseen = |r: reqwest::Response| assert_eq!(r.status(), StatusCode::NOT_FOUND);
    c.act(&alice, id, "disable").await;
    assert_eq!(
        error_code(c.test_event(&alice, id).await).await,
        "app_disabled"
    );
    unseen(c.test_event(&carol, id).await);
    c.act(&alice, id, "enable").await;
    c.patch_app(&alice, app.app.id, json!({ "paused": true }))
        .await;
    assert_eq!(
        error_code(c.test_event(&alice, id).await).await,
        "app_paused"
    );
    unseen(c.test_event(&carol, id).await);
    c.patch_app(&alice, app.app.id, json!({ "paused": false }))
        .await;
    // Alice is an instance admin as well as its developer (see `register`).
    assert_eq!(
        c.set_killed(&alice, app.app.id, true).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        error_code(c.test_event(&alice, id).await).await,
        "app_killed"
    );
    unseen(c.test_event(&carol, id).await);
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM app_events WHERE type = 'app.ping'")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(queued, 0);
    c.set_killed(&alice, app.app.id, false).await;
    assert_eq!(
        c.test_event(&alice, id).await.status(),
        StatusCode::ACCEPTED
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn test_events_are_limited_per_caller(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (_, installed) = c
        .hooked_app(&alice, "com.example.limited", &[], PING_ONLY, None)
        .await;
    let id = installed.installation.id;
    // Bob runs Workspace A with alice.
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let bob = c.login("bob").await;
    for n in 0..10 {
        assert_eq!(
            c.test_event(&alice, id).await.status(),
            StatusCode::ACCEPTED,
            "{n}"
        );
    }
    let r = c.test_event(&alice, id).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "apps");
    // Alice's budget is hers: bob still may.
    assert_eq!(c.test_event(&bob, id).await.status(), StatusCode::ACCEPTED);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_the_bot_may_no_longer_get_is_logged_as_dropped(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (hook, addr) = Hook::start(usize::MAX).await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.dropped", &[], PING_ONLY, Some(addr))
        .await;
    hook.until("a failing try", |g| !g.is_empty()).await;
    c.act(&alice, installed.installation.id, "disable").await;
    let dropped = c
        .logged(&alice, app.app.id, "the drop", |e| {
            e.outcome == AppLogOutcome::Dropped
        })
        .await;
    assert_eq!(dropped.what, "app.installed");
    assert_eq!(dropped.error.as_deref(), Some("not_allowed"));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_pages_newest_first_and_filters_errors(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.paged", &[], PING_ONLY, None)
        .await;
    for n in 0..120 {
        let outcome = if n % 3 == 0 { "failed" } else { "delivered" };
        sqlx::query(
            "INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome) \
             VALUES ($1, $2, $3, 'delivery', 'message.created', $4)",
        )
        .bind(app.app.id.as_uuid())
        .bind(installed.installation.id.as_uuid())
        .bind(c.s.ws_a.as_uuid())
        .bind(outcome)
        .execute(&c.pool)
        .await
        .unwrap();
    }
    let first = c.log_page(&alice, app.app.id, "").await;
    assert_eq!(first.entries.len(), 50);
    assert!(
        first.entries.windows(2).all(|w| w[0].id > w[1].id),
        "newest first"
    );
    let before = first.next_before.unwrap();
    assert_eq!(before, first.entries[49].id);
    let second = c
        .log_page(&alice, app.app.id, &format!("?before={before}"))
        .await;
    assert!(second.entries.iter().all(|e| e.id < before));
    let errors = c.log_page(&alice, app.app.id, "?errors=true").await;
    assert_eq!(errors.entries.len(), 40);
    assert!(
        errors
            .entries
            .iter()
            .all(|e| e.outcome != AppLogOutcome::Delivered)
    );
    assert_eq!(errors.next_before, None);
    let r = c.log(&alice, app.app.id, "?before=soon").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_keeps_three_days_and_500_rows_an_app(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let (app, installed) = c
        .hooked_app(&alice, "com.example.kept", &[], PING_ONLY, None)
        .await;
    let (other, other_installed) = c
        .hooked_app(&alice, "com.example.other", &[], PING_ONLY, None)
        .await;
    let insert = "INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome, at) \
                  SELECT $1, $2, $3, 'delivery', 'message.created', 'delivered', \
                  now() - make_interval(secs => $4) FROM generate_series(1, $5)";
    for (app, installation, age_s, rows) in [
        (
            app.app.id,
            installed.installation.id,
            4.0 * 24.0 * 3600.0,
            10,
        ),
        (app.app.id, installed.installation.id, 60.0, 600),
        (other.app.id, other_installed.installation.id, 60.0, 20),
    ] {
        sqlx::query(insert)
            .bind(app.as_uuid())
            .bind(installation.as_uuid())
            .bind(c.s.ws_a.as_uuid())
            .bind(age_s)
            .bind(rows)
            .execute(&c.pool)
            .await
            .unwrap();
    }
    yapp_server::apps::app_log::prune(&c.pool).await.unwrap();
    let count = |app: AppId| {
        let pool = c.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM app_log WHERE app_id = $1")
                .bind(app.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(count(app.app.id).await, 500);
    assert_eq!(count(other.app.id).await, 20);
    let oldest: OffsetDateTime =
        sqlx::query_scalar("SELECT min(at) FROM app_log WHERE app_id = $1")
            .bind(app.app.id.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert!(OffsetDateTime::now_utc() - oldest < time::Duration::days(3));
}
