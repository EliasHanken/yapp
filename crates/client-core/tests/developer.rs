//! The Developer page's calls (`apps.dev.v1`, Connect slice 3) against the real server:
//! a developer who isn't an instance admin registers an app, installs it, pauses and
//! resumes it, shares it, sends it a test event, reads where it's installed and its log
//! page by page, and gets a new webhook secret; someone else is refused each of these;
//! and a server without the feature is asked nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{AppId, InstallationId, UserId};
use yapp_protocol::apps::{AppLogOutcome, Approval};

const MANIFEST: &str = "manifest = 1\nid = \"alice.dice\"\nname = \"Dice\"\nversion = \"1.0.0\"\n\
                        host_api = \"^1\"\nscopes = [\"messages:write\"]\n";

async fn online(c: &ClientHandle) {
    assert!(
        eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        })
        .await
    );
}

/// Alice's Dice, registered and installed in her workspace A.
async fn dice(env: &Env, alice: &ClientHandle) -> (AppId, InstallationId) {
    let registered = alice.register_app(MANIFEST).await.unwrap();
    let installed = alice
        .install_app(
            env.s.ws_a,
            registered.app.id,
            Approval {
                version: "1.0.0".into(),
                scopes: vec!["messages:write".into()],
                actions: Vec::new(),
            },
            support::proof(),
        )
        .await
        .unwrap();
    (registered.app.id, installed.installation.id)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_developer_pauses_shares_tests_and_rotates_their_app(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(alice.server_has_apps_dev());
    let (app, installation) = dice(&env, &alice).await;

    let installed = alice.app_installations(app).await.unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].id, installation);
    assert_eq!(installed[0].workspace_name.as_deref(), Some("Workspace A"));
    assert!(installed[0].enabled && !installed[0].paused);

    // Paused, every installation behaves as disabled: no test event.
    let paused = alice.set_app_paused(app, true).await.unwrap();
    assert!(paused.paused);
    assert!(alice.app_installations(app).await.unwrap()[0].paused);
    let refused = alice.send_test_event(installation).await.unwrap_err();
    assert!(
        matches!(&refused, ClientError::Refused(why) if why.contains("paused")),
        "{refused:?}"
    );
    let resumed = alice.set_app_paused(app, false).await.unwrap();
    assert!(!resumed.paused);
    alice.send_test_event(installation).await.unwrap();

    assert!(!resumed.shared, "private by default");
    assert!(alice.set_app_shared(app, true).await.unwrap().shared);
    assert!(alice.app(app).await.unwrap().shared);

    let fresh = alice.rotate_webhook_secret(app).await.unwrap();
    // Plain `assert!`s: a failure never prints a secret.
    assert!(fresh.webhook_secret.starts_with("yapp_whsec_"));
    assert!(!format!("{fresh:?}").contains(&fresh.webhook_secret));
    assert!(fresh.previous_until > time::OffsetDateTime::now_utc());
    alice.end_webhook_secret_overlap(app).await.unwrap();
    alice.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_else_is_refused_every_developer_call(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (app, installation) = dice(&env, &alice).await;
    let bob = env.client("bob").await;
    online(&bob).await;

    let not_found = |r: Result<(), ClientError>, what: &str| {
        assert!(matches!(r, Err(ClientError::NotFound)), "{what}: {r:?}");
    };
    not_found(bob.set_app_paused(app, true).await.map(drop), "pause");
    not_found(bob.set_app_shared(app, true).await.map(drop), "share");
    not_found(bob.app_installations(app).await.map(drop), "installations");
    not_found(bob.app_log(app, None, false).await.map(drop), "log");
    not_found(bob.rotate_webhook_secret(app).await.map(drop), "rotate");
    not_found(bob.end_webhook_secret_overlap(app).await, "end overlap");
    // A member who doesn't manage the workspace can't send its bot a test.
    assert!(bob.send_test_event(installation).await.is_err());
    assert!(!alice.app(app).await.unwrap().paused, "nothing changed");
    alice.shutdown().await;
    bob.shutdown().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_log_comes_newest_first_in_pages_with_an_errors_filter(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (app, installation) = dice(&env, &alice).await;
    // 60 rows, oldest first: every tenth a failure.
    for n in 0..60 {
        let failed = n % 10 == 0;
        sqlx::query(
            "INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome, \
             status, error, latency_ms, attempt) \
             VALUES ($1, $2, $3, 'delivery', 'message.created', $4, $5, $6, 120, 1)",
        )
        .bind(app.as_uuid())
        .bind(installation.as_uuid())
        .bind(env.s.ws_a.as_uuid())
        .bind(if failed { "failed" } else { "delivered" })
        .bind(failed.then_some(500_i16))
        .bind(failed.then_some("http_5xx"))
        .execute(&env.pool)
        .await
        .unwrap();
    }

    let first = alice.app_log(app, None, false).await.unwrap();
    assert_eq!(first.entries.len(), 50);
    assert!(first.entries.windows(2).all(|w| w[0].id > w[1].id));
    assert_eq!(
        first.entries[0].workspace_name.as_deref(),
        Some("Workspace A")
    );
    let before = first.next_before.expect("more");
    let rest = alice.app_log(app, Some(before), false).await.unwrap();
    assert_eq!(rest.entries.len(), 10);
    assert_eq!(rest.next_before, None);

    let errors = alice.app_log(app, None, true).await.unwrap();
    assert_eq!(errors.entries.len(), 6);
    assert!(
        errors
            .entries
            .iter()
            .all(|e| e.outcome == AppLogOutcome::Failed && e.status == Some(500))
    );
    alice.shutdown().await;
}

#[tokio::test]
async fn a_server_without_the_developer_page_is_asked_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let client = ClientHandle::open_offline(&dir.path().join("c.sqlite3"), UserId::new())
        .await
        .unwrap();
    assert!(!client.server_has_apps_dev());
    let app = AppId::new();
    let outdated = |r: Result<(), ClientError>| matches!(r, Err(ClientError::ServerOutdated));
    assert!(outdated(client.set_app_paused(app, true).await.map(drop)));
    assert!(outdated(client.app_installations(app).await.map(drop)));
    assert!(outdated(client.app_log(app, None, true).await.map(drop)));
    assert!(outdated(
        client.send_test_event(InstallationId::new()).await
    ));
    assert!(outdated(client.rotate_webhook_secret(app).await.map(drop)));
    assert!(outdated(client.end_webhook_secret_overlap(app).await));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_the_feature_is_refused_here_not_there(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (app, installation) = dice(&env, &alice).await;
    // Online, to a server that would accept every call: only the gate refuses.
    alice.pretend_server_lacks_apps_dev_for_tests();
    let outdated = |r: Result<(), ClientError>| matches!(r, Err(ClientError::ServerOutdated));
    assert!(outdated(alice.set_app_paused(app, true).await.map(drop)));
    assert!(outdated(alice.set_app_shared(app, true).await.map(drop)));
    assert!(outdated(alice.app_installations(app).await.map(drop)));
    assert!(outdated(alice.app_log(app, None, false).await.map(drop)));
    assert!(outdated(alice.send_test_event(installation).await));
    assert!(outdated(alice.rotate_webhook_secret(app).await.map(drop)));
    assert!(outdated(alice.end_webhook_secret_overlap(app).await));
    // Nothing reached the server: the app is neither paused nor shared.
    let seen = alice.app(app).await.unwrap();
    assert!(!seen.paused && !seen.shared);
    alice.shutdown().await;
}
