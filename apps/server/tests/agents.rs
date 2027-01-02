//! Agents (docs/plans/2026-12-29-agents-server.md, threats T142 to T147): a bot of somebody's own
//! that sees the pages it was let into, never more than its owner, and is gone when its owner may
//! not have it any more.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::shared::agent_support;
use crate::shared::app_support;
use crate::shared::bot_gateway as bot_ws;
use crate::shared::support;

use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, DocId, MAX_BODY_CHARS, MessageId, Username};
use yapp_protocol::agents::{AgentDto, MadeAgentResponse};
use yapp_protocol::bot::BotMessageDto;
use yapp_protocol::bot_gateway::close;
use yapp_protocol::docs::DocAccessResponse;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, CreateChannelResponse, LoginResponse};
use yapp_protocol::keys::KeysResponse;
use yapp_protocol::making::{LinkCodeDto, TradeCodeResponse};
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::recovery::by_operator;
use yapp_server::two_factor;

impl Agents {
    /// `agent` writes `text` in `channel`.
    async fn posted(&self, agent: &Linked, channel: ChannelId, text: &str) -> MessageId {
        let path = format!("/v1/bot/channels/{channel}/messages");
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self
            .ask(Method::POST, &agent.token, &path, Some(body))
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<BotMessageDto>().await.unwrap().id
    }

    /// `agent` changes `message` in `channel` to `text`.
    async fn change_message(
        &self,
        agent: &Linked,
        channel: ChannelId,
        message: MessageId,
        text: &str,
    ) -> Response {
        let path = format!("/v1/bot/channels/{channel}/messages/{message}");
        let body = Some(json!({ "body": text }));
        self.ask(Method::PATCH, &agent.token, &path, body).await
    }
}

// ---- What kind of app it is, and whose ----

#[sqlx::test]
async fn an_agent_is_made_with_its_owner_and_a_code(pool: PgPool) {
    let a = Agents::new(pool).await;
    let body = json!({
        "name": "Claude", "computer_label": "The one in the attic",
        "scopes": ["messages:write", "messages:read"],
    });
    let made: MadeAgentResponse = ok(a.make(&a.bob, body).await).await;
    let agent = &made.agent;
    assert_eq!((&*agent.bot.display_name, agent.bot.bot), ("Claude", true));
    assert_eq!(agent.owner.id, a.c.s.bob);
    assert!(!agent.connected && !agent.off);
    assert_eq!(
        a.log(AuditAction::AgentAdded).await,
        ["Claude 1.0.0: messages:read, messages:write"]
    );
    assert!(a.log(AuditAction::AppInstalled).await.is_empty());

    let traded: TradeCodeResponse = ok(a.trade(&made.link.code).await).await;
    assert_eq!(traded.installation_id, agent.installation_id);
    let me: Value = ok(a.c.bot_me(&traded.token).await).await;
    assert_eq!(me["scopes"], json!(["messages:read", "messages:write"]));
    let bob =
        json!({ "id": a.c.s.bob, "username": "bob", "display_name": agent.owner.display_name });
    assert_eq!(me["owner"], bob, "whose it is, for the agent itself");

    // Every member sees it and whose it is; what its computer is called is its owner's.
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    for (token, label) in [(&a.bob, Some("The one in the attic")), (&cy, None)] {
        let seen = a.seen(token, agent.bot.id).await;
        assert_eq!(seen.owner.id, a.c.s.bob);
        assert_eq!(seen.computer_label.as_deref(), label);
        assert!(seen.connected && seen.heard_at.is_some());
    }
    let outsider = a.c.login("carol").await;
    let path = format!("/v1/workspaces/{}/agents", a.ws());
    let r = a.c.get(&outsider, &path).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
}

#[sqlx::test]
async fn who_may_not_have_an_agent_makes_none(pool: PgPool) {
    let a = Agents::new(pool).await;
    let body = json!({ "name": "Claude", "scopes": ["messages:read"] });

    a.role(a.c.s.bob, "member").await;
    let r = a.make(&a.bob, body.clone()).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    a.role(a.c.s.bob, "admin").await;

    a.ai_tools(false).await;
    let r = a.make(&a.bob, body.clone()).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    a.ai_tools(true).await;
    // One who isn't in it isn't told that it's there.
    let carol = a.c.login("carol").await;
    let r = a.make(&carol, body.clone()).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;

    // What bots are started with isn't an agent's, nor are rights this server doesn't know.
    for scopes in [
        json!([]),
        json!(["commands"]),
        json!(["games"]),
        json!(["messages:read", "widgets"]),
        json!(["members:read"]),
        json!(["voice:speak"]),
        json!(["docs:burn"]),
    ] {
        let r = a
            .make(&a.bob, json!({ "name": "Claude", "scopes": scopes }))
            .await;
        refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    for label in ["", "  ", "a\nb", &"a".repeat(41)] {
        let mut body = body.clone();
        body["computer_label"] = json!(label);
        refused(
            a.make(&a.bob, body).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        )
        .await;
    }
    assert!(a.list(&a.alice).await.is_empty());
}

/// Off unless the operator switched on both docs and AI tools: no routes, and not listed.
#[sqlx::test]
async fn agents_need_docs_and_ai_tools_switched_on(pool: PgPool) {
    let theirs = [
        "agents.v1",
        "agents.write.v1",
        "agents.tab.v1",
        "agents.doing.v1",
        "agents.ways.v1",
        "agents.stop.v1",
    ];
    let features = [&["docs.v1", "mcp.v1"], &theirs[..]].concat();
    let mut c = Ctx::with_config(pool, config()).await;
    for (docs, mcp) in [(true, true), (true, false), (false, true), (false, false)] {
        c = c
            .restarted_as(Config {
                docs,
                mcp,
                ..config()
            })
            .await;
        let alice = c.login("alice").await;
        let listed = c.server_lists(&alice, &features).await;
        for feature in theirs {
            assert_eq!(listed.iter().any(|f| f == feature), docs && mcp);
        }
        let path = format!("/v1/workspaces/{}/agents", c.s.ws_a);
        let r = c.get(&alice, &path).await;
        let expected = match docs && mcp {
            true => StatusCode::OK,
            false => StatusCode::NOT_FOUND,
        };
        assert_eq!(r.status(), expected, "docs {docs}, mcp {mcp}");
    }
}

#[sqlx::test]
async fn nobody_makes_or_lets_in_an_agent_for_somebody_else(pool: PgPool) {
    let a = Agents::new(pool).await;
    // There's no way to say whose it is but to be them.
    let body = json!({ "name": "Claude", "scopes": ["docs:read"], "owner": a.c.s.bob });
    let r = a.make(&a.alice, body).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;

    let agent = a.linked(&a.bob, "Claude").await;
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    // Alice owns the workspace, and made the page.
    let r = a.place(Method::PUT, &a.alice, agent.bot(), page).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    // Nor does the agent itself, or somebody outside.
    let r = a.place(Method::PUT, &agent.token, agent.bot(), page).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let carol = a.c.login("carol").await;
    let r = a.place(Method::PUT, &carol, agent.bot(), page).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    // A person isn't an agent, and neither is any other bot.
    let bot =
        a.c.bot_app(&a.alice, "com.example.b", &["messages:read"], "");
    let bot = bot.await.installation.bot.id;
    for whom in [a.c.s.alice, bot] {
        let r = a.place(Method::PUT, &a.alice, whom, page).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
    }
    assert_eq!(a.pages(&agent, &[page]).await, [""; 0]);
}

/// Its token is its computer's, its app the server's to write, and its rights its owner's to give:
/// what may be done to other apps may not be done to it.
#[sqlx::test]
async fn an_agents_app_is_nobodys_to_change(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let id = agent.dto.installation_id;
    let app = a.c.installation(&a.alice, id).await.app_id;
    a.c.names(app, "Lantern").await;
    let games = a.c.installation(&a.alice, id).await.games;
    assert_eq!(games, [], "nothing is offered that would be refused");
    // Its owner too, who is its app's developer.
    for token in [&a.alice, &a.bob] {
        for what in ["token", "writes", "games"] {
            let r = a.c.act(token, id, what).await;
            refused(r, StatusCode::CONFLICT, "conflict").await;
        }
    }
    let shared = a.c.patch_app(&a.bob, app, json!({ "shared": true })).await;
    refused(shared, StatusCode::CONFLICT, "conflict").await;
    let hook = json!({ "url": "https://example.com/hook", "proof": { "password": support::PW } });
    let hook = a
        .ask(
            Method::PUT,
            &a.bob,
            &format!("/v1/apps/{app}/webhook"),
            Some(hook),
        )
        .await;
    refused(hook, StatusCode::CONFLICT, "conflict").await;
    let more = app_support::manifest_for("bob.claude", "2.0.0", &["commands"], "");
    let r = a.c.upload(&a.bob, app, &more).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    // Nobody adds it to a private channel, gives it a role, or names it on a doc.
    let (ws, bot) = (a.ws(), agent.bot());
    let path = format!("/v1/channels/{}/members/{bot}", a.c.s.a_private);
    let r = a.ask(Method::PUT, &a.alice, &path, None).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    a.bob_is_staff(&["manage_apps"]).await;
    let role: Uuid = sqlx::query_scalar("SELECT id FROM workspace_roles WHERE name = 'Staff'")
        .fetch_one(&a.c.pool)
        .await
        .unwrap();
    let path = format!("/v1/workspaces/{ws}/members/{bot}/roles/{role}");
    let r = a.c.http.put(a.c.url(&path)).bearer_auth(&a.alice);
    let r = r.header("yapp-features", "roles.v1").send().await.unwrap();
    refused(r, StatusCode::CONFLICT, "conflict").await;
    let page = a.c.page(&a.alice, ws, "Plan", None).await;
    let body = json!({ "from": 1, "everyone": false, "people": [bot] });
    let path = format!("/v1/docs/{page}/access");
    let r = a.c.put_json(&a.alice, &path, &body).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    // Nor is there a second one of it.
    let sql = "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'admin')";
    let made = sqlx::query(sql).bind(a.c.s.ws_b.as_uuid());
    let made = made.bind(a.c.s.bob.as_uuid()).execute(&a.c.pool).await;
    made.unwrap();
    let scopes = ["messages:read", "messages:write"];
    let r = a.c.install(&a.bob, a.c.s.ws_b, app, "1.0.0", &scopes).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    assert_eq!(a.c.bot_me(&agent.token).await.status(), StatusCode::OK);
}

/// A stolen session makes none, nor a code for one that's there: both go on without it.
#[sqlx::test]
async fn an_agent_asks_for_its_owners_password_and_code(pool: PgPool) {
    let few = Config {
        login_attempts: (8, Duration::from_secs(600)),
        ..config()
    };
    let a = Agents::with(pool, few).await;
    let body = json!({ "name": "Claude", "scopes": ["docs:read"], "password": "a guess" });
    let r = a.make(&a.bob, body.clone()).await;
    refused(r, StatusCode::FORBIDDEN, "wrong_password").await;
    assert!(a.list(&a.bob).await.is_empty());

    let agent = a.made(&a.bob, "Claude").await.agent.bot.id;
    let on = "INSERT INTO two_factor (user_id, secret_ct, nonce, enabled_at) \
              VALUES ($1, '\\x00', decode(repeat('00', 24), 'hex'), now())";
    let on = sqlx::query(on).bind(a.c.s.bob.as_uuid());
    on.execute(&a.c.pool).await.unwrap();
    let mut right = body.clone();
    right["password"] = json!(support::PW);
    let r = a.make(&a.bob, right).await;
    refused(r, StatusCode::UNAUTHORIZED, "two_factor_required").await;
    let r = a.code_for(&a.bob, agent, support::PW).await;
    refused(r, StatusCode::UNAUTHORIZED, "two_factor_required").await;
    assert_eq!(a.list(&a.bob).await.len(), 1);

    // A guess counts with those at changing the password.
    let mut last = StatusCode::OK;
    for _ in 0..8 {
        last = a.make(&a.bob, body.clone()).await.status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let r = a.code_for(&a.bob, agent, support::PW).await;
    refused(r, StatusCode::TOO_MANY_REQUESTS, "rate_limited").await;
}

/// How someone, or whoever helps them, takes their account back.
#[derive(Clone, Copy, Debug)]
enum Way {
    NewPassword,
    RecoveryCode,
    /// One made with `yapp-server admin recovery-code`.
    OperatorsCode,
    /// `yapp-server admin two-factor-off`.
    Operator,
}

/// Cy takes the account back by `way`: no computer has their agents now, nor does a code that
/// wasn't used yet link one. The agents and their places stay, for Cy to link anew.
async fn agents_lose_their_computers(a: &Agents, way: Way) {
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let (cy, token) = a.c.joined("cy", a.ws(), "admin").await;
    let agent = a.linked(&token, "Claude").await;
    a.let_in(&token, &agent, page).await;
    let unused = a.made(&token, "Forge").await;
    let others = a.linked(&a.bob, "Atlas").await;
    let mut open = bot_ws::gateway(&a.c, &agent.token).await;

    let new = "another long password";
    let password = match way {
        Way::NewPassword => {
            let body = json!({ "current_password": support::PW, "new_password": new });
            let r = a.c.post_json(&token, "/v1/account/password", &body).await;
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
            new
        }
        Way::RecoveryCode | Way::OperatorsCode => {
            let code = if let Way::OperatorsCode = way {
                let cy = Username::parse("cy").unwrap();
                by_operator::make(&a.c.pool, &cy).await.unwrap().shown
            } else {
                let ask = async |path: &str, body: Value| {
                    let ask = a.c.http.post(a.c.url(path)).bearer_auth(&token);
                    let ask = ask.header("yapp-features", "onboarding.v1").json(&body);
                    let r = ask.send().await.unwrap();
                    assert!(r.status().is_success(), "{path}");
                    r
                };
                let password = json!({ "password": support::PW });
                let codes: Value = ok(ask("/v1/account/recovery-codes", password).await).await;
                let batch = json!({ "batch": codes["batch"] });
                ask("/v1/account/recovery-codes/confirm", batch).await;
                codes["recovery_codes"][0].as_str().unwrap().to_owned()
            };
            let body = json!({ "username": "cy", "recovery_code": code, "new_password": new });
            let ask = a.c.http.post(a.c.url("/v1/account/recover")).json(&body);
            let _: Value = ok(ask.send().await.unwrap()).await;
            new
        }
        Way::Operator => {
            let cy = Username::parse("cy").unwrap();
            let off = two_factor::turn_off_by_operator(&a.c.pool, &cy).await;
            assert!(off.unwrap().is_some());
            support::PW
        }
    };
    assert_eq!(
        bot_ws::closed_with(&mut open).await,
        close::REVOKED,
        "{way:?}"
    );
    let r = a.c.bot_me(&agent.token).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let r = a.trade(&unused.link.code).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(a.c.bot_me(&others.token).await.status(), StatusCode::OK);

    // The operator's way and a recovery code sign every device out.
    let old = a.c.get(&token, "/v1/workspaces").await.status();
    let over = !matches!(way, Way::NewPassword);
    assert_eq!(old == StatusCode::UNAUTHORIZED, over, "{way:?}");
    let body = json!({ "username": "cy", "password": password });
    let ask = a.c.http.post(a.c.url("/v1/sessions")).json(&body);
    let session: LoginResponse = ok(ask.send().await.unwrap()).await;
    let token = session.token;
    let seen = a.seen(&token, agent.bot()).await;
    assert_eq!((seen.owner.id, seen.places.len()), (cy, 1));
    let link: LinkCodeDto = ok(a.code_for(&token, agent.bot(), password).await).await;
    let traded: TradeCodeResponse = ok(a.trade(&link.code).await).await;
    let anew = Linked {
        dto: seen,
        token: traded.token,
    };
    assert_eq!(a.pages(&anew, &[page]).await, ["Plan"]);
}

/// Whoever is banned has no agent left there, linked or not, and what it had open ends at once.
#[sqlx::test(migrations = "./migrations")]
async fn a_ban_takes_their_agents_out(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (cy, token) = a.c.joined("cy", a.ws(), "admin").await;
    let agent = a.linked(&token, "Claude").await;
    let unused = a.made(&token, "Forge").await;
    let others = a.linked(&a.bob, "Atlas").await;
    let mut open = bot_ws::gateway(&a.c, &agent.token).await;

    let path = a.c.url(&format!("/v1/workspaces/{}/bans/{cy}", a.ws()));
    let ask = a.c.http.put(path).bearer_auth(&a.alice);
    let r = ask.json(&json!({ "reason": "" })).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(bot_ws::closed_with(&mut open).await, close::REVOKED);
    let r = a.c.bot_me(&agent.token).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let r = a.trade(&unused.link.code).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(a.c.bot_me(&others.token).await.status(), StatusCode::OK);
}

/// Your agents are among the bots that can sign in, each with an end of its own: ending all of them
/// ends exactly what the list shows.
#[sqlx::test]
async fn your_agents_are_among_what_can_sign_in(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (one, two) = (
        a.linked(&a.alice, "claude").await,
        a.linked(&a.alice, "codex").await,
    );
    let bobs = a.linked(&a.bob, "gemini").await;
    let path = "/v1/account/keys";
    let listed = async || {
        let keys: KeysResponse = ok(a.c.get(&a.alice, path).await).await;
        let bots = keys.bots.into_iter();
        bots.map(|b| (b.installation_id, b.agent, b.computer))
            .collect::<Vec<_>>()
    };
    let shown = |agent: &Linked| (agent.dto.installation_id, true, Some("ATTIC".to_owned()));
    let works = async |agent: &Linked| a.c.bot_me(&agent.token).await.status() == StatusCode::OK;
    let end = async |token: &str, which: &str| {
        let path = format!("{path}{which}");
        a.ask(Method::DELETE, token, &path, None).await.status()
    };
    assert_eq!(listed().await, [shown(&two), shown(&one)]);

    let its = format!("/bots/{}", one.dto.installation_id);
    assert_eq!(end(&a.bob, &its).await, StatusCode::NOT_FOUND);
    assert_eq!(end(&a.alice, &its).await, StatusCode::NO_CONTENT);
    assert_eq!((works(&one).await, works(&two).await), (false, true));
    assert_eq!(listed().await, [shown(&two)]);

    assert_eq!(end(&a.alice, "").await, StatusCode::NO_CONTENT);
    assert_eq!((works(&two).await, works(&bobs).await), (false, true));
    assert_eq!(listed().await, []);
}

/// An admin removes an agent in the moment its owner changes their password: both happen.
#[sqlx::test]
async fn a_new_password_as_an_admin_removes_the_agent(pool: PgPool) {
    let c = Ctx::on_pool(yapp_server::testing::server_pool_of(&pool, 12), config()).await;
    let a = Agents::on(c).await;
    let agent = a.linked(&a.alice, "claude").await;
    let id = agent.dto.installation_id;
    let _: LinkCodeDto = ok(a.code_for(&a.alice, agent.bot(), support::PW).await).await;
    let token = "SELECT 1 FROM bot_tokens WHERE installation_id = ANY($1) FOR UPDATE";
    let held = a.c.hold(token, &[id.as_uuid()]).await;
    let removing = format!("/v1/installations/{id}");
    let new = json!({ "current_password": support::PW, "new_password": "another password" });
    let changing = a.c.post_json(&a.alice, "/v1/account/password", &new);
    let removing = a.ask(Method::DELETE, &a.bob, &removing, None);
    let (gone, changed) = a.c.one_behind_the_other(held, removing, changing).await;
    assert_eq!(gone.status(), StatusCode::NO_CONTENT);
    assert_eq!(changed.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test]
async fn a_new_password_takes_your_agents_their_computers(pool: PgPool) {
    agents_lose_their_computers(&Agents::new(pool).await, Way::NewPassword).await;
}

#[sqlx::test]
async fn a_recovery_code_takes_your_agents_their_computers(pool: PgPool) {
    agents_lose_their_computers(&Agents::new(pool).await, Way::RecoveryCode).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_recovery_code_from_the_operator_unlinks_your_agents(pool: PgPool) {
    agents_lose_their_computers(&Agents::new(pool).await, Way::OperatorsCode).await;
}

/// A code is used at the very moment the password changes: whichever comes first, no computer has
/// the agent after it.
#[sqlx::test]
async fn a_code_used_while_the_password_changes_links_nothing(pool: PgPool) {
    let a = Agents::new(pool).await;
    for (name, code_first) in [("cy", true), ("di", false)] {
        let (person, token) = a.c.joined(name, a.ws(), "admin").await;
        let made = a.made(&token, "Claude").await;
        let mut held = a.c.pool.begin().await.unwrap();
        let hold = "SELECT 1 FROM users WHERE id = $1 FOR UPDATE";
        let hold = sqlx::query(hold).bind(person.as_uuid());
        hold.execute(&mut *held).await.unwrap();
        let after = async |first: bool| {
            if !first {
                a.c.someone_waits().await;
            }
        };
        let trade = async {
            after(code_first).await;
            a.trade(&made.link.code).await
        };
        let change = async {
            after(!code_first).await;
            let new = "another long password";
            let body = json!({ "current_password": support::PW, "new_password": new });
            a.c.post_json(&token, "/v1/account/password", &body).await
        };
        let go = async {
            a.c.so_many_wait(2).await;
            held.commit().await.unwrap();
        };
        let (traded, changed, ()) = tokio::join!(trade, change, go);
        assert_eq!(changed.status(), StatusCode::NO_CONTENT, "{name}");
        if traded.status() == StatusCode::OK {
            let traded: TradeCodeResponse = ok(traded).await;
            let r = a.c.bot_me(&traded.token).await;
            refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
        } else {
            refused(traded, StatusCode::NOT_FOUND, "not_found").await;
        }
        for left in [
            "SELECT count(*) FROM bot_tokens",
            "SELECT count(*) FROM app_link_codes",
        ] {
            let n: i64 = sqlx::query_scalar(left).fetch_one(&a.c.pool).await.unwrap();
            assert_eq!(n, 0, "{name}: {left}");
        }
    }
}

#[sqlx::test]
async fn the_operators_reset_takes_your_agents_their_computers(pool: PgPool) {
    // Another process does it, so an open connection hears of it at its next poll.
    let polls = Config {
        delivery: DeliveryConfig::default(),
        ..config()
    };
    agents_lose_their_computers(&Agents::with(pool, polls).await, Way::Operator).await;
}

#[sqlx::test]
async fn only_its_owner_links_a_computer(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let path = format!("/v1/installations/{}/link", agent.dto.installation_id);
    // Alice owns the workspace, and manages its apps.
    let proof = json!({ "proof": { "password": support::PW } });
    let r = a.c.post_json(&a.alice, &path, &proof).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    let r = a.c.get(&a.alice, &path).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    // Nor does bob by the door for other apps.
    let r = a.c.post_json(&a.bob, &path, &proof).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    let r = a.code_for(&a.alice, agent.bot(), support::PW).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    let r = a.code_for(&a.bob, agent.bot(), "not my password").await;
    refused(r, StatusCode::FORBIDDEN, "wrong_password").await;
    let link: LinkCodeDto = ok(a.code_for(&a.bob, agent.bot(), support::PW).await).await;
    let traded = a.trade(&link.code).await;
    let traded: TradeCodeResponse = ok(traded).await;
    // The computer before it is no longer linked.
    let r = a.c.bot_me(&agent.token).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    assert_eq!(a.c.bot_me(&traded.token).await.status(), StatusCode::OK);
}

// ---- What it sees ----

#[sqlx::test]
async fn an_agent_sees_no_page_until_its_let_in(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let agent = a.linked(&a.bob, "Claude").await;
    let folder = a.c.folder(&a.alice, ws, "Trip", None).await;
    let plan = a.c.page(&a.alice, ws, "Plan", Some(folder)).await;
    let part = a.c.page(&a.alice, ws, "Part", Some(plan)).await;
    let other = a.c.page(&a.alice, ws, "Other", None).await;
    let all = [folder, plan, part, other, DocId::new()];
    // Every one of them is open to all.
    assert_eq!(a.pages(&agent, &all).await, [""; 0]);

    let now = a.let_in(&a.bob, &agent, plan).await;
    let places: Vec<_> = now.places.iter().map(|p| p.doc_id).collect();
    assert_eq!(places, [Some(plan)]);
    // That page, and what's in it.
    assert_eq!(a.pages(&agent, &all).await, ["Part", "Plan"]);
    // Another agent of the same person sees nothing of it.
    let second = a.linked(&a.bob, "Forge").await;
    assert_eq!(a.pages(&second, &all).await, [""; 0]);

    let out: AgentDto = ok(a.place(Method::DELETE, &a.bob, agent.bot(), plan).await).await;
    assert!(out.places.is_empty());
    assert_eq!(a.pages(&agent, &all).await, [""; 0]);
    let r = a.place(Method::DELETE, &a.bob, agent.bot(), plan).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    // Folders come later.
    let r = a.place(Method::PUT, &a.bob, agent.bot(), folder).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    let more = json!({ "doc_id": plan, "may": "suggest" });
    let path = format!("/v1/agents/{}/places", agent.bot());
    let r = a.ask(Method::PUT, &a.bob, &path, Some(more)).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
}

#[sqlx::test]
async fn an_agent_never_sees_more_than_its_owner(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    a.bob_is_staff(&["manage_apps", "manage_workspace"]).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let bob = a.c.s.bob;
    let hidden = a.c.page(&a.alice, ws, "Hidden", None).await;
    let folder = a.c.folder(&a.alice, ws, "Trip", None).await;
    let plan = a.c.page(&a.alice, ws, "Plan", Some(folder)).await;
    let all = [hidden, folder, plan];
    a.close(hidden, &[]).await;
    // One its owner doesn't see isn't there for them to let it into.
    let r = a.place(Method::PUT, &a.bob, agent.bot(), hidden).await;
    a.is_not_there(r).await;

    a.let_in(&a.bob, &agent, plan).await;
    assert_eq!(a.pages(&agent, &all).await, ["Plan"]);
    // Bob loses the page, then what it's in, and gets each back.
    for closed in [plan, folder] {
        a.close(closed, &[]).await;
        assert_eq!(a.pages(&agent, &all).await, [""; 0]);
        assert!(a.seen(&a.bob, agent.bot()).await.places.is_empty());
        a.close(closed, &[bob]).await;
        assert_eq!(a.pages(&agent, &all).await, ["Plan"]);
    }
    // The page in the bin is nowhere.
    assert_eq!(a.c.deleted(&a.alice, plan, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(a.pages(&agent, &all).await, [""; 0]);

    // The other way round: that alice, an owner, sees everything opens nothing to hers.
    let hers = a.linked(&a.alice, "Atlas").await;
    assert_eq!(a.pages(&hers, &all).await, [""; 0]);
}

#[sqlx::test]
async fn a_closed_page_in_an_open_page_stays_closed(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let agent = a.linked(&a.bob, "Claude").await;
    let plan = a.c.page(&a.alice, ws, "Plan", None).await;
    let secret = a.c.page(&a.alice, ws, "Secret", Some(plan)).await;
    let deeper = a.c.page(&a.alice, ws, "Deeper", Some(secret)).await;
    a.close(secret, &[a.c.s.bob]).await;
    let all = [plan, secret, deeper];
    a.let_in(&a.bob, &agent, plan).await;
    // Bob sees all three.
    assert_eq!(a.pages(&agent, &all).await, ["Plan"]);
    // Until he lets it in there by hand.
    a.let_in(&a.bob, &agent, secret).await;
    assert_eq!(a.pages(&agent, &all).await, ["Deeper", "Plan", "Secret"]);
}

/// Letting it into a closed page adds a reader: for those who say who reads it.
#[sqlx::test]
async fn a_closed_page_takes_who_may_add_people(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    a.bob_is_staff(&["manage_apps"]).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let folder = a.c.folder(&a.alice, ws, "Trip", None).await;
    let plan = a.c.page(&a.alice, ws, "Plan", Some(folder)).await;
    let open = a.c.page(&a.alice, ws, "Open", None).await;
    a.close(folder, &[a.c.s.bob]).await;
    let r = a.place(Method::PUT, &a.bob, agent.bot(), plan).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    a.let_in(&a.bob, &agent, open).await;
    assert_eq!(a.pages(&agent, &[plan, open]).await, ["Open"]);
}

/// Who sees a page can see which agents read it, and whose they are.
#[sqlx::test]
async fn letting_in_shows_on_the_page_and_in_the_log(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let agent = a.linked(&a.bob, "Claude").await;
    let (cy, cys) = a.c.joined("cy", ws, "member").await;
    let plan = a.c.page(&a.alice, ws, "Plan", None).await;
    let part = a.c.page(&a.alice, ws, "Part", Some(plan)).await;
    let secret = a.c.page(&a.alice, ws, "Secret", Some(plan)).await;
    a.close(secret, &[cy]).await;
    a.let_in(&a.bob, &agent, plan).await;
    // Again changes nothing, and says nothing.
    a.let_in(&a.bob, &agent, plan).await;
    for (doc, there) in [(plan, true), (part, true), (secret, false)] {
        let path = format!("/v1/docs/{doc}/access");
        let access: DocAccessResponse = ok(a.c.get(&a.alice, &path).await).await;
        let here = access.agents.iter();
        let here: Vec<_> = here.map(|h| (h.bot.id, h.owner.id, h.let_into)).collect();
        let expected = there.then_some((agent.bot(), a.c.s.bob, plan));
        assert_eq!(here, Vec::from_iter(expected));
    }
    let places = a.seen(&cys, agent.bot()).await.places;
    assert_eq!(places.len(), 1, "she sees the page");
    assert_eq!(a.log(AuditAction::AgentLetIn).await, ["Claude: Plan"]);

    // Closed to her, she's told of it nowhere.
    a.close(plan, &[]).await;
    assert!(a.seen(&cys, agent.bot()).await.places.is_empty());
    // She may read the log, and manages neither the workspace nor its docs.
    let sql = "INSERT INTO workspace_roles (id, workspace_id, name, switches, staff) \
               VALUES ($1, $2, 'Reader', '{read_audit_log}', true)";
    let role = Uuid::now_v7();
    let made = sqlx::query(sql).bind(role).bind(ws.as_uuid());
    made.execute(&a.c.pool).await.unwrap();
    let sql = "INSERT INTO member_roles (workspace_id, user_id, role_id) VALUES ($1, $2, $3)";
    let given = sqlx::query(sql).bind(ws.as_uuid()).bind(cy.as_uuid());
    given.bind(role).execute(&a.c.pool).await.unwrap();
    let path = format!("/v1/workspaces/{ws}/audit");
    let log: AuditLogResponse = ok(a.c.get(&cys, &path).await).await;
    let told = |e: &&yapp_protocol::http::AuditEntryDto| e.action == AuditAction::AgentLetIn;
    assert_eq!(log.entries.iter().filter(told).count(), 0);
    assert!(!log.entries.is_empty());

    // Whoever says who sees a page takes any agent out of it; others don't.
    let r = a.place(Method::DELETE, &cys, agent.bot(), plan).await;
    a.is_not_there(r).await;
    let _: AgentDto = ok(a.place(Method::DELETE, &a.alice, agent.bot(), plan).await).await;
    assert_eq!(a.log(AuditAction::AgentTakenOut).await, ["Claude: Plan"]);
    assert_eq!(a.pages(&agent, &[plan, part, secret]).await, [""; 0]);
}

// ---- When it's over ----

/// Whatever ends its owner's right ends the agent's, on the connection it has open too: at once,
/// as the next poll is an hour away here.
#[sqlx::test]
async fn an_agent_goes_when_its_owner_may_not_have_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let page = a.c.page(&a.alice, ws, "Plan", None).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.let_in(&a.bob, &agent, page).await;
    let member = format!("/v1/workspaces/{ws}/members/{}/role", a.c.s.bob);
    let timeout = format!("/v1/workspaces/{ws}/timeouts/{}", a.c.s.bob);
    let tools = format!("/v1/workspaces/{ws}/ai-tools");
    let (put, delete) = (Method::PUT, Method::DELETE);
    let as_member = Some(json!({ "role": "member" }));
    let as_admin = Some(json!({ "role": "admin" }));
    let hour = Some(json!({ "minutes": 60, "reason": "" }));
    let (on, off) = (json!({ "enabled": true }), json!({ "enabled": false }));
    for (what, over, back) in [
        (
            "role",
            (&put, &member, as_member),
            (&put, &member, as_admin),
        ),
        (
            "time-out",
            (&put, &timeout, hour),
            (&delete, &timeout, None),
        ),
        (
            "switch",
            (&put, &tools, Some(off)),
            (&put, &tools, Some(on)),
        ),
    ] {
        let mut ws = bot_ws::gateway(&a.c, &agent.token).await;
        let (method, path, body) = over;
        let r = a.ask(method.clone(), &a.alice, path, body).await;
        assert!(r.status().is_success(), "{what}: {:?}", r.text().await);
        assert_eq!(bot_ws::closed_with(&mut ws).await, close::REVOKED, "{what}");
        for path in [
            "/v1/bot/me",
            "/v1/bot/docs",
            &format!("/v1/bot/docs/{page}"),
        ] {
            let r = a.c.get(&agent.token, path).await;
            refused(r, StatusCode::FORBIDDEN, "app_disabled").await;
        }
        let r = bot_ws::connect(&a.c, Some(&agent.token)).await;
        assert_eq!(r.err(), Some(403), "{what}");
        let (method, path, body) = back;
        let r = a.ask(method.clone(), &a.alice, path, body).await;
        assert!(r.status().is_success(), "{what}: {:?}", r.text().await);
        assert_eq!(a.pages(&agent, &[page]).await, ["Plan"], "{what}");
    }
}

/// Its owner leaves, is taken out, banned or deleted: nothing of theirs is left, and coming back
/// brings nothing back.
#[sqlx::test]
async fn an_agent_goes_with_its_owner(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let page = a.c.page(&a.alice, ws, "Plan", None).await;
    let stays = a.linked(&a.alice, "Atlas").await;
    a.let_in(&a.alice, &stays, page).await;
    for (n, how) in ["leaves", "removed", "banned", "deleted"]
        .into_iter()
        .enumerate()
    {
        let name = format!("cy{n}");
        let (cy, token) = a.c.joined(&name, ws, "admin").await;
        let agent = a.linked(&token, "Claude").await;
        a.let_in(&token, &agent, page).await;
        let mut ws_open = bot_ws::gateway(&a.c, &agent.token).await;
        let member = format!("/v1/workspaces/{ws}/members/{cy}");
        let ban = format!("/v1/workspaces/{ws}/bans/{cy}");
        let gone = json!({ "username": name, "password": support::PW });
        let r = match how {
            "leaves" => a.c.delete(&token, &member).await,
            "removed" => a.c.delete(&a.alice, &member).await,
            "banned" => {
                let body = Some(json!({ "reason": "" }));
                a.ask(Method::PUT, &a.alice, &ban, body).await
            }
            _ => {
                let ask = a.c.http.post(a.c.url("/v1/account/delete"));
                let ask = ask
                    .bearer_auth(&token)
                    .header("yapp-features", "account.v1");
                ask.json(&gone).send().await.unwrap()
            }
        };
        assert!(r.status().is_success(), "{how}: {:?}", r.text().await);
        assert_eq!(
            bot_ws::closed_with(&mut ws_open).await,
            close::REVOKED,
            "{how}"
        );
        if how == "deleted" {
            // From asking on. It may be taken back for a week, and until then the agent is there,
            // and no computer has it.
            let r = a.c.bot_me(&agent.token).await;
            refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
            assert_eq!(a.list(&a.alice).await.len(), 2);
            let week = "UPDATE account_deletions SET requested_at = now() - interval '8 days'";
            sqlx::query(week).execute(&a.c.pool).await.unwrap();
            let gone = "SELECT deleted_at IS NOT NULL FROM users WHERE id = $1";
            while !sqlx::query_scalar::<_, bool>(gone)
                .bind(cy.as_uuid())
                .fetch_one(&a.c.pool)
                .await
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        let r = a.c.bot_me(&agent.token).await;
        refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
        let left = a.list(&a.alice).await;
        assert_eq!(left.len(), 1, "{how}: {left:?}");
        for left in [
            "SELECT count(*) FROM agents",
            "SELECT count(*) FROM agent_places",
            "SELECT count(*) FROM apps WHERE agent",
            "SELECT count(*) FROM memberships WHERE only_let_in",
        ] {
            let n: i64 = sqlx::query_scalar(left).fetch_one(&a.c.pool).await.unwrap();
            assert_eq!(n, 1, "{how}: {left}");
        }
    }
    assert_eq!(a.pages(&stays, &[page]).await, ["Plan"]);
}

#[sqlx::test]
async fn a_removed_agent_leaves_no_place_open(pool: PgPool) {
    let a = Agents::new(pool).await;
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.let_in(&a.bob, &agent, page).await;
    let path = format!("/v1/installations/{}", agent.dto.installation_id);
    let r = a.c.delete(&a.alice, &path).await;
    assert!(r.status().is_success());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_places")
        .fetch_one(&a.c.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let r = a.place(Method::PUT, &a.bob, agent.bot(), page).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
}

/// It goes while it's let in: it isn't there, and nothing went wrong.
#[sqlx::test]
async fn letting_in_an_agent_that_goes_meanwhile_finds_none(pool: PgPool) {
    let a = Agents::new(pool).await;
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let mut going = a.c.pool.begin().await.unwrap();
    let gone = sqlx::query("DELETE FROM app_installations WHERE id = $1");
    let gone = gone.bind(agent.dto.installation_id.as_uuid());
    gone.execute(&mut *going).await.unwrap();
    let goes = async {
        a.c.someone_waits().await;
        going.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(a.place(Method::PUT, &a.bob, agent.bot(), page), goes);
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert!(a.log(AuditAction::AgentLetIn).await.is_empty());
}

/// An app marked as an agent, whose row is gone, isn't another kind of bot now.
#[sqlx::test]
async fn an_agent_nobody_owns_is_refused(pool: PgPool) {
    let a = Agents::new(pool).await;
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.let_in(&a.bob, &agent, page).await;
    let gone = sqlx::query("DELETE FROM agents").execute(&a.c.pool).await;
    assert_eq!(gone.unwrap().rows_affected(), 1);
    let r = a.c.bot_me(&agent.token).await;
    refused(r, StatusCode::FORBIDDEN, "app_disabled").await;
}

// ---- What it can't do ----

/// Stands for any id in a route.
const NO_ID: &str = "01900000-0000-7000-8000-00000000000a";

/// What the function that begins with `begins` says in `source`.
fn body<'a>(source: &'a str, begins: &str) -> &'a str {
    let from = source.find(begins).expect("the function");
    let source = &source[from..];
    &source[..source.find("\n}\n").expect("its end")]
}

/// The routes of the bot API, as the source says them, those of routers merged into it too.
fn bot_routes() -> Vec<(Method, String)> {
    // Windows checks the files out with its own line ends.
    let app = include_str!("../src/app.rs").replace("\r\n", "\n");
    let agents = include_str!("../src/apps/agents/http.rs").replace("\r\n", "\n");
    let app = body(&app, "fn bot_api(");
    let merged = app.split(".merge(").skip(1);
    let merged: Vec<&str> = merged.filter_map(|m| m.split(')').next()).collect();
    assert_eq!(merged, ["agents"], "read the routes of a new one here too");
    let uploads = body(&agents, "fn bot_uploads(");
    let agents = body(&agents, "fn bot_routes(");
    for of_agents in [agents, uploads] {
        assert!(
            !of_agents.contains(".merge("),
            "nor may one be hidden in that"
        );
    }
    let mut found = Vec::new();
    for route in [app, agents, uploads]
        .iter()
        .flat_map(|s| s.split(".route(").skip(1))
    {
        let mut quoted = route.split('"');
        let path = quoted.nth(1).expect("a path");
        let path = path.split('/').map(|part| match part {
            "{id}" | "{message_id}" => NO_ID,
            part if part.starts_with('{') => "x",
            part => part,
        });
        let path = path.collect::<Vec<_>>().join("/");
        for (word, method) in [
            ("get(", Method::GET),
            ("post(", Method::POST),
            ("put(", Method::PUT),
            ("patch(", Method::PATCH),
            ("delete(", Method::DELETE),
        ] {
            if route.contains(word) {
                found.push((method, path.clone()));
            }
        }
    }
    found
}

/// A new route on the bot API refuses agents until its handler says otherwise.
#[sqlx::test]
async fn an_agent_reaches_no_other_bot_route(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let routes = bot_routes();
    // Exactly: one that isn't found here isn't asked for below either.
    assert_eq!(routes.len(), 45, "{routes:#?}");
    let mut let_through = Vec::new();
    for (method, path) in routes {
        // Its own request, or it's turned away before anybody asks who it is.
        let upgrades = path.ends_with("/gateway") || path.ends_with("/games");
        // That one takes its token from it: below, as the last.
        if upgrades || path.ends_with("/token") {
            continue;
        }
        let r = a
            .ask(method.clone(), &agent.token, &path, Some(json!({})))
            .await;
        if r.status() != StatusCode::FORBIDDEN || error_code(r).await != "forbidden" {
            let path = path.replace(NO_ID, "{id}").replace("/v1/bot/", "");
            let_through.push(format!("{method} {path}"));
        }
    }
    assert_eq!(
        let_through,
        [
            "GET me",
            "POST channels/{id}/typing",
            "GET channels/{id}/messages",
            "POST channels/{id}/messages",
            "PATCH channels/{id}/messages/{id}",
            "GET docs",
            "POST docs",
            "PUT offer",
            "PUT stop",
            "GET docs/{id}",
            "GET docs/{id}/readers",
            "GET channels/{id}/readers",
            "POST channels/{id}/tabs",
            "PUT channels/{id}/tabs/x",
            "POST channels/{id}/tabs/x/end",
            "PUT channels/{id}/doing/x",
            "DELETE channels/{id}/doing/x",
            "POST docs/{id}/edits",
            "POST docs/{id}/pictures",
        ]
    );
    let games = a.c.url("/v1/bot/games").replace("http", "ws");
    let mut games =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(games)
            .unwrap();
    let bearer = format!("Bearer {}", agent.token).parse().unwrap();
    games.headers_mut().insert("authorization", bearer);
    match tokio_tungstenite::connect_async(games).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => assert_eq!(r.status(), 403),
        other => panic!("{other:?}"),
    }
    let r = a.c.delete(&agent.token, "/v1/bot/token").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = a.c.bot_me(&agent.token).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

/// How the message about its work stays one: it changes its own, where it is, and nothing else.
#[sqlx::test]
async fn an_agent_changes_only_its_own_messages(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let other = a.linked(&a.bob, "Codex").await;
    let (here, private) = (a.c.s.a_general, a.c.s.a_private);
    let working = a.posted(&agent, here, "Working").await;
    let alices = a.c.said(&a.alice, here, "mine").await;

    let changed: BotMessageDto = ok(a.change_message(&agent, here, working, "Done").await).await;
    assert_eq!((changed.id, &*changed.body), (working, "Done"));
    assert!(changed.edited_at.is_some(), "people see that it changed");

    let forbidden = StatusCode::FORBIDDEN;
    let r = a.change_message(&agent, here, alices, "hijacked").await;
    refused(r, forbidden, "forbidden").await;
    let r = a.change_message(&other, here, working, "hijacked").await;
    refused(r, forbidden, "forbidden").await;
    // Nor through another channel, or one that it isn't in.
    let new = json!({ "name": "elsewhere", "kind": "public" });
    let path = format!("/v1/workspaces/{}/channels", a.ws());
    let new: CreateChannelResponse = ok(a.c.post_json(&a.alice, &path, &new).await).await;
    let elsewhere = new.channel.id;
    let r = a.change_message(&agent, elsewhere, working, "x").await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    let r = a.change_message(&agent, private, working, "x").await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    // It's no way around how long a message may be.
    let long = "a".repeat(MAX_BODY_CHARS + 1);
    let r = a.change_message(&agent, here, working, &long).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    // And what it said can't be taken away.
    let path = format!("/v1/bot/channels/{here}/messages/{working}");
    let r = a.ask(Method::DELETE, &agent.token, &path, None).await;
    refused(r, forbidden, "forbidden").await;
    let texts: Vec<String> = sqlx::query_scalar("SELECT body FROM messages ORDER BY id")
        .fetch_all(&a.c.pool)
        .await
        .unwrap();
    assert_eq!(texts, ["Done", "mine"]);
}

/// A change takes what a message takes, so it's no way around the limits, nor the right to write.
#[sqlx::test]
async fn an_agents_change_takes_what_its_message_takes(pool: PgPool) {
    let mut few = config();
    few.bot_limits.writes_per_minute = 4;
    let a = Agents::with(pool, few).await;
    let here = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Claude").await;
    let id = a.posted(&agent, here, "Working").await;
    for text in ["Reads", "Runs"] {
        let _: BotMessageDto = ok(a.change_message(&agent, here, id, text).await).await;
    }
    let scopes = "UPDATE app_versions SET scopes = $1";
    let only = |scopes: &[&str]| scopes.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let without = sqlx::query(scopes).bind(only(&["messages:read"]));
    assert!(without.execute(&a.c.pool).await.unwrap().rows_affected() > 0);
    let r = a.change_message(&agent, here, id, "Done").await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    let with = sqlx::query(scopes).bind(only(&["messages:read", "messages:write"]));
    with.execute(&a.c.pool).await.unwrap();
    let r = a.change_message(&agent, here, id, "Done").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// People see that it's at work, as they do of each other, and only where it may write.
#[sqlx::test]
async fn an_agent_is_shown_typing(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let (here, private) = (a.c.s.a_general, a.c.s.a_private);
    let mut alices = a.c.gateway_with(&a.alice, &["typing.v1"]).await;
    let typing = |token: String, channel: ChannelId| {
        let path = format!("/v1/bot/channels/{channel}/typing");
        let a = &a;
        async move { a.ask(Method::POST, &token, &path, None).await }
    };
    let r = typing(agent.token.clone(), here).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let who = support::next_matching(&mut alices, "typing.started", |f| match f {
        ServerFrame::TypingStarted {
            channel_id,
            user_id,
        } => Some((channel_id, user_id)),
        _ => None,
    });
    assert_eq!(who.await, (here, agent.bot()));

    let r = typing(agent.token.clone(), private).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    // Whoever may not write there isn't at work on an answer either.
    let sql = "UPDATE app_versions SET scopes = '{messages:read}'";
    sqlx::query(sql).execute(&a.c.pool).await.unwrap();
    let r = typing(agent.token.clone(), here).await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
}

/// It changes a message every few seconds, so a name that turns up in it calls nobody. When it's
/// posted a name does, as in anybody's.
#[sqlx::test]
async fn what_an_agent_changes_notifies_nobody(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let here = a.c.s.a_general;
    let called = async || -> Vec<String> {
        let sql = "SELECT u.username::text FROM inbox_items i JOIN users u ON u.id = i.user_id";
        sqlx::query_scalar(sql).fetch_all(&a.c.pool).await.unwrap()
    };
    let quiet = a.posted(&agent, here, "Working").await;
    for text in ["Working for @alice", "Working", "For @alice and @bob"] {
        let _: BotMessageDto = ok(a.change_message(&agent, here, quiet, text).await).await;
        assert!(called().await.is_empty(), "{text}");
    }
    let loud = a.posted(&agent, here, "@alice look").await;
    assert_eq!(called().await, ["alice"]);
    let r = a
        .change_message(&agent, here, loud, "@alice look, it's done")
        .await;
    let _: BotMessageDto = ok(r).await;
    assert_eq!(called().await, ["alice"]);
}

/// A person's routes don't know its token, so it can't make, change, move, close or delete a page
/// it reads, nor let anybody in.
#[sqlx::test]
async fn an_agent_can_do_none_of_these(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let page = a.c.page(&a.alice, ws, "Plan", None).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.let_in(&a.bob, &agent, page).await;
    let (put, post, delete) = (Method::PUT, Method::POST, Method::DELETE);
    let (doc, bot) = (format!("/v1/docs/{page}"), agent.bot());
    for (method, path, body) in [
        (
            &put,
            doc.clone(),
            json!({ "title": "x", "text": "", "version": 1 }),
        ),
        (&put, format!("{doc}/place"), json!({ "parent": null })),
        (
            &put,
            format!("{doc}/access"),
            json!({ "from": 1, "everyone": true }),
        ),
        (&delete, format!("{doc}?inside=0"), json!({})),
        (
            &post,
            format!("/v1/workspaces/{ws}/docs"),
            json!({ "title": "x", "text": "" }),
        ),
        (
            &post,
            format!("/v1/workspaces/{ws}/agents"),
            json!({ "name": "x", "scopes": [] }),
        ),
        (
            &put,
            format!("/v1/agents/{bot}/places"),
            json!({ "doc_id": page, "may": "read" }),
        ),
        (&post, format!("/v1/workspaces/{ws}/invites"), json!({})),
        (
            &post,
            "/v1/dms".to_owned(),
            json!({ "user_ids": [a.c.s.alice] }),
        ),
    ] {
        let r = a.ask(method.clone(), &agent.token, &path, Some(body)).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert_eq!(a.pages(&agent, &[page]).await, ["Plan"]);
}

/// Docs on the bot API are for agents: any other bot finds nothing there, whatever it asked for,
/// and none can ask for more.
/// It can't have the scope (ADR-0016's amendment of 2026-12-28).
#[sqlx::test]
async fn an_agent_isnt_told_that_bots_may_ask_for_a_yes(pool: PgPool) {
    let asks = true;
    let a = Agents::with(pool, Config { asks, ..config() }).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let bot =
        a.c.bot_app(&a.alice, "example.board", &["messages:read"], "");
    for (token, is_told) in [(&agent.token, false), (&bot.await.token, true)] {
        let me: Value = ok(a.c.bot_me(token).await).await;
        let features = me["features"].as_array().unwrap();
        assert_eq!(features.contains(&json!("asks.v1")), is_told);
    }
}

#[sqlx::test]
async fn other_bots_have_no_docs(pool: PgPool) {
    let a = Agents::new(pool).await;
    let page = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let four = [
        "commands",
        "members:read",
        "messages:read",
        "messages:write",
    ];
    let bot = a.c.bot_app(&a.alice, "com.example.bot", &four, "").await;
    let me: Value = ok(a.c.bot_me(&bot.token).await).await;
    assert!(me.get("owner").is_none(), "nobody's agent: {me}");
    for path in ["/v1/bot/docs".to_owned(), format!("/v1/bot/docs/{page}")] {
        let r = a.c.get(&bot.token, &path).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
    }
    let id = Uuid::now_v7();
    let change = json!({ "request_id": id, "changes": [{ "append": { "text": "x" } }] });
    let new = json!({ "request_id": id, "parent": page, "title": "x" });
    let writes = [
        (format!("/v1/bot/docs/{page}/edits"), change),
        ("/v1/bot/docs".to_owned(), new),
        (format!("/v1/bot/docs/{page}/pictures"), Value::Null),
    ];
    for (path, body) in &writes {
        let r = a.c.post_json(&bot.token, path, body).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
    }
    for scope in ["docs:read", "docs:write"] {
        let toml = app_support::manifest_for("com.example.docs", "1.0.0", &[scope], "");
        let r = a.c.register(&a.alice, &toml).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    // An agent without the right isn't told of docs either.
    let body = json!({ "name": "Mute", "scopes": ["messages:write"] });
    let made: MadeAgentResponse = ok(a.make(&a.bob, body).await).await;
    let traded: TradeCodeResponse = ok(a.trade(&made.link.code).await).await;
    let r = a.c.get(&traded.token, "/v1/bot/docs").await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    // Nor does one that only reads write anything.
    let body = json!({ "name": "Reader", "scopes": ["docs:read"] });
    let made: MadeAgentResponse = ok(a.make(&a.bob, body).await).await;
    let traded: TradeCodeResponse = ok(a.trade(&made.link.code).await).await;
    for (path, body) in &writes {
        let r = a.c.post_json(&traded.token, path, body).await;
        refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    }
}
