#![allow(clippy::unwrap_used, clippy::expect_used)]

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use yapp_domain::ClientMessageId;
use yapp_protocol::http::{HistoryResponse, ListWorkspacesResponse, MessageDto};

#[path = "support/mod.rs"]
mod support;
use support::{Ctx, PW, error_code};

#[sqlx::test(migrations = "./migrations")]
async fn login_then_list_workspaces(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c.get(&t, "/v1/workspaces").await;
    assert_eq!(r.status(), StatusCode::OK);
    let w: ListWorkspacesResponse = r.json().await.unwrap();
    assert_eq!(w.workspaces.len(), 1);
    assert_eq!(w.workspaces[0].channels.len(), 1);
    let h = c.http.get(c.url("/healthz")).send().await.unwrap();
    assert_eq!(h.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn post_returns_201_then_200_on_retry(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("alice").await;
    let k = ClientMessageId::new();
    let r1 = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": k, "body": "hello"}),
        )
        .await;
    assert_eq!(r1.status(), StatusCode::CREATED);
    let m1: MessageDto = r1.json().await.unwrap();
    let r2 = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": k, "body": "hello"}),
        )
        .await;
    assert_eq!(r2.status(), StatusCode::OK);
    let m2: MessageDto = r2.json().await.unwrap();
    assert_eq!((m1.id, m1.seq), (m2.id, m2.seq));
    assert_eq!(m1.author.id, c.s.alice);
    let bob = c.login("bob").await;
    let h: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(h.messages.len(), 1);
    assert!(!h.has_more);
}

#[sqlx::test(migrations = "./migrations")]
async fn cross_workspace_history_and_post_are_404(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("carol").await;
    let r = c
        .get(&t, &format!("/v1/channels/{}/messages", c.s.a_general))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "not_found");
    let r = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "x"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Unparseable and unknown ids look identical.
    let r = c.get(&t, "/v1/channels/not-a-uuid/messages").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn private_channel_is_404_for_non_member(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .get(&t, &format!("/v1/channels/{}/messages", c.s.a_private))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn author_field_in_body_is_rejected(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .post(&t, c.s.a_general, json!({"client_message_id": ClientMessageId::new(), "body": "x", "author_id": c.s.alice}))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_request");
}

#[sqlx::test(migrations = "./migrations")]
async fn oversize_body_is_413(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "a".repeat(40_000)}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(r).await, "payload_too_large");
}

#[sqlx::test(migrations = "./migrations")]
async fn body_4001_chars_is_400(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "a".repeat(4001)}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "a".repeat(4000)}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_with_nothing_in_it_is_400(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    for body in ["", "  \n "] {
        let r = c
            .post(
                &t,
                c.s.a_general,
                json!({"client_message_id": ClientMessageId::new(), "body": body}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body:?}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn missing_or_bad_token_is_401(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let r = c.http.get(c.url("/v1/workspaces")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(r).await, "unauthorized");
    let r = c.get("yapp_s_nope", "/v1/workspaces").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = c
        .http
        .post(c.url("/v1/sessions"))
        .json(&json!({"username": "alice", "password": "bad"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn send_rate_limit_returns_429_with_retry_after(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    for i in 0..20 {
        let r = c
            .post(
                &t,
                c.s.a_general,
                json!({"client_message_id": ClientMessageId::new(), "body": format!("m{i}")}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED, "post {i}");
    }
    let r = c
        .post(
            &t,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "one too many"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = r.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=10).contains(&retry));
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "messages", "it says which limit");
}

#[sqlx::test(migrations = "./migrations")]
async fn login_rate_limit_per_ip_and_username(pool: PgPool) {
    // The per-account delay would answer first; this test is about the window limiter.
    let config = yapp_server::app::Config {
        login_backoff_free: 1_000,
        ..Default::default()
    };
    let c = Ctx::with_config(pool, config).await;
    for _ in 0..10 {
        let r = c
            .http
            .post(c.url("/v1/sessions"))
            .json(&json!({"username": "alice", "password": "bad"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    let r = c
        .http
        .post(c.url("/v1/sessions"))
        .json(&json!({"username": "alice", "password": PW}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn logout_revokes_token(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .http
        .delete(c.url("/v1/sessions/current"))
        .bearer_auth(&t)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.get(&t, "/v1/workspaces").await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn history_rejects_both_cursors(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t = c.login("bob").await;
    let r = c
        .get(
            &t,
            &format!(
                "/v1/channels/{}/messages?before_seq=5&after_seq=1",
                c.s.a_general
            ),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn send_limit_is_per_user_not_per_session(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let t1 = c.login("bob").await;
    let t2 = c.login("bob").await;
    for i in 0..20 {
        let r = c
            .post(
                &t1,
                c.s.a_general,
                json!({"client_message_id": ClientMessageId::new(), "body": format!("m{i}")}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    // A second session of the same user must not get a fresh allowance.
    let r = c
        .post(
            &t2,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "bypass"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // Another user is unaffected.
    let alice = c.login("alice").await;
    let r = c
        .post(
            &alice,
            c.s.a_general,
            json!({"client_message_id": ClientMessageId::new(), "body": "fine"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[test]
fn login_limit_keys_never_lock_a_username_globally() {
    let ip: std::net::IpAddr = "203.0.113.7".parse().unwrap();
    let keys = login_keys(ip, "alice");
    assert_eq!(keys.len(), 2);
    // No key depends on the username alone: an attacker elsewhere cannot lock alice out.
    assert!(keys.iter().all(|k| k.contains("203.0.113.7")), "{keys:?}");
    assert!(keys.iter().any(|k| k.contains("alice")));
}

#[test]
fn ipv6_limit_keys_cover_the_whole_slash_64() {
    let a: std::net::IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
    let b: std::net::IpAddr = "2001:db8:1:2:bbbb:cccc:dddd:eeee".parse().unwrap();
    let other: std::net::IpAddr = "2001:db8:1:3::1".parse().unwrap();
    assert_eq!(login_keys(a, "alice"), login_keys(b, "alice"));
    assert_ne!(login_keys(a, "alice"), login_keys(other, "alice"));
    // IPv4-mapped IPv6 is the same client as plain IPv4.
    let v4: std::net::IpAddr = "203.0.113.7".parse().unwrap();
    let mapped: std::net::IpAddr = "::ffff:203.0.113.7".parse().unwrap();
    assert_eq!(login_keys(v4, "alice"), login_keys(mapped, "alice"));
}

#[test]
fn private_ipv6_addresses_in_one_slash_64_share_a_limit_by_default() {
    // On a unique-local network a device may choose its own address (SLAAC), so a /64
    // is one client unless the operator says otherwise.
    let a: std::net::IpAddr = "fd7a:115c:a1e0::1a01:5208".parse().unwrap();
    let b: std::net::IpAddr = "fd7a:115c:a1e0::2b02:6309".parse().unwrap();
    assert_eq!(login_keys(a, "alice"), login_keys(b, "alice"));
}

#[test]
fn private_ipv6_addresses_are_told_apart_only_in_a_per_address_range() {
    use yapp_server::client_addr::{ClientKey, PerAddressIpv6};
    use yapp_server::http::login_limit_keys;
    let tailnet = PerAddressIpv6::parse(&["fd7a:115c:a1e0::/48"]).unwrap();
    let keys = |ip: &str| login_limit_keys(&ClientKey::new(ip.parse().unwrap(), &tailnet), "alice");
    assert_ne!(
        keys("fd7a:115c:a1e0::1a01:5208"),
        keys("fd7a:115c:a1e0::2b02:6309")
    );
    // Outside the range, still one /64.
    assert_eq!(keys("fd00:1:2:3::1"), keys("fd00:1:2:3::2"));
    assert_eq!(keys("2001:db8:1:2::1"), keys("2001:db8:1:2::2"));
}

/// Login limit keys with the default settings.
fn login_keys(ip: std::net::IpAddr, username: &str) -> Vec<String> {
    use yapp_server::client_addr::{ClientKey, PerAddressIpv6};
    yapp_server::http::login_limit_keys(&ClientKey::new(ip, &PerAddressIpv6::default()), username)
}

#[sqlx::test(migrations = "./migrations")]
async fn an_address_the_server_does_not_have_says_so_distinctly(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let token = c.login("alice").await;
    let r = c.get(&token, "/v1/not-a-thing").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        error_code(r).await,
        "unknown_endpoint",
        "not the not_found of a missing object"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn small_changes_share_one_limit_per_account(pool: PgPool) {
    use reqwest::Method;
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let send = async |token: &str, method: &Method, path: &str, body: &serde_json::Value| {
        let r = c
            .http
            .request(method.clone(), c.url(path))
            .bearer_auth(token)
            .header("yapp-features", "reminders.v1")
            .json(body)
            .send()
            .await
            .unwrap();
        r.status()
    };
    let block = format!("/v1/account/blocks/{}", c.s.bob);
    for i in 0..60 {
        let method = [Method::PUT, Method::DELETE][i % 2].clone();
        let status = send(&alice, &method, &block, &json!({})).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "change {i}");
    }
    let message = format!(
        "/v1/channels/{}/messages/{}",
        c.s.a_general,
        yapp_domain::MessageId::new()
    );
    let (pin, reminder) = (format!("{message}/pin"), format!("{message}/reminder"));
    let channels = format!("/v1/workspaces/{}/channels", c.s.ws_a);
    let invites = format!("/v1/workspaces/{}/invites", c.s.ws_a);
    let room = json!({"name": "one-more", "kind": "public"});
    let tomorrow = time::OffsetDateTime::now_utc() + time::Duration::DAY;
    let tomorrow = tomorrow
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let later = json!({ "remind_at": tomorrow });
    let workspace = json!({"name": "One more"});
    for (method, path, body) in [
        (Method::PUT, &block, &json!({})),
        (Method::DELETE, &block, &json!({})),
        (Method::PUT, &pin, &json!({})),
        (Method::DELETE, &pin, &json!({})),
        (Method::PUT, &reminder, &later),
        (Method::DELETE, &reminder, &json!({})),
        (Method::POST, &channels, &room),
        (Method::POST, &invites, &json!({})),
        (Method::POST, &"/v1/workspaces".to_owned(), &workspace),
    ] {
        let status = send(&alice, &method, path, body).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{method} {path}");
    }
    let other = format!("/v1/account/blocks/{}", c.s.carol);
    let status = send(&bob, &Method::PUT, &other, &json!({})).await;
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "only their own");
}
