//! Beta slice 4: recovery codes. Ten per account, made at sign-up only for apps that show
//! them, stored only as hashes, each usable once to set a new password; a use signs out
//! every session. New codes count only once the app confirms they were saved, and until
//! then the old ones keep working. A wrong, used or unknown recovery gets one answer, and
//! attempts are limited per address and per username. No code is ever logged.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::RecoveryBatchId;
use yapp_protocol::http::{AccountDto, LoginResponse, RecoveryCodesResponse};
use yapp_protocol::recovery;
use yapp_protocol::version::{FEATURES_HEADER, ONBOARDING};
use yapp_server::app::Config;
use yapp_server::client_addr::TrustedProxies;
use yapp_server::invites;

const PW: &str = "dana's long password";

/// A new account and the codes it saved.
struct Account {
    token: String,
    codes: Vec<String>,
}
const NEW_PW: &str = "a brand new long password";

impl Ctx {
    /// An instance invite's code, for signing up.
    async fn invite_code(&self) -> String {
        let new = invites::NewInvite {
            workspace: Some(self.s.ws_a),
            creates_accounts: true,
            issued_as: invites::IssuedAs::Instance,
            landing: None,
            max_uses: Some(10),
            expires_in_hours: None,
        };
        invites::create(&self.pool, None, &new).await.unwrap().0
    }

    /// Sign `username` up, as an app with or without `onboarding.v1`; an app with it
    /// confirms the codes were saved.
    async fn sign_up(&self, username: &str, onboarding: bool) -> Account {
        let r = self.sign_up_unconfirmed(username, onboarding).await;
        let Some(codes) = r.recovery_codes else {
            return Account {
                token: r.token,
                codes: Vec::new(),
            };
        };
        let confirmed = self.confirm(&r.token, codes.batch).await;
        assert_eq!(confirmed.status(), StatusCode::NO_CONTENT);
        Account {
            token: r.token,
            codes: codes.recovery_codes,
        }
    }

    /// Sign `username` up and leave the codes unconfirmed.
    async fn sign_up_unconfirmed(&self, username: &str, onboarding: bool) -> LoginResponse {
        let code = self.invite_code().await;
        let mut req = self.http.post(self.url("/v1/accounts")).json(&json!({
            "invite": code,
            "username": username,
            "display_name": "Dana Doe",
            "password": PW,
        }));
        if onboarding {
            req = req.header(FEATURES_HEADER, ONBOARDING);
        }
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn recover(&self, username: &str, code: &str, password: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/recover"))
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({
                "username": username,
                "recovery_code": code,
                "new_password": password,
            }))
            .send()
            .await
            .unwrap()
    }

    async fn login_as(&self, username: &str, password: &str) -> String {
        let r = self
            .http
            .post(self.url("/v1/sessions"))
            .json(&json!({ "username": username, "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<LoginResponse>().await.unwrap().token
    }

    async fn sign_in(&self, username: &str, password: &str) -> StatusCode {
        self.http
            .post(self.url("/v1/sessions"))
            .json(&json!({ "username": username, "password": password }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn codes_left(&self, token: &str) -> Option<u8> {
        let r = self
            .http
            .get(self.url("/v1/account"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, ONBOARDING)
            .send()
            .await
            .unwrap();
        let account: AccountDto = r.json().await.unwrap();
        account.recovery_codes_left
    }

    async fn new_codes(&self, token: &str, password: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/recovery-codes"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({ "password": password }))
            .send()
            .await
            .unwrap()
    }

    async fn confirm(&self, token: &str, batch: RecoveryBatchId) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/recovery-codes/confirm"))
            .bearer_auth(token)
            .header(FEATURES_HEADER, ONBOARDING)
            .json(&json!({ "batch": batch }))
            .send()
            .await
            .unwrap()
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM recovery_codes")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn recovery_codes_are_made_only_for_apps_that_show_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let older = c.sign_up("erin", false).await;
    assert!(older.codes.is_empty());
    assert_eq!(c.rows().await, 0, "no codes nobody saw");

    let dana = c.sign_up("dana", true).await;
    assert_eq!(dana.codes.len(), recovery::COUNT);
    for code in &dana.codes {
        assert!(recovery::canonical(code).is_some(), "{code}");
    }
    let distinct: std::collections::HashSet<_> = dana.codes.iter().collect();
    assert_eq!(distinct.len(), recovery::COUNT);
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
}

#[sqlx::test(migrations = "./migrations")]
async fn recovery_codes_are_stored_only_as_hashes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let dump: Vec<String> = sqlx::query_scalar("SELECT row_to_json(r)::text FROM recovery_codes r")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    assert_eq!(dump.len(), recovery::COUNT);
    let dump = dump.join("\n").to_ascii_uppercase();
    for code in &dana.codes {
        let bare = code.trim_start_matches(recovery::PREFIX).replace('-', "");
        assert!(!dump.contains(&bare), "{code} stored as itself");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_works_once_and_signs_out_every_session(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let other = c.login_as("dana", PW).await;
    let code = recovery::shown(&dana.codes[3]);

    let r = c.recover("dana", &code.to_lowercase(), NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
    let recovered: LoginResponse = r.json().await.unwrap();
    assert!(recovered.recovery_codes.is_none(), "no codes said again");
    for old in [&dana.token, &other] {
        assert_eq!(
            c.get(old, "/v1/account").await.status(),
            StatusCode::UNAUTHORIZED,
            "every earlier session ends"
        );
    }
    assert_eq!(
        c.get(&recovered.token, "/v1/account").await.status(),
        StatusCode::OK
    );
    assert_eq!(c.sign_in("dana", PW).await, StatusCode::UNAUTHORIZED);
    assert_eq!(c.sign_in("dana", NEW_PW).await, StatusCode::OK);
    assert_eq!(c.codes_left(&recovered.token).await, Some(9));

    // Once only.
    let r = c.recover("dana", &code, "yet another long password").await;
    assert_eq!(error_code(r).await, "invalid_recovery");
    // The account's own record of it: when and from where, never the code.
    let (used, from): (i64, Option<String>) = sqlx::query_as(
        "SELECT count(*), max(used_from) FROM recovery_codes WHERE used_at IS NOT NULL",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(used, 1);
    assert!(from.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_wrong_used_or_unknown_recovery_gets_one_answer(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let erin = c.sign_up("erin", true).await;
    let used = dana.codes[0].clone();
    assert_eq!(
        c.recover("dana", &used, NEW_PW).await.status(),
        StatusCode::OK
    );

    let answer = |r: reqwest::Response| async move {
        let status = r.status();
        let body: Value = r.json().await.unwrap();
        (status, body)
    };
    let first = answer(c.recover("dana", &used, NEW_PW).await).await;
    assert_eq!(first.0, StatusCode::UNAUTHORIZED);
    assert_eq!(first.1["error"]["code"], "invalid_recovery");
    for (who, code) in [
        ("dana", "yapp_r_0000-0000-0000-0000"),
        ("dana", erin.codes[0].as_str()),
        ("nobody", dana.codes[1].as_str()),
        ("dana", "not a code"),
    ] {
        assert_eq!(
            answer(c.recover(who, code, NEW_PW).await).await,
            first,
            "{who} {code}"
        );
    }
    // None of that used up erin's code or dana's unused ones.
    assert_eq!(c.codes_left(&erin.token).await, Some(10));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_weak_new_password_uses_no_code(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let r = c.recover("dana", &dana.codes[0], "short").await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
}

/// Tests connect from loopback: trusting it lets `X-Forwarded-For` name the client.
fn behind_a_proxy(config: Config) -> Config {
    Config {
        trusted_proxies: TrustedProxies::parse(&["127.0.0.1", "::1"]).unwrap(),
        ..config
    }
}

impl Ctx {
    async fn recover_from(&self, address: &str, username: &str, code: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/recover"))
            .header("x-forwarded-for", address)
            .json(&json!({
                "username": username,
                "recovery_code": code,
                "new_password": NEW_PW,
            }))
            .send()
            .await
            .unwrap()
    }
}

const WRONG: &str = "yapp_r_0000-0000-0000-0000";

#[sqlx::test(migrations = "./migrations")]
async fn recovery_is_rate_limited_per_address(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        behind_a_proxy(Config {
            login_attempts_per_ip: (3, Duration::from_secs(60)),
            ..Config::default()
        }),
    )
    .await;
    let dana = c.sign_up("dana", true).await;
    for who in ["dana", "erin", "fred"] {
        let r = c.recover_from("203.0.113.9", who, WRONG).await;
        assert_eq!(error_code(r).await, "invalid_recovery");
    }
    // Any username, from that address.
    let r = c.recover_from("203.0.113.9", "gina", WRONG).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // Another address isn't held up.
    let r = c.recover_from("198.51.100.7", "dana", &dana.codes[0]).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn failures_from_elsewhere_dont_block_the_owners_code(pool: PgPool) {
    // Per (address, username) like signing in: someone spamming wrong codes for your
    // name from their address can't lock you out of recovering from yours.
    let c = Ctx::with_config(
        pool,
        behind_a_proxy(Config {
            login_attempts: (2, Duration::from_secs(60)),
            ..Config::default()
        }),
    )
    .await;
    let dana = c.sign_up("dana", true).await;
    for _ in 0..2 {
        let r = c.recover_from("203.0.113.9", "dana", WRONG).await;
        assert_eq!(error_code(r).await, "invalid_recovery");
    }
    let r = c.recover_from("203.0.113.9", "dana", WRONG).await;
    assert_eq!(
        r.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the attacker is held"
    );
    let r = c.recover_from("198.51.100.7", "dana", &dana.codes[0]).await;
    assert_eq!(r.status(), StatusCode::OK, "the owner isn't");
}

#[sqlx::test(migrations = "./migrations")]
async fn recovering_forgets_every_trusted_network_and_the_sign_in_delay(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        behind_a_proxy(Config {
            login_backoff_free: 1,
            ..Config::default()
        }),
    )
    .await;
    let dana = c.sign_up("dana", true).await;
    // A session signed out before: its network is still remembered on its row.
    let earlier = c.login_as("dana", PW).await;
    let r = c
        .http
        .delete(c.url("/v1/sessions/current"))
        .bearer_auth(&earlier)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    // Wrong passwords from a network the account doesn't know: its sign-in delay starts.
    for _ in 0..2 {
        c.http
            .post(c.url("/v1/sessions"))
            .header("x-forwarded-for", "203.0.113.9")
            .json(&json!({ "username": "dana", "password": "not the password at all" }))
            .send()
            .await
            .unwrap();
    }
    let recovered: LoginResponse = c
        .recover("dana", &dana.codes[0], NEW_PW)
        .await
        .json()
        .await
        .unwrap();
    let remembered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE u.username = 'dana' AND s.client_key IS NOT NULL",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(remembered, 1, "only the new session's network");
    assert_eq!(
        c.get(&recovered.token, "/v1/account").await.status(),
        StatusCode::OK
    );
    // From a network no session of the account knows: the delay would apply there.
    let r = c
        .http
        .post(c.url("/v1/sessions"))
        .header("x-forwarded-for", "198.51.100.7")
        .json(&json!({ "username": "dana", "password": NEW_PW }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK, "no delay left from before");
}

#[sqlx::test(migrations = "./migrations")]
async fn new_recovery_codes_replace_the_old_ones_once_confirmed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let r = c.new_codes(&dana.token, "not my password at all").await;
    assert_eq!(error_code(r).await, "wrong_password");
    assert_eq!(c.codes_left(&dana.token).await, Some(10), "unchanged");

    let r = c.new_codes(&dana.token, PW).await;
    assert_eq!(r.status(), StatusCode::OK);
    let fresh: RecoveryCodesResponse = r.json().await.unwrap();
    assert_eq!(fresh.recovery_codes.len(), recovery::COUNT);
    assert!(fresh.recovery_codes.iter().all(|n| !dana.codes.contains(n)));
    // Not saved yet: they don't count and don't work, and the old ones still do.
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
    let r = c.recover("dana", &fresh.recovery_codes[0], NEW_PW).await;
    assert_eq!(
        error_code(r).await,
        "invalid_recovery",
        "not until confirmed"
    );

    let r = c.confirm(&dana.token, fresh.batch).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.confirm(&dana.token, fresh.batch).await;
    assert_eq!(
        r.status(),
        StatusCode::NO_CONTENT,
        "confirming again is fine"
    );
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
    let r = c.recover("dana", &dana.codes[0], NEW_PW).await;
    assert_eq!(error_code(r).await, "invalid_recovery", "the old ones stop");
    let r = c.recover("dana", &fresh.recovery_codes[0], NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// Whoever had the old password may have made codes with it, so changing the password
/// ends every unused one, those still waiting to be saved too. New ones work as ever,
/// and the account says it has none until then.
#[sqlx::test(migrations = "./migrations")]
async fn changing_the_password_ends_unused_codes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let r = c.recover("dana", &dana.codes[0], NEW_PW).await;
    let token = r.json::<LoginResponse>().await.unwrap().token;
    assert_eq!(
        c.codes_left(&token).await,
        Some(9),
        "using one keeps the rest"
    );
    let r = c.new_codes(&token, NEW_PW).await;
    let waiting: RecoveryCodesResponse = r.json().await.unwrap();

    let change = async |current: &str, new: &str| {
        let body = json!({ "current_password": current, "new_password": new });
        c.post_json(&token, "/v1/account/password", &body)
            .await
            .status()
    };
    assert_eq!(change("a wrong guess", PW).await, StatusCode::FORBIDDEN);
    assert_eq!(c.codes_left(&token).await, Some(9), "nothing changed");
    assert_eq!(change(NEW_PW, PW).await, StatusCode::NO_CONTENT);

    assert_eq!(c.codes_left(&token).await, Some(0));
    let r = c.recover("dana", &dana.codes[1], NEW_PW).await;
    assert_eq!(error_code(r).await, "invalid_recovery");
    let r = c.confirm(&token, waiting.batch).await;
    assert_eq!(error_code(r).await, "recovery_codes_expired");
    assert_eq!(c.rows().await, 1, "a used code keeps its record");

    let r = c.new_codes(&token, PW).await;
    let fresh: RecoveryCodesResponse = r.json().await.unwrap();
    let r = c.confirm(&token, fresh.batch).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.recover("dana", &fresh.recovery_codes[0], NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// A code used while the password is being changed waits for the change, then finds
/// itself ended: neither waits for the other forever.
#[sqlx::test(migrations = "./migrations")]
async fn a_code_used_during_a_password_change_finds_itself_ended(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    // A password change that has the account and is still checking the password.
    let mut change = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE username = 'dana' FOR UPDATE")
        .execute(&mut *change)
        .await
        .unwrap();
    let recovering = c.recover("dana", &dana.codes[0], NEW_PW);
    let ending = async {
        // The recovery has reached the account and waits for it.
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a USING (pid) \
                 WHERE NOT l.granted AND a.datname = current_database()",
            )
            .fetch_one(&c.pool)
            .await
            .unwrap();
            if waiting > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        sqlx::query("DELETE FROM recovery_codes WHERE used_at IS NULL")
            .execute(&mut *change)
            .await
            .unwrap();
        change.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(recovering, ending);
    assert_eq!(error_code(r).await, "invalid_recovery");
}

#[sqlx::test(migrations = "./migrations")]
async fn unconfirmed_new_codes_leave_the_old_ones_working(pool: PgPool) {
    // Quitting before saving new codes must not leave the account with none.
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let r = c.new_codes(&dana.token, PW).await;
    let _unsaved: RecoveryCodesResponse = r.json().await.unwrap();
    let r = c.recover("dana", &dana.codes[0], NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn new_codes_wait_only_so_long_and_only_the_latest(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let erin = c.sign_up("erin", true).await;
    let first: RecoveryCodesResponse = c.new_codes(&dana.token, PW).await.json().await.unwrap();
    let second: RecoveryCodesResponse = c.new_codes(&dana.token, PW).await.json().await.unwrap();
    let r = c.confirm(&dana.token, first.batch).await;
    assert_eq!(r.status(), StatusCode::GONE);
    assert_eq!(error_code(r).await, "recovery_codes_expired", "replaced");
    let r = c.confirm(&erin.token, second.batch).await;
    assert_eq!(
        error_code(r).await,
        "recovery_codes_expired",
        "not erin's to confirm"
    );

    sqlx::query(
        "UPDATE recovery_codes SET pending_until = now() - interval '1 second' \
         WHERE pending_until IS NOT NULL",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.confirm(&dana.token, second.batch).await;
    assert_eq!(error_code(r).await, "recovery_codes_expired", "too late");
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
    let r = c.recover("dana", &dana.codes[0], NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK, "the old ones still work");
}

#[sqlx::test(migrations = "./migrations")]
async fn sign_up_codes_count_once_confirmed(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up_unconfirmed("dana", true).await;
    let codes = dana.recovery_codes.unwrap();
    assert_eq!(c.codes_left(&dana.token).await, Some(0), "none saved yet");
    let r = c.recover("dana", &codes.recovery_codes[0], NEW_PW).await;
    assert_eq!(error_code(r).await, "invalid_recovery");

    let r = c.confirm(&dana.token, codes.batch).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.codes_left(&dana.token).await, Some(10));
    let r = c.recover("dana", &codes.recovery_codes[0], NEW_PW).await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_count_of_codes_left_reaches_only_apps_that_ask(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let raw: Value = c
        .get(&dana.token, "/v1/account")
        .await
        .json()
        .await
        .unwrap();
    assert!(raw.get("recovery_codes_left").is_none(), "{raw}");
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

/// Everything this test binary logs, from every thread: one global subscriber, set once.
/// A thread-local one (`set_default`) flaked in CI: tests running beside it could leave a
/// log line's cached interest at "never", and the line went missing. The global one keeps
/// every line enabled, so a test looks for its own lines (by user) in the shared buffer.
fn all_logs() -> &'static Buf {
    static LOGS: OnceLock<Buf> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        #[allow(clippy::expect_used)] // once per binary, before any other subscriber
        tracing::subscriber::set_global_default(subscriber).expect("the only global subscriber");
        buf
    })
}
impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn recovery_codes_are_never_logged(pool: PgPool) {
    use yapp_domain::{DisplayName, NewPassword, Username};
    use yapp_server::auth::SessionMeta;
    use yapp_server::invites::Registration;
    use yapp_server::sign_up_ceiling::SignUpCeilings;

    // Through the library, so the codes and the new password are known here.
    let seeded = yapp_server::testing::seed_basic(&pool).await;
    let new = invites::NewInvite {
        workspace: Some(seeded.ws_a),
        creates_accounts: true,
        issued_as: invites::IssuedAs::Instance,
        landing: None,
        max_uses: Some(1),
        expires_in_hours: None,
    };
    let (invite, _) = invites::create(&pool, None, &new).await.unwrap();
    let buf = all_logs();

    let registered = invites::register(
        &pool,
        Registration {
            invite: &invite,
            username: Username::parse("dana").unwrap(),
            display_name: DisplayName::parse("Dana Doe").unwrap(),
            password: NewPassword::parse(PW).unwrap(),
        },
        SessionMeta::default(),
        false,
        &SignUpCeilings::new(30, 10),
        true,
    )
    .await
    .unwrap();
    let codes = registered.recovery_codes.unwrap();
    yapp_server::recovery::confirm(&pool, registered.user.id, codes.batch)
        .await
        .unwrap();
    let new_pw = NewPassword::parse(NEW_PW).unwrap();
    yapp_server::recovery::recover(
        &pool,
        "dana",
        &codes.shown[0],
        &new_pw,
        SessionMeta::default(),
        "203.0.113.9",
    )
    .await
    .unwrap();
    let wrong = yapp_server::recovery::recover(
        &pool,
        "dana",
        "yapp_r_ZZZZ-ZZZZ-ZZZZ-ZZZZ",
        &new_pw,
        SessionMeta::default(),
        "203.0.113.9",
    )
    .await;
    assert!(wrong.is_err());
    let fresh = yapp_server::recovery::renew(&pool, registered.user.id, NEW_PW)
        .await
        .unwrap();

    let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let dana = registered.user.id.to_string();
    assert!(
        logs.lines()
            .any(|l| l.contains("recovery code used") && l.contains(&dana)),
        "dana's use is on record: {logs}"
    );
    for code in codes.shown.iter().chain(&fresh.shown) {
        let bare = code.trim_start_matches(recovery::PREFIX);
        assert!(!logs.contains(bare), "{code} logged");
    }
    assert!(!logs.contains("ZZZZ"));
    assert!(!logs.contains(NEW_PW));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_nobody_can_have_is_answered_alike_and_not_remembered(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let dana = c.sign_up("dana", true).await;
    let kept = c.srv.state().login_limiter.keys();
    let long = c.recover(&"n".repeat(20_000), &dana.codes[0], NEW_PW).await;
    assert_eq!(long.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(support::error_code(long).await, "invalid_recovery");
    assert_eq!(c.srv.state().login_limiter.keys(), kept);
}
