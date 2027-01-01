//! What agents do right now, from the client (`agents.doing.v1`), against the real server and with an
//! agent that says it: heard and over, as a newer one says it, without the connection, and from a
//! server that doesn't have it.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, back_online, cut_off, eventually, http, proxy::FaultProxy, server_config};
use yapp_client_core::{AgentDoing, ClientEvent, ClientHandle};
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::agent_doing::AgentDoingKind;
use yapp_protocol::agents::MakeAgentRequest;
use yapp_protocol::version::AGENTS_DOING;
use yapp_server::app::Config;

const T: Duration = support::PATIENCE;

fn config() -> Config {
    Config {
        mcp: true,
        agent_doing_told_every: Duration::ZERO,
        ..server_config()
    }
}

/// Alice's agent, with an order of hers in #general.
struct Agent {
    at: String,
    token: String,
    bot: UserId,
    general: ChannelId,
    order: MessageId,
}

impl Agent {
    async fn of(env: &Env, alice: &ClientHandle) -> Agent {
        let (ws, general) = (env.s.ws_a, env.s.a_general);
        alice.set_workspace_ai_tools(ws, true).await.unwrap();
        let skipper = MakeAgentRequest {
            name: "Skipper".into(),
            computer_label: None,
            scopes: vec!["messages:read".into(), "messages:write".into()],
            password: support::PW.into(),
            code: None,
        };
        let made = alice.make_agent(ws, skipper).await.unwrap();
        let code = json!({ "code": made.link.code, "computer": "ATTIC" });
        let linked = http().post(format!("http://{}/v1/app-links", env.addr));
        let linked = linked.json(&code).send().await.unwrap();
        let linked: Value = linked.json().await.unwrap();
        let token = linked["token"].as_str().unwrap().to_owned();
        let mut agent = Agent {
            at: format!("http://{}", env.addr),
            token,
            bot: made.agent.bot.id,
            general,
            order: MessageId::new(),
        };
        agent.order = agent.order_from(alice).await;
        agent
    }

    async fn order_from(&self, alice: &ClientHandle) -> MessageId {
        // Found again by its words.
        let text = format!("@skipper a dark theme {}", MessageId::new());
        alice.send_message(self.general, &text).await.unwrap();
        let sent = || {
            let shown = alice.open_channel(self.general).unwrap();
            let shown = shown.rows(0..shown.len()).unwrap();
            shown.iter().find(|m| m.body == text).and_then(|m| m.id)
        };
        assert!(eventually(T, || async { sent().is_some() }).await);
        sent().unwrap()
    }

    async fn does(&self, order: MessageId, said: Value) {
        let status = self.ask(Method::PUT, order, Some(&said)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    }

    async fn is_over(&self, order: MessageId) {
        let status = self.ask(Method::DELETE, order, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    async fn ask(&self, method: Method, order: MessageId, said: Option<&Value>) -> StatusCode {
        let path = format!("{}/v1/bot/channels/{}/doing/{order}", self.at, self.general);
        let ask = http().request(method, path).bearer_auth(&self.token);
        let ask = match said {
            Some(said) => ask.json(said),
            None => ask,
        };
        ask.send().await.unwrap().status()
    }

    fn seen_by(&self, c: &ClientHandle) -> Vec<AgentDoing> {
        c.agent_doing(self.general, self.bot)
    }

    /// Whether `c` comes to see exactly these of its jobs.
    async fn shows(&self, c: &ClientHandle, jobs: &[(MessageId, AgentDoingKind)]) -> bool {
        let same = || async {
            let seen = self.seen_by(c);
            let seen: Vec<_> = seen.iter().map(|d| (d.order, d.kind)).collect();
            seen == jobs
        };
        eventually(T, same).await
    }
}

async fn two(env: &Env) -> (ClientHandle, ClientHandle) {
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    (alice, bob)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn others_see_what_it_does_for_each_job(pool: PgPool) {
    let env = Env::with_config(pool, config()).await;
    let (alice, bob) = two(&env).await;
    assert!(bob.server_has_agent_doing());
    let agent = Agent::of(&env, &alice).await;
    let first = agent.order;
    let mut events = bob.events();
    assert!(agent.seen_by(&bob).is_empty());

    agent.does(first, json!({ "kind": "reading" })).await;
    assert!(agent.shows(&bob, &[(first, AgentDoingKind::Reading)]).await);
    let second = agent.order_from(&alice).await;
    let helpers = json!({ "kind": "helpers", "helpers": 3 });
    agent.does(second, helpers).await;
    let both = [
        (first, AgentDoingKind::Reading),
        (second, AgentDoingKind::Helpers),
    ];
    assert!(agent.shows(&bob, &both).await);
    let seen = agent.seen_by(&bob);
    assert_eq!((seen[0].helpers, seen[1].helpers), (None, Some(3)));
    assert!(seen[0].since <= seen[1].since);
    // Not in another channel, and it's nobody else who does it.
    assert!(bob.agent_doing(env.s.a_private, agent.bot).is_empty());
    assert!(bob.agent_doing(agent.general, alice.user_id()).is_empty());

    agent.is_over(first).await;
    agent.is_over(second).await;
    assert!(agent.shows(&bob, &[]).await);
    let mut told = 0;
    while let Ok(event) = events.try_recv() {
        if let ClientEvent::AgentDoingChanged { channel_id } = event {
            assert_eq!(channel_id, agent.general);
            told += 1;
        }
    }
    assert_eq!(told, 4, "once for each change");
}

/// An agent newer than the server, and a server newer than this app.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_kind_nobody_knows_yet_is_work(pool: PgPool) {
    let env = Env::with_config(pool, config()).await;
    let (alice, bob) = two(&env).await;
    let agent = Agent::of(&env, &alice).await;
    let order = agent.order;
    let working = [(order, AgentDoingKind::Working)];
    agent.does(order, json!({ "kind": "reviewing" })).await;
    assert!(agent.shows(&bob, &working).await);
    agent.does(order, json!({ "kind": "reading" })).await;
    assert!(agent.shows(&bob, &[(order, AgentDoingKind::Reading)]).await);
    let frame = json!({ "t": "agent.doing", "d": {
        "channel_id": agent.general, "agent_id": agent.bot, "order": order,
        "doing": { "kind": "reviewing", "helpers": 3, "since": "2027-01-01T10:00:00Z", "mood": 1 },
    }});
    let sent = (env.hub).send_raw_to_user(bob.user_id(), &frame.to_string());
    assert_eq!(sent.delivered, 1);
    assert!(agent.shows(&bob, &working).await);
    assert_eq!(agent.seen_by(&bob)[0].helpers, None, "only with helpers");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_gone_with_the_connection_and_comes_back_with_it(pool: PgPool) {
    let env = Env::with_config(pool, config()).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, bob) = (
        env.client("alice").await,
        env.client_via(&proxy, "bob").await,
    );
    back_online(&[&alice, &bob]).await;
    let agent = Agent::of(&env, &alice).await;
    let reading = [(agent.order, AgentDoingKind::Reading)];
    agent.does(agent.order, json!({ "kind": "reading" })).await;
    assert!(agent.shows(&bob, &reading).await);
    let mut events = bob.events();
    cut_off(&proxy, &bob).await;
    assert!(agent.seen_by(&bob).is_empty(), "nobody knows by then");
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, ClientEvent::AgentDoingChanged { .. });
    }
    assert!(told, "the app is told to take it away");
    assert!(agent.shows(&alice, &reading).await, "hers went on");
    agent.does(agent.order, json!({ "kind": "reading" })).await;
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(agent.shows(&bob, &reading).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_blocked_agent_shows_nothing(pool: PgPool) {
    let env = Env::with_config(pool, config()).await;
    let (alice, bob) = two(&env).await;
    let agent = Agent::of(&env, &alice).await;
    let reading = [(agent.order, AgentDoingKind::Reading)];
    agent.does(agent.order, json!({ "kind": "reading" })).await;
    assert!(agent.shows(&bob, &reading).await);
    bob.block(agent.bot).await.unwrap();
    assert!(agent.shows(&bob, &[]).await);
    bob.unblock(agent.bot).await.unwrap();
    assert!(agent.shows(&bob, &reading).await);
}

/// The server names only what both have, so this is what an older one says.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_older_server_says_nothing_of_it(pool: PgPool) {
    let env = Env::with_config(pool, config()).await;
    let mut older = env.config(env.origin(), "bob");
    older.features.retain(|f| *f != AGENTS_DOING);
    let bob = ClientHandle::login(older, "bob", support::PW, None);
    let (alice, bob) = (env.client("alice").await, bob.await.unwrap());
    back_online(&[&alice, &bob]).await;
    assert!(!bob.server_has_agent_doing());
    let agent = Agent::of(&env, &alice).await;
    agent.does(agent.order, json!({ "kind": "reading" })).await;
    let reading = [(agent.order, AgentDoingKind::Reading)];
    assert!(agent.shows(&alice, &reading).await);
    // What's sent to both after it has come, so it would have.
    let after = agent.order_from(&alice).await;
    let came = eventually(T, || async { bob.message(after).unwrap().is_some() });
    assert!(came.await);
    assert!(agent.seen_by(&bob).is_empty());
}
