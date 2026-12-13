#![allow(clippy::unwrap_used, clippy::expect_used)]

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_domain::ClientMessageId;
use yapp_protocol::http::{HistoryResponse, ListWorkspacesResponse, LoginResponse, MessageDto};
use yapp_server::app::{AppState, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::testing::{Seeded, seed_basic_with_hash};

const PW: &str = "pw-test-123";

struct Ctx {
    srv: RunningServer,
    http: reqwest::Client,
    s: Seeded,
}

impl Ctx {
    async fn new(pool: PgPool) -> Ctx {
        let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let srv = spawn(AppState::new(pool), "127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        Ctx {
            srv,
            http: reqwest::Client::new(),
            s,
        }
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.srv.addr, path)
    }
    async fn login(&self, user: &str) -> String {
        let r = self
            .http
            .post(self.url("/v1/sessions"))
            .json(&json!({"username": user, "password": PW}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<LoginResponse>().await.unwrap().token
    }
    async fn post(
        &self,
        token: &str,
        channel: impl std::fmt::Display,
        body: Value,
    ) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/channels/{channel}/messages")))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    async fn get(&self, token: &str, path: &str) -> reqwest::Response {
        self.http
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

async fn error_code(r: reqwest::Response) -> String {
    let v: Value = r.json().await.unwrap();
    v["error"]["code"].as_str().unwrap().to_owned()
}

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
}

#[sqlx::test(migrations = "./migrations")]
async fn login_rate_limit_per_ip_and_username(pool: PgPool) {
    let c = Ctx::new(pool).await;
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
    use yapp_server::http::login_limit_keys;
    let ip: std::net::IpAddr = "203.0.113.7".parse().unwrap();
    let keys = login_limit_keys(ip, "alice");
    assert_eq!(keys.len(), 2);
    // No key depends on the username alone: an attacker elsewhere cannot lock alice out.
    assert!(keys.iter().all(|k| k.contains("203.0.113.7")), "{keys:?}");
    assert!(keys.iter().any(|k| k.contains("alice")));
}

#[test]
fn ipv6_limit_keys_cover_the_whole_slash_64() {
    use yapp_server::http::login_limit_keys;
    let a: std::net::IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
    let b: std::net::IpAddr = "2001:db8:1:2:bbbb:cccc:dddd:eeee".parse().unwrap();
    let other: std::net::IpAddr = "2001:db8:1:3::1".parse().unwrap();
    assert_eq!(login_limit_keys(a, "alice"), login_limit_keys(b, "alice"));
    assert_ne!(
        login_limit_keys(a, "alice"),
        login_limit_keys(other, "alice")
    );
    // IPv4-mapped IPv6 is the same client as plain IPv4.
    let v4: std::net::IpAddr = "203.0.113.7".parse().unwrap();
    let mapped: std::net::IpAddr = "::ffff:203.0.113.7".parse().unwrap();
    assert_eq!(
        login_limit_keys(v4, "alice"),
        login_limit_keys(mapped, "alice")
    );
}
