//! Passkeys (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md, T97), with a passkey in
//! software (support/authenticator.rs): added with the password and the two-step code,
//! used once per page to sign in without either, bound to this server's own address,
//! listed, renamed and removed; gone after a recovery code, and after a password change
//! unless kept. Nothing about them exists on a server without a domain for them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/authenticator.rs"]
mod authenticator;
mod support;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use authenticator::SoftPasskey;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use reqwest::header::{CONTENT_SECURITY_POLICY, HOST, HeaderMap, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, error_code, http_builder, next_matching};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::LoginResponse;
use yapp_protocol::passkeys::{
    MAX_PASSKEYS, PasskeyDto, PasskeyPageResponse, PasskeysResponse, SignInOptions,
};
use yapp_protocol::two_factor::TwoFactorSetup;
use yapp_protocol::version::{ACCOUNT, FEATURES_HEADER, PASSKEYS, TWO_FACTOR};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::client_addr::TrustedProxies;
use yapp_server::passkeys::Site;
use yapp_server::two_factor::totp;

const ORIGIN: &str = "https://chat.example.org";
const DOMAIN: &str = "example.org";
const SECRET: &str = "the-secret-only-the-app-that-started-knows";
const PORT: u16 = 49_152;
const FEATURES: &str = "passkeys.v1, account.v1, two_factor.v1, onboarding.v1";

fn config() -> Config {
    Config {
        public_origin: Some(ORIGIN.into()),
        passkeys: Some(Site::new(DOMAIN, Some(ORIGIN)).unwrap()),
        trusted_proxies: TrustedProxies::parse(&["127.0.0.1", "::1"]).unwrap(),
        ..Config::default()
    }
}

fn hand_back() -> Value {
    json!({ "challenge": B64.encode(Sha256::digest(SECRET)), "port": PORT })
}

/// What stands between `before` and `after` in `html`.
fn between(html: &str, before: &str, after: &str) -> String {
    let from = html.split_once(before).expect(before).1;
    from.split_once(after).expect(after).0.to_owned()
}

/// What the page asks the browser for: its `data-options`.
fn options(html: &str) -> Value {
    let from = html.split_once("data-options=\"").expect("options").1;
    let json = from.split_once('"').unwrap().0;
    let json = json
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    serde_json::from_str(&json).unwrap()
}

/// The same server once it has moved, as the operator would have it: passkeys belong to
/// the whole name in its address.
fn moved_to(origin: &str) -> Config {
    let host = origin.strip_prefix("https://").unwrap();
    Config {
        public_origin: Some(origin.into()),
        passkeys: Some(Site::new(host, Some(origin)).unwrap()),
        login_attempts: (100, Duration::from_secs(60)),
        login_attempts_per_ip: (1000, Duration::from_secs(60)),
        ..config()
    }
}

/// A page the app started: whose address it's on, which server it says it is, to the app
/// and to the person, its path, and what it asks for.
struct Page {
    origin: String,
    server: String,
    host: String,
    path: String,
    options: Value,
}

impl Ctx {
    async fn passkeys(pool: PgPool) -> Ctx {
        Ctx::with_config(pool, config()).await
    }

    /// A request as an app that speaks passkeys.
    async fn ask(
        &self,
        m: Method,
        token: Option<&str>,
        path: &str,
        body: Value,
    ) -> reqwest::Response {
        self.ask_from("198.51.100.7", m, token, path, body).await
    }

    async fn ask_from(
        &self,
        address: &str,
        method: Method,
        token: Option<&str>,
        path: &str,
        body: Value,
    ) -> reqwest::Response {
        let mut r = self
            .http
            .request(method, self.url(path))
            .header(FEATURES_HEADER, FEATURES)
            .header("x-forwarded-for", address);
        if let Some(token) = token {
            r = r.bearer_auth(token);
        }
        if !body.is_null() {
            r = r.json(&body);
        }
        r.send().await.unwrap()
    }

    async fn open(&self, r: reqwest::Response) -> Page {
        assert_eq!(r.status(), StatusCode::OK);
        let page: PasskeyPageResponse = r.json().await.unwrap();
        let at = reqwest::Url::parse(&page.url).unwrap();
        let html = self.http.get(self.url(at.path())).send().await.unwrap();
        assert_eq!(html.status(), StatusCode::OK);
        let html = html.text().await.unwrap();
        Page {
            origin: at.origin().ascii_serialization(),
            server: between(&html, "name=\"server\" value=\"", "\""),
            host: between(&html, "Server: <strong>", "</strong>"),
            path: at.path().to_owned(),
            options: options(&html),
        }
    }

    async fn start_adding(
        &self,
        token: &str,
        password: &str,
        code: Option<&str>,
    ) -> reqwest::Response {
        let mut body = json!({ "password": password, "hand_back": hand_back() });
        if let Some(code) = code {
            body["code"] = json!(code);
        }
        self.ask(
            Method::POST,
            Some(token),
            "/v1/account/passkeys/pages",
            body,
        )
        .await
    }

    async fn sign_in_page(&self) -> Page {
        let r = self
            .ask(Method::POST, None, "/v1/passkeys/pages", hand_back())
            .await;
        self.open(r).await
    }

    async fn answer(&self, page: &Page, answer: &Value) -> reqwest::Response {
        self.http
            .post(self.url(&format!("{}/answer", page.path)))
            .header("x-forwarded-for", "198.51.100.7")
            .json(answer)
            .send()
            .await
            .unwrap()
    }

    /// The code the page hands to the app.
    async fn code(&self, page: &Page, answer: &Value) -> String {
        let r = self.answer(page, answer).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<Value>().await.unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn finish(&self, token: Option<&str>, code: &str, secret: &str) -> reqwest::Response {
        let path = match token {
            Some(_) => "/v1/account/passkeys/finish",
            None => "/v1/passkeys/finish",
        };
        self.ask(
            Method::POST,
            token,
            path,
            json!({ "code": code, "secret": secret }),
        )
        .await
    }

    /// Adding one, up to the code the page handed back: only finishing is left.
    async fn answered_adding(&self, token: &str) -> String {
        let page = self.open(self.start_adding(token, PW, None).await).await;
        let (_, answer) = SoftPasskey::create(&page.options, &page.origin);
        self.code(&page, &answer).await
    }

    async fn add(&self, token: &str) -> (SoftPasskey, PasskeyDto) {
        let r = self.start_adding(token, PW, None).await;
        let page = self.open(r).await;
        let (key, answer) = SoftPasskey::create(&page.options, &page.origin);
        let code = self.code(&page, &answer).await;
        let r = self.finish(Some(token), &code, SECRET).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        (key, r.json().await.unwrap())
    }

    /// Sign in with `key`, to the end: the answer of whichever step refused it, or the last.
    async fn sign_in_with(&self, key: &mut SoftPasskey) -> reqwest::Response {
        let page = self.sign_in_page().await;
        let answer = key.sign_in(&page.options);
        let r = self.answer(&page, &answer).await;
        if r.status() != StatusCode::OK {
            return r;
        }
        let code = r.json::<Value>().await.unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned();
        self.finish(None, &code, SECRET).await
    }

    async fn list(&self, token: &str) -> Vec<PasskeyDto> {
        let r = self
            .ask(
                Method::GET,
                Some(token),
                "/v1/account/passkeys",
                Value::Null,
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<PasskeysResponse>().await.unwrap().passkeys
    }

    async fn two_factor_on(&self, token: &str) -> Vec<u8> {
        let r = self
            .ask(
                Method::POST,
                Some(token),
                "/v1/account/two-factor/setup",
                json!({"password": PW}),
            )
            .await;
        let setup: TwoFactorSetup = r.json().await.unwrap();
        let secret = totp::decode_secret(&setup.secret).unwrap();
        let r = self
            .ask(
                Method::POST,
                Some(token),
                "/v1/account/two-factor/enable",
                json!({ "code": code_now(&secret, 0) }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        secret
    }
}

/// The two-step code `steps` steps from now.
fn code_now(secret: &[u8], steps: u64) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
    totp::code_at(secret, now + steps * totp::PERIOD)
}

async fn told(ws: &mut Ws) {
    next_matching(ws, "passkeys.changed", |f| {
        matches!(f, ServerFrame::PasskeysChanged).then_some(())
    })
    .await;
}

async fn refused(r: reqwest::Response, status: StatusCode) {
    assert_eq!(r.status(), status);
    assert_eq!(error_code(r).await, "passkey_refused");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_passkey_is_added_and_signs_in_without_a_password(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let mut phone = c.gateway_with(&bob, &[PASSKEYS]).await;
    let (mut key, made) = c.add(&bob).await;
    told(&mut phone).await;
    assert_eq!(
        (made.name.as_str(), made.works, made.last_used_at),
        ("Passkey", true, None)
    );

    let r = c.sign_in_with(&mut key).await;
    assert_eq!(r.status(), StatusCode::OK);
    let signed_in: LoginResponse = r.json().await.unwrap();
    assert_eq!(signed_in.user.username, "bob");
    let list = c.list(&signed_in.token).await;
    assert_eq!(list.len(), 1);
    assert!(list[0].last_used_at.is_some());
    assert_eq!(
        c.sign_in_with(&mut key).await.status(),
        StatusCode::OK,
        "and again"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_page_asks_for_a_checked_person_and_says_nothing_personal(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let page = c.open(c.start_adding(&bob, PW, None).await).await;
    assert_eq!(page.origin, ORIGIN);
    let o = &page.options;
    assert_eq!(o["rp"]["id"], DOMAIN);
    assert_eq!(o["authenticatorSelection"]["residentKey"], "required");
    assert_eq!(o["authenticatorSelection"]["requireResidentKey"], true);
    assert_eq!(o["authenticatorSelection"]["userVerification"], "required");
    let handle = B64.decode(o["user"]["id"].as_str().unwrap()).unwrap();
    assert_ne!(
        handle,
        c.s.bob.as_uuid().as_bytes(),
        "not our own id for them"
    );
    let page = c.sign_in_page().await;
    assert_eq!(page.options["userVerification"], "required");
    assert_eq!(
        page.options["allowCredentials"],
        json!([]),
        "it names no passkeys"
    );

    let r = c.http.get(c.url(&page.path)).send().await.unwrap();
    let csp = r.headers()[CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    for part in [
        "default-src 'none'",
        "script-src 'sha256-",
        "connect-src 'self'",
        "form-action http://127.0.0.1:49152",
        "frame-ancestors 'none'",
    ] {
        assert!(csp.contains(part), "{part} in {csp}");
    }
    assert!(!csp.contains("unsafe"));
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
}

#[sqlx::test(migrations = "./migrations")]
async fn adding_and_removing_take_the_password_not_only_a_session(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let r = c.start_adding(&bob, "not it", None).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "wrong_password");

    let (_, made) = c.add(&bob).await;
    let path = format!("/v1/account/passkeys/{}/remove", made.id);
    let r = c
        .ask(
            Method::POST,
            Some(&bob),
            &path,
            json!({"password": "not it"}),
        )
        .await;
    assert_eq!(error_code(r).await, "wrong_password");
    assert_eq!(c.list(&bob).await.len(), 1);

    // Someone else's is as good as none.
    let alice = c.login("alice").await;
    let r = c
        .ask(Method::POST, Some(&alice), &path, json!({"password": PW}))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let mut phone = c.gateway_with(&bob, &[PASSKEYS]).await;
    let r = c
        .ask(Method::POST, Some(&bob), &path, json!({"password": PW}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    told(&mut phone).await;
    assert!(c.list(&bob).await.is_empty());
    assert!(
        !c.login("bob").await.is_empty(),
        "the last one gone, the password works"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_removed_passkey_no_longer_signs_in(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, made) = c.add(&bob).await;
    // One under way when it's removed doesn't get in either.
    let page = c.sign_in_page().await;
    let code = c.code(&page, &key.sign_in(&page.options)).await;
    let path = format!("/v1/account/passkeys/{}/remove", made.id);
    c.ask(Method::POST, Some(&bob), &path, json!({"password": PW}))
        .await;
    refused(
        c.finish(None, &code, SECRET).await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn two_step_sign_in_guards_adding_and_isnt_asked_after_a_passkey(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let secret = c.two_factor_on(&bob).await;
    let r = c.start_adding(&bob, PW, None).await;
    assert_eq!(error_code(r).await, "two_factor_required");
    let r = c.start_adding(&bob, PW, Some(&code_now(&secret, 1))).await;
    let page = c.open(r).await;
    let (mut key, answer) = SoftPasskey::create(&page.options, ORIGIN);
    let code = c.code(&page, &answer).await;
    assert_eq!(
        c.finish(Some(&bob), &code, SECRET).await.status(),
        StatusCode::CREATED
    );

    assert_eq!(
        c.sign_in_with(&mut key).await.status(),
        StatusCode::OK,
        "no code asked"
    );
    let r = c
        .ask(
            Method::POST,
            None,
            "/v1/sessions",
            json!({"username": "bob", "password": PW}),
        )
        .await;
    assert_eq!(
        error_code(r).await,
        "two_factor_required",
        "the password still asks"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_works_once_and_only_for_its_own_page(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let page = c.sign_in_page().await;
    let other = c.sign_in_page().await;
    let answer = key.sign_in(&page.options);
    refused(c.answer(&other, &answer).await, StatusCode::UNAUTHORIZED).await;
    let code = c.code(&page, &answer).await;
    // The page, its challenge and its answer are used up.
    refused(c.answer(&page, &answer).await, StatusCode::UNAUTHORIZED).await;
    let gone = c.http.get(c.url(&page.path)).send().await.unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    // So is the code, once finished.
    assert_eq!(c.finish(None, &code, SECRET).await.status(), StatusCode::OK);
    refused(
        c.finish(None, &code, SECRET).await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_code_is_worth_nothing_without_the_apps_secret(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let page = c.sign_in_page().await;
    let code = c.code(&page, &key.sign_in(&page.options)).await;
    refused(
        c.finish(None, &code, "a guess").await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let after = c.finish(None, &code, SECRET).await;
    refused(after, StatusCode::UNAUTHORIZED).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn pages_and_codes_run_out(pool: PgPool) {
    let short = Duration::from_millis(300);
    let c = Ctx::with_config(
        pool.clone(),
        Config {
            passkey_page_life: short,
            ..config()
        },
    )
    .await;
    let bob = c.login("bob").await;
    let page = c.open(c.start_adding(&bob, PW, None).await).await;
    let (_, answer) = SoftPasskey::create(&page.options, ORIGIN);
    tokio::time::sleep(short * 2).await;
    refused(c.answer(&page, &answer).await, StatusCode::UNAUTHORIZED).await;
    let gone = c.http.get(c.url(&page.path)).send().await.unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_code_runs_out(pool: PgPool) {
    let short = Duration::from_millis(300);
    let c = Ctx::with_config(
        pool,
        Config {
            passkey_code_life: short,
            ..config()
        },
    )
    .await;
    let bob = c.login("bob").await;
    let page = c.open(c.start_adding(&bob, PW, None).await).await;
    let (_, answer) = SoftPasskey::create(&page.options, ORIGIN);
    let code = c.code(&page, &answer).await;
    tokio::time::sleep(short * 2).await;
    refused(
        c.finish(Some(&bob), &code, SECRET).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(c.list(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_our_own_page_domain_and_a_checked_person_are_accepted(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    // Making one from elsewhere.
    for origin in [
        "https://example.org",
        "https://evil.example.org",
        "https://x.chat.example.org",
        "https://chat.example.org:8443",
        "http://chat.example.org",
        "https://chat.example.com",
    ] {
        let page = c.open(c.start_adding(&bob, PW, None).await).await;
        let (_, answer) = SoftPasskey::create(&page.options, origin);
        refused(c.answer(&page, &answer).await, StatusCode::UNAUTHORIZED).await;
    }
    let (mut key, _) = c.add(&bob).await;
    for origin in [
        "https://example.org",
        "https://evil.example.org",
        "https://x.chat.example.org",
    ] {
        key.origin = origin.into();
        refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    }
    key.origin = ORIGIN.into();
    key.domain = "example.com".into();
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    key.domain = DOMAIN.into();
    key.verified = false;
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    key.verified = true;
    key.framed = true;
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    key.framed = false;
    assert_eq!(c.sign_in_with(&mut key).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_unknown_passkey_and_a_wrong_answer_look_the_same(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    // One made and never finished: the server doesn't know it.
    let page = c.open(c.start_adding(&bob, PW, None).await).await;
    let (mut unknown, _) = SoftPasskey::create(&page.options, ORIGIN);
    let mut answers = Vec::new();
    for (what, wrong) in [
        ("unknown", 0),
        ("signature", 1),
        ("someone else", 2),
        ("nonsense", 3),
    ] {
        let page = c.sign_in_page().await;
        let answer = match wrong {
            0 => unknown.sign_in(&page.options),
            1 => {
                let mut a = key.sign_in(&page.options);
                a["response"]["signature"] = json!(B64.encode([0x30, 6, 2, 1, 1, 2, 1, 1]));
                a
            }
            2 => {
                let own = std::mem::replace(&mut key.handle, vec![7; 16]);
                let a = key.sign_in(&page.options);
                key.handle = own;
                a
            }
            _ => json!({"id": "x"}),
        };
        let r = c.answer(&page, &answer).await;
        answers.push((what, r.status(), r.text().await.unwrap()));
    }
    for a in &answers {
        assert_eq!((a.1, &a.2), (answers[0].1, &answers[0].2), "{}", a.0);
    }
    assert_eq!(answers[0].1, StatusCode::UNAUTHORIZED);
    // Starting takes no name at all: there's nothing to ask about someone.
    let mut body = hand_back();
    body["username"] = json!("bob");
    let r = c.ask(Method::POST, None, "/v1/passkeys/pages", body).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_counter_running_backwards_is_refused(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    key.counter = 10;
    assert_eq!(c.sign_in_with(&mut key).await.status(), StatusCode::OK);
    key.counter = 5;
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
}

/// A copy that answered from the same count, before the first was finished.
#[sqlx::test(migrations = "./migrations")]
async fn two_answers_with_one_count_sign_in_once(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let mut codes = Vec::new();
    for _ in 0..2 {
        key.counter = 10;
        let page = c.sign_in_page().await;
        codes.push(c.code(&page, &key.sign_in(&page.options)).await);
    }
    let first = c.finish(None, &codes[0], SECRET).await;
    assert_eq!(first.status(), StatusCode::OK);
    let second = c.finish(None, &codes[1], SECRET).await;
    refused(second, StatusCode::UNAUTHORIZED).await;
    // One that doesn't count, as synced ones don't, may be used on two devices at once.
    let (mut synced, _) = c.add(&bob).await;
    for page in [c.sign_in_page().await, c.sign_in_page().await] {
        let code = c.code(&page, &synced.sign_in(&page.options)).await;
        let r = c.finish(None, &code, SECRET).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_session_that_started_adding_can_finish_it(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let (bob, bob_elsewhere, alice) = (
        c.login("bob").await,
        c.login("bob").await,
        c.login("alice").await,
    );
    for wrong in [Some(&alice), Some(&bob_elsewhere), None] {
        let page = c.open(c.start_adding(&bob, PW, None).await).await;
        let (_, answer) = SoftPasskey::create(&page.options, ORIGIN);
        let code = c.code(&page, &answer).await;
        let r = c.finish(wrong.map(String::as_str), &code, SECRET).await;
        assert_eq!(error_code(r).await, "passkey_refused");
    }
    // Nor a sign-in's code add anything.
    let (mut key, _) = c.add(&alice).await;
    let page = c.sign_in_page().await;
    let code = c.code(&page, &key.sign_in(&page.options)).await;
    refused(
        c.finish(Some(&bob), &code, SECRET).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(c.list(&bob).await.is_empty());
}

/// The session ends while the finish is at work: what's checked on the way in isn't enough.
#[sqlx::test(migrations = "./migrations")]
async fn a_session_ended_meanwhile_adds_nothing(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let code = c.answered_adding(&bob).await;
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(c.s.bob.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let sign_out = async {
        // Until the finish is past its own look at the session, waiting for the account.
        c.someone_waits().await;
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1")
            .bind(c.s.bob.as_uuid())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(c.finish(Some(&bob), &code, SECRET), sign_out);
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let bob = c.login("bob").await;
    assert!(c.list(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn turning_on_two_step_sign_in_ends_an_adding_under_way(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    // Started with the password alone, by someone who couldn't give a code.
    let code = c.answered_adding(&bob).await;
    c.two_factor_on(&bob).await;
    let r = c.finish(Some(&bob), &code, SECRET).await;
    refused(r, StatusCode::BAD_REQUEST).await;
    assert!(c.list(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn guessing_the_password_here_is_limited(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts: (3, Duration::from_secs(60)),
            ..config()
        },
    )
    .await;
    let (bob, alice) = (c.login("bob").await, c.login("alice").await);
    let (_, made) = c.add(&alice).await;
    for _ in 0..3 {
        let r = c.start_adding(&bob, "a guess", None).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    let r = c.start_adding(&bob, PW, None).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let path = format!("/v1/account/passkeys/{}/remove", made.id);
    let remove = |password: &'static str| {
        let body = json!({ "password": password });
        c.ask(Method::POST, Some(&alice), &path, body)
    };
    // Adding hers counted as one.
    for _ in 0..2 {
        assert_eq!(remove("a guess").await.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(remove(PW).await.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn starting_is_limited_with_password_sign_ins(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts_per_ip: (3, Duration::from_secs(60)),
            ..config()
        },
    )
    .await;
    let start = |address: &'static str| {
        c.ask_from(
            address,
            Method::POST,
            None,
            "/v1/passkeys/pages",
            hand_back(),
        )
    };
    let wrong = json!({"username": "bob", "password": "not it"});
    c.ask(Method::POST, None, "/v1/sessions", wrong).await;
    for _ in 0..2 {
        assert_eq!(start("198.51.100.7").await.status(), StatusCode::OK);
    }
    let r = start("198.51.100.7").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key(RETRY_AFTER));
    assert_eq!(
        start("203.0.113.9").await.status(),
        StatusCode::OK,
        "others aren't"
    );
    // Guessing codes has a limit too.
    let mut last = StatusCode::OK;
    for _ in 0..4 {
        last = c.finish(None, "guess", SECRET).await.status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_account_has_at_most_ten(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            login_attempts: (100, Duration::from_secs(60)),
            login_attempts_per_ip: (1000, Duration::from_secs(60)),
            ..config()
        },
    )
    .await;
    let bob = c.login("bob").await;
    let waiting = c.open(c.start_adding(&bob, PW, None).await).await;
    for _ in 0..MAX_PASSKEYS {
        c.add(&bob).await;
    }
    let r = c.start_adding(&bob, PW, None).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    // Nor by a page started while there was room (adding again replaced it).
    let (_, answer) = SoftPasskey::create(&waiting.options, ORIGIN);
    refused(c.answer(&waiting, &answer).await, StatusCode::UNAUTHORIZED).await;
    let list = c.list(&bob).await;
    assert_eq!(list.len(), MAX_PASSKEYS);

    // Nor by two answered while there was room for one.
    let path = format!("/v1/account/passkeys/{}/remove", list[0].id);
    c.ask(Method::POST, Some(&bob), &path, json!({"password": PW}))
        .await;
    let codes = [c.answered_adding(&bob).await, c.answered_adding(&bob).await];
    let [first, second] = codes.each_ref();
    let r = c.finish(Some(&bob), first, SECRET).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = c.finish(Some(&bob), second, SECRET).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(c.list(&bob).await.len(), MAX_PASSKEYS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_password_change_keeps_only_the_passkeys_named(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut kept, kept_dto) = c.add(&bob).await;
    let (mut dropped, _) = c.add(&bob).await;
    let mut phone = c.gateway_with(&bob, &[PASSKEYS]).await;
    let change = json!({
        "current_password": PW, "new_password": "a new password entirely",
        "keep_passkeys": [kept_dto.id],
    });
    let r = c
        .ask(Method::POST, Some(&bob), "/v1/account/password", change)
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    told(&mut phone).await;
    assert_eq!(c.sign_in_with(&mut kept).await.status(), StatusCode::OK);
    refused(c.sign_in_with(&mut dropped).await, StatusCode::UNAUTHORIZED).await;
    // An older app names none: they all go.
    let change = json!({
        "current_password": "a new password entirely", "new_password": "and another one",
    });
    c.ask(Method::POST, Some(&bob), "/v1/account/password", change)
        .await;
    assert!(c.list(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_password_change_ends_an_adding_under_way(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    // Someone with a copy of this very session and the old password gets this far.
    let r = c.start_adding(&bob, PW, None).await;
    let page = c.open(r).await;
    let (_, answer) = SoftPasskey::create(&page.options, ORIGIN);
    let code = c.code(&page, &answer).await;
    let change = json!({ "current_password": PW, "new_password": "a new password entirely" });
    let r = c
        .ask(Method::POST, Some(&bob), "/v1/account/password", change)
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.finish(Some(&bob), &code, SECRET).await;
    refused(r, StatusCode::BAD_REQUEST).await;
    assert!(c.list(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_removes_them_all_and_says_so(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let r = c
        .ask(
            Method::POST,
            Some(&bob),
            "/v1/account/recovery-codes",
            json!({"password": PW}),
        )
        .await;
    let codes: Value = r.json().await.unwrap();
    c.ask(
        Method::POST,
        Some(&bob),
        "/v1/account/recovery-codes/confirm",
        json!({"batch": codes["batch"]}),
    )
    .await;
    let r = c
        .ask(
            Method::POST,
            None,
            "/v1/account/recover",
            json!({
                "username": "bob", "recovery_code": codes["recovery_codes"][0],
                "new_password": "a new password entirely",
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let recovered: LoginResponse = r.json().await.unwrap();
    assert!(recovered.passkeys_removed);
    assert!(c.list(&recovered.token).await.is_empty());
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn signing_in_with_one_cancels_the_accounts_deletion(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let delete = json!({"password": PW, "username": "bob"});
    let r = c
        .ask(Method::POST, Some(&bob), "/v1/account/delete", delete)
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c.sign_in_with(&mut key).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(r.json::<LoginResponse>().await.unwrap().deletion_cancelled);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_can_remove_someones(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    let name = yapp_domain::Username::parse("bob").unwrap();
    let done = yapp_server::passkeys::remove_all_by_operator(&c.pool, &name)
        .await
        .unwrap();
    assert_eq!(done, Some((c.s.bob, 1)));
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    let nobody = yapp_domain::Username::parse("nobody").unwrap();
    let done = yapp_server::passkeys::remove_all_by_operator(&c.pool, &nobody)
        .await
        .unwrap();
    assert_eq!(done, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operator_removing_them_ends_an_adding_under_way(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    c.add(&bob).await;
    // One is answered already, the other still open in the browser.
    let answered = c.answered_adding(&bob).await;
    let open = c.open(c.start_adding(&bob, PW, None).await).await;
    let name = yapp_domain::Username::parse("bob").unwrap();
    let done = yapp_server::passkeys::remove_all_by_operator(&c.pool, &name).await;
    assert_eq!(done.unwrap(), Some((c.s.bob, 1)));

    let r = c.finish(Some(&bob), &answered, SECRET).await;
    refused(r, StatusCode::BAD_REQUEST).await;
    let (_, answer) = SoftPasskey::create(&open.options, &open.origin);
    let code = c.code(&open, &answer).await;
    let r = c.finish(Some(&bob), &code, SECRET).await;
    refused(r, StatusCode::BAD_REQUEST).await;
    assert!(c.list(&bob).await.is_empty());

    // From here on they add one as before, and it signs in.
    let (mut key, _) = c.add(&bob).await;
    assert_eq!(c.sign_in_with(&mut key).await.status(), StatusCode::OK);
}

/// The operator's reset of two-step sign-in leaves the password as the one way in.
#[sqlx::test(migrations = "./migrations")]
async fn the_operators_reset_removes_them_too(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, _) = c.add(&bob).await;
    // One is answered already, in the browser.
    let answered = c.answered_adding(&bob).await;
    let name = yapp_domain::Username::parse("bob").unwrap();
    let off = yapp_server::two_factor::turn_off_by_operator(&c.pool, &name).await;
    assert!(off.unwrap().is_some());

    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    let bob = c.login("bob").await;
    let r = c.finish(Some(&bob), &answered, SECRET).await;
    refused(r, StatusCode::BAD_REQUEST).await;
    assert!(c.list(&bob).await.is_empty());

    // From here on they add one as before, and it signs in.
    let (mut key, _) = c.add(&bob).await;
    assert_eq!(c.sign_in_with(&mut key).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_can_be_renamed(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (_, made) = c.add(&bob).await;
    let path = format!("/v1/account/passkeys/{}", made.id);
    let r = c
        .ask(
            Method::PATCH,
            Some(&bob),
            &path,
            json!({"name": " Blue key "}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.list(&bob).await[0].name, "Blue key");
    for bad in [String::new(), "x".repeat(41)] {
        let r = c
            .ask(Method::PATCH, Some(&bob), &path, json!({"name": bad}))
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    let alice = c.login("alice").await;
    let r = c
        .ask(Method::PATCH, Some(&alice), &path, json!({"name": "Mine"}))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn after_a_change_of_domain_the_old_ones_say_they_dont_work(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let (mut key, made) = c.add(&bob).await;
    sqlx::query("UPDATE passkeys SET domain = 'example.com'")
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(!c.list(&bob).await[0].works);
    refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    let elsewhere = yapp_server::passkeys::made_for_another_domain(&c.pool, Some(DOMAIN));
    assert_eq!(elsewhere.await.unwrap(), 1);
    let path = format!("/v1/account/passkeys/{}/remove", made.id);
    let r = c
        .ask(Method::POST, Some(&bob), &path, json!({"password": PW}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// The server moves to another address and starts again with everything it had. The
/// passkeys from before are of no use there, and in nobody's way.
#[sqlx::test(migrations = "./migrations")]
async fn after_a_move_people_add_theirs_again(pool: PgPool) {
    const NEW: &str = "https://yapp.example.dev";
    let c = Ctx::with_config(pool, moved_to(ORIGIN)).await;
    let bob = c.login("bob").await;
    let (mut old, _) = c.add(&bob).await;
    for _ in 1..MAX_PASSKEYS {
        c.add(&bob).await;
    }
    let state = AppState::with_config(c.pool.clone(), moved_to(NEW));
    let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let c = Ctx { srv, ..c };

    assert!(c.list(&bob).await.iter().all(|p| !p.works));
    refused(c.sign_in_with(&mut old).await, StatusCode::UNAUTHORIZED).await;
    let bob = c.login("bob").await;

    // As many as before may be added, none of them kept out by an old one.
    let r = c.start_adding(&bob, PW, None).await;
    assert_eq!(r.status(), StatusCode::OK, "the old ones take no room");
    let page = c.open(r).await;
    assert_eq!(page.origin, NEW);
    let known = page.options.get("excludeCredentials");
    assert!(known.is_none_or(|k| k.as_array().unwrap().is_empty()));
    let (mut new, _) = c.add(&bob).await;
    assert_eq!(c.sign_in_with(&mut new).await.status(), StatusCode::OK);
    for _ in 1..MAX_PASSKEYS {
        c.add(&bob).await;
    }
    let r = c.start_adding(&bob, PW, None).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let first = c.list(&bob).await.remove(0);
    assert!(!first.works);
    let path = format!("/v1/account/passkeys/{}/remove", first.id);
    let r = c
        .ask(Method::POST, Some(&bob), &path, json!({"password": PW}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// While the server answers on two names, an app that only knows the old one starts and
/// finishes there; the page between is on the name the passkeys belong to.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_on_the_old_name_gets_its_pages_on_the_new_one(pool: PgPool) {
    const NEW: &str = "https://yapp.example.dev";
    const OLD: &str = "chat.203-0-113-7.example.net";
    let mut c = Ctx::with_config(pool, moved_to(NEW)).await;
    let named = HeaderMap::from_iter([(HOST, OLD.parse().unwrap())]);
    c.http = http_builder().default_headers(named).build().unwrap();
    let bob = c.login("bob").await;
    let adding = c.open(c.start_adding(&bob, PW, None).await).await;
    assert_eq!(adding.origin, NEW);
    // From the settings, whatever the request called it: the app checks it.
    assert_eq!(adding.server, NEW);
    assert_eq!(adding.host, "yapp.example.dev");
    assert_eq!(adding.options["rp"]["id"], "yapp.example.dev");
    let (mut key, _) = c.add(&bob).await;
    let page = c.sign_in_page().await;
    assert_eq!(page.origin, NEW);
    assert_eq!((&*page.server, &*page.host), (NEW, "yapp.example.dev"));
    assert_eq!(page.options["rpId"], "yapp.example.dev");
    assert_eq!(c.sign_in_with(&mut key).await.status(), StatusCode::OK);

    // The old name, the site on the domain itself and the names beside ours: not from there.
    for origin in [
        "https://chat.203-0-113-7.example.net",
        "https://example.dev",
        "https://media.yapp.example.dev",
        "https://updates.example.dev",
    ] {
        key.origin = origin.into();
        refused(c.sign_in_with(&mut key).await, StatusCode::UNAUTHORIZED).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_domain_there_are_none(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let r = c.http.get(c.url("/v1/sign-in")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.json::<SignInOptions>().await.unwrap(),
        SignInOptions::default()
    );
    let bob = c.login("bob").await;
    for (token, method, path, body) in [
        (None, Method::POST, "/v1/passkeys/pages", hand_back()),
        (
            None,
            Method::POST,
            "/v1/passkeys/finish",
            json!({"code": "a", "secret": "b"}),
        ),
        (Some(&bob), Method::GET, "/v1/account/passkeys", Value::Null),
    ] {
        let r = c.ask(method, token.map(String::as_str), path, body).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(r).await, "unknown_endpoint", "{path}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_without_the_feature_is_told_nothing(pool: PgPool) {
    let c = Ctx::passkeys(pool).await;
    let r = c.http.get(c.url("/v1/sign-in")).send().await.unwrap();
    assert!(r.json::<SignInOptions>().await.unwrap().passkeys);
    let bob = c.login("bob").await;
    let r = c
        .http
        .get(c.url("/v1/account/passkeys"))
        .bearer_auth(&bob)
        .header(FEATURES_HEADER, format!("{ACCOUNT}, {TWO_FACTOR}"))
        .send()
        .await
        .unwrap();
    assert_eq!(error_code(r).await, "unknown_endpoint");
    c.add(&bob).await;
    // The older app still changes its password, and is never sent the frame.
    let r = c
        .http
        .post(c.url("/v1/account/password"))
        .bearer_auth(&bob)
        .json(&json!({"current_password": PW, "new_password": "a new password entirely"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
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

/// Every log line of this test binary, from now on, at every level.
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
async fn pages_codes_and_secrets_are_never_logged(pool: PgPool) {
    let logs = all_logs();
    let c = Ctx::passkeys(pool).await;
    let bob = c.login("bob").await;
    let secret = "a-secret-nobody-logs-5c19";
    let hand_back = json!({ "challenge": B64.encode(Sha256::digest(secret)), "port": PORT });
    let r = c
        .ask(
            Method::POST,
            Some(&bob),
            "/v1/account/passkeys/pages",
            json!({ "password": PW, "hand_back": hand_back }),
        )
        .await;
    let adding = c.open(r).await;
    let (mut key, answer) = SoftPasskey::create(&adding.options, ORIGIN);
    let first = c.code(&adding, &answer).await;
    let r = c.finish(Some(&bob), &first, secret).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let r = c
        .ask(Method::POST, None, "/v1/passkeys/pages", hand_back)
        .await;
    let page = c.open(r).await;
    let second = c.code(&page, &key.sign_in(&page.options)).await;
    let r = c.finish(None, &second, secret).await;
    let token = r.json::<LoginResponse>().await.unwrap().token;

    let logs = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(
        logs.contains("signed in with a passkey"),
        "the logs were kept"
    );
    let name = |p: &Page| p.path.rsplit('/').next().unwrap().to_owned();
    for never in [
        name(&adding),
        name(&page),
        first,
        second,
        secret.into(),
        token,
    ] {
        assert!(!logs.contains(&never), "logged: {never}");
    }
}
