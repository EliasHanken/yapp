//! Hostile manifests at the API (M3 slice 9): whatever arrives as a manifest to register
//! or upload, or as the version and scopes to approve, the answer is the app or a client
//! error saying what's wrong, never a server error, and a refusal stores nothing. The
//! parser's own properties are in `crates/app-manifest/tests/properties.rs`; this is the
//! same hostility end to end.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use proptest::prelude::*;
use proptest::sample::Index;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Ctx;
use yapp_protocol::apps::RegisterAppResponse;

/// `n` values of `strategy`, the same ones each run.
fn cases<S: Strategy>(strategy: S, n: usize) -> Vec<S::Value> {
    let mut runner = TestRunner::deterministic();
    (0..n)
        .map(|_| strategy.new_tree(&mut runner).unwrap().current())
        .collect()
}

/// A manifest using every part: scopes, events, a command and limits.
fn full_manifest(id: &str) -> String {
    app_support::manifest_for(
        id,
        "1.0.0",
        &["messages:read", "messages:write", "commands"],
        "events = [\"message.created\"]\n\
         [[commands]]\nname = \"poll\"\ndescription = \"Start a poll\"\n\
         [limits]\nwrites_per_minute = 5\n",
    )
}

/// A valid manifest broken in one place: a line dropped, doubled or cut short, or one
/// byte swapped for another.
fn mutated() -> impl Strategy<Value = String> {
    let valid = full_manifest("com.example.fuzz");
    (0..4_u8, any::<Index>(), any::<u8>()).prop_map(move |(how, at, byte)| {
        let mut lines: Vec<String> = valid.lines().map(str::to_owned).collect();
        let line = at.index(lines.len());
        match how {
            0 => {
                lines.remove(line);
            }
            1 => {
                let doubled = lines[line].clone();
                lines.insert(line, doubled);
            }
            2 => {
                let cut = at.index(lines[line].len() + 1);
                let cut = lines[line].floor_char_boundary(cut);
                lines[line].truncate(cut);
            }
            _ => {
                let mut bytes = valid.clone().into_bytes();
                let at = at.index(bytes.len());
                bytes[at] = byte;
                return String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        lines.join("\n")
    })
}

/// A client error, never a server error; a `400` says what's wrong in the usual shape.
async fn refused_well(r: reqwest::Response, case: &str) {
    let status = r.status();
    assert!(status.is_client_error(), "{status} for {case:?}");
    if status == StatusCode::BAD_REQUEST {
        let body: Value = r.json().await.unwrap();
        assert!(body["error"]["code"].is_string(), "{body} for {case:?}");
    }
}

impl Ctx {
    async fn apps_stored(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM apps")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn any_manifest_text_is_registered_or_refused_never_a_server_error(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let mut texts = cases("(?s).{0,600}", 100);
    texts.extend(cases(mutated(), 300));
    texts.push("x".repeat(70_000));
    texts.push(format!(
        "{}\n{}",
        full_manifest("com.example.big"),
        "# ".repeat(40_000)
    ));

    let mut accepted = 0;
    for text in &texts {
        let r = c.register(&alice, text).await;
        if r.status() == StatusCode::OK {
            let app: RegisterAppResponse = r.json().await.unwrap();
            assert!(!app.webhook_secret.is_empty());
            accepted += 1;
        } else {
            refused_well(r, text).await;
        }
    }
    assert!(accepted >= 1, "some mutations are still valid manifests");
    assert_eq!(c.apps_stored().await, accepted, "a refusal stored nothing");

    // Not even a manifest: the body itself is wrong.
    for body in [
        json!({}),
        json!({ "manifest": 1 }),
        json!({ "manifest": null }),
        json!({ "manifest": ["a"] }),
        json!([]),
        json!("manifest"),
        json!({ "manifest": full_manifest("com.example.extra"), "extra": true }),
    ] {
        let r = c.post_json(&alice, "/v1/apps", &body).await;
        refused_well(r, &body.to_string()).await;
    }
    assert_eq!(c.apps_stored().await, accepted);
}

#[sqlx::test(migrations = "./migrations")]
async fn any_upgrade_or_approval_is_taken_or_refused_never_a_server_error(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let r = c.register(&alice, &full_manifest("com.example.fuzz")).await;
    let status = r.status();
    let body: Value = r.json().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let app: RegisterAppResponse = serde_json::from_value(body).unwrap();
    let id = app.app.id;

    for text in cases(mutated(), 150) {
        let r = c.upload(&alice, id, &text).await;
        if !r.status().is_success() {
            refused_well(r, &text).await;
        }
    }

    let approvals = (
        "(?s).{0,40}|[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
        prop::collection::vec("[a-z:._]{0,24}|(?s).{0,8}", 0..6),
    );
    for (version, scopes) in cases(approvals, 150) {
        let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
        let r = c.install(&alice, c.s.ws_a, id, &version, &scopes).await;
        if !r.status().is_success() {
            refused_well(r, &format!("{version:?} {scopes:?}")).await;
        }
    }
}
