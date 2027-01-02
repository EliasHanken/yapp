//! What a recovery code and the operator's reset end (T172): the tokens of bots somebody made,
//! codes that link a computer, webhooks' addresses, and the events sent to an app's own address.
//! What others made goes on, and so does everything else of the bot's. Agents: `agents.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/hooks.rs"]
mod hooks;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use app_support::SCOPES;
use hooks::{Hook, MESSAGE_EVENTS, quick};
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW};
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId, Username};
use yapp_protocol::apps::{BotTokenResponse, InstallAppResponse};
use yapp_protocol::bot_gateway::close;
use yapp_protocol::gateway::close::SESSION_REVOKED;
use yapp_protocol::http::{AuditAction, AuditLogResponse};
use yapp_protocol::making::{MadeBotResponse, MadePanelResponse, TradeCodeResponse};
use yapp_protocol::webhooks::{WebhookCreatedResponse, WebhooksResponse};
use yapp_server::app::Config;
use yapp_server::invites::{self, IssuedAs, NewInvite};
use yapp_server::recovery::by_operator;
use yapp_server::testing::add_member;
use yapp_server::{db, two_factor};

/// How somebody gets their account back.
#[derive(Debug, Clone, Copy)]
enum Back {
    RecoveryCode,
    /// A recovery code too, made by whoever runs the server (`recovery-code`).
    OperatorsCode,
    /// `two-factor-off`.
    Operator,
}

impl Ctx {
    async fn back(&self, name: &str, token: &str, how: Back) {
        if let Back::Operator = how {
            let name = Username::parse(name).unwrap();
            let off = two_factor::turn_off_by_operator(&self.pool, &name).await;
            assert!(off.unwrap().is_some());
            return;
        }
        let ask = async |path: &str, body: Value| -> Response {
            let ask = self.http.post(self.url(path)).bearer_auth(token);
            let ask = ask.header("yapp-features", "onboarding.v1").json(&body);
            let r = ask.send().await.unwrap();
            assert!(r.status().is_success(), "{path}");
            r
        };
        let code = if let Back::OperatorsCode = how {
            let name = Username::parse(name).unwrap();
            by_operator::make(&self.pool, &name).await.unwrap().shown
        } else {
            let codes = ask("/v1/account/recovery-codes", json!({ "password": PW })).await;
            let codes: Value = codes.json().await.unwrap();
            let batch = json!({ "batch": codes["batch"] });
            ask("/v1/account/recovery-codes/confirm", batch).await;
            codes["recovery_codes"][0].as_str().unwrap().to_owned()
        };
        let body = json!({ "username": name, "recovery_code": code, "new_password": PW });
        ask("/v1/account/recover", body).await;
    }

    async fn new_password(&self, token: &str) {
        let body = json!({ "current_password": PW, "new_password": PW });
        let r = self.post_json(token, "/v1/account/password", &body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// Bob is an admin beside alice, and signed in.
    async fn bob_admin(&self) -> String {
        sqlx::query("UPDATE memberships SET role = 'admin' WHERE user_id = $1")
            .bind(self.s.bob.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
        self.login("bob").await
    }

    /// The code of an invite by `by`, who runs the server, that anyone can make an account with.
    async fn signs_up_by(&self, by: UserId) -> String {
        let new = NewInvite {
            workspace: None,
            creates_accounts: true,
            issued_as: IssuedAs::Instance,
            landing: None,
            max_uses: Some(5),
            expires_in_hours: None,
        };
        invites::create(&self.pool, Some(by), &new).await.unwrap().0
    }

    async fn sign_up(&self, invite: &str, name: &str) -> StatusCode {
        let body =
            json!({ "invite": invite, "username": name, "display_name": name, "password": PW });
        let ask = self.http.post(self.url("/v1/accounts")).json(&body);
        ask.send().await.unwrap().status()
    }

    async fn rotated(&self, token: &str, id: InstallationId) -> String {
        let r = self.act(token, id, "token").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<BotTokenResponse>().await.unwrap().token
    }

    /// An app of alice's, installed by her.
    async fn poll(&self, alice: &str) -> InstallAppResponse {
        let app = self.registered(alice).await;
        self.installed(alice, self.s.ws_a, app.app.id).await
    }

    async fn webhook(&self, token: &str, name: &str) -> WebhookCreatedResponse {
        let path = format!("/v1/workspaces/{}/webhooks", self.s.ws_a);
        let body =
            json!({ "name": name, "channel_id": self.s.a_general, "proof": { "password": PW } });
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn posts(&self, hook: &WebhookCreatedResponse) -> StatusCode {
        let ask = self.http.post(self.url(&hook.secrets.path));
        let ask = ask.json(&json!({ "text": "hi" }));
        ask.send().await.unwrap().status()
    }

    async fn works(&self, bot_token: &str) -> bool {
        self.bot_me(bot_token).await.status() == StatusCode::OK
    }

    async fn made_by(&self, id: InstallationId) -> Option<UserId> {
        let sql = "SELECT made_by FROM bot_tokens WHERE installation_id = $1";
        let by: Option<Uuid> = sqlx::query_scalar(sql)
            .bind(id.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap();
        by.map(UserId::from_uuid)
    }
}

async fn a_token_ends(pool: PgPool, how: Back) {
    let mut config = quick();
    if let Back::RecoveryCode | Back::OperatorsCode = how {
        // The server itself ends the connection, and not its next look at the token.
        config.delivery.poll = Duration::from_secs(3600);
    }
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let mine = c.poll(&alice).await;
    let id = mine.installation.id;
    assert!(!mine.installation.needs_token);
    let (_, others) = c
        .hooked_app(&bob, "com.example.other", &SCOPES, "", None)
        .await;
    let mut open = bot_ws::gateway(&c, &mine.token).await;

    c.back("alice", &alice, how).await;

    assert!(!c.works(&mine.token).await, "{how:?}");
    assert_eq!(bot_ws::closed_with(&mut open).await, close::REVOKED);
    assert!(c.works(&others.token).await, "bob made that one");
    // The bot is still there, and the admins see why it's silent.
    assert!(c.installation(&bob, id).await.needs_token);
    assert!(
        !c.installation(&bob, others.installation.id)
            .await
            .needs_token
    );
    let log = c.audit(&bob, c.s.ws_a).await;
    let ended: Vec<_> = log
        .iter()
        .filter(|(action, _)| *action == AuditAction::AppTokenEnded)
        .collect();
    assert_eq!(ended.len(), 1, "{log:?}");
    assert_eq!(ended[0].1, "Poll", "and not why");

    let new = c.rotated(&bob, id).await;
    assert!(c.works(&new).await);
    assert!(!c.installation(&bob, id).await.needs_token);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_ends_the_tokens_you_made(pool: PgPool) {
    a_token_ends(pool, Back::RecoveryCode).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_from_the_operator_ends_the_tokens_you_made(pool: PgPool) {
    a_token_ends(pool, Back::OperatorsCode).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operators_reset_ends_the_tokens_you_made(pool: PgPool) {
    a_token_ends(pool, Back::Operator).await;
}

/// Whose it is goes by who made this token, not by who installed the app or made it.
#[sqlx::test(migrations = "./migrations")]
async fn a_token_somebody_else_made_since_goes_on(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&alice).await;
    let bobs = c.rotated(&bob, poll.installation.id).await;
    assert_eq!(c.made_by(poll.installation.id).await, Some(c.s.bob));

    c.back("alice", &alice, Back::RecoveryCode).await;
    assert!(c.works(&bobs).await);
    c.back("bob", &bob, Back::RecoveryCode).await;
    assert!(!c.works(&bobs).await, "however it came to be there");
}

/// Bob makes a new token at the moment alice gets her account back: his stays.
#[sqlx::test(migrations = "./migrations")]
async fn a_token_made_in_that_moment_is_whoever_made_its(pool: PgPool) {
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), quick()).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&alice).await;
    let id = poll.installation.id;
    let held = c
        .hold(
            "SELECT 1 FROM bot_tokens WHERE installation_id = ANY($1) FOR UPDATE",
            &[id.as_uuid()],
        )
        .await;
    let name = Username::parse("alice").unwrap();
    let (bobs, back) = c
        .one_behind_the_other(
            held,
            c.rotated(&bob, id),
            two_factor::turn_off_by_operator(&c.pool, &name),
        )
        .await;
    back.unwrap();
    assert!(c.works(&bobs).await);
    let _ = alice;
}

/// People change their password for ordinary reasons, and others rely on the bot.
#[sqlx::test(migrations = "./migrations")]
async fn a_new_password_ends_no_bot_but_the_codes_nobody_used(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let poll = c.poll(&alice).await;
    let hook = c.webhook(&alice, "Builds").await;
    let (linked, unused) = (c.panel(&alice).await, c.panel(&alice).await);
    let computer = c.traded(&linked.link.code).await;

    c.new_password(&alice).await;
    assert!(c.works(&poll.token).await);
    assert!(c.works(&computer.token).await);
    assert_eq!(c.posts(&hook).await, StatusCode::NO_CONTENT);
    let r = c.trade(&unused.link.code).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

impl Ctx {
    async fn panel(&self, token: &str) -> MadePanelResponse {
        let path = format!("/v1/channels/{}/panels/make", self.s.a_general);
        let r = self
            .post_json(
                token,
                &path,
                &json!({ "name": "Thursday", "proof": { "password": PW } }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn trade(&self, code: &str) -> Response {
        let body = json!({ "code": code, "computer": "ADA-LAPTOP" });
        let ask = self.http.post(self.url("/v1/app-links")).json(&body);
        ask.send().await.unwrap()
    }

    async fn traded(&self, code: &str) -> TradeCodeResponse {
        let r = self.trade(code).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_unlinks_the_computers_of_what_you_made(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (linked, unused) = (c.panel(&alice).await, c.panel(&alice).await);
    let computer = c.traded(&linked.link.code).await;
    let path = format!("/v1/channels/{}/bots/make", c.s.a_general);
    let plants = json!({ "name": "Plants", "proof": { "password": PW } });
    let plants = c.post_json(&alice, &path, &plants).await;
    let plants: MadeBotResponse = plants.json().await.unwrap();
    c.back("alice", &alice, Back::RecoveryCode).await;
    assert!(!c.works(&computer.token).await);
    for unused in [unused.link, plants.link] {
        let r = c.trade(&unused.code).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    let alice = c.login("alice").await;
    let path = format!("/v1/installations/{}/link", linked.installation_id);
    let link: Value = c.get(&alice, &path).await.json().await.unwrap();
    assert_eq!(link["computer"], Value::Null, "{link}");
}

/// An app with an address of its own is sent events without showing its token.
#[sqlx::test(migrations = "./migrations")]
async fn an_apps_own_address_hears_nothing_until_theres_a_new_token(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let (hook, addr) = Hook::start(0).await;
    let watch = "com.example.watch";
    let (_, mine) = c
        .hooked_app(
            &alice,
            watch,
            &["messages:read"],
            MESSAGE_EVENTS,
            Some(addr),
        )
        .await;
    let (others, addr) = Hook::start(0).await;
    c.hooked_app(
        &bob,
        "com.example.two",
        &["messages:read"],
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;
    let general = c.s.a_general;
    c.says(&bob, general, "before").await;
    hook.until("the first", |g| !g.is_empty()).await;
    others.until("the first", |g| !g.is_empty()).await;

    // One was written down before, and hasn't gone out.
    let waits = "INSERT INTO app_events (id, installation_id, app_id, workspace_id, type, data, \
                 next_attempt_at) SELECT gen_random_uuid(), id, app_id, workspace_id, 'app.ping', \
                 '{}'::jsonb, now() + interval '1 second' FROM app_installations WHERE id = $1";
    sqlx::query(waits)
        .bind(mine.installation.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    // And a message, held up as long as the app has no address.
    let address = "UPDATE apps SET webhook_url = $1 WHERE manifest_id = 'com.example.watch' \
                   RETURNING (SELECT webhook_url FROM apps WHERE manifest_id = 'com.example.watch')";
    let address = async |to: Option<String>| -> Option<String> {
        let set = sqlx::query_scalar(address).bind(to).fetch_one(&c.pool);
        set.await.unwrap()
    };
    let sends_to = async || c.installation(&bob, mine.installation.id).await.sends_to;
    assert_eq!(sends_to().await, None, "it has a token");
    let its = address(None).await;
    c.says(&bob, general, "waits").await;
    c.back("alice", &alice, Back::RecoveryCode).await;
    address(its).await;
    assert_eq!(
        sends_to().await.as_deref(),
        Some("127.0.0.1"),
        "the host alone"
    );
    c.says(&bob, general, "between").await;
    others.until("the others", |g| g.len() >= 3).await;
    c.drained("what waited is dropped").await;
    assert_eq!(hook.received().len(), 1, "and never sent");

    c.rotated(&bob, mine.installation.id).await;
    c.says(&bob, general, "after").await;
    let got = hook.until("the next", |g| g.len() >= 2).await;
    assert_eq!(got.len(), 2);
}

async fn an_address_ends(pool: PgPool, how: Back) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let (mine, bobs) = (
        c.webhook(&alice, "Builds").await,
        c.webhook(&bob, "Alerts").await,
    );
    assert_eq!(c.posts(&mine).await, StatusCode::NO_CONTENT);
    c.back("alice", &alice, how).await;
    assert_eq!(c.posts(&mine).await, StatusCode::NOT_FOUND, "{how:?}");
    assert_eq!(c.posts(&bobs).await, StatusCode::NO_CONTENT);
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    let list: WebhooksResponse = c.get(&bob, &path).await.json().await.unwrap();
    let needs: Vec<_> = (list.webhooks.iter())
        .map(|w| (w.name.as_str(), w.needs_address))
        .collect();
    assert_eq!(needs, [("Builds", true), ("Alerts", false)]);
    let log = c.audit(&bob, c.s.ws_a).await;
    let ended = (AuditAction::WebhookEnded, "Builds in #general".to_owned());
    assert!(log.contains(&ended), "{log:?}");

    let path = format!("/v1/webhooks/{}/regenerate", mine.webhook.id);
    let new = c
        .post_json(&bob, &path, &json!({ "proof": { "password": PW } }))
        .await;
    let new: WebhookCreatedResponse = new.json().await.unwrap();
    assert!(!new.webhook.needs_address);
    assert_eq!(c.posts(&new).await, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_ends_the_addresses_of_your_webhooks(pool: PgPool) {
    an_address_ends(pool, Back::RecoveryCode).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_from_the_operator_ends_the_addresses_of_your_webhooks(pool: PgPool) {
    an_address_ends(pool, Back::OperatorsCode).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn the_operators_reset_ends_the_addresses_of_your_webhooks(pool: PgPool) {
    an_address_ends(pool, Back::Operator).await;
}

/// Whoever bans bob, and how.
#[derive(Debug, Clone, Copy)]
enum Ban {
    Owner,
    /// Bob is a member like any other by then.
    Moderator,
    /// The same, who may do nothing with bots, once bob has left.
    AfterLeaving,
    FromAReport,
}

impl Ctx {
    async fn ban_bob(&self, alice: &str, how: Ban) {
        let (bob, ws) = (self.s.bob, self.s.ws_a);
        if let Ban::FromAReport = how {
            let general = self.s.a_general;
            let said = self.says(&self.login("bob").await, general, "fools").await;
            let message = json!({ "channel_id": general, "message_id": said });
            let body = json!({ "message": message, "reason": "harassment" });
            let r = self.post_json(alice, "/v1/reports", &body).await;
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
            let id: Uuid = sqlx::query_scalar("SELECT id FROM reports")
                .fetch_one(&self.pool)
                .await
                .unwrap();
            let path = format!("/v1/reports/{id}/resolve");
            let body = json!({ "action": "ban", "reason": "" });
            let r = self.post_json(alice, &path, &body).await;
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
            return;
        }
        let by = match how {
            Ban::Moderator => {
                let role = "UPDATE memberships SET role = 'member' WHERE user_id = $1";
                let role = sqlx::query(role).bind(bob.as_uuid());
                role.execute(&self.pool).await.unwrap();
                self.joined("mo", ws, "moderator").await.1
            }
            Ban::AfterLeaving => {
                let path = format!("/v1/workspaces/{ws}/members/{bob}");
                let theirs = self.login("bob").await;
                // Only who has written here can be banned once they're gone.
                self.says(&theirs, self.s.a_general, "bye").await;
                let r = self.delete(&theirs, &path).await;
                assert_eq!(r.status(), StatusCode::NO_CONTENT);
                let mo = self.joined("mo", ws, "moderator").await.1;
                let path = format!("/v1/workspaces/{ws}/apps");
                let r = self.get(&mo, &path).await;
                assert_eq!(
                    r.status(),
                    StatusCode::FORBIDDEN,
                    "bots aren't theirs to manage"
                );
                mo
            }
            _ => alice.to_owned(),
        };
        let r = self.ban(&by).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// Bob, from workspace A.
    async fn ban(&self, by: &str) -> Response {
        let path = format!("/v1/workspaces/{}/bans/{}", self.s.ws_a, self.s.bob);
        let ask = self.http.put(self.url(&path)).bearer_auth(by);
        ask.json(&json!({ "reason": "" })).send().await.unwrap()
    }

    /// The bot with `token` writes a message there.
    async fn bot_says(&self, token: &str, channel: ChannelId) -> StatusCode {
        let path = format!("/v1/bot/channels/{channel}/messages");
        let body = json!({ "client_message_id": Uuid::now_v7(), "body": "hi" });
        self.post_json(token, &path, &body).await.status()
    }

    /// Bob may come back, and is an admin again.
    async fn bob_is_back(&self, alice: &str) {
        let path = format!("/v1/workspaces/{}/bans/{}", self.s.ws_a, self.s.bob);
        let r = self.delete(alice, &path).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        add_member(&self.pool, self.s.ws_a, self.s.bob, "admin").await;
    }
}

async fn a_ban_ends_a_token(pool: PgPool, how: Ban) {
    let mut config = quick();
    // The server itself ends the connection, and not its next look at the token.
    config.delivery.poll = Duration::from_secs(3600);
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&bob).await;
    let id = poll.installation.id;
    let (_, others) = c
        .hooked_app(&alice, "com.example.other", &SCOPES, "", None)
        .await;
    // The same app elsewhere, where bob is an admin too.
    add_member(&c.pool, c.s.ws_b, c.s.bob, "admin").await;
    let elsewhere = c.installed(&bob, c.s.ws_b, poll.installation.app_id).await;
    let mut open = bot_ws::gateway(&c, &poll.token).await;
    let general = c.s.a_general;
    let said = c.bot_says(&poll.token, general).await;
    assert_eq!(said, StatusCode::CREATED);

    c.ban_bob(&alice, how).await;

    let said = c.bot_says(&poll.token, general).await;
    assert_eq!(said, StatusCode::UNAUTHORIZED, "{how:?}");
    assert_eq!(bot_ws::closed_with(&mut open).await, close::REVOKED);
    assert!(c.works(&others.token).await, "alice made that one");
    assert!(c.works(&elsewhere.token).await, "nobody banned bob there");
    assert!(c.installation(&alice, id).await.needs_token);
    let log = c.audit(&alice, c.s.ws_a).await;
    let ended = |(action, _): &&(AuditAction, String)| *action == AuditAction::AppTokenEnded;
    let ended: Vec<_> = log.iter().filter(ended).collect();
    assert_eq!(ended.len(), 1, "{log:?}");
    assert_eq!(ended[0].1, "Poll", "and not why");
    let sql = "SELECT count(*) FROM messages m JOIN app_installations i ON i.bot_id = m.author_id \
               WHERE i.id = $1 AND m.deleted_at IS NULL";
    let stay = sqlx::query_scalar::<_, i64>(sql).bind(id.as_uuid());
    assert_eq!(stay.fetch_one(&c.pool).await.unwrap(), 1, "what it wrote");

    c.bob_is_back(&alice).await;
    assert!(
        !c.works(&poll.token).await,
        "lifting it brings nothing back"
    );
    let new = c.rotated(&alice, id).await;
    assert!(c.works(&new).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_ends_the_tokens_they_made(pool: PgPool) {
    a_ban_ends_a_token(pool, Ban::Owner).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_moderators_ban_ends_the_tokens_they_made(pool: PgPool) {
    a_ban_ends_a_token(pool, Ban::Moderator).await;
}

/// Who may ban, and not touch bots, ends what an admin made who left before.
#[sqlx::test(migrations = "./migrations")]
async fn a_moderators_ban_ends_what_an_admin_who_left_made(pool: PgPool) {
    a_ban_ends_a_token(pool, Ban::AfterLeaving).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_from_a_report_ends_the_tokens_they_made(pool: PgPool) {
    a_ban_ends_a_token(pool, Ban::FromAReport).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_ends_the_addresses_of_their_webhooks(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let bobs = c.webhook(&bob, "Builds").await;
    let mine = c.webhook(&alice, "Alerts").await;
    assert_eq!(c.posts(&bobs).await, StatusCode::NO_CONTENT);
    c.ban_bob(&alice, Ban::Owner).await;
    assert_eq!(c.posts(&bobs).await, StatusCode::NOT_FOUND);
    assert_eq!(c.posts(&mine).await, StatusCode::NO_CONTENT);
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    let list: WebhooksResponse = c.get(&alice, &path).await.json().await.unwrap();
    let needs: Vec<_> = (list.webhooks.iter())
        .map(|w| (w.name.as_str(), w.needs_address))
        .collect();
    assert_eq!(needs, [("Builds", true), ("Alerts", false)]);
    let ended = (AuditAction::WebhookEnded, "Builds in #general".to_owned());
    let log = c.audit(&alice, c.s.ws_a).await;
    assert!(log.contains(&ended), "{log:?}");
    c.bob_is_back(&alice).await;
    assert_eq!(c.posts(&bobs).await, StatusCode::NOT_FOUND);
}

/// What a deleted account made ends as it's emptied, and not while they can still come back.
#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_account_leaves_nothing_that_works(pool: PgPool) {
    let mut config = quick();
    config.account_every = Duration::from_millis(50);
    // The server itself ends the connection, and not its next look at the token.
    config.delivery.poll = Duration::from_secs(3600);
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&alice).await;
    let id = poll.installation.id;
    let bobs = c.rotated(&bob, id).await;
    let (_, others) = c
        .hooked_app(&alice, "com.example.other", &SCOPES, "", None)
        .await;
    let (builds, alerts) = (
        c.webhook(&bob, "Builds").await,
        c.webhook(&alice, "Alerts").await,
    );
    let mut open = bot_ws::gateway(&c, &bobs).await;

    let invite = c.signs_up_by(c.s.bob).await;
    let alices = c.signs_up_by(c.s.alice).await;

    let body = json!({ "password": PW, "username": "bob", "delete_messages": false });
    let ask = c.http.post(c.url("/v1/account/delete")).bearer_auth(&bob);
    let ask = ask.header("yapp-features", "account.v1").json(&body);
    assert!(ask.send().await.unwrap().status().is_success());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(c.works(&bobs).await, "they may still come back");
    assert_eq!(c.posts(&builds).await, StatusCode::NO_CONTENT);
    assert!(c.sign_up(&invite, "dana").await.is_success());

    let asked = "UPDATE account_deletions SET requested_at = now() - interval '8 days'";
    sqlx::query(asked).execute(&c.pool).await.unwrap();
    assert_eq!(bot_ws::closed_with(&mut open).await, close::REVOKED);
    assert!(!c.works(&bobs).await);
    assert_eq!(c.posts(&builds).await, StatusCode::NOT_FOUND);
    assert!(c.works(&others.token).await, "alice made that one");
    assert_eq!(c.posts(&alerts).await, StatusCode::NO_CONTENT);
    assert!(!c.sign_up(&invite, "erin").await.is_success());
    assert!(c.sign_up(&alices, "erin").await.is_success());
    assert!(c.installation(&alice, id).await.needs_token);
    let log = c.audit(&alice, c.s.ws_a).await;
    for ended in [
        (AuditAction::AppTokenEnded, "Poll"),
        (AuditAction::WebhookEnded, "Builds in #general"),
    ] {
        assert!(log.contains(&(ended.0, ended.1.to_owned())), "{log:?}");
    }
    let new = c.rotated(&alice, id).await;
    assert!(c.works(&new).await);
}

/// Those deleted before that came: as it is after the older server emptied one.
#[sqlx::test(migrations = "./migrations")]
async fn an_update_ends_what_accounts_deleted_before_made(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&bob).await;
    let (linked, unused) = (c.panel(&bob).await, c.panel(&bob).await);
    let computer = c.traded(&linked.link.code).await;
    let hook = c.webhook(&bob, "Builds").await;
    let mine = c.webhook(&alice, "Alerts").await;
    let alices = c.traded(&c.panel(&alice).await.link.code).await;
    let others = c.panel(&alice).await;
    let invites = [c.s.bob, c.s.alice].map(|by| c.signs_up_by(by));
    let [bobs_invite, alices_invite] = invites;
    let (bobs_invite, alices_invite) = (bobs_invite.await, alices_invite.await);
    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(c.works(&poll.token).await, "the update comes next");

    let sql = include_str!("../migrations/0125_deleted_accounts_from_before.sql");
    for _ in 0..2 {
        sqlx::raw_sql(sql).execute(&c.pool).await.unwrap();
    }

    assert!(!c.works(&poll.token).await);
    assert!(!c.works(&computer.token).await);
    assert_eq!(c.posts(&hook).await, StatusCode::NOT_FOUND);
    let r = c.trade(&unused.link.code).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(!c.sign_up(&bobs_invite, "dana").await.is_success());
    assert!(c.works(&alices.token).await);
    assert_eq!(c.posts(&mine).await, StatusCode::NO_CONTENT);
    assert_eq!(c.trade(&others.link.code).await.status(), StatusCode::OK);
    assert!(c.sign_up(&alices_invite, "dana").await.is_success());

    // Once each, and by nobody.
    let path = format!("/v1/workspaces/{}/audit", c.s.ws_a);
    let log: AuditLogResponse = c.get(&alice, &path).await.json().await.unwrap();
    let ended = |action: AuditAction| -> Vec<_> {
        let of = log.entries.iter().filter(|e| e.action == action);
        of.map(|e| (e.actor.is_none(), e.detail.as_str())).collect()
    };
    let mut tokens = ended(AuditAction::AppTokenEnded);
    tokens.sort_unstable();
    assert_eq!(tokens, [(true, "Poll"), (true, "Thursday")]);
    let hooks = ended(AuditAction::WebhookEnded);
    assert_eq!(hooks, [(true, "Builds in #general")]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_ends_their_codes_and_linked_computers(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let (linked, unused) = (c.panel(&bob).await, c.panel(&bob).await);
    let computer = c.traded(&linked.link.code).await;
    c.ban_bob(&alice, Ban::Owner).await;
    assert!(!c.works(&computer.token).await);
    let r = c.trade(&unused.link.code).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    c.bob_is_back(&alice).await;
    let r = c.trade(&unused.link.code).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "nor once they're back");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_ends_what_their_apps_own_address_hears(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let reads = ["messages:read"];
    let (hook, addr) = Hook::start(0).await;
    c.hooked_app(
        &bob,
        "com.example.watch",
        &reads,
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;
    let (others, addr) = Hook::start(0).await;
    c.hooked_app(
        &alice,
        "com.example.two",
        &reads,
        MESSAGE_EVENTS,
        Some(addr),
    )
    .await;
    let general = c.s.a_general;
    c.says(&alice, general, "before").await;
    hook.until("the first", |g| !g.is_empty()).await;
    others.until("the first", |g| !g.is_empty()).await;
    c.ban_bob(&alice, Ban::Owner).await;
    c.says(&alice, general, "after").await;
    others.until("the next", |g| g.len() >= 2).await;
    c.drained("nothing waits").await;
    assert_eq!(hook.received().len(), 1);
}

impl Ctx {
    /// Bob's ban from workspace A, written straight into the database.
    async fn bob_was_banned(&self) {
        for sql in [
            "DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2",
            "INSERT INTO workspace_bans (workspace_id, user_id) VALUES ($1, $2)",
        ] {
            let sql = sqlx::query(sql).bind(self.s.ws_a.as_uuid());
            let sql = sql.bind(self.s.bob.as_uuid());
            sql.execute(&self.pool).await.unwrap();
        }
    }

    /// What the update does about such bans, twice: the second time finds nothing.
    async fn updated(&self) {
        let sql = include_str!("../migrations/0121_bans_from_before.sql");
        for _ in 0..2 {
            sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
        }
    }

    async fn count(&self, what: &'static str) -> i64 {
        let count = sqlx::query_scalar(what).fetch_one(&self.pool);
        count.await.unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_update_ends_what_those_banned_before_made(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&bob).await;
    let id = poll.installation.id;
    let (linked, unused) = (c.panel(&bob).await, c.panel(&bob).await);
    let computer = c.traded(&linked.link.code).await;
    let hook = c.webhook(&bob, "Builds").await;
    let mine = c.webhook(&alice, "Alerts").await;
    let mut others = c.panel(&alice).await;
    let alices = c.traded(&others.link.code).await;
    others = c.panel(&alice).await;
    // Banned from A alone.
    add_member(&c.pool, c.s.ws_b, c.s.bob, "admin").await;
    let elsewhere = c.installed(&bob, c.s.ws_b, poll.installation.app_id).await;
    c.bob_was_banned().await;
    assert!(c.works(&poll.token).await, "the update comes next");

    c.updated().await;

    assert!(!c.works(&poll.token).await);
    assert!(!c.works(&computer.token).await);
    assert_eq!(c.posts(&hook).await, StatusCode::NOT_FOUND);
    assert!(c.works(&elsewhere.token).await);
    assert!(c.works(&alices.token).await);
    assert_eq!(c.posts(&mine).await, StatusCode::NO_CONTENT);
    assert_eq!(c.trade(&others.link.code).await.status(), StatusCode::OK);
    assert!(c.installation(&alice, id).await.needs_token);
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    let list: WebhooksResponse = c.get(&alice, &path).await.json().await.unwrap();
    let needs: Vec<_> = (list.webhooks.iter())
        .map(|w| (w.name.as_str(), w.needs_address))
        .collect();
    assert_eq!(needs, [("Builds", true), ("Alerts", false)]);

    // Once each, and by nobody.
    let path = format!("/v1/workspaces/{}/audit", c.s.ws_a);
    let log: AuditLogResponse = c.get(&alice, &path).await.json().await.unwrap();
    let ended = |action: AuditAction| -> Vec<_> {
        let of = log.entries.iter().filter(|e| e.action == action);
        of.map(|e| (e.actor.is_none(), e.detail.as_str())).collect()
    };
    let mut tokens = ended(AuditAction::AppTokenEnded);
    tokens.sort_unstable();
    assert_eq!(tokens, [(true, "Poll"), (true, "Thursday")]);
    let hooks = ended(AuditAction::WebhookEnded);
    assert_eq!(hooks, [(true, "Builds in #general")]);

    // A code that wasn't used is gone, not only refused while bob is away.
    let sql = "SELECT count(*) FROM app_link_codes c JOIN app_installations i \
               ON i.id = c.installation_id JOIN apps a ON a.id = i.app_id \
               JOIN users u ON u.id = a.developer_id WHERE u.username = 'bob'";
    assert_eq!(c.count(sql).await, 0);
    c.bob_is_back(&alice).await;
    let r = c.trade(&unused.link.code).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(!c.works(&poll.token).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_update_ends_nothing_of_those_whose_ban_was_lifted(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&bob).await;
    let hook = c.webhook(&bob, "Builds").await;
    c.bob_was_banned().await;
    c.bob_is_back(&alice).await;
    c.updated().await;
    assert!(c.works(&poll.token).await);
    assert_eq!(c.posts(&hook).await, StatusCode::NO_CONTENT);
}

/// A bot let into a private room after the ban, by somebody who may not know who had its token.
async fn a_banned_holder_reads_no_private_room(pool: PgPool, before: bool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let poll = c.poll(&bob).await;
    match before {
        true => {
            c.bob_was_banned().await;
            c.updated().await;
        }
        false => c.ban_bob(&alice, Ban::Owner).await,
    }
    let room = c.s.a_private;
    let path = format!("/v1/channels/{room}/members/{}", poll.installation.bot.id);
    let ask = c.http.put(c.url(&path)).bearer_auth(&alice);
    let r = ask.send().await.unwrap();
    assert!(r.status().is_success(), "{:?}", r.text().await);
    c.says(&alice, room, "between us").await;

    let path = format!("/v1/bot/channels/{room}/messages");
    let r = c.get(&poll.token, &path).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let new = c.rotated(&alice, poll.installation.id).await;
    let r = c.get(&new, &path).await;
    assert_eq!(r.status(), StatusCode::OK, "the bot itself is in it");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_banned_holder_reads_no_private_room_its_bot_is_let_into(pool: PgPool) {
    a_banned_holder_reads_no_private_room(pool, false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_holder_banned_before_reads_no_private_room_its_bot_is_let_into(pool: PgPool) {
    a_banned_holder_reads_no_private_room(pool, true).await;
}

/// Bob makes a new token as he's banned. Whichever is first, none is left.
#[sqlx::test(migrations = "./migrations")]
async fn a_token_made_as_theyre_banned_doesnt_outlast_it(pool: PgPool) {
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), quick()).await;
    let alice = c.login("alice").await;
    let bob = c.bob_admin().await;
    let id = c.poll(&bob).await.installation.id;
    for ban_first in [true, false] {
        let account = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
        let held = c.hold(account, &[c.s.bob.as_uuid()]).await;
        let (ban, new) = (c.ban(&alice), c.act(&bob, id, "token"));
        let (ban, new) = if ban_first {
            c.one_behind_the_other(held, ban, new).await
        } else {
            let (new, ban) = c.one_behind_the_other(held, new, ban).await;
            (ban, new)
        };
        assert_eq!(ban.status(), StatusCode::NO_CONTENT);
        assert_eq!(new.status() == StatusCode::OK, !ban_first);
        assert!(c.installation(&alice, id).await.needs_token, "{ban_first}");
        c.bob_is_back(&alice).await;
    }
}

/// They, or whoever bans them, get their account back in the same moment. Neither waits for the
/// other for ever, whoever made the app or its token.
#[sqlx::test(migrations = "./migrations")]
async fn a_ban_and_getting_back_at_once_both_end(pool: PgPool) {
    let config = Config {
        login_attempts: (1000, Duration::from_secs(60)),
        ..quick()
    };
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), config).await;
    for (who, id) in [("bob", c.s.bob), ("alice", c.s.alice)] {
        for ban_first in [true, false] {
            let alice = c.login("alice").await;
            let bob = c.bob_admin().await;
            // One of alice's own making, whose token bob has.
            let panel = c.panel(&alice).await.installation_id;
            c.rotated(&bob, panel).await;
            let hook = c.webhook(&bob, "Builds").await;
            let app = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
            let held = match ban_first {
                true => c.hold(app, &[panel.as_uuid()]).await,
                false => {
                    let account = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
                    c.hold(account, &[id.as_uuid()]).await
                }
            };
            let name = Username::parse(who).unwrap();
            let (ban, back) = (
                c.ban(&alice),
                two_factor::turn_off_by_operator(&c.pool, &name),
            );
            let (ban, back) = if ban_first {
                c.one_behind_the_other(held, ban, back).await
            } else {
                let (back, ban) = c.one_behind_the_other(held, back, ban).await;
                (ban, back)
            };
            assert_eq!(ban.status(), StatusCode::NO_CONTENT, "{who} {ban_first}");
            back.unwrap();
            assert!(
                c.installation(&c.login("alice").await, panel)
                    .await
                    .needs_token
            );
            assert_eq!(c.posts(&hook).await, StatusCode::NOT_FOUND);
            c.bob_is_back(&c.login("alice").await).await;
        }
    }
}

/// Asked for with a session that ends while it waits for the account: nothing is made.
#[sqlx::test(migrations = "./migrations")]
async fn a_session_that_ends_meanwhile_makes_nothing(pool: PgPool) {
    // More passwords in a minute than people may give.
    let config = yapp_server::app::Config {
        login_attempts: (100, Duration::from_secs(60)),
        ..Default::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let poll = c.poll(&alice).await.installation.id;
    let dice = app_support::manifest_for("com.example.dice", "1.0.0", &SCOPES, "");
    let dice: Value = c.register(&alice, &dice).await.json().await.unwrap();
    let hook = c.webhook(&alice, "Builds").await.webhook.id;
    let made = c.panel(&alice).await.installation_id;
    let password = json!({ "password": PW });
    let codes = c.post_json(&alice, "/v1/account/recovery-codes", &password);
    let codes: Value = codes.await.json().await.unwrap();
    let (ws, ch) = (c.s.ws_a, c.s.a_general);
    let install = json!({ "app_id": dice["app"]["id"], "version": "1.0.0", "scopes": SCOPES });
    let asks = [
        (format!("/v1/installations/{poll}/token"), json!({})),
        (format!("/v1/workspaces/{ws}/apps"), install),
        (
            format!("/v1/workspaces/{ws}/webhooks"),
            json!({ "name": "New", "channel_id": ch }),
        ),
        (format!("/v1/webhooks/{hook}/regenerate"), json!({})),
        (format!("/v1/installations/{made}/link"), json!({})),
        (
            format!("/v1/channels/{ch}/panels/make"),
            json!({ "name": "Friday" }),
        ),
        (
            format!("/v1/channels/{ch}/bots/make"),
            json!({ "name": "Plants" }),
        ),
        (
            "/v1/account/recovery-codes/confirm".to_owned(),
            json!({ "batch": codes["batch"] }),
        ),
    ];
    let there = async || -> String {
        let sql = "SELECT concat_ws('|', \
            (SELECT string_agg(encode(token_hash, 'hex'), ',' ORDER BY token_hash) FROM bot_tokens), \
            (SELECT string_agg(encode(token_hash, 'hex'), ',' ORDER BY token_hash) FROM webhooks), \
            (SELECT string_agg(encode(code_hash, 'hex'), ',' ORDER BY code_hash) FROM app_link_codes), \
            (SELECT count(*) FROM app_installations), (SELECT count(*) FROM audit_log), \
            (SELECT count(*) FROM recovery_codes WHERE pending_until IS NULL))";
        sqlx::query_scalar(sql).fetch_one(&c.pool).await.unwrap()
    };
    let before = there().await;
    let mut slipped = Vec::new();
    for (path, body) in &asks {
        let session = c.login("alice").await;
        // As a recovery does it: the account, then its sessions.
        let account = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
        let mut back = c.hold(account, &[c.s.alice.as_uuid()]).await;
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id = $1")
            .bind(c.s.alice.as_uuid())
            .execute(&mut *back)
            .await
            .unwrap();
        let ends = async {
            c.someone_waits().await;
            back.commit().await.unwrap();
        };
        let mut body = body.clone();
        if body["batch"].is_null() {
            body["proof"] = password.clone();
        }
        let (r, ()) = tokio::join!(c.post_json(&session, path, &body), ends);
        if r.status() != StatusCode::UNAUTHORIZED {
            slipped.push((path, r.status()));
        }
    }
    assert!(slipped.is_empty(), "{slipped:?}");
    assert_eq!(there().await, before);
}

/// The operator's command runs beside the server: what's asked with an old session is refused at
/// once, and an app that's open closes when the server looks.
#[sqlx::test(migrations = "./migrations")]
async fn the_operators_reset_signs_every_device_out(pool: PgPool) {
    let mut config = quick();
    config.sessions_every = Duration::from_millis(50);
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut hers = c.gateway(&alice).await;
    let mut his = c.gateway(&bob).await;
    let mine = c.poll(&alice).await.installation.id;
    c.back("alice", &alice, Back::Operator).await;
    let r = c.act(&alice, mine, "token").await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(bot_ws::closed_with(&mut hers).await, SESSION_REVOKED);
    let bobs = c.get(&bob, "/v1/workspaces").await;
    assert_eq!(bobs.status(), StatusCode::OK);
    his.close(None).await.unwrap();
}

/// The one who gets their account back removes the app in the same moment. Whichever is first,
/// neither waits for the other for ever: they're signed out by then, and nothing is removed.
#[sqlx::test(migrations = "./migrations")]
async fn getting_back_and_removing_at_once_both_end(pool: PgPool) {
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), quick()).await;
    let alice = c.login("alice").await;
    let poll = c.poll(&alice).await.installation.id;
    let hook = c.webhook(&alice, "Builds").await.webhook.id;
    let name = Username::parse("alice").unwrap();
    for path in [
        format!("/v1/webhooks/{hook}"),
        format!("/v1/installations/{poll}"),
    ] {
        for back_first in [true, false] {
            let alice = c.login("alice").await;
            c.rotated(&alice, poll).await;
            let account = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
            let held = c.hold(account, &[c.s.alice.as_uuid()]).await;
            let back = two_factor::turn_off_by_operator(&c.pool, &name);
            let gone = c.http.delete(c.url(&path)).bearer_auth(&alice).send();
            let (back, gone) = if back_first {
                c.one_behind_the_other(held, back, gone).await
            } else {
                let (gone, back) = c.one_behind_the_other(held, gone, back).await;
                (back, gone)
            };
            back.unwrap();
            let expected = match back_first {
                true => StatusCode::UNAUTHORIZED,
                false => StatusCode::NO_CONTENT,
            };
            assert_eq!(gone.unwrap().status(), expected, "{path}");
        }
    }
}

/// An admin removes the bot in the moment its maker gets their account back. Its token and a code
/// that waits go with it, and each takes them from the other without one of them failing.
#[sqlx::test(migrations = "./migrations")]
async fn getting_back_as_an_admin_removes_the_bot_both_happen(pool: PgPool) {
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), quick()).await;
    let (alice, bob) = (c.login("alice").await, c.bob_admin().await);
    let panel = c.panel(&alice).await;
    let id = panel.installation_id;
    c.traded(&panel.link.code).await;
    assert_eq!(c.act(&alice, id, "link").await.status(), StatusCode::OK);
    let token = "SELECT 1 FROM bot_tokens WHERE installation_id = ANY($1) FOR UPDATE";
    let held = c.hold(token, &[id.as_uuid()]).await;
    let path = c.url(&format!("/v1/installations/{id}"));
    let name = Username::parse("alice").unwrap();
    let (gone, back) = c
        .one_behind_the_other(
            held,
            c.http.delete(path).bearer_auth(&bob).send(),
            two_factor::turn_off_by_operator(&c.pool, &name),
        )
        .await;
    assert_eq!(gone.unwrap().status(), StatusCode::NO_CONTENT);
    assert!(back.unwrap().is_some());
}

/// A server from before a token said who made it.
struct Before {
    s: yapp_server::testing::Seeded,
    /// GitHub's webhook, made by alice, its address renewed by bob.
    hook: Uuid,
    /// Each app: whether it's official, and whose its token is.
    apps: [(&'static str, bool, Option<Uuid>); 5],
}

fn manifest_id(name: &str) -> String {
    match name {
        "official" => format!("yapp.{name}"),
        _ => format!("com.example.{name}"),
    }
}

async fn before_a_token_said_whose(pool: &PgPool) -> Before {
    const THIS: i64 = 120;
    yapp_server::testing::empty_database(pool).await.unwrap();
    let mut before = sqlx::migrate!("./migrations");
    before.migrations.to_mut().retain(|m| m.version < THIS);
    before.run(pool).await.unwrap();
    let s = yapp_server::testing::seed_basic(pool).await;
    // Each app: who holds its token, who rotated it, and who installed it.
    let (alice, bob) = (Some(s.alice.as_uuid()), Some(s.bob.as_uuid()));
    let apps = [
        ("held", false, bob, None, alice, bob),
        ("rotated", false, None, bob, alice, bob),
        ("installed", false, None, None, alice, alice),
        ("unknown", false, None, None, None, None),
        ("official", true, None, None, alice, None),
    ];
    for (name, official, holder, rotated, installer, _) in apps {
        let (app, version, bot, id) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            yapp_server::testing::insert_user(pool, name, "!").await,
            Uuid::now_v7(),
        );
        let bot = bot.as_uuid();
        let named = manifest_id(name);
        let manifest = json!({
            "manifest": 1, "id": named, "name": name, "version": "1.0.0",
            "host_api": "^1", "scopes": ["messages:write"],
        });
        for (sql, binds) in [
            (
                "UPDATE users SET kind = 'bot' WHERE id = $1",
                vec![Some(bot)],
            ),
            (
                "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')",
                vec![Some(s.ws_a.as_uuid()), Some(bot)],
            ),
        ] {
            let mut query = sqlx::query(sql);
            for bind in binds {
                query = query.bind(bind);
            }
            query.execute(pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO apps (id, manifest_id, developer_id, webhook_secret, official) \
             VALUES ($1, $2, CASE WHEN $4 THEN NULL ELSE $3 END, 'x', $4)",
        )
        .bind(app)
        .bind(&named)
        .bind(alice)
        .bind(official)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app_versions (id, app_id, ordinal, version, manifest, scopes) \
             VALUES ($1, $2, 1, '1.0.0', $3, '{messages:write}')",
        )
        .bind(version)
        .bind(app)
        .bind(manifest.to_string())
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app_installations (id, app_id, workspace_id, bot_id, version_id, \
             installed_by, token_holder) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(app)
        .bind(s.ws_a.as_uuid())
        .bind(bot)
        .bind(version)
        .bind(installer)
        .bind(holder)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO bot_tokens (installation_id, token_hash) \
             VALUES ($1, sha256($2::text::bytea))",
        )
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
        if let Some(by) = rotated {
            sqlx::query(
                "INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, detail) \
                 VALUES ($1, $2, 'app_token_rotated', $3, $4)",
            )
            .bind(s.ws_a.as_uuid())
            .bind(by)
            .bind(bot)
            .bind(name)
            .execute(pool)
            .await
            .unwrap();
        }
    }
    let hooks = [
        ("github-hook", bob, None),
        ("renewed-hook", None, bob),
        ("made-hook", None, None),
    ];
    let mut github = None;
    for (name, holder, renewed) in hooks {
        let bot = yapp_server::testing::insert_user(pool, name, "!").await;
        yapp_server::testing::add_member(pool, s.ws_a, bot, "member").await;
        let hook = Uuid::now_v7();
        github = github.or(Some(hook));
        sqlx::query(
            "INSERT INTO webhooks (id, workspace_id, channel_id, bot_id, token_hash, secret_ct, \
             secret_nonce, created_by, secrets_holder) VALUES ($1, $2, $3, $4, \
             sha256($5::text::bytea), 'x', decode(repeat('00', 24), 'hex'), $6, $7)",
        )
        .bind(hook)
        .bind(s.ws_a.as_uuid())
        .bind(s.a_general.as_uuid())
        .bind(bot.as_uuid())
        .bind(if name == "github-hook" {
            "address"
        } else {
            name
        })
        .bind(alice)
        .bind(holder)
        .execute(pool)
        .await
        .unwrap();
        if let Some(by) = renewed {
            sqlx::query(
                "INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, detail) \
                 VALUES ($1, $2, 'webhook_regenerated', $3, $4)",
            )
            .bind(s.ws_a.as_uuid())
            .bind(by)
            .bind(bot.as_uuid())
            .bind(name)
            .execute(pool)
            .await
            .unwrap();
        }
    }
    // Something of every kind that the audit log may say by then.
    let kinds = "INSERT INTO audit_log (workspace_id, action) \
        SELECT $1, k[1] FROM pg_constraint c, \
          LATERAL regexp_matches(pg_get_constraintdef(c.oid), $$'([a-z_]+)'$$, 'g') k \
        WHERE c.conname = 'audit_log_action_check'";
    let kinds = sqlx::query(kinds).bind(s.ws_a.as_uuid());
    assert!(kinds.execute(pool).await.unwrap().rows_affected() >= 96);

    Before {
        s,
        hook: github.unwrap(),
        apps: apps.map(|(name, official, .., whose)| (name, official, whose)),
    }
}

/// The migration ends nothing: a server's bots and webhooks go on, and it knows whose they are as
/// far as anything says so.
#[sqlx::test(migrations = false)]
async fn the_migration_ends_nothing(pool: PgPool) {
    let Before { hook, apps, .. } = before_a_token_said_whose(&pool).await;

    db::MIGRATOR.run(&pool).await.unwrap();

    // As it is right after the update, before the server starts: that ends every token of an
    // official bot's, whose process asks for a new one.
    for (name, _, whose) in apps {
        let by: Option<Uuid> = sqlx::query_scalar(
            "SELECT t.made_by FROM bot_tokens t JOIN app_installations i \
             ON i.id = t.installation_id JOIN apps a ON a.id = i.app_id WHERE a.manifest_id = $1",
        )
        .bind(manifest_id(name))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(by, whose, "{name}");
    }
    let end = async |who: &str| {
        let who = Username::parse(who).unwrap();
        let done = two_factor::turn_off_by_operator(&pool, &who).await;
        assert!(done.unwrap().is_some());
    };
    let state = yapp_server::app::AppState::with_config(pool.clone(), quick());
    let srv = yapp_server::app::spawn(state, "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let http = support::http();
    let works = async |name: &str| {
        let ask = http.get(format!("http://{}/v1/bot/me", srv.addr));
        let r = ask.bearer_auth(name).send().await.unwrap();
        r.status() == StatusCode::OK
    };
    let posts = async || {
        let ask = http.post(format!("http://{}/v1/hooks/{hook}/address", srv.addr));
        let r = ask.json(&json!({ "text": "built" })).send().await.unwrap();
        r.status() == StatusCode::NO_CONTENT
    };
    for (name, official, ..) in apps {
        assert!(official || works(name).await, "{name} goes on");
    }
    assert!(posts().await, "GitHub's goes on");

    // And they end with whoever has them. An official app's, never, though alice added it.
    sqlx::query(
        "INSERT INTO bot_tokens (installation_id, token_hash) SELECT i.id, sha256('official') \
         FROM app_installations i JOIN apps a ON a.id = i.app_id WHERE a.official",
    )
    .execute(&pool)
    .await
    .unwrap();
    let left = async || {
        let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bot_tokens");
        left.fetch_one(&pool).await.unwrap()
    };
    end("alice").await;
    assert!(!works("installed").await);
    assert!(works("held").await && works("rotated").await);
    assert!(posts().await, "bob has its address");
    end("bob").await;
    assert!(!works("held").await && !works("rotated").await);
    assert!(works("unknown").await, "nothing says whose it is");
    assert_eq!(left().await, 2, "that one's and the official bot's");
    assert!(!posts().await);
}

/// What the operator's page says to ask before the update, for one of the two who's banned.
async fn the_list_beforehand_is_what_ends(pool: PgPool, bob: bool, expected: &[(&str, &str)]) {
    const PAGE: &str = include_str!("../../../docs/self-hosting.md");
    let sql = PAGE.split("```sql").nth(1).unwrap();
    let sql = sql.split("```").next().unwrap();
    let Before { s, .. } = before_a_token_said_whose(&pool).await;
    let (banned, other) = if bob {
        (s.bob, s.alice)
    } else {
        (s.alice, s.bob)
    };
    // The other one is banned too, where none of these are.
    for (ws, who) in [(s.ws_a, banned), (s.ws_b, other)] {
        sqlx::query("INSERT INTO workspace_bans (workspace_id, user_id) VALUES ($1, $2)")
            .bind(ws.as_uuid())
            .bind(who.as_uuid())
            .execute(&pool)
            .await
            .unwrap();
    }
    let listed: Vec<(String, String, String)> = sqlx::query_as(sql).fetch_all(&pool).await.unwrap();

    db::MIGRATOR.run(&pool).await.unwrap();

    let ended: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT s.name, CASE l.action WHEN 'app_token_ended' THEN 'bot' ELSE 'webhook' END, \
         u.display_name FROM audit_log l JOIN workspaces s ON s.id = l.workspace_id \
         JOIN users u ON u.id = l.target_user_id \
         WHERE l.action IN ('app_token_ended', 'webhook_ended') ORDER BY 1, 2, 3",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(listed, ended);
    let short: Vec<_> = (listed.iter())
        .map(|(_, what, name)| (what.as_str(), name.as_str()))
        .collect();
    assert_eq!(short, expected);
}

#[sqlx::test(migrations = false)]
async fn the_list_beforehand_is_what_ends_of_bobs(pool: PgPool) {
    let bobs = [
        ("bot", "Held"),
        ("bot", "Rotated"),
        ("webhook", "Github-hook"),
        ("webhook", "Renewed-hook"),
    ];
    the_list_beforehand_is_what_ends(pool, true, &bobs).await;
}

#[sqlx::test(migrations = false)]
async fn the_list_beforehand_is_what_ends_of_alices(pool: PgPool) {
    let alices = [("bot", "Installed"), ("webhook", "Made-hook")];
    the_list_beforehand_is_what_ends(pool, false, &alices).await;
}
