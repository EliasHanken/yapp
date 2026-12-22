//! Incoming webhooks in the app's core (`webhooks.v1`, docs/plans/2026-12-19-webhooks.md),
//! against the real server: an admin makes one and gets its URLs to copy, a script posts
//! through it, a new URL stops the old one, deleting stops it for good, and a member is
//! refused.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use sqlx::PgPool;
use support::{Env, eventually, http};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};

async fn online(c: &ClientHandle) {
    assert!(
        eventually(Duration::from_secs(10), || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

async fn send(url: &str, text: &str) -> StatusCode {
    http()
        .post(url)
        .json(&serde_json::json!({ "text": text }))
        .send()
        .await
        .unwrap()
        .status()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_admin_makes_renews_and_deletes_a_webhook(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(alice.server_has_webhooks());
    let (ws, general) = (env.s.ws_a, env.s.a_general);

    let made = alice
        .create_webhook(ws, general, "  Deploys  ")
        .await
        .unwrap();
    assert_eq!(made.webhook.name, "Deploys");
    let origin = env.origin().to_string();
    let origin = origin.trim_end_matches('/');
    assert!(
        made.url
            .starts_with(&format!("{origin}/v1/hooks/{}/", made.webhook.id)),
        "the URL is on the server this app reaches"
    );
    // Plain `assert!`s: a failure never prints a secret.
    assert!(made.github_url == format!("{}/github", made.url));
    assert!(made.github_secret.starts_with("yapp_whsig_"));
    let shown = format!("{made:?}");
    assert!(
        !shown.contains(&made.url) && !shown.contains(&made.github_secret),
        "Debug shows no secret"
    );

    assert_eq!(
        send(&made.url, "Deployed v1.2").await,
        StatusCode::NO_CONTENT
    );
    let listed = alice.webhooks(ws).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].last_used_at.is_some());

    let renewed = alice.regenerate_webhook(made.webhook.id).await.unwrap();
    assert!(renewed.url != made.url, "a new URL");
    assert_eq!(send(&made.url, "old").await, StatusCode::NOT_FOUND);
    assert_eq!(send(&renewed.url, "new").await, StatusCode::NO_CONTENT);

    alice.delete_webhook(made.webhook.id).await.unwrap();
    assert!(alice.webhooks(ws).await.unwrap().is_empty());
    assert_eq!(send(&renewed.url, "gone").await, StatusCode::NOT_FOUND);
    let e = alice.delete_webhook(made.webhook.id).await.unwrap_err();
    assert!(matches!(e, ClientError::NotFound), "{e:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_member_is_refused_and_a_bad_name_says_why(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let e = bob
        .create_webhook(env.s.ws_a, env.s.a_general, "CI")
        .await
        .unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");
    let e = bob.webhooks(env.s.ws_a).await.unwrap_err();
    assert!(matches!(e, ClientError::Forbidden), "{e:?}");

    let alice = env.client("alice").await;
    online(&alice).await;
    let e = alice
        .create_webhook(env.s.ws_a, env.s.a_general, "")
        .await
        .unwrap_err();
    assert!(
        matches!(&e, ClientError::Refused(m) if !m.is_empty()),
        "{e:?}"
    );
}
