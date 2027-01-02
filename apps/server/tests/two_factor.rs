//! Two-step sign-in (`two_factor.v1`, docs/plans/2026-12-19-two-factor.md): a 6-digit
//! TOTP code after the password. Setting it up takes the password, turning it on a code
//! from the new secret, turning it off the password and a code. Signing in asks for the
//! code only after a right password; a wrong or used code counts as a failed sign-in,
//! being asked doesn't. A recovery code turns it off. Apps without the feature can't
//! sign in to an account with it on, and aren't answered on its routes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, error_code};
use yapp_protocol::http::LoginResponse;
use yapp_protocol::two_factor::{TwoFactorSetup, TwoFactorStatus};
use yapp_protocol::version::{FEATURES_HEADER, TWO_FACTOR};
use yapp_server::app::Config;
use yapp_server::client_addr::TrustedProxies;
use yapp_server::two_factor::totp;

/// Now, in Unix seconds.
fn now() -> u64 {
    time::OffsetDateTime::now_utc().unix_timestamp() as u64
}

/// The code `steps` steps from now.
fn code(secret: &str, steps: i64) -> String {
    let secret = totp::decode_secret(secret).unwrap();
    let at = now() as i64 + steps * totp::PERIOD as i64;
    totp::code_at(&secret, at as u64)
}

/// A code that's none of the three the server accepts now.
fn wrong_code(secret: &str) -> String {
    let near: Vec<String> = (-1..=1).map(|s| code(secret, s)).collect();
    (0..)
        .map(|n| format!("{:06}", (n * 7919) % 1_000_000))
        .find(|c| !near.contains(c))
        .unwrap()
}

impl Ctx {
    /// A request to `path` as an app with two-step sign-in.
    async fn two_factor(&self, token: &str, path: &str, body: Value) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/account/two-factor{path}")))
            .bearer_auth(token)
            .header(FEATURES_HEADER, TWO_FACTOR)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn status(&self, token: &str) -> TwoFactorStatus {
        let r = self
            .http
            .get(self.url("/v1/account/two-factor"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, TWO_FACTOR)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn setup(&self, token: &str) -> TwoFactorSetup {
        let r = self
            .two_factor(token, "/setup", json!({"password": PW}))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// Turn it on for `token`'s account with the code now; returns the secret.
    async fn turn_on(&self, token: &str) -> String {
        let setup = self.setup(token).await;
        let r = self
            .two_factor(token, "/enable", json!({"code": code(&setup.secret, 0)}))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        let status: TwoFactorStatus = r.json().await.unwrap();
        assert!(status.enabled_at.is_some());
        setup.secret
    }

    /// Sign in as an app with two-step sign-in, from `address` (behind the test proxy).
    async fn sign_in(
        &self,
        username: &str,
        password: &str,
        code: Option<&str>,
        address: &str,
    ) -> reqwest::Response {
        let mut body = json!({"username": username, "password": password});
        if let Some(code) = code {
            body["code"] = json!(code);
        }
        self.http
            .post(self.url("/v1/sessions"))
            .header(FEATURES_HEADER, TWO_FACTOR)
            .header("x-forwarded-for", address)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
}

/// Requests from 127.0.0.1 name their client in X-Forwarded-For, so a test can sign in
/// from a network the account never used (where the sign-in delay applies).
fn behind_a_proxy(config: Config) -> Config {
    Config {
        trusted_proxies: TrustedProxies::parse(&["127.0.0.1", "::1"]).unwrap(),
        ..config
    }
}

const ELSEWHERE: &str = "203.0.113.9";

async fn message(r: reqwest::Response) -> (String, String) {
    let v: Value = r.json().await.unwrap();
    (
        v["error"]["code"].as_str().unwrap().to_owned(),
        v["error"]["message"].as_str().unwrap().to_owned(),
    )
}

#[sqlx::test(migrations = "./migrations")]
async fn setting_up_then_a_code_turns_it_on(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    assert_eq!(c.status(&bob).await.enabled_at, None);

    // The password, so a session alone can't.
    let r = c
        .two_factor(&bob, "/setup", json!({"password": "not it"}))
        .await;
    assert_eq!(error_code(r).await, "wrong_password");

    let setup = c.setup(&bob).await;
    assert_eq!(setup.secret.len(), 32);
    assert_eq!(
        setup.uri,
        format!(
            "otpauth://totp/YAPP:bob?secret={}&issuer=YAPP&algorithm=SHA1&digits=6&period=30",
            setup.secret
        )
    );
    assert_eq!(c.status(&bob).await.enabled_at, None, "not on until a code");

    let r = c
        .two_factor(&bob, "/enable", json!({"code": wrong_code(&setup.secret)}))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_two_factor");

    // Another setup replaces the one not finished: the first secret's codes stop.
    let again = c.setup(&bob).await;
    assert_ne!(again.secret, setup.secret);
    let r = c
        .two_factor(&bob, "/enable", json!({"code": code(&setup.secret, 0)}))
        .await;
    assert_eq!(error_code(r).await, "invalid_two_factor");

    let r = c
        .two_factor(&bob, "/enable", json!({"code": code(&again.secret, 0)}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let on: TwoFactorStatus = r.json().await.unwrap();
    assert!(on.enabled_at.is_some());
    assert_eq!(c.status(&bob).await, on);
}

#[sqlx::test(migrations = "./migrations")]
async fn setting_up_while_its_on_is_a_conflict(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    c.turn_on(&bob).await;
    let r = c.two_factor(&bob, "/setup", json!({"password": PW})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "conflict");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_secret_is_stored_sealed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;
    let raw = totp::decode_secret(&secret).unwrap();
    let (ct, nonce): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT secret_ct, nonce FROM two_factor WHERE user_id = $1")
            .bind(c.s.bob.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(nonce.len(), 24);
    assert!(!ct.windows(raw.len()).any(|w| w == raw.as_slice()));
    let dump: String = sqlx::query_scalar("SELECT row_to_json(t)::text FROM two_factor t")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert!(!dump.to_uppercase().contains(&secret));
}

#[sqlx::test(migrations = "./migrations")]
async fn signing_in_asks_for_the_code_after_the_password(pool: PgPool) {
    let c = Ctx::with_config(pool, behind_a_proxy(Config::default())).await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;

    // A wrong password is told nothing of two-step sign-in.
    let r = c.sign_in("bob", "not it", None, ELSEWHERE).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(r).await, "unauthorized");

    let r = c.sign_in("bob", PW, None, ELSEWHERE).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let (code_name, said) = message(r).await;
    assert_eq!(code_name, "two_factor_required");
    assert_eq!(said, "enter the 6-digit code from your authenticator app");

    let r = c
        .sign_in("bob", PW, Some(&wrong_code(&secret)), ELSEWHERE)
        .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(r).await, "invalid_two_factor");

    // Enabling used now's step, so the next one, and with spaces as people type it.
    let next = code(&secret, 1);
    let spaced = format!("{} {}", &next[..3], &next[3..]);
    let r = c.sign_in("bob", PW, Some(&spaced), ELSEWHERE).await;
    assert_eq!(r.status(), StatusCode::OK);
    let signed_in: LoginResponse = r.json().await.unwrap();
    assert_eq!(
        c.get(&signed_in.token, "/v1/account").await.status(),
        StatusCode::OK
    );
    assert!(!signed_in.two_factor_turned_off);

    // The same code again: used.
    let r = c.sign_in("bob", PW, Some(&next), ELSEWHERE).await;
    assert_eq!(error_code(r).await, "invalid_two_factor");
    // And the step it came from: the one enabling used is older still.
    let r = c
        .sign_in("bob", PW, Some(&code(&secret, 0)), ELSEWHERE)
        .await;
    assert_eq!(error_code(r).await, "invalid_two_factor");

    // Another account, without it, signs in as before, a code or not.
    let r = c.sign_in("alice", PW, Some("123456"), ELSEWHERE).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn two_sign_ins_cant_share_one_code(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;
    let next = code(&secret, 1);
    let (a, b) = tokio::join!(
        c.sign_in("bob", PW, Some(&next), "127.0.0.1"),
        c.sign_in("bob", PW, Some(&next), "127.0.0.1"),
    );
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::UNAUTHORIZED]);
}

#[sqlx::test(migrations = "./migrations")]
async fn being_asked_for_the_code_isnt_a_failed_sign_in_but_a_wrong_code_is(pool: PgPool) {
    // One free attempt; each failure after it waits longer.
    let c = Ctx::with_config(
        pool,
        behind_a_proxy(Config {
            login_backoff_free: 1,
            ..Config::default()
        }),
    )
    .await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;
    for _ in 0..3 {
        let r = c.sign_in("bob", PW, None, ELSEWHERE).await;
        assert_eq!(error_code(r).await, "two_factor_required");
    }
    let r = c
        .sign_in("bob", PW, Some(&code(&secret, 1)), ELSEWHERE)
        .await;
    assert_eq!(r.status(), StatusCode::OK, "never held up");

    // From yet another network (signing in made the first one trusted).
    let other = "198.51.100.7";
    let r = c
        .sign_in("bob", PW, Some(&wrong_code(&secret)), other)
        .await;
    assert_eq!(error_code(r).await, "invalid_two_factor");
    let r = c
        .sign_in("bob", PW, Some(&wrong_code(&secret)), other)
        .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "a failure");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_cant_sign_in_to_an_account_with_it_on(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;
    for body in [
        json!({"username": "bob", "password": PW}),
        // A code without the feature named isn't taken either.
        json!({"username": "bob", "password": PW, "code": code(&secret, 1)}),
    ] {
        let r = c
            .http
            .post(c.url("/v1/sessions"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        let (code_name, said) = message(r).await;
        assert_eq!(code_name, "two_factor_required");
        assert_eq!(
            said,
            "this account uses two-step sign-in: update YAPP to sign in"
        );
    }
    // Its routes aren't there for such an app.
    let r = c
        .http
        .get(c.url("/v1/account/two-factor"))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert_eq!(error_code(r).await, "unknown_endpoint");
}

#[sqlx::test(migrations = "./migrations")]
async fn turning_it_off_takes_the_password_and_a_code(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let secret = c.turn_on(&bob).await;
    let next = code(&secret, 1);

    let r = c
        .two_factor(
            &bob,
            "/disable",
            json!({"password": "not it", "code": next}),
        )
        .await;
    assert_eq!(error_code(r).await, "wrong_password");
    let r = c
        .two_factor(
            &bob,
            "/disable",
            json!({"password": PW, "code": wrong_code(&secret)}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(r).await, "invalid_two_factor");
    assert!(c.status(&bob).await.enabled_at.is_some(), "still on");

    let r = c
        .two_factor(&bob, "/disable", json!({"password": PW, "code": next}))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let off: TwoFactorStatus = r.json().await.unwrap();
    assert_eq!(off.enabled_at, None);
    assert_eq!(c.status(&bob).await.enabled_at, None);
    let r = c.sign_in("bob", PW, None, "127.0.0.1").await;
    assert_eq!(r.status(), StatusCode::OK, "no code asked");

    // Off already: nothing to turn off.
    let r = c
        .two_factor(&bob, "/disable", json!({"password": PW, "code": next}))
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_turns_it_off_and_says_so_to_apps_that_know(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let codes = yapp_server::recovery::renew(&c.pool, c.s.bob, PW)
        .await
        .unwrap();
    yapp_server::recovery::confirm_for(&c.pool, c.s.bob, codes.batch)
        .await
        .unwrap();

    let recover = |code: String, features: Option<&'static str>| {
        let mut req = c.http.post(c.url("/v1/account/recover")).json(&json!({
            "username": "bob",
            "recovery_code": code,
            "new_password": PW,
        }));
        if let Some(features) = features {
            req = req.header(FEATURES_HEADER, features);
        }
        async move {
            let r = req.send().await.unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            r.json::<LoginResponse>().await.unwrap()
        }
    };

    c.turn_on(&bob).await;
    let told = recover(codes.shown[0].clone(), Some(TWO_FACTOR)).await;
    assert!(told.two_factor_turned_off);
    assert_eq!(c.status(&told.token).await.enabled_at, None);

    // An app without the feature isn't told, but it's off all the same.
    let token = told.token;
    c.turn_on(&token).await;
    let older = recover(codes.shown[1].clone(), None).await;
    assert!(!older.two_factor_turned_off);
    assert_eq!(c.status(&older.token).await.enabled_at, None);

    // Nothing to say when it wasn't on.
    let again = recover(codes.shown[2].clone(), Some(TWO_FACTOR)).await;
    assert!(!again.two_factor_turned_off);

    // One whoever runs the server made does the same.
    c.turn_on(&again.token).await;
    let bob = yapp_domain::Username::parse("bob").unwrap();
    let made = yapp_server::recovery::by_operator::make(&c.pool, &bob).await;
    let told = recover(made.ok().unwrap().shown, Some(TWO_FACTOR)).await;
    assert!(told.two_factor_turned_off);
    assert_eq!(c.status(&told.token).await.enabled_at, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_turns_it_off_by_username(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    c.turn_on(&bob).await;
    let username = yapp_domain::Username::parse("Bob").unwrap();
    let done = yapp_server::two_factor::turn_off_by_operator(&c.pool, &username)
        .await
        .unwrap();
    assert_eq!(done, Some((c.s.bob, true)));
    let old = c.get(&bob, "/v1/account").await.status();
    assert_eq!(old, StatusCode::UNAUTHORIZED, "signed out");
    let bob = c.login("bob").await;
    assert_eq!(c.status(&bob).await.enabled_at, None);
    let again = yapp_server::two_factor::turn_off_by_operator(&c.pool, &username)
        .await
        .unwrap();
    assert_eq!(again, Some((c.s.bob, false)), "off already");
    let nobody = yapp_domain::Username::parse("nobody").unwrap();
    assert_eq!(
        yapp_server::two_factor::turn_off_by_operator(&c.pool, &nobody)
            .await
            .unwrap(),
        None
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_routes_are_limited_like_other_password_guesses(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts: (3, Duration::from_secs(60)),
            ..Config::default()
        },
    )
    .await;
    let bob = c.login("bob").await;
    for _ in 0..3 {
        let r = c
            .two_factor(&bob, "/setup", json!({"password": "not it"}))
            .await;
        assert_eq!(error_code(r).await, "wrong_password");
    }
    let r = c
        .two_factor(&bob, "/enable", json!({"code": "123456"}))
        .await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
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

/// Everything this test binary logs, from every thread: one global subscriber, set once
/// (a thread-local one misses lines; see tests/recovery.rs).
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
async fn secrets_and_codes_are_never_logged(pool: PgPool) {
    let buf = all_logs();
    let c = Ctx::new(pool).await;
    let bob = c.login("bob").await;
    let setup = c.setup(&bob).await;
    let now = code(&setup.secret, 0);
    let r = c.two_factor(&bob, "/enable", json!({"code": now})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let wrong = wrong_code(&setup.secret);
    c.sign_in("bob", PW, Some(&wrong), "127.0.0.1").await;
    let next = code(&setup.secret, 1);
    let r = c.sign_in("bob", PW, Some(&next), "127.0.0.1").await;
    assert_eq!(r.status(), StatusCode::OK);

    let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let bob_id = c.s.bob.to_string();
    assert!(
        logs.lines()
            .any(|l| l.contains("two-step sign-in turned on") && l.contains(&bob_id)),
        "turning it on is on record, by account: {logs}"
    );
    for code in [&now, &wrong, &next] {
        let line = logs.lines().find(|l| says(l, code));
        assert_eq!(line, None, "{code} logged");
    }
    for secret in [&setup.secret, &setup.uri] {
        assert!(!logs.contains(secret.as_str()), "{secret} logged");
    }
}

/// Whether `line` says `code`, six digits that also turn up inside longer numbers: a
/// timestamp's microseconds, or how long a query took (`0.000000841`).
fn says(line: &str, code: &str) -> bool {
    line.match_indices(code).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + code.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit() || c == '.')
            && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

#[test]
fn a_code_inside_a_longer_number_isnt_a_code() {
    for line in [
        "took=0.000000841",
        "took=1.000000ms",
        "id=71000000",
        "0000001",
    ] {
        assert!(!says(line, "000000"), "{line}");
    }
    for line in [
        "000000",
        "code=000000",
        "code \"000000\".",
        "71000000 then 000000,",
    ] {
        assert!(says(line, "000000"), "{line}");
    }
}
