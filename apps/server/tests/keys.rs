//! Making what works without signing in takes the password, and people see what they made and end
//! it (T172). What a recovery ends: `tokens.rs`. Agents: `agents.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use app_support::SCOPES;
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW};
use yapp_domain::InstallationId;
use yapp_protocol::http::AuditAction;
use yapp_protocol::keys::KeysResponse;
use yapp_protocol::making::{LinkCodeDto, MadePanelResponse};
use yapp_protocol::webhooks::WebhookCreatedResponse;
use yapp_server::app::Config;
use yapp_server::recovery::by_operator;
use yapp_server::two_factor::totp;

/// Everything that asks, with something of alice's to ask it for.
struct Doors {
    c: Ctx,
    alice: String,
    asks: Vec<(&'static str, String, Value)>,
}

/// How much there is of everything, and which of it: nothing was made if it's the same after.
const THERE: &str = "SELECT concat_ws('|', \
    (SELECT string_agg(encode(token_hash, 'hex'), ',' ORDER BY token_hash) FROM bot_tokens), \
    (SELECT string_agg(encode(token_hash, 'hex'), ',' ORDER BY token_hash) FROM webhooks), \
    (SELECT string_agg(encode(code_hash, 'hex'), ',' ORDER BY code_hash) FROM app_link_codes), \
    (SELECT string_agg(webhook_url, ',' ORDER BY id) FROM apps), \
    (SELECT count(*) FROM app_installations), (SELECT count(*) FROM audit_log))";

impl Doors {
    async fn new(pool: PgPool) -> Doors {
        Self::with_guesses(pool, 1000).await
    }

    /// Where so many `guesses` a minute are allowed.
    async fn with_guesses(pool: PgPool, guesses: usize) -> Doors {
        let config = Config {
            login_attempts: (guesses, Duration::from_secs(60)),
            ..Config::default()
        };
        let c = Ctx::with_config(pool, config).await;
        let alice = c.login("alice").await;
        let app = c.registered(&alice).await.app.id;
        let id = c.installed(&alice, c.s.ws_a, app).await.installation.id;
        let new = app_support::manifest_for("com.example.dice", "1.0.0", &SCOPES, "");
        let new: Value = c.register(&alice, &new).await.json().await.unwrap();
        let hook = c.hook(&alice, "Old").await.webhook.id;
        let made = c.panel(&alice, "Friday").await.installation_id;
        let (ws, ch) = (c.s.ws_a, c.s.a_general);
        let asks = vec![
            (
                "install",
                format!("/v1/workspaces/{ws}/apps"),
                json!({ "app_id": new["app"]["id"], "version": "1.0.0", "scopes": SCOPES }),
            ),
            (
                "make",
                format!("/v1/channels/{ch}/panels/make"),
                json!({ "name": "Thursday" }),
            ),
            (
                "make a bot",
                format!("/v1/channels/{ch}/bots/make"),
                json!({ "name": "Plants" }),
            ),
            ("code", format!("/v1/installations/{made}/link"), json!({})),
            ("token", format!("/v1/installations/{id}/token"), json!({})),
            (
                "webhook",
                format!("/v1/workspaces/{ws}/webhooks"),
                json!({ "name": "New", "channel_id": ch }),
            ),
            (
                "address",
                format!("/v1/webhooks/{hook}/regenerate"),
                json!({}),
            ),
            (
                "events",
                format!("/v1/apps/{app}/webhook"),
                json!({ "url": "https://bot.example.com/hook" }),
            ),
        ];
        Doors { c, alice, asks }
    }

    async fn there(&self) -> String {
        (sqlx::query_scalar(THERE).fetch_one(&self.c.pool).await).unwrap()
    }

    async fn ask(&self, path: &str, body: &Value, proof: Value) -> Response {
        let mut body = body.clone();
        body["proof"] = proof;
        self.send(path, &body).await
    }

    async fn send(&self, path: &str, body: &Value) -> Response {
        if path.starts_with("/v1/apps/") {
            let ask = self.c.http.put(self.c.url(path)).bearer_auth(&self.alice);
            return ask.json(body).send().await.unwrap();
        }
        self.c.post_json(&self.alice, path, body).await
    }
}

impl Ctx {
    async fn hook(&self, token: &str, name: &str) -> WebhookCreatedResponse {
        let path = format!("/v1/workspaces/{}/webhooks", self.s.ws_a);
        let proof = json!({ "password": PW });
        let body = json!({ "name": name, "channel_id": self.s.a_general, "proof": proof });
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn panel(&self, token: &str, name: &str) -> MadePanelResponse {
        let path = format!("/v1/channels/{}/panels/make", self.s.a_general);
        let body = json!({ "name": name, "proof": { "password": PW } });
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn keys(&self, token: &str) -> KeysResponse {
        let r = self.get(token, "/v1/account/keys").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn end(&self, token: &str, which: &str) -> StatusCode {
        let url = self.url(&format!("/v1/account/keys{which}"));
        let ask = self.http.delete(url).bearer_auth(token);
        ask.send().await.unwrap().status()
    }
}

async fn error(r: Response) -> (StatusCode, String, String) {
    let status = r.status();
    let body: Value = r.json().await.unwrap();
    let of = |what: &str| body["error"][what].as_str().unwrap().to_owned();
    (status, of("code"), of("message"))
}

#[sqlx::test(migrations = "./migrations")]
async fn every_door_asks_for_the_password(pool: PgPool) {
    let d = Doors::new(pool).await;
    let before = d.there().await;
    for (door, path, body) in &d.asks {
        // With none, the answer says what to do.
        let r = d.send(path, body).await;
        let (status, code, message) = error(r).await;
        assert_eq!(
            (status, &*code),
            (StatusCode::CONFLICT, "conflict"),
            "{door}"
        );
        assert!(
            message.contains("password") && message.contains("update"),
            "{door}: {message}"
        );
        let r = d
            .ask(path, body, json!({ "password": "not-alices-1" }))
            .await;
        assert_eq!(error(r).await.1, "wrong_password", "{door}");
    }
    assert_eq!(d.there().await, before, "nothing was made");
    for (door, path, body) in &d.asks {
        let before = d.there().await;
        let r = d.ask(path, body, json!({ "password": PW })).await;
        assert!(r.status().is_success(), "{door}: {:?}", error(r).await);
        assert_ne!(d.there().await, before, "{door}");
    }
}

/// Some of these can be asked for with nothing in the body.
#[sqlx::test(migrations = "./migrations")]
async fn no_body_is_no_proof(pool: PgPool) {
    let d = Doors::new(pool).await;
    for (door, path, _) in (d.asks.iter()).filter(|(_, _, body)| *body == json!({})) {
        let ask = d.c.http.post(d.c.url(path)).bearer_auth(&d.alice);
        let (status, code, _) = error(ask.send().await.unwrap()).await;
        assert_eq!(
            (status, &*code),
            (StatusCode::CONFLICT, "conflict"),
            "{door}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn every_door_asks_for_the_two_step_code_when_thats_on(pool: PgPool) {
    let d = Doors::new(pool).await;
    let on = async |path: &str, body: Value| -> Value {
        let ask = d.c.http.post(d.c.url(path)).bearer_auth(&d.alice);
        let r = ask.header("yapp-features", "two_factor.v1").json(&body);
        r.send().await.unwrap().json().await.unwrap()
    };
    let setup = on("/v1/account/two-factor/setup", json!({ "password": PW })).await;
    let secret = totp::decode_secret(setup["secret"].as_str().unwrap()).unwrap();
    let code = || {
        let now = time::OffsetDateTime::now_utc().unix_timestamp() as u64;
        totp::code_at(&secret, now)
    };
    let first = code();
    let enabled = on("/v1/account/two-factor/enable", json!({ "code": first })).await;
    assert!(enabled["enabled_at"].is_string(), "{enabled}");

    let before = d.there().await;
    for (door, path, body) in &d.asks {
        let r = d.ask(path, body, json!({ "password": PW })).await;
        assert_eq!(error(r).await.1, "two_factor_required", "{door}");
        // Used already, to turn it on. One of now may be a new one.
        let used = json!({ "password": PW, "code": first });
        let r = d.ask(path, body, used).await;
        assert_eq!(error(r).await.1, "invalid_two_factor", "{door}");
    }
    assert_eq!(d.there().await, before, "nothing was made");
    for (door, path, body) in &d.asks {
        // As if the last code was long ago.
        sqlx::query("UPDATE two_factor SET last_step = 0")
            .execute(&d.c.pool)
            .await
            .unwrap();
        let proof = json!({ "password": PW, "code": code() });
        let r = d.ask(path, body, proof.clone()).await;
        assert!(r.status().is_success(), "{door}: {:?}", error(r).await);
        let again = d.ask(path, body, proof).await;
        assert_eq!(error(again).await.1, "invalid_two_factor", "{door}: once");
    }
}

/// The password is changed while something is being made with the old one.
#[sqlx::test(migrations = "./migrations")]
async fn a_password_that_just_changed_makes_nothing(pool: PgPool) {
    let d = Doors::new(pool).await;
    let before = d.there().await;
    for (door, path, body) in &d.asks {
        let mut back = d.c.pool.begin().await.unwrap();
        // Another password, of which the old one isn't the hash.
        sqlx::query("UPDATE users SET password_hash = password_hash || 'x' WHERE id = $1")
            .bind(d.c.s.alice.as_uuid())
            .execute(&mut *back)
            .await
            .unwrap();
        let asked = d.ask(path, body, json!({ "password": PW }));
        let done = async {
            // It checked the old password by then, and waits for this.
            let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = \
                         current_database() AND wait_event_type = 'Lock')";
            while !(sqlx::query_scalar::<_, bool>(waits)
                .fetch_one(&d.c.pool)
                .await)
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            back.commit().await.unwrap();
        };
        let both = async { tokio::join!(asked, done).0 };
        let r = tokio::time::timeout(Duration::from_secs(20), both).await;
        let r = r.unwrap_or_else(|_| panic!("{door}: it didn't wait"));
        assert_eq!(error(r).await.1, "wrong_password", "{door}");
        sqlx::query("UPDATE users SET password_hash = left(password_hash, -1) WHERE id = $1")
            .bind(d.c.s.alice.as_uuid())
            .execute(&d.c.pool)
            .await
            .unwrap();
    }
    assert_eq!(d.there().await, before, "nothing was made");
}

/// Back in with a recovery code, an app with `features` is told how many bots and webhooks stopped.
async fn a_recovery_says(pool: PgPool, features: &str, says: Option<u64>) {
    // A bot with a token and a webhook. The panel's bot has only a code.
    let d = Doors::new(pool).await;
    let name = yapp_domain::Username::parse("alice").unwrap();
    let made = by_operator::make(&d.c.pool, &name).await.unwrap();
    let body = json!({ "username": "alice", "recovery_code": made.shown, "new_password": PW });
    let ask = d.c.http.post(d.c.url("/v1/account/recover"));
    let r = ask.header("yapp-features", features).json(&body).send();
    let r = r.await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let said: Value = r.json().await.unwrap();
    assert_eq!(said["bots_and_webhooks_ended"].as_u64(), says);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_says_how_many_stopped(pool: PgPool) {
    a_recovery_says(pool, "keys.v1", Some(2)).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_ask_isnt_told_how_many_stopped(pool: PgPool) {
    a_recovery_says(pool, "onboarding.v1", None).await;
}

/// An app's address for events goes by its session alone, as that only takes away.
#[sqlx::test(migrations = "./migrations")]
async fn an_apps_own_address_is_cleared_without_a_password(pool: PgPool) {
    let d = Doors::new(pool).await;
    let (_, path, body) = d.asks.last().unwrap();
    let r = d.ask(path, body, json!({ "password": PW })).await;
    assert_eq!(r.status(), StatusCode::OK);
    let set = d.there().await;
    // To another one, or to the same, it's asked for.
    for url in ["https://other.example.com/", "https://bot.example.com/hook"] {
        let r = d.send(path, &json!({ "url": url })).await;
        assert_eq!(error(r).await.1, "conflict");
    }
    assert_eq!(d.there().await, set);
    let r = d.send(path, &json!({ "url": null })).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!d.there().await.contains("bot.example.com"));
}

#[sqlx::test(migrations = "./migrations")]
async fn guesses_are_limited_whatever_door_they_try(pool: PgPool) {
    let d = Doors::with_guesses(pool, 10).await;
    let wrong = json!({ "password": "not-alices-1" });
    let mut limited = 0;
    for (_, path, body) in d.asks.iter().cycle().take(12) {
        let r = d.ask(path, body, wrong.clone()).await;
        limited += usize::from(r.status() == StatusCode::TOO_MANY_REQUESTS);
    }
    assert!(limited > 0);
    // The same guesses as at changing it.
    let body = json!({ "current_password": PW, "new_password": PW });
    let r = d.c.post_json(&d.alice, "/v1/account/password", &body).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn you_see_what_you_made_and_nobody_else_does(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&alice).await.app.id;
    let poll = c.installed(&alice, c.s.ws_a, app).await.installation;
    let panel = c.panel(&alice, "Thursday").await;
    assert_eq!(
        c.keys(&alice).await.bots.len(),
        1,
        "the panel's code isn't used yet"
    );
    let trade = json!({ "code": panel.link.code, "computer": "ADA-LAPTOP" });
    let traded = c
        .http
        .post(c.url("/v1/app-links"))
        .json(&trade)
        .send()
        .await;
    assert!(traded.unwrap().status().is_success());
    let hook = c.hook(&alice, "Deploys").await.webhook;

    let keys = c.keys(&alice).await;
    let ids: Vec<_> = keys.bots.iter().map(|b| b.installation_id).collect();
    assert_eq!(ids, [panel.installation_id, poll.id], "the newest first");
    assert_eq!(keys.bots[0].computer.as_deref(), Some("ADA-LAPTOP"));
    assert_eq!(keys.bots[1].computer, None);
    assert_eq!(keys.bots[1].name, poll.bot.display_name);
    let place = keys.bots[0].workspace.clone();
    assert!(place.is_some());
    let [listed] = &keys.webhooks[..] else {
        panic!("{keys:?}")
    };
    assert_eq!((listed.webhook_id, &*listed.name), (hook.id, "Deploys"));
    assert_eq!(
        (&listed.workspace, listed.channel.as_deref()),
        (&place, Some("general"))
    );
    assert_eq!(c.keys(&bob).await, KeysResponse::default());

    // Out of the workspace they still work, and are still hers to end; its names aren't hers.
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let keys = c.keys(&alice).await;
    assert_eq!((keys.bots.len(), keys.webhooks.len()), (2, 1));
    assert!(keys.bots.iter().all(|b| b.workspace.is_none()));
    assert_eq!(
        (&keys.webhooks[0].workspace, &keys.webhooks[0].channel),
        (&None, &None)
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn you_end_one_or_all_and_the_log_says_so(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c.registered(&alice).await.app.id;
    let poll = c.installed(&alice, c.s.ws_a, app).await;
    let dice = app_support::manifest_for("com.example.dice", "1.0.0", &SCOPES, "");
    let dice: Value = c.register(&alice, &dice).await.json().await.unwrap();
    let dice = serde_json::from_value(dice["app"]["id"].clone()).unwrap();
    let dice = c.installed(&alice, c.s.ws_a, dice).await;
    let (one, two) = (c.hook(&alice, "One").await, c.hook(&alice, "Two").await);
    let bot = format!("/bots/{}", poll.installation.id);
    let webhook = format!("/webhooks/{}", one.webhook.id);

    // Not somebody else's.
    for which in [&bot, &webhook] {
        assert_eq!(c.end(&bob, which).await, StatusCode::NOT_FOUND);
    }
    assert_eq!(c.end(&bob, "").await, StatusCode::NO_CONTENT);
    let keys = c.keys(&alice).await;
    assert_eq!((keys.bots.len(), keys.webhooks.len()), (2, 2));

    let works = async |token: &str| c.bot_me(token).await.status() == StatusCode::OK;
    assert_eq!(c.end(&alice, &bot).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.end(&alice, &bot).await,
        StatusCode::NOT_FOUND,
        "it's over"
    );
    assert!(!works(&poll.token).await);
    assert!(works(&dice.token).await);
    assert_eq!(c.end(&alice, &webhook).await, StatusCode::NO_CONTENT);
    let keys = c.keys(&alice).await;
    assert_eq!(keys.bots[0].installation_id, dice.installation.id);
    assert_eq!(keys.webhooks[0].webhook_id, two.webhook.id);
    assert_eq!((keys.bots.len(), keys.webhooks.len()), (1, 1));

    assert_eq!(c.end(&alice, "").await, StatusCode::NO_CONTENT);
    assert!(!works(&dice.token).await);
    assert_eq!(c.keys(&alice).await, KeysResponse::default());
    let log = c.audit(&alice, c.s.ws_a).await;
    let how_often = |what| log.iter().filter(|(action, _)| *action == what).count();
    assert_eq!(how_often(AuditAction::AppTokenEnded), 2);
    assert_eq!(how_often(AuditAction::WebhookEnded), 2);
}

/// A code that waits goes with the rest, also where no computer had the bot yet.
#[sqlx::test(migrations = "./migrations")]
async fn ending_them_ends_the_codes_that_wait(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let trade = async |code: &str| {
        let body = json!({ "code": code, "computer": "ADA-LAPTOP" });
        let ask = c.http.post(c.url("/v1/app-links")).json(&body);
        ask.send().await.unwrap().status()
    };
    let another = async |id: InstallationId| -> LinkCodeDto {
        c.act(&alice, id, "link").await.json().await.unwrap()
    };
    let (one, two, new) = (
        c.panel(&alice, "Monday").await,
        c.panel(&alice, "Tuesday").await,
        c.panel(&alice, "Friday").await,
    );
    for panel in [&one, &two] {
        assert_eq!(trade(&panel.link.code).await, StatusCode::OK);
    }
    let (ones, twos) = (
        another(one.installation_id).await,
        another(two.installation_id).await,
    );

    let which = format!("/bots/{}", one.installation_id);
    assert_eq!(c.end(&alice, &which).await, StatusCode::NO_CONTENT);
    assert_eq!(trade(&ones.code).await, StatusCode::NOT_FOUND);
    // Only that one's.
    assert_eq!(trade(&twos.code).await, StatusCode::OK);
    let twos = another(two.installation_id).await;
    assert_eq!(c.end(&alice, "").await, StatusCode::NO_CONTENT);
    for code in [&twos.code, &new.link.code] {
        assert_eq!(trade(code).await, StatusCode::NOT_FOUND);
    }
}

/// Agents have a page of their own, and what somebody else gave a new token is theirs.
#[sqlx::test(migrations = "./migrations")]
async fn a_token_somebody_else_made_is_theirs_to_end(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let app = c.registered(&alice).await.app.id;
    let poll = c.installed(&alice, c.s.ws_a, app).await.installation;
    let r = c.act(&bob, poll.id, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(c.keys(&alice).await.bots.is_empty());
    let which = format!("/bots/{}", poll.id);
    assert_eq!(c.end(&alice, &which).await, StatusCode::NOT_FOUND);
    assert_eq!(c.end(&bob, &which).await, StatusCode::NO_CONTENT);
}
