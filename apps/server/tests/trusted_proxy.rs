//! Behind a reverse proxy: per-address limits and remembered networks follow the client
//! the proxy names in `X-Forwarded-For`, and only when the proxy is trusted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use yapp_server::app::Config;
use yapp_server::client_addr::{PerAddressIpv6, TrustedProxies};

#[path = "support/mod.rs"]
mod support;
use support::{Ctx, PW};

/// Tests connect from loopback, so trusting it makes the test client the proxy.
fn behind_a_proxy(config: Config) -> Config {
    Config {
        trusted_proxies: TrustedProxies::parse(&["127.0.0.1", "::1"]).unwrap(),
        ..config
    }
}

/// The per-account delay would answer first; these tests are about the window limiters.
fn no_backoff() -> Config {
    Config {
        login_backoff_free: 1_000,
        ..Default::default()
    }
}

async fn login_as(c: &Ctx, client: &str, password: &str) -> reqwest::Response {
    c.http
        .post(c.url("/v1/sessions"))
        .header("x-forwarded-for", client)
        .json(&json!({"username": "alice", "password": password}))
        .send()
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_spoofed_forwarded_header_from_an_untrusted_peer_is_ignored(pool: PgPool) {
    let c = Ctx::with_config(pool, no_backoff()).await;
    // Claiming a new address each time doesn't buy fresh attempts.
    for i in 0..10 {
        let r = login_as(&c, &format!("198.51.100.{i}"), "bad").await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    let r = login_as(&c, "198.51.100.200", PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn behind_a_trusted_proxy_two_clients_get_separate_login_limits(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(no_backoff())).await;
    for _ in 0..10 {
        let r = login_as(&c, "100.64.0.1", "bad").await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        login_as(&c, "100.64.0.1", PW).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    // Someone else behind the same proxy is unaffected, IPv6 as well.
    assert_eq!(
        login_as(&c, "100.64.0.2", PW).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&c, "fd7a:115c:a1e0::2", PW).await.status(),
        StatusCode::OK
    );
    // A client can't escape its limit by claiming an address before the proxy's.
    assert_eq!(
        login_as(&c, "100.64.0.9, 100.64.0.1", PW).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn behind_a_trusted_proxy_a_session_remembers_the_clients_network(pool: PgPool) {
    let c = Ctx::with_config(pool.clone(), behind_a_proxy(Config::default())).await;
    assert_eq!(
        login_as(&c, "100.64.0.7", PW).await.status(),
        StatusCode::OK
    );
    let clients: Vec<Option<String>> =
        sqlx::query_scalar("SELECT client_key FROM sessions WHERE user_id = $1")
            .bind(c.s.alice.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(clients, vec![Some("100.64.0.7".to_owned())]);
}

#[sqlx::test(migrations = "./migrations")]
async fn behind_a_trusted_proxy_account_creation_is_limited_per_client(pool: PgPool) {
    let config = Config {
        login_attempts_per_ip: (2, std::time::Duration::from_secs(60)),
        ..Default::default()
    };
    let c = Ctx::with_config(pool, behind_a_proxy(config)).await;
    let register = |client: &'static str| {
        c.http
            .post(c.url("/v1/accounts"))
            .header("x-forwarded-for", client)
            .json(&json!({
                "invite": "no-such-invite",
                "username": "dana",
                "display_name": "Dana",
                "password": "a-long-enough-password",
            }))
            .send()
    };
    for _ in 0..2 {
        let r = register("100.64.0.1").await.unwrap();
        assert_ne!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let r = register("100.64.0.1").await.unwrap();
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let r = register("100.64.0.2").await.unwrap();
    assert_ne!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// Two devices on a tailnet: one /64, each with an address the tailnet assigned.
const TAILNET_A: &str = "fd7a:115c:a1e0::1a01:5208";
const TAILNET_B: &str = "fd7a:115c:a1e0::2b02:6309";

async fn exhaust_login_limit(c: &Ctx, client: &str) {
    for _ in 0..10 {
        let r = login_as(c, client, "bad").await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    let r = login_as(c, client, PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn tailnet_ipv6_clients_share_a_limit_by_default(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(no_backoff())).await;
    exhaust_login_limit(&c, TAILNET_A).await;
    let r = login_as(&c, TAILNET_B, PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn tailnet_ipv6_clients_are_separate_when_their_range_is_per_address(pool: PgPool) {
    let config = Config {
        per_address_ipv6: PerAddressIpv6::parse(&["fd7a:115c:a1e0::/48"]).unwrap(),
        ..behind_a_proxy(no_backoff())
    };
    let c = Ctx::with_config(pool, config).await;
    exhaust_login_limit(&c, TAILNET_A).await;
    assert_eq!(login_as(&c, TAILNET_B, PW).await.status(), StatusCode::OK);
}

/// One /64 that more than one person may use (a LAN, a tailnet without
/// `--per-address-ipv6`): alice's device, and someone else's.
const ALICES_DEVICE: &str = "2001:db8:1:2::1";
const NEIGHBOUR: &str = "2001:db8:1:2::99";

/// Failed logins for alice from `client`, then whether any was held back by the
/// per-account delay (5 free attempts by default).
async fn delayed_after_failures(c: &Ctx, client: &str) -> bool {
    let mut delayed = false;
    for _ in 0..7 {
        let r = login_as(c, client, "bad").await;
        match r.status() {
            StatusCode::UNAUTHORIZED => {}
            StatusCode::TOO_MANY_REQUESTS => delayed = true,
            other => panic!("unexpected {other}"),
        }
    }
    delayed
}

#[sqlx::test(migrations = "./migrations")]
async fn a_remembered_address_is_trusted_but_not_the_rest_of_its_slash_64(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(Config::default())).await;
    assert_eq!(
        login_as(&c, ALICES_DEVICE, PW).await.status(),
        StatusCode::OK
    );
    assert!(
        delayed_after_failures(&c, NEIGHBOUR).await,
        "another address in alice's /64 isn't her network"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_exact_address_a_session_signed_in_from_is_trusted(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(Config::default())).await;
    assert_eq!(
        login_as(&c, ALICES_DEVICE, PW).await.status(),
        StatusCode::OK
    );
    assert!(!delayed_after_failures(&c, ALICES_DEVICE).await);
    assert_eq!(
        login_as(&c, ALICES_DEVICE, PW).await.status(),
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn behind_a_trusted_proxy_rate_limits_still_group_ipv6_by_slash_64(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(no_backoff())).await;
    exhaust_login_limit(&c, ALICES_DEVICE).await;
    let r = login_as(&c, NEIGHBOUR, PW).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}
