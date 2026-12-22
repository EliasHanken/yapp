//! Sending crash reports from the client (beta slice 8): only with the person's consent,
//! only to a server that takes them, and a report the server refuses for good is
//! deleted while one it limits waits.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, SystemTime};

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::crash_reports::Delivery;
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_crash::store::{Consent, Store};
use yapp_protocol::crash::{CrashKind, CrashReportRequest};
use yapp_server::app::Config;

const T: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

fn report(fingerprint: &str) -> CrashReportRequest {
    CrashReportRequest {
        app_version: "0.0.3".into(),
        os: "macos".into(),
        arch: "aarch64".into(),
        kind: CrashKind::Panic,
        fingerprint: fingerprint.into(),
        summary: "called `Option::unwrap()` on a `None` value".into(),
        location: Some("apps/desktop-gpui/src/shell.rs:10:5".into()),
        thread: Some("main".into()),
        frames: vec!["yapp_gpui::shell::Shell::select_channel".into()],
    }
}

fn store_with(fingerprints: &[&str]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path().join("crash-reports"));
    let now = SystemTime::now();
    for (n, fp) in fingerprints.iter().enumerate() {
        let at = now - Duration::from_secs(60) + Duration::from_millis(n as u64);
        store.add(&report(fp), at).unwrap();
    }
    (dir, store)
}

async fn kept(env: &Env) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM crash_reports")
        .fetch_one(&env.pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_is_sent_without_consent(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let (_dir, store) = store_with(&["0000000000000001", "0000000000000002"]);
    assert_eq!(store.consent(), Consent::Ask);
    assert!(
        bob.send_waiting_crash_reports(&store).await.is_empty(),
        "ask"
    );
    assert_eq!(store.pending(SystemTime::now()).len(), 2);
    // Send, from the after-crash sheet: this one report.
    let first = store.pending(SystemTime::now()).remove(0);
    assert_eq!(bob.send_crash_report(&store, &first).await, Delivery::Sent);
    assert_eq!(store.pending(SystemTime::now()).len(), 1);
    // Always: the rest go.
    store.set_consent(Consent::Always).unwrap();
    assert_eq!(
        bob.send_waiting_crash_reports(&store).await,
        [Delivery::Sent]
    );
    assert!(store.pending(SystemTime::now()).is_empty());
    assert_eq!(kept(&env).await, 2);
    // Never: what waits is deleted, and nothing is sent.
    let (_dir, store) = store_with(&["0000000000000003"]);
    store.set_consent(Consent::Never).unwrap();
    assert!(store.pending(SystemTime::now()).is_empty());
    assert!(bob.send_waiting_crash_reports(&store).await.is_empty());
    assert_eq!(kept(&env).await, 2);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_report_waits_for_a_server_that_takes_them(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    // Before Ready, the client doesn't know whether the server takes reports.
    assert!(!bob.server_takes_crash_reports());
    let (_dir, store) = store_with(&["0000000000000001"]);
    store.set_consent(Consent::Always).unwrap();
    let pending = store.pending(SystemTime::now()).remove(0);
    assert_eq!(
        bob.send_crash_report(&store, &pending).await,
        Delivery::Waiting
    );
    assert!(bob.send_waiting_crash_reports(&store).await.is_empty());
    assert_eq!(store.pending(SystemTime::now()).len(), 1, "kept");
    assert_eq!(kept(&env).await, 0, "nothing requested");
    online(&bob).await;
    assert!(bob.server_takes_crash_reports());
    assert_eq!(
        bob.send_waiting_crash_reports(&store).await,
        [Delivery::Sent]
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_report_is_deleted_and_a_limited_one_waits(pool: PgPool) {
    let config = Config {
        // Every request counts against the hour, a refused one too.
        crash_reports_per_user: (2, Duration::from_secs(60 * 60)),
        ..server_config()
    };
    let env = Env::with_config(pool, config).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    // A bad fingerprint is refused for good; the next is taken; the one after is limited.
    let (_dir, store) = store_with(&["NOT-HEX-AT-ALL!!", "0000000000000002", "0000000000000003"]);
    store.set_consent(Consent::Always).unwrap();
    assert_eq!(
        bob.send_waiting_crash_reports(&store).await,
        [Delivery::Refused, Delivery::Sent, Delivery::Waiting]
    );
    let left = store.pending(SystemTime::now());
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].report.fingerprint, "0000000000000003");
}
