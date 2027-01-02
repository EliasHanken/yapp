//! What kind of work an agent does right now (`agents.doing.v1`, ADR-0022, 17, threat T217): who hears
//! it and who never does, everything that ends it, whose word is taken, and how often it's told.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use futures_util::StreamExt;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ws, comes_true, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingKind, MOST_HELPERS, MOST_JOBS};
use yapp_protocol::agent_tabs::TabAgentDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::version::FEATURES;
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;
use yapp_server::testing::{add_channel_member, insert_channel};

const DOING: &str = "agents.doing.v1";
/// How long nothing has to come before nothing more does.
const QUIET: Duration = Duration::from_millis(400);

const NOT_THERE: (StatusCode, &str) = (StatusCode::NOT_FOUND, "not_found");
const NOT_NOW: (StatusCode, &str) = (StatusCode::CONFLICT, "conflict");
const WRONG: (StatusCode, &str) = (StatusCode::BAD_REQUEST, "invalid_request");

/// What was heard of one job: what's done for it, or nothing any more.
type Heard = (MessageId, Option<AgentDoingKind>);

/// Each word is told at once, and as often as a test likes.
fn quick() -> Config {
    let config = config();
    Config {
        bot_limits: Budget {
            doings_per_minute: 10_000,
            panel_requests_per_minute: 10_000,
            panel_changes_per_minute: 10_000,
            panel_change_every: Duration::ZERO,
            ..config.bot_limits
        },
        agent_doing_told_every: Duration::ZERO,
        ..config
    }
}

impl Agents {
    /// A message of `person`'s to the agents here.
    async fn order(&self, person: &str, channel: ChannelId) -> MessageId {
        let to_them = json!({ "body": "@skipper @forge a dark theme" });
        self.says(person, channel, to_them).await
    }

    async fn says(&self, person: &str, channel: ChannelId, mut body: Value) -> MessageId {
        body["client_message_id"] = json!(ClientMessageId::new());
        let path = format!("/v1/channels/{channel}/messages");
        let ask = self.c.http.post(self.c.url(&path)).bearer_auth(person);
        let ask = ask.header("yapp-features", FEATURES.join(","));
        let r = ask.json(&body).send().await.unwrap();
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert!(status.is_success(), "{text}");
        let sent: Value = serde_json::from_str(&text).unwrap();
        serde_json::from_value(sent["id"].clone()).unwrap()
    }

    async fn say(
        &self,
        agent: &Linked,
        channel: ChannelId,
        order: MessageId,
        said: Value,
    ) -> Response {
        let path = format!("/v1/bot/channels/{channel}/doing/{order}");
        self.ask(Method::PUT, &agent.token, &path, Some(said)).await
    }

    async fn does(&self, agent: &Linked, channel: ChannelId, order: MessageId, kind: &str) {
        let r = self.say(agent, channel, order, json!({ "kind": kind }));
        let r = r.await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::NO_CONTENT, "{kind}: {text}");
    }

    async fn over(&self, agent: &Linked, channel: ChannelId, order: MessageId) -> Response {
        let path = format!("/v1/bot/channels/{channel}/doing/{order}");
        self.ask(Method::DELETE, &agent.token, &path, None).await
    }

    /// An app that knows everything, or everything but what agents do.
    async fn app(&self, token: &str, knows: bool) -> Ws {
        let features = FEATURES.iter().copied();
        let features: Vec<&str> = features.filter(|f| knows || *f != DOING).collect();
        self.c.gateway_with(token, &features).await
    }

    /// Alice changes something that's there only for apps that know of it.
    async fn changed(&self, method: Method, path: &str, body: Value) {
        self.changed_by(&self.alice, method, path, body).await;
    }

    /// `agent`, with the token of another computer. Bob's password is `password`.
    async fn linked_again(&self, agent: &Linked, password: &str) -> Linked {
        let code = self.code_for(&self.bob, agent.bot(), password).await;
        let code: Value = ok(code).await;
        let traded = self.trade(code["code"].as_str().unwrap()).await;
        let traded: Value = ok(traded).await;
        Linked {
            token: traded["token"].as_str().unwrap().to_owned(),
            dto: agent.dto.clone(),
        }
    }

    async fn changed_by(&self, person: &str, method: Method, path: &str, body: Value) {
        let ask = self.c.http.request(method, self.c.url(path));
        let ask = ask.bearer_auth(person);
        let ask = ask.header("yapp-features", FEATURES.join(","));
        let r = ask.json(&body).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    }

    fn held(&self) -> usize {
        let hub = &self.c.srv.state().hub;
        hub.agents_doing_in(self.c.s.a_general).len()
            + hub.agents_doing_in(self.c.s.a_private).len()
    }
}

/// An agent of bob's, with an order of his in #general that it reads files for.
struct AtWork {
    a: Agents,
    agent: Linked,
    general: ChannelId,
    order: MessageId,
}

impl AtWork {
    async fn new(pool: PgPool) -> AtWork {
        AtWork::with(pool, quick()).await
    }

    async fn with(pool: PgPool, config: Config) -> AtWork {
        let a = Agents::with(pool, config).await;
        let agent = a.linked(&a.bob, "Skipper").await;
        let general = a.c.s.a_general;
        let order = a.order(&a.bob, general).await;
        a.does(&agent, general, order, "reading").await;
        AtWork {
            a,
            agent,
            general,
            order,
        }
    }

    /// It's reading again, and `app` heard.
    async fn goes_on(&self, app: &mut Ws) {
        self.a
            .does(&self.agent, self.general, self.order, "reading")
            .await;
        hears(app, &[(self.order, Some(AgentDoingKind::Reading))]).await;
    }
}

/// Every text that comes until nothing has for a while.
async fn texts(ws: &mut Ws) -> Vec<String> {
    let mut texts = Vec::new();
    loop {
        match tokio::time::timeout(QUIET, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => texts.push(t.to_string()),
            Ok(Some(Ok(_))) => {}
            _ => return texts,
        }
    }
}

async fn frames(ws: &mut Ws) -> Vec<AgentDoing> {
    let texts = texts(ws).await;
    let frames = texts.iter().filter_map(|t| ServerFrame::decode(t).unwrap());
    let doing = frames.filter_map(|frame| match frame {
        ServerFrame::AgentDoing(now) => Some(now),
        _ => None,
    });
    doing.collect()
}

async fn heard(ws: &mut Ws) -> Vec<Heard> {
    let frames = frames(ws).await.into_iter();
    frames
        .map(|now| (now.order, now.doing.map(|d| d.kind)))
        .collect()
}

/// These come, in that order, and no more.
async fn hears(ws: &mut Ws, expected: &[Heard]) {
    for (n, expected) in expected.iter().enumerate() {
        let now = next(ws).await;
        let heard = (now.order, now.doing.map(|d| d.kind));
        assert_eq!(heard, *expected, "word {n}");
    }
    let more = heard(ws).await;
    assert!(more.is_empty(), "no more than that: {more:?}");
}

/// The next word about a job. It doesn't wait for quiet.
async fn next(ws: &mut Ws) -> AgentDoing {
    next_matching(ws, "agent.doing", |frame| match frame {
        ServerFrame::AgentDoing(now) => Some(now),
        _ => None,
    })
    .await
}

async fn is(r: Response, (status, code): (StatusCode, &str)) {
    refused(r, status, code).await;
}

// ---- Who hears it ----

#[sqlx::test]
async fn who_reads_the_channel_hears_it_and_nobody_else(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.alice, "Skipper").await;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    let carol = a.c.login("carol").await;
    let order = a.order(&a.alice, private).await;
    let mut alices = a.app(&a.alice, true).await;
    let mut outside = a.app(&cy, true).await;
    let mut elsewhere = a.app(&carol, true).await;
    let mut older = a.app(&a.alice, false).await;
    for ws in [&mut alices, &mut outside, &mut elsewhere, &mut older] {
        texts(ws).await;
    }

    a.does(&agent, private, order, "reading").await;
    let now = next(&mut alices).await;
    assert_eq!((now.channel_id, now.agent_id), (private, agent.bot()));
    assert_eq!(now.order, order);
    let reading = now.doing.unwrap();
    assert_eq!(
        (reading.kind, reading.helpers),
        (AgentDoingKind::Reading, None)
    );
    // The same again is only for the server.
    a.does(&agent, private, order, "reading").await;
    hears(&mut alices, &[]).await;
    a.does(&agent, private, order, "waiting_for_yes").await;
    let waits = Some(AgentDoingKind::WaitingForYes);
    hears(&mut alices, &[(order, waits)]).await;
    // A device that connects is told how it is, and since when.
    let later = frames(&mut a.app(&a.alice, true).await).await;
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].doing.unwrap().kind, AgentDoingKind::WaitingForYes);
    assert!(later[0].doing.unwrap().since >= reading.since);
    let r = a.over(&agent, private, order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    hears(&mut alices, &[(order, None)]).await;
    hears(&mut a.app(&a.alice, true).await, &[]).await;

    a.does(&agent, private, order, "editing").await;
    let mut told = texts(&mut outside).await;
    told.extend(texts(&mut elsewhere).await);
    told.extend(texts(&mut older).await);
    told.extend(texts(&mut a.app(&cy, true).await).await);
    told.extend(texts(&mut a.app(&a.alice, false).await).await);
    for text in told {
        assert!(!text.contains("agent.doing"), "{text}");
        let skips = text.contains(&order.to_string()) && text.contains("doing");
        assert!(!skips, "{text}");
    }
}

/// Bob comes into a closed channel while an agent works there, and is taken out again.
#[sqlx::test]
async fn it_comes_and_goes_with_the_channel(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let private = a.c.s.a_private;
    let agent = a.linked(&a.alice, "Skipper").await;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    let (cy_id, cy) = a.c.joined("cy", a.ws(), "member").await;
    let order = a.order(&a.alice, private).await;
    a.does(&agent, private, order, "reading").await;
    let mut cys = a.app(&cy, true).await;
    hears(&mut cys, &[]).await;
    let mut alices = a.app(&a.alice, true).await;
    texts(&mut alices).await;

    let member = format!("/v1/channels/{private}/members/{cy_id}");
    a.changed(Method::PUT, &member, json!({})).await;
    let reading = Some(AgentDoingKind::Reading);
    hears(&mut cys, &[(order, reading)]).await;
    a.does(&agent, private, order, "editing").await;
    let editing = Some(AgentDoingKind::Editing);
    hears(&mut cys, &[(order, editing)]).await;

    // Kept out, it's over for cy, and nothing comes after. Let in again, it's there again.
    let ban = format!("/v1/channels/{private}/bans/{cy_id}");
    a.changed(Method::PUT, &ban, json!({ "minutes": 10 })).await;
    hears(&mut cys, &[(order, None)]).await;
    a.does(&agent, private, order, "running").await;
    hears(&mut cys, &[]).await;
    hears(&mut a.app(&cy, true).await, &[]).await;
    a.changed(Method::DELETE, &ban, json!({})).await;
    let running = Some(AgentDoingKind::Running);
    hears(&mut cys, &[(order, running)]).await;

    // Out for good: that closes the connections, and a new one hears nothing.
    a.changed(Method::DELETE, &member, json!({})).await;
    a.does(&agent, private, order, "thinking").await;
    assert!(heard(&mut cys).await.is_empty());
    hears(&mut a.app(&cy, true).await, &[]).await;
    // For alice it just went on.
    let thinking = Some(AgentDoingKind::Thinking);
    let all = [(order, editing), (order, running), (order, thinking)];
    hears(&mut alices, &all).await;
}

/// Older apps never see a reply that's only in a thread, so they don't hear of a job it began.
#[sqlx::test]
async fn a_job_from_a_thread_is_told_to_those_who_see_threads(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let reply = json!({ "body": "@skipper and a light one", "thread_root": w.order });
    let reply = w.a.says(&w.a.bob, w.general, reply).await;
    let mut knows = w.a.app(&w.a.alice, true).await;
    let mut without = w.a.c.gateway_with(&w.a.alice, &[DOING]).await;
    for ws in [&mut knows, &mut without] {
        let here = [(w.order, Some(AgentDoingKind::Reading))];
        hears(ws, &here).await;
    }
    w.a.does(&w.agent, w.general, reply, "editing").await;
    let editing = Some(AgentDoingKind::Editing);
    hears(&mut knows, &[(reply, editing)]).await;
    hears(&mut without, &[]).await;
    let mut without = w.a.c.gateway_with(&w.a.alice, &[DOING]).await;
    assert_eq!(heard(&mut without).await.len(), 1);
}

#[sqlx::test]
async fn two_jobs_in_a_channel_are_told_apart(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let second = w.a.order(&w.a.bob, w.general).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    w.a.does(&w.agent, w.general, second, "editing").await;
    let editing = Some(AgentDoingKind::Editing);
    hears(&mut app, &[(second, editing)]).await;
    let r = w.a.over(&w.agent, w.general, w.order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    hears(&mut app, &[(w.order, None)]).await;
    let mut later = w.a.app(&w.a.alice, true).await;
    hears(&mut later, &[(second, editing)]).await;
}

// ---- What's said ----

/// What people hear of one is the kind, whatever else an agent sent, or tried to.
#[sqlx::test]
async fn its_a_kind_and_nothing_else(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    let say = |said: Value| w.a.say(&w.agent, w.general, w.order, said);

    // One that the server doesn't know is work.
    let r = say(json!({ "kind": "opening ~/.ssh/id_ed25519" })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let told = texts(&mut app).await.concat();
    assert!(
        told.contains("\"working\"") && !told.contains("ssh"),
        "{told}"
    );

    for (said, helpers) in [(json!(3), Some(3)), (json!(4_000), Some(MOST_HELPERS))] {
        let r = say(json!({ "kind": "helpers", "helpers": said })).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let now = next(&mut app).await.doing.unwrap();
        assert_eq!((now.kind, now.helpers), (AgentDoingKind::Helpers, helpers));
    }
    let r = say(json!({ "kind": "reading", "helpers": 3 })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(next(&mut app).await.doing.unwrap().helpers, None);

    // Anything more is refused, and what was said before is over with it.
    let r = say(json!({ "kind": "editing", "file": "src/settings.js" })).await;
    is(r, WRONG).await;
    let told = texts(&mut app).await.concat();
    assert!(told.contains("agent.doing"), "it's over: {told}");
    assert!(
        !told.contains("settings.js") && !told.contains("editing"),
        "{told}"
    );
    assert_eq!(w.a.held(), 0);
}

/// Two more helpers aren't another kind of work.
#[sqlx::test]
async fn since_when_goes_by_the_kind(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    let reading = next(&mut app).await.doing.unwrap();
    let mut with = async |n: u32| {
        let said = json!({ "kind": "helpers", "helpers": n });
        let r = w.a.say(&w.agent, w.general, w.order, said).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        next(&mut app).await.doing.unwrap()
    };
    let (one, three) = (with(1).await, with(3).await);
    assert!(one.since > reading.since);
    assert_eq!(three.since, one.since);
}

// ---- Whose word is taken ----

#[sqlx::test]
async fn its_only_for_an_order_of_its_owners(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general) = (&w.a, w.general);
    let other = insert_channel(&a.c.pool, a.ws(), "other", "public").await;
    let not_theirs = a.order(&a.alice, general).await;
    let elsewhere = a.order(&a.bob, other).await;
    let deleted = a.order(&a.bob, general).await;
    let path = format!("/v1/channels/{general}/messages/{deleted}");
    a.changed(Method::DELETE, &path, json!({})).await;
    let to_nobody = json!({ "body": "Who wants lunch?" });
    let to_nobody = a.says(&a.bob, general, to_nobody).await;
    let old = a.order(&a.bob, general).await;
    let passed_on = a.order(&a.bob, general).await;
    for (sql, id) in [
        (
            "UPDATE messages SET created_at = now() - interval '8 days' WHERE id = $1",
            old,
        ),
        (
            "UPDATE messages SET forwarded = '{\"from\": {}}' WHERE id = $1",
            passed_on,
        ),
    ] {
        let done = sqlx::query(sql).bind(id.as_uuid()).execute(&a.c.pool);
        assert_eq!(done.await.unwrap().rows_affected(), 1);
    }
    let reading = json!({ "kind": "reading" });
    for order in [
        not_theirs,
        elsewhere,
        deleted,
        to_nobody,
        old,
        passed_on,
        MessageId::new(),
    ] {
        is(
            a.say(&w.agent, general, order, reading.clone()).await,
            NOT_THERE,
        )
        .await;
    }
    // Nor where it isn't, under an order that's real.
    let private = a.c.s.a_private;
    is(a.say(&w.agent, private, w.order, reading).await, NOT_THERE).await;
    assert_eq!(a.held(), 1, "the one that is");
}

/// Another agent, an app's bot, and a person.
#[sqlx::test]
async fn nobody_else_says_what_an_agent_does(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general) = (&w.a, w.general);
    let other = a.linked(&a.alice, "Forge").await;
    let bot = a.c.bot_app(
        &a.alice,
        "example.board",
        &["messages:write", "messages:read"],
        "",
    );
    let bot = Linked {
        token: bot.await.token,
        dto: w.agent.dto.clone(),
    };
    let editing = json!({ "kind": "editing" });
    for who in [&other, &bot] {
        is(
            a.say(who, general, w.order, editing.clone()).await,
            NOT_THERE,
        )
        .await;
    }
    is(a.over(&bot, general, w.order).await, NOT_THERE).await;
    // It ends what's its own, which is nothing.
    let r = a.over(&other, general, w.order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let person = Linked {
        token: a.bob.clone(),
        dto: w.agent.dto.clone(),
    };
    let r = a.say(&person, general, w.order, editing).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let mut app = a.app(&a.alice, true).await;
    let reading = Some(AgentDoingKind::Reading);
    hears(&mut app, &[(w.order, reading)]).await;

    let me: Value = ok(a.c.bot_me(&w.agent.token).await).await;
    assert!(me["features"].as_array().unwrap().contains(&json!(DOING)));
    let me: Value = ok(a.c.bot_me(&bot.token).await).await;
    assert!(!me["features"].as_array().unwrap().contains(&json!(DOING)));
}

// ---- When it's over ----

/// It needs no bot gateway: an agent that has one may open and lose it, and nothing changes.
#[sqlx::test]
async fn a_gateway_makes_no_difference(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    hears(&mut app, &[(w.order, Some(AgentDoingKind::Reading))]).await;
    let gateway = bot_ws::gateway(&w.a.c, &w.agent.token).await;
    let mut second = bot_ws::gateway(&w.a.c, &w.agent.token).await;
    drop(gateway);
    second.close(None).await.unwrap();
    hears(&mut app, &[]).await;
    assert_eq!(w.a.held(), 1);
}

/// It's over after its time, and not before when it's said again.
#[sqlx::test]
async fn it_ends_when_nobody_says_it_again(pool: PgPool) {
    let config = Config {
        agent_doing_holds: Duration::from_secs(2),
        ..quick()
    };
    let w = AtWork::with(pool, config).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    let began = next(&mut app).await.doing.unwrap();
    let second = w.a.order(&w.a.bob, w.general).await;
    w.a.does(&w.agent, w.general, second, "editing").await;
    assert_eq!(next(&mut app).await.order, second);
    let hub = w.a.c.srv.state().hub.clone();
    let gone = comes_true(async || {
        w.a.does(&w.agent, w.general, w.order, "reading").await;
        hub.agents_doing_in(w.general).len() == 1
    });
    assert!(gone.await, "the one that nobody says again");
    hears(&mut app, &[(second, None)]).await;
    w.a.does(&w.agent, w.general, w.order, "reading").await;
    let mut later = w.a.app(&w.a.alice, true).await;
    assert_eq!(next(&mut later).await.doing, Some(began));
    // Nothing is left of either in the end.
    assert!(comes_true(async || hub.agent_doing_count() == 0).await);
}

#[sqlx::test]
async fn it_ends_with_what_began_it(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    let path = format!("/v1/channels/{}/messages/{}", w.general, w.order);
    w.a.changed(Method::DELETE, &path, json!({})).await;
    hears(&mut app, &[(w.order, None)]).await;
    let reading = json!({ "kind": "reading" });
    is(
        w.a.say(&w.agent, w.general, w.order, reading).await,
        NOT_THERE,
    )
    .await;

    // The channel itself, which only the keeper of empty rooms deletes: what it says to the hub.
    let order = w.a.order(&w.a.bob, w.general).await;
    w.a.does(&w.agent, w.general, order, "reading").await;
    let reading = Some(AgentDoingKind::Reading);
    hears(&mut app, &[(order, reading)]).await;
    let state = w.a.c.srv.state();
    state.hub.channel_gone(w.general, &[w.a.c.s.alice]);
    hears(&mut app, &[(order, None)]).await;
}

/// An order that's changed after the job began, or gets old meanwhile, is still what began it.
#[sqlx::test]
async fn a_changed_order_goes_on(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let sql = "UPDATE messages SET body = 'a dark theme', \
               created_at = now() - interval '8 days' WHERE id = $1";
    let done = sqlx::query(sql).bind(w.order.as_uuid());
    done.execute(&w.a.c.pool).await.unwrap();
    w.a.does(&w.agent, w.general, w.order, "editing").await;
}

#[sqlx::test]
async fn it_ends_with_the_jobs_tab(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general) = (&w.a, w.general);
    let allow = format!(
        "/v1/channels/{general}/agent-tabs/{}",
        w.agent.dto.installation_id
    );
    let yes = Some(json!({ "allowed": true }));
    let now: TabAgentDto = ok(a.ask(Method::PUT, &a.alice, &allow, yes).await).await;
    assert!(now.allowed);
    let mut app = a.app(&a.alice, true).await;
    texts(&mut app).await;
    let tabs = format!("/v1/bot/channels/{general}/tabs");
    let page = |how: &str| json!({ "how": how });
    for how in ["done", "stopped by end"] {
        let order = a.order(&a.bob, general).await;
        let made = json!({ "order": order, "title": "Dark theme", "page": page("working") });
        let r = a.ask(Method::POST, &w.agent.token, &tabs, Some(made)).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{how}");
        a.does(&w.agent, general, order, "editing").await;
        let r = match how {
            "done" => {
                let path = format!("{tabs}/{order}");
                a.ask(Method::PUT, &w.agent.token, &path, Some(page("done")))
                    .await
            }
            _ => {
                let path = format!("{tabs}/{order}/end");
                let stopped = Some(page("stopped"));
                a.ask(Method::POST, &w.agent.token, &path, stopped).await
            }
        };
        assert!(
            r.status().is_success(),
            "{how}: {}",
            r.text().await.unwrap()
        );
        let editing = Some(AgentDoingKind::Editing);
        hears(&mut app, &[(order, editing), (order, None)]).await;
        let more = a.say(&w.agent, general, order, json!({ "kind": "editing" }));
        is(more.await, NOT_NOW).await;
    }
    assert_eq!(a.held(), 1, "the other job goes on");
}

/// Switched off, without its token, and removed. Each at once: the next poll is an hour away here.
#[sqlx::test]
async fn it_ends_when_the_agent_may_not_run(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, id) = (&w.a, w.agent.dto.installation_id);
    let mut app = a.app(&a.alice, true).await;
    texts(&mut app).await;
    let r = a.c.act(&a.alice, id, "disable").await;
    assert!(r.status().is_success(), "{}", r.status());
    hears(&mut app, &[(w.order, None)]).await;
    let r = a.c.act(&a.alice, id, "enable").await;
    assert!(r.status().is_success(), "{}", r.status());
    w.goes_on(&mut app).await;

    // The workspace's AI tools.
    let tools = format!("/v1/workspaces/{}/ai-tools", a.ws());
    a.changed(Method::PUT, &tools, json!({ "enabled": false }))
        .await;
    hears(&mut app, &[(w.order, None)]).await;
    let more = a.say(&w.agent, w.general, w.order, json!({ "kind": "editing" }));
    assert!(!more.await.status().is_success());
    a.changed(Method::PUT, &tools, json!({ "enabled": true }))
        .await;
    w.goes_on(&mut app).await;

    // Its owner's new password takes the token away.
    let new = "another-pw-456";
    let body = json!({ "current_password": support::PW, "new_password": new });
    a.changed_by(&a.bob, Method::POST, "/v1/account/password", body)
        .await;
    hears(&mut app, &[(w.order, None)]).await;
    let agent = a.linked_again(&w.agent, new).await;
    a.does(&agent, w.general, w.order, "reading").await;
    let reading = Some(AgentDoingKind::Reading);
    hears(&mut app, &[(w.order, reading)]).await;

    // Another computer is linked: the one before has lost the token.
    let agent = a.linked_again(&w.agent, new).await;
    hears(&mut app, &[(w.order, None)]).await;
    a.does(&agent, w.general, w.order, "editing").await;
    let editing = Some(AgentDoingKind::Editing);
    hears(&mut app, &[(w.order, editing)]).await;

    let path = format!("/v1/installations/{id}");
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success(), "{}", r.status());
    hears(&mut app, &[(w.order, None)]).await;
}

/// Its owner ends its token alone, in the list of what works without signing in.
#[sqlx::test]
async fn it_ends_with_the_agents_token(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, id) = (&w.a, w.agent.dto.installation_id);
    let mut app = a.app(&a.alice, true).await;
    texts(&mut app).await;
    let key = format!("/v1/account/keys/bots/{id}");
    a.changed_by(&a.bob, Method::DELETE, &key, json!({})).await;
    hears(&mut app, &[(w.order, None)]).await;
    assert_eq!(a.held(), 0);
    let more = a.say(&w.agent, w.general, w.order, json!({ "kind": "editing" }));
    assert_eq!(more.await.status(), StatusCode::UNAUTHORIZED);
}

/// The agent or its owner is kept out of the channel, or may not write there.
#[sqlx::test]
async fn it_ends_where_the_agent_may_not_be(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general, bot) = (&w.a, w.general, w.agent.bot());
    let mut app = a.app(&a.alice, true).await;
    texts(&mut app).await;
    for who in [bot, a.c.s.bob] {
        let bans = format!("/v1/channels/{general}/bans/{who}");
        a.changed(Method::PUT, &bans, json!({ "minutes": 10 }))
            .await;
        hears(&mut app, &[(w.order, None)]).await;
        let more = a.say(&w.agent, general, w.order, json!({ "kind": "editing" }));
        is(more.await, NOT_THERE).await;
        a.changed(Method::DELETE, &bans, json!({})).await;
        w.goes_on(&mut app).await;
    }

    let from = "SELECT access_version FROM channels WHERE id = $1";
    let from = sqlx::query_scalar::<_, i32>(from).bind(general.as_uuid());
    let from = from.fetch_one(&a.c.pool).await.unwrap();
    let path = format!("/v1/channels/{general}/access");
    let only_admins = json!([{ "what": "post", "roles": [] }]);
    let body = json!({ "from": from, "everyone": true, "limits": only_admins });
    a.changed(Method::PUT, &path, body).await;
    hears(&mut app, &[(w.order, None)]).await;
}

/// What lets a word be taken can't be gone by the time it's taken.
#[sqlx::test]
async fn no_word_lands_after_its_order_is_deleted(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general) = (&w.a, w.general);
    let row = "SELECT 1 FROM messages WHERE id = ANY($1) FOR UPDATE";
    let held = a.c.hold(row, &[w.order.as_uuid()]).await;
    let path = format!("/v1/channels/{general}/messages/{}", w.order);
    let (deleted, word) =
        a.c.one_behind_the_other(
            held,
            a.ask(Method::DELETE, &a.bob, &path, None),
            a.say(&w.agent, general, w.order, json!({ "kind": "editing" })),
        )
        .await;
    assert!(deleted.status().is_success());
    is(word, NOT_THERE).await;
    assert_eq!(a.held(), 0);
}

/// A limit that came without anybody looking at the agents, as in the moment between two words: the
/// next one is refused, and ends what the one before said.
#[sqlx::test]
async fn a_repeat_ends_what_may_not_be_said_any_more(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    hears(&mut app, &[(w.order, Some(AgentDoingKind::Reading))]).await;
    let sql = "UPDATE channels SET limited = '{post}' WHERE id = $1";
    let done = sqlx::query(sql).bind(w.general.as_uuid());
    assert_eq!(done.execute(&w.a.c.pool).await.unwrap().rows_affected(), 1);
    hears(&mut app, &[]).await;
    let again = json!({ "kind": "reading" });
    let r = w.a.say(&w.agent, w.general, w.order, again).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    hears(&mut app, &[(w.order, None)]).await;
    hears(&mut w.a.app(&w.a.alice, true).await, &[]).await;
}

/// The first word waits for the database, and `second` comes meanwhile: how both are answered.
async fn overtaken(w: &AtWork, second: impl Future<Output = Response>) -> [StatusCode; 2] {
    let c = &w.a.c;
    let row = "SELECT 1 FROM messages WHERE id = ANY($1) FOR UPDATE";
    let held = c.hold(row, &[w.order.as_uuid()]).await;
    let second = async {
        c.someone_waits().await;
        second.await
    };
    let let_go = async {
        c.someone_waits().await;
        // Long enough for the second to come, and to be done if it waits for nobody.
        tokio::time::sleep(QUIET).await;
        held.commit().await.unwrap();
    };
    let first = json!({ "kind": "editing" });
    let first = w.a.say(&w.agent, w.general, w.order, first);
    let (first, second, ()) = tokio::join!(first, second, let_go);
    [first.status(), second.status()]
}

const BOTH_TAKEN: [StatusCode; 2] = [StatusCode::NO_CONTENT; 2];

#[sqlx::test]
async fn of_two_words_at_once_the_later_one_stands(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    let running = json!({ "kind": "running" });
    let second = w.a.say(&w.agent, w.general, w.order, running);
    assert_eq!(overtaken(&w, second).await, BOTH_TAKEN);
    let editing = Some(AgentDoingKind::Editing);
    let running = Some(AgentDoingKind::Running);
    hears(&mut app, &[(w.order, editing), (w.order, running)]).await;
    let mut later = w.a.app(&w.a.alice, true).await;
    hears(&mut later, &[(w.order, running)]).await;
}

#[sqlx::test]
async fn no_word_lands_after_the_end(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    let end = w.a.over(&w.agent, w.general, w.order);
    assert_eq!(overtaken(&w, end).await, BOTH_TAKEN);
    let editing = Some(AgentDoingKind::Editing);
    hears(&mut app, &[(w.order, editing), (w.order, None)]).await;
    assert_eq!(w.a.held(), 0);
}

/// Many at once, over and over: everybody has the same in the end, and it's what stands.
#[sqlx::test]
async fn words_that_race_leave_everybody_with_the_same(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    for round in 0..10 {
        let say = |kind: &str| {
            w.a.say(&w.agent, w.general, w.order, json!({ "kind": kind }))
        };
        let (a, b, c, end) = tokio::join!(
            say("editing"),
            say("running"),
            say("searching"),
            w.a.over(&w.agent, w.general, w.order),
        );
        for r in [a, b, c, end] {
            assert_eq!(r.status(), StatusCode::NO_CONTENT, "round {round}");
        }
        let last = heard(&mut app).await.pop().and_then(|(_, kind)| kind);
        let stands = heard(&mut w.a.app(&w.a.alice, true).await).await;
        let stands = stands.first().and_then(|(_, kind)| *kind);
        assert_eq!(last, stands, "round {round}");
    }
}

// ---- How much, how often ----

#[sqlx::test]
async fn an_agent_has_only_so_many_jobs(pool: PgPool) {
    let w = AtWork::new(pool).await;
    let (a, general) = (&w.a, w.general);
    let other = insert_channel(&a.c.pool, a.ws(), "other", "public").await;
    for n in 1..MOST_JOBS {
        // Over all channels.
        let channel = if n % 2 == 0 { general } else { other };
        let order = a.order(&a.bob, channel).await;
        a.does(&w.agent, channel, order, "reading").await;
    }
    let one_more = a.order(&a.bob, general).await;
    let reading = json!({ "kind": "reading" });
    is(a.say(&w.agent, general, one_more, reading).await, NOT_NOW).await;
    a.does(&w.agent, general, w.order, "editing").await;
    let r = a.over(&w.agent, general, w.order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let taken = comes_true(async || {
        let r = a.say(&w.agent, general, one_more, json!({ "kind": "reading" }));
        r.await.status() == StatusCode::NO_CONTENT
    });
    assert!(taken.await, "once there's room");
}

/// Many at once: people hear the first and the newest, and what stands is the newest.
#[sqlx::test]
async fn a_quick_change_waits_and_the_newest_counts(pool: PgPool) {
    let config = Config {
        agent_doing_told_every: Duration::from_millis(1_500),
        ..quick()
    };
    let w = AtWork::with(pool, config).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    assert_eq!(next(&mut app).await.order, w.order);
    for kind in ["editing", "searching", "thinking", "running"] {
        w.a.does(&w.agent, w.general, w.order, kind).await;
    }
    // On a slow computer one of them may be told before.
    let mut before = 0;
    while next(&mut app).await.doing.unwrap().kind != AgentDoingKind::Running {
        before += 1;
    }
    assert!(before <= 1, "{before}");
    // That it's over doesn't wait.
    w.a.does(&w.agent, w.general, w.order, "editing").await;
    let r = w.a.over(&w.agent, w.general, w.order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let over = next(&mut app).await;
    assert_eq!((over.order, over.doing), (w.order, None));
    hears(&mut app, &[]).await;
}

/// Said too often, the newest word of a job under way still arrives. One that isn't has to wait.
#[sqlx::test]
async fn the_limit_loses_no_last_word(pool: PgPool) {
    let quick = quick();
    let config = Config {
        bot_limits: Budget {
            doings_per_minute: 2,
            ..quick.bot_limits
        },
        ..quick
    };
    let w = AtWork::with(pool, config).await;
    let mut app = w.a.app(&w.a.alice, true).await;
    texts(&mut app).await;
    for kind in ["editing", "searching", "thinking", "waiting_for_yes"] {
        w.a.does(&w.agent, w.general, w.order, kind).await;
    }
    let last = heard(&mut app).await.pop();
    assert_eq!(last, Some((w.order, Some(AgentDoingKind::WaitingForYes))));
    let second = w.a.order(&w.a.bob, w.general).await;
    let reading = json!({ "kind": "reading" });
    let r = w.a.say(&w.agent, w.general, second, reading).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let r = w.a.over(&w.agent, w.general, w.order).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT, "over is always taken");
    hears(&mut app, &[(w.order, None)]).await;
}
