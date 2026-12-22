//! Crash reports (beta slice 8, docs/plans/2026-12-18-beta-slice8.md, T68): an app sends
//! one after the person agreed; the server keeps it scrubbed and without who sent it, for
//! 90 days, within per-account and per-server limits.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::SinkExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_protocol::crash::CrashKind;
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::version::{CRASH_REPORTS, FEATURES};
use yapp_server::app::Config;
use yapp_server::crash_reports::{self, CrashFilter};

fn report(fingerprint: &str) -> Value {
    json!({
        "app_version": "0.0.3",
        "os": "macos 15.2",
        "arch": "aarch64",
        "kind": "panic",
        "fingerprint": fingerprint,
        "summary": "called `Option::unwrap()` on a `None` value",
        "location": "apps/desktop-gpui/src/message_list.rs:412:31",
        "thread": "main",
        "frames": ["yapp_gpui::shell::Shell::select_channel"],
    })
}

const FP: &str = "8f3c1e0a9b2d4c17";

impl Ctx {
    async fn send_crash(&self, token: &str, body: &Value) -> reqwest::Response {
        self.post_json(token, "/v1/crash-reports", body).await
    }

    async fn stored(&self) -> Vec<Value> {
        sqlx::query_scalar("SELECT body FROM crash_reports ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_crash_report_is_kept_without_who_sent_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let r = c.send_crash(&bob, &report(FP)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.stored().await, [report(FP)]);
    // Nothing in the table could say who: no column holds a user, session or address.
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'crash_reports' ORDER BY ordinal_position",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(
        columns,
        [
            "id",
            "received_at",
            "app_version",
            "os",
            "arch",
            "kind",
            "fingerprint",
            "body",
            "repeats"
        ]
    );
    let body = c.stored().await.remove(0).to_string();
    for who in ["bob", &c.s.bob.to_string(), "127.0.0.1"] {
        assert!(!body.contains(who), "{who} in {body}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_endpoint_refuses_large_or_too_many_reports(pool: PgPool) {
    let config = Config {
        crash_reports_per_user: (3, Duration::from_secs(60 * 60)),
        crash_reports_per_day: 4,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut big = report(FP);
    big["frames"] = json!(vec!["f".repeat(300); 120]);
    let r = c.send_crash(&bob, &big).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    for fp in ["0000000000000001", "0000000000000002", "0000000000000003"] {
        let r = c.send_crash(&bob, &report(fp)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let r = c.send_crash(&bob, &report("0000000000000004")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "bob's hour");
    // The server's day, across accounts: alice's first fills it, her second is refused.
    let r = c.send_crash(&alice, &report("00000000000000a1")).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.send_crash(&alice, &report("00000000000000a2")).await;
    assert_eq!(
        r.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the server's day"
    );
    assert_eq!(c.stored().await.len(), 4);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_with_unknown_fields_or_bad_shapes_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let mut cases = Vec::new();
    let mut extra = report(FP);
    extra["user_id"] = json!("someone");
    cases.push(extra);
    let mut unknown_kind = report(FP);
    unknown_kind["kind"] = json!("hang");
    cases.push(unknown_kind);
    let mut frames = report(FP);
    frames["frames"] = json!(vec!["f"; 65]);
    cases.push(frames);
    let mut summary = report(FP);
    summary["summary"] = json!("s".repeat(301));
    cases.push(summary);
    cases.push(report("NOT-A-FINGERPRINT"));
    for (i, body) in cases.iter().enumerate() {
        let r = c.send_crash(&bob, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "case {i}");
        assert_eq!(error_code(r).await, "invalid_request", "case {i}");
    }
    assert!(c.stored().await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn the_server_scrubs_what_a_modified_app_sends(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let mut sly = report(FP);
    sly["summary"] = json!("token yapp_s_8f3K2mQ9xL4vT7wR1zB6 from 10.1.2.3 for bob@example.org");
    sly["frames"] = json!([
        "at \"my secret message\"",
        "code 7KQ2-M9XD-4TZP-81LD",
        "7KQ2-M9XD-4TZP-81LD+0x10",
        "api-ms-win-core-synch-l1-2-0.dll+0x1a2b"
    ]);
    let r = c.send_crash(&bob, &sly).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let kept = c.stored().await.remove(0);
    assert_eq!(kept["summary"], "token <redacted> from <ip> for <email>");
    assert_eq!(
        kept["frames"],
        json!([
            "at \"…\"",
            "code <redacted>",
            "<redacted>+0x10",
            "api-ms-win-core-synch-l1-2-0.dll+0x1a2b"
        ])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_expire_after_90_days(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    for fp in ["0000000000000001", "0000000000000002"] {
        let r = c.send_crash(&bob, &report(fp)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    sqlx::query(
        "UPDATE crash_reports SET received_at = now() - interval '91 days'
         WHERE fingerprint = '0000000000000001'",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    // Not how many it took: the server's own first pass may only come now, and take them.
    crash_reports::sweep(&c.pool, OffsetDateTime::now_utc())
        .await
        .unwrap();
    let left = c.stored().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["fingerprint"], "0000000000000002");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_signed_in_apps_send_crash_reports(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let r = c
        .http
        .post(c.url("/v1/crash-reports"))
        .json(&report(FP))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(c.stored().await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn the_server_says_it_takes_crash_reports(pool: PgPool) {
    assert!(FEATURES.contains(&CRASH_REPORTS));
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: bob,
        features: vec![CRASH_REPORTS.to_owned()],
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    let features = support::next_matching(&mut ws, "ready", |f| match f {
        ServerFrame::Ready(r) => Some(r.features),
        _ => None,
    })
    .await;
    assert_eq!(features, [CRASH_REPORTS]);
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_crashes_groups_by_fingerprint(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let (older, newer) = ("00000000000000aa", "00000000000000bb");
    for fp in [older, newer, newer] {
        let r = c.send_crash(&bob, &report(fp)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    sqlx::query(
        "UPDATE crash_reports SET received_at = now() - interval '1 day'
         WHERE fingerprint = $1",
    )
    .bind(older)
    .execute(&c.pool)
    .await
    .unwrap();
    let groups = crash_reports::groups(&c.pool, &CrashFilter::default())
        .await
        .unwrap();
    let counts: Vec<_> = groups
        .iter()
        .map(|g| (g.fingerprint.as_str(), g.count))
        .collect();
    assert_eq!(counts, [(newer, 2), (older, 1)], "most recently seen first");
    assert_eq!(groups[0].versions, ["0.0.3"]);
    let recent = CrashFilter {
        since: Some(OffsetDateTime::now_utc() - time::Duration::hours(1)),
        ..CrashFilter::default()
    };
    let groups = crash_reports::groups(&c.pool, &recent).await.unwrap();
    assert_eq!(groups.len(), 1);
    let natives = CrashFilter {
        kind: Some(CrashKind::Native),
        ..CrashFilter::default()
    };
    assert!(
        crash_reports::groups(&c.pool, &natives)
            .await
            .unwrap()
            .is_empty()
    );
    // bob's second of the same crash was counted on the first, not kept again.
    assert_eq!(
        crash_reports::delete_group(&c.pool, newer).await.unwrap(),
        1
    );
    assert_eq!(c.stored().await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_invalid_report_doesnt_spend_the_servers_ceiling(pool: PgPool) {
    let config = Config {
        crash_reports_per_day: 1,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    for _ in 0..3 {
        let r = c.send_crash(&bob, &report("NOT-A-FINGERPRINT")).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    let r = c.send_crash(&bob, &report(FP)).await;
    assert_eq!(
        r.status(),
        StatusCode::NO_CONTENT,
        "the day's one place is still free"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn one_account_cant_spend_the_servers_whole_day(pool: PgPool) {
    let config = Config {
        crash_reports_per_user_per_day: 2,
        crash_reports_per_day: 3,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for fp in ["0000000000000001", "0000000000000002"] {
        let r = c.send_crash(&bob, &report(fp)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let r = c.send_crash(&bob, &report("0000000000000003")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "bob's day");
    let r = c.send_crash(&alice, &report("00000000000000a1")).await;
    assert_eq!(
        r.status(),
        StatusCode::NO_CONTENT,
        "bob left room for others"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_repeated_crash_is_counted_not_stored(pool: PgPool) {
    let config = Config {
        crash_reports_per_day: 1,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for _ in 0..3 {
        let r = c.send_crash(&bob, &report(FP)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(c.stored().await.len(), 1, "kept once");
    let groups = crash_reports::groups(&c.pool, &CrashFilter::default())
        .await
        .unwrap();
    assert_eq!(groups[0].count, 3, "and counted three times");
    // The repeats spent no place: the day's one place went to bob's first.
    let r = c.send_crash(&alice, &report(FP)).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_with_control_characters_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let cases = [
        ("summary", json!("ok\u{1b}[2Jforged")),
        ("summary", json!("line\rover")),
        ("location", json!("a.rs:1\nb.rs:2")),
        ("thread", json!("main\u{9b}")),
        ("frames", json!(["one\ntwo"])),
        ("frames", json!(["link \u{1b}]8;;http://x\u{7}"])),
    ];
    for (i, (field, value)) in cases.into_iter().enumerate() {
        let mut body = report(FP);
        body[field] = value;
        let r = c.send_crash(&bob, &body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "case {i}");
    }
    assert!(c.stored().await.is_empty());
    // A tab is let through, as a space.
    let mut tab = report(FP);
    tab["summary"] = json!("called\tunwrap");
    let r = c.send_crash(&bob, &tab).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.stored().await[0]["summary"], "called unwrap");
}
