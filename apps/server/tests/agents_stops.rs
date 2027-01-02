//! Stopping agents, all at once (`agents.stop.v1`, ADR-0022, 20, threat T221): who may, which doors
//! close on a program that ignores it, what the server says of one, and what came first.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::shared::agent_support;
use crate::shared::support;

use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_domain::{AgentStopId, ChannelId, ClientMessageId, MessageId, UserId};
use yapp_protocol::agent_stops::{
    AgentStopHow, BotStopDto, LAST_WORD_CHARS, MOST_LAST_WORDS, MyAgentDto, MyAgentsResponse,
};
use yapp_protocol::agents::AgentsResponse;
use yapp_protocol::bot::BotHistoryResponse;
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::TradeCodeResponse;
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

const STOP: &str = "agents.stop.v1";
const SHUT: (StatusCode, &str) = (StatusCode::FORBIDDEN, "agents_stopped");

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
        ..config
    }
}

/// Bob's agent in Alice's workspace. Its program reads #general, and knows of stops.
struct World {
    a: Agents,
    agent: Linked,
    general: ChannelId,
}

impl World {
    async fn new(pool: PgPool) -> World {
        let a = Agents::with(pool, quick()).await;
        let agent = a.linked(&a.bob, "Skipper").await;
        let general = a.c.s.a_general;
        World { a, agent, general }
    }

    async fn order(&self) -> MessageId {
        self.a.order(&self.a.bob, self.general).await
    }

    async fn stops_mine(&self, token: &str) -> Vec<MyAgentDto> {
        let r = self.a.ask(Method::POST, token, "/v1/agents/stop", None);
        let all: MyAgentsResponse = ok(r.await).await;
        all.agents
    }

    /// How Bob's one agent took his stop.
    async fn mine(&self) -> MyAgentDto {
        let all: MyAgentsResponse = ok(self.a.c.get(&self.a.bob, "/v1/agents/stop").await).await;
        let mut all = all.agents;
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    async fn stop_here(&self, token: &str) -> Response {
        let path = format!("/v1/workspaces/{}/agents/stop", self.a.ws());
        self.a.ask(Method::POST, token, &path, None).await
    }

    async fn stopped_here(&self) -> AgentStopId {
        let now: AgentsResponse = ok(self.stop_here(&self.a.alice).await).await;
        now.stopped.unwrap().stop
    }

    async fn go_on(&self, token: &str, stop: AgentStopId) -> Response {
        let path = format!("/v1/workspaces/{}/agents/go-on", self.a.ws());
        let body = json!({ "stop": stop });
        self.a.ask(Method::POST, token, &path, Some(body)).await
    }

    async fn all(&self, token: &str) -> AgentsResponse {
        let path = format!("/v1/workspaces/{}/agents", self.a.ws());
        ok(self.a.c.get(token, &path).await).await
    }

    async fn reads(&self, query: &str, knows: bool) -> Response {
        let path = format!("/v1/bot/channels/{}/messages?{query}", self.general);
        let ask = self.a.c.http.get(self.a.c.url(&path));
        let mut ask = ask.bearer_auth(&self.agent.token);
        if knows {
            ask = ask.header("yapp-features", STOP);
        }
        ask.send().await.unwrap()
    }

    /// What's new after `seq`, as its program asks every two seconds.
    async fn new_after(&self, seq: i64) -> BotHistoryResponse {
        let query = format!("after_seq={seq}&limit=50");
        ok(self.reads(&query, true).await).await
    }

    /// The stop that it gets, and with it no message.
    async fn is_told(&self) -> BotStopDto {
        let page = self.new_after(0).await;
        assert!(page.messages.is_empty() && !page.has_more, "{page:?}");
        page.stop.expect("a stop")
    }

    async fn hears(&self, seq: i64) -> Vec<MessageId> {
        let page = self.new_after(seq).await;
        assert_eq!(page.stop, None);
        page.messages.into_iter().map(|m| m.id).collect()
    }

    async fn answers(&self, stop: AgentStopId) -> StatusCode {
        self.says(stop, true).await
    }

    async fn says(&self, stop: AgentStopId, over: bool) -> StatusCode {
        let (path, body) = (format!("/v1/bot/stops/{stop}"), json!({ "over": over }));
        let token = &self.agent.token;
        let said = self.a.ask(Method::POST, token, &path, Some(body));
        said.await.status()
    }

    async fn posts(&self, text: &str) -> Response {
        let path = format!("/v1/bot/channels/{}/messages", self.general);
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let token = &self.agent.token;
        self.a.ask(Method::POST, token, &path, Some(body)).await
    }

    async fn posted(&self, text: &str) -> MessageId {
        let r = self.posts(text).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        let posted: Value = r.json().await.unwrap();
        serde_json::from_value(posted["id"].clone()).unwrap()
    }

    async fn changes(&self, message: MessageId, body: Value) -> Response {
        let path = format!("/v1/bot/channels/{}/messages/{message}", self.general);
        let token = &self.agent.token;
        self.a.ask(Method::PATCH, token, &path, Some(body)).await
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.a.c.pool).await.unwrap();
    }
}

fn is_shut(r: Response) -> impl Future<Output = ()> {
    refused(r, SHUT.0, SHUT.1)
}

// ---- An owner's stop ----

#[sqlx::test]
async fn only_its_owner_stops_an_agent_with_all_of_theirs(pool: PgPool) {
    let w = World::new(pool).await;
    // Alice owns the workspace, and none of the agents.
    assert!(w.stops_mine(&w.a.alice).await.is_empty());
    assert_eq!(w.mine().await.stop, None);
    assert_eq!(w.new_after(0).await.stop, None);

    let stopped = w.stops_mine(&w.a.bob).await;
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0].stop.as_ref().unwrap().how, AgentStopHow::Asked);
    let told = w.is_told().await;
    assert!(told.by_owner && !told.lasts);
    assert_eq!(told.by, None);
    // An agent can't press it, with its own token.
    let here = format!("/v1/workspaces/{}/agents/stop", w.a.ws());
    for path in ["/v1/agents/stop", &here] {
        let r = w.a.ask(Method::POST, &w.agent.token, path, None).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    // It's between the two of them: nobody else sees it, and it isn't in the log.
    let all = w.all(&w.a.alice).await;
    assert_eq!((all.stopped, &all.agents[0].stop), (None, &None));
    assert!(w.a.log(AuditAction::AgentsStopped).await.is_empty());
}

/// Also where they may not have agents any more: safety doesn't wait for a right.
#[sqlx::test]
async fn it_reaches_every_workspace_and_needs_no_right_there(pool: PgPool) {
    let w = World::new(pool).await;
    w.a.role(w.a.c.s.bob, "member").await;
    let stopped = w.stops_mine(&w.a.bob).await;
    assert!(stopped[0].stop.is_some());
    w.a.role(w.a.c.s.bob, "admin").await;
    w.is_told().await;
}

#[sqlx::test]
async fn what_was_ordered_before_it_is_never_handed_over_and_what_comes_after_is(pool: PgPool) {
    let w = World::new(pool).await;
    let before = w.order().await;
    assert_eq!(w.hears(0).await, [before]);
    w.stops_mine(&w.a.bob).await;
    // It's given before the program answered. It waits for that, and isn't lost.
    let after = w.order().await;
    let told = w.is_told().await;
    assert_eq!(told.up_to.get(), 1);
    // A program that says nothing gets no order at all, however it asks.
    for query in [
        "after_seq=1&limit=50",
        "limit=50",
        "limit=1",
        "before_seq=9&limit=5",
    ] {
        let page: BotHistoryResponse = ok(w.reads(query, true).await).await;
        assert!(page.messages.is_empty() && page.stop.is_some(), "{query}");
    }
    assert_eq!(w.answers(told.id).await, StatusCode::NO_CONTENT);
    // From wherever it reads on. It looks at an order once more before it begins, like this.
    assert_eq!(w.hears(0).await, [after]);
    let again: BotHistoryResponse = ok(w.reads("after_seq=0&limit=1", true).await).await;
    assert_eq!(again.messages[0].id, after);
}

#[sqlx::test]
async fn it_says_stopped_only_once_its_program_answered_that_very_stop(pool: PgPool) {
    let w = World::new(pool).await;
    w.stops_mine(&w.a.bob).await;
    let first = w.mine().await.stop.unwrap();
    // Before it was handed over, nothing can have stopped because of it.
    assert_eq!(w.answers(first.id).await, StatusCode::NOT_FOUND);
    assert_eq!(w.is_told().await.id, first.id);
    assert_eq!(w.mine().await.stop.unwrap().how, AgentStopHow::Asked);

    // Another comes, and the answer to the first one says nothing of it.
    w.stops_mine(&w.a.bob).await;
    assert_eq!(w.answers(first.id).await, StatusCode::NOT_FOUND);
    w.sql("UPDATE agent_stops SET asked_at = now() - interval '31 seconds'")
        .await;
    let now = w.mine().await.stop.unwrap();
    assert_eq!((now.how, now.answered_at), (AgentStopHow::NoAnswer, None));
    // Its program is there, and silent: both are said.
    assert!(w.mine().await.connected);

    let second = w.is_told().await;
    assert_ne!(second.id, first.id);
    assert_eq!(w.answers(AgentStopId::new()).await, StatusCode::NOT_FOUND);
    assert_eq!(w.answers(second.id).await, StatusCode::NO_CONTENT);
    let now = w.mine().await.stop.unwrap();
    assert_eq!(now.how, AgentStopHow::SaysStopped);
    // Said twice, as after a lost answer, it's from the first time.
    assert_eq!(w.answers(second.id).await, StatusCode::NO_CONTENT);
    assert_eq!(w.mine().await.stop.unwrap().answered_at, now.answered_at);
}

/// Another person's agent can't say it for this one.
#[sqlx::test]
async fn nobody_answers_for_another_agent(pool: PgPool) {
    let w = World::new(pool).await;
    let other = w.a.linked(&w.a.alice, "Forge").await;
    w.stops_mine(&w.a.bob).await;
    let stop = w.is_told().await.id;
    let path = format!("/v1/bot/stops/{stop}");
    let body = json!({ "over": true });
    let r = (w.a.ask(Method::POST, &other.token, &path, Some(body))).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_ne!(w.mine().await.stop.unwrap().how, AgentStopHow::SaysStopped);
}

/// One that's being connected right then has no computer yet.
#[sqlx::test]
async fn one_that_is_being_connected_gets_it_first_of_all(pool: PgPool) {
    let a = Agents::with(pool, quick()).await;
    let made = a.made(&a.bob, "Skipper").await;
    let general = a.c.s.a_general;
    let mut w = World {
        agent: Linked {
            dto: made.agent,
            token: String::new(),
        },
        a,
        general,
    };
    w.order().await;
    w.stops_mine(&w.a.bob).await;
    let traded: TradeCodeResponse = ok(w.a.trade(&made.link.code).await).await;
    w.agent.token = traded.token;
    let told = w.is_told().await;
    w.answers(told.id).await;
    assert!(w.hears(0).await.is_empty());
}

// ---- A program that knows nothing of it ----

#[sqlx::test]
async fn an_older_program_is_refused_until_its_started_again_and_never_counts_as_stopped(
    pool: PgPool,
) {
    let w = World::new(pool).await;
    w.order().await;
    assert_eq!(w.reads("after_seq=0&limit=50", false).await.status(), 200);
    w.stops_mine(&w.a.bob).await;
    // This ends its AI, and the program with it.
    is_shut(w.reads("after_seq=1&limit=50", false).await).await;
    is_shut(w.reads("after_seq=0&limit=1", false).await).await;
    is_shut(w.reads("limit=50", false).await).await;
    // Started again it reads its newest message first, and then what was there before.
    assert_eq!(w.reads("limit=1", false).await.status(), 200);
    let after = w.order().await;
    let page: BotHistoryResponse = ok(w.reads("after_seq=0&limit=50", false).await).await;
    let heard: Vec<_> = page.messages.iter().map(|m| m.id).collect();
    assert_eq!((heard, page.stop), (vec![after], None));
    w.sql("UPDATE agent_stops SET asked_at = now() - interval '31 seconds'")
        .await;
    assert_eq!(w.mine().await.stop.unwrap().how, AgentStopHow::NoAnswer);
    // The next one ends it as well.
    w.stops_mine(&w.a.bob).await;
    is_shut(w.reads("after_seq=1&limit=50", false).await).await;
}

// ---- All in a workspace ----

#[sqlx::test]
async fn who_manages_apps_stops_them_all_and_turns_them_on_again(pool: PgPool) {
    let w = World::new(pool).await;
    let (_, cy) = w.a.c.joined("cy", w.a.ws(), "member").await;
    refused(w.stop_here(&cy).await, StatusCode::FORBIDDEN, "forbidden").await;
    assert_eq!(w.new_after(0).await.stop, None);

    let stop = w.stopped_here().await;
    // Everybody sees it, since when and by whom, and how each took it.
    let seen = w.all(&cy).await;
    let stopped = seen.stopped.unwrap();
    assert_eq!(stopped.stop, stop);
    assert_eq!(stopped.by.unwrap().username, "alice");
    let its = seen.agents[0].stop.as_ref().unwrap();
    assert_eq!((its.id, its.how), (stop, AgentStopHow::Asked));
    let told = w.is_told().await;
    assert!(!told.by_owner && told.lasts && told.by.is_some());
    w.answers(told.id).await;
    let its = w.all(&cy).await.agents.remove(0).stop.unwrap();
    assert_eq!(its.how, AgentStopHow::SaysStopped);

    // The owner of the agent has no way round it, without the right.
    w.a.role(w.a.c.s.bob, "member").await;
    let r = w.go_on(&w.a.bob, stop).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    let r = w.go_on(&cy, stop).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    w.a.role(w.a.c.s.bob, "admin").await;
    assert!(w.new_after(0).await.stop.is_some());

    let now: AgentsResponse = ok(w.go_on(&w.a.bob, stop).await).await;
    assert_eq!((now.stopped, &now.agents[0].stop), (None, &None));
    assert_eq!(w.a.log(AuditAction::AgentsStopped).await.len(), 1);
    assert_eq!(w.a.log(AuditAction::AgentsTurnedOn).await.len(), 1);
    w.posted("Back again").await;
}

/// What was written to them in between would all begin at once, hours later.
#[sqlx::test]
async fn orders_from_while_they_were_stopped_dont_begin_later(pool: PgPool) {
    let w = World::new(pool).await;
    let stop = w.stopped_here().await;
    w.answers(w.is_told().await.id).await;
    w.order().await;
    // Answered or not: as long as it lasts there's nothing to begin.
    assert!(w.is_told().await.lasts);
    let _: Value = ok(w.go_on(&w.a.alice, stop).await).await;
    assert!(w.hears(0).await.is_empty());
    let after = w.order().await;
    assert_eq!(w.hears(0).await, [after]);
}

/// A program that goes on as if nothing was: every route there is for it, with what it would take.
#[sqlx::test]
async fn a_program_that_ignores_it_gets_through_no_door(pool: PgPool) {
    let w = World::new(pool).await;
    let order = w.order().await;
    let doc = w.a.c.page(&w.a.alice, w.a.ws(), "Plan", None).await;
    w.a.let_in_to_write(&w.a.bob, &w.agent, doc).await;
    let edit = json!({ "request_id": uuid::Uuid::now_v7(),
        "changes": [{ "append": { "text": "more" } }] });
    let page = json!({ "request_id": uuid::Uuid::now_v7(), "parent": doc, "title": "New" });
    let (general, post) = (w.general, ClientMessageId::new());
    let message = json!({ "client_message_id": post, "body": "still at it" });
    let doors = [
        (
            Method::POST,
            format!("/v1/bot/channels/{general}/messages"),
            Some(message),
        ),
        (
            Method::POST,
            format!("/v1/bot/channels/{general}/typing"),
            None,
        ),
        (
            Method::GET,
            format!("/v1/bot/channels/{general}/readers"),
            None,
        ),
        (
            Method::POST,
            format!("/v1/bot/channels/{general}/tabs"),
            Some(json!({ "order": order, "title": "T", "page": { "how": "working" } })),
        ),
        (
            Method::PUT,
            format!("/v1/bot/channels/{general}/tabs/{order}"),
            Some(json!({ "how": "stopped" })),
        ),
        (
            Method::POST,
            format!("/v1/bot/channels/{general}/tabs/{order}/end"),
            Some(json!({ "how": "unfinished" })),
        ),
        (
            Method::PUT,
            format!("/v1/bot/channels/{general}/doing/{order}"),
            Some(json!({ "kind": "reading" })),
        ),
        (
            Method::PUT,
            "/v1/bot/offer".into(),
            Some(json!({ "channel": general, "ways": ["ask"], "models": [] })),
        ),
        (Method::GET, "/v1/bot/docs".into(), None),
        (Method::POST, "/v1/bot/docs".into(), Some(page)),
        (Method::GET, format!("/v1/bot/docs/{doc}"), None),
        (Method::GET, format!("/v1/bot/docs/{doc}/readers"), None),
        (
            Method::POST,
            format!("/v1/bot/docs/{doc}/edits"),
            Some(edit),
        ),
        (
            Method::POST,
            format!("/v1/bot/docs/{doc}/pictures"),
            Some(json!("a picture")),
        ),
    ];
    let token = &w.agent.token;
    let stop = w.stopped_here().await;
    w.is_told().await;
    for (method, path, body) in &doors {
        let r = w.a.ask(method.clone(), token, path, body.clone()).await;
        assert_eq!(r.status(), SHUT.0, "{method} {path}");
        let code = support::error_code(r).await;
        assert_eq!(code, SHUT.1, "{method} {path}");
    }
    // A program that doesn't know of stops isn't handed one, and gets nothing else either.
    is_shut(w.reads("limit=1", false).await).await;
    is_shut(w.reads("after_seq=0&limit=50", false).await).await;
    // What begins nothing stays: who it is, that its job is over, and giving up its token.
    let doing = format!("/v1/bot/channels/{general}/doing/{order}");
    for (method, path) in [(Method::GET, "/v1/bot/me"), (Method::DELETE, &*doing)] {
        let r = w.a.ask(method, token, path, None).await;
        assert!(r.status().is_success(), "{path}");
    }

    // The same doors open again with it.
    let _: Value = ok(w.go_on(&w.a.alice, stop).await).await;
    for (method, path, body) in doors {
        let r = w.a.ask(method.clone(), token, &path, body).await;
        let text = r.text().await.unwrap();
        assert!(!text.contains(SHUT.1), "{method} {path}: {text}");
    }
}

/// Each route for agents, by what the router has: a new one has to be shut, or named here.
#[test]
fn every_route_that_stays_open_is_named() {
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src/apps");
    let read = |file: &str| std::fs::read_to_string(format!("{src}/{file}")).unwrap();
    let mut open = Vec::new();
    for text in [read("http.rs"), read("agents/http.rs")] {
        for handler in text.split("async fn ").skip(1) {
            let (name, rest) = handler.split_once('(').unwrap();
            let takes = rest.split_once(") ->").unwrap().0;
            if takes.contains("EvenStopped(bot)") {
                open.push(name.to_owned());
            }
        }
    }
    let begin_nothing = [
        "bot_me",
        "bot_gives_up_token",
        "bot_history",
        "bot_edit",
        "says_stopped",
        "end_tab",
        "doing_is_over",
    ];
    assert_eq!(open, begin_nothing);
}

#[sqlx::test]
async fn it_may_say_that_it_stopped_where_it_wrote_before_and_nothing_else(pool: PgPool) {
    let w = World::new(pool).await;
    let mut its = Vec::new();
    for n in 0..=MOST_LAST_WORDS {
        its.push(w.posted(&format!("Working {n}")).await);
    }
    let bobs = w.order().await;
    w.stopped_here().await;
    let said = || json!({ "body": "Stopped.", "components": [] });
    // Not before its program got the stop: what it changes then is no answer to it.
    is_shut(w.changes(its[0], said()).await).await;
    w.is_told().await;

    let long = json!({ "body": "x".repeat(LAST_WORD_CHARS + 1) });
    is_shut(w.changes(its[0], long).await).await;
    let card = json!({ "body": "Stopped.", "components": [
        { "type": "card", "title": "More", "text": "of the work" }] });
    assert!(!w.changes(its[0], card).await.status().is_success());
    let r = w.changes(bobs, said()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    assert_eq!(w.changes(its[0], said()).await.status(), 200);
    // Once: it's no way to go on telling.
    is_shut(w.changes(its[0], json!({ "body": "and more" })).await).await;
    for one in &its[1..MOST_LAST_WORDS] {
        assert_eq!(w.changes(*one, said()).await.status(), 200);
    }
    is_shut(w.changes(its[MOST_LAST_WORDS], said()).await).await;
}

#[sqlx::test]
async fn the_last_word_has_its_time(pool: PgPool) {
    let w = World::new(pool).await;
    let its = w.posted("Working").await;
    w.stopped_here().await;
    w.is_told().await;
    w.sql("UPDATE agent_stops SET told_at = now() - interval '11 minutes'")
        .await;
    // Asking again doesn't give it more.
    w.is_told().await;
    is_shut(w.changes(its, json!({ "body": "Stopped." })).await).await;
}

/// The words on a job's tab are the server's, and name who it was.
#[sqlx::test]
async fn a_jobs_tab_says_who_stopped_it(pool: PgPool) {
    let w = World::new(pool).await;
    let (general, installation) = (w.general, w.agent.dto.installation_id);
    let path = format!("/v1/channels/{general}/agent-tabs/{installation}");
    let yes = json!({ "allowed": true });
    let _: Value = ok(w.a.ask(Method::PUT, &w.a.alice, &path, Some(yes)).await).await;
    let order = w.order().await;
    let tabs = format!("/v1/bot/channels/{general}/tabs");
    let tab = json!({ "order": order, "title": "Dark theme", "page": { "how": "working" } });
    let token = &w.agent.token;
    let r = w.a.ask(Method::POST, token, &tabs, Some(tab)).await;
    assert_eq!(r.status(), StatusCode::CREATED);

    w.stopped_here().await;
    w.is_told().await;
    let end = format!("{tabs}/{order}/end");
    let how = json!({ "how": "stopped" });
    let r = w.a.ask(Method::POST, token, &end, Some(how)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let id = order.as_uuid().simple();
    let path = format!("/v1/channels/{general}/panels/{installation}/{id}");
    let page = w.a.c.get(&w.a.bob, &path).await.text().await.unwrap();
    let alice: (String,) =
        sqlx::query_as("SELECT display_name FROM users WHERE username = 'alice'")
            .fetch_one(&w.a.c.pool)
            .await
            .unwrap();
    assert!(page.contains(&format!("{} stopped it", alice.0)), "{page}");
}

/// An agent that's made, or connected, while they're stopped is stopped like the others.
#[sqlx::test]
async fn one_that_comes_while_they_are_stopped_is_stopped_too(pool: PgPool) {
    let mut w = World::new(pool).await;
    let stop = w.stopped_here().await;
    w.agent = w.a.linked(&w.a.bob, "Forge").await;
    let told = w.is_told().await;
    assert_eq!((told.id, told.lasts), (stop, true));
    is_shut(w.posts("hello").await).await;
    assert!(
        w.all(&w.a.bob)
            .await
            .agents
            .iter()
            .all(|a| a.stop.is_some())
    );
}

/// Another workspace goes on, and so does a bot that's no agent.
#[sqlx::test]
async fn it_stops_nobody_else(pool: PgPool) {
    let w = World::new(pool).await;
    w.stopped_here().await;
    let elsewhere: bool = sqlx::query_scalar(
        "SELECT bool_or(agents_stop_id IS NOT NULL) FROM workspaces WHERE id <> $1",
    )
    .bind(w.a.ws().as_uuid())
    .fetch_one(&w.a.c.pool)
    .await
    .unwrap();
    assert!(!elsewhere);
    // The same bot, as one that's no agent: what it may isn't touched.
    let bot: UserId = w.agent.bot();
    sqlx::query("DELETE FROM agents WHERE bot_id = $1")
        .bind(bot.as_uuid())
        .execute(&w.a.c.pool)
        .await
        .unwrap();
    w.sql("UPDATE apps SET agent = false").await;
    w.posted("I'm a bot like any other").await;
    assert_eq!(w.new_after(0).await.messages.len(), 1);
}

// ---- What came first ----

#[sqlx::test]
async fn turning_them_on_doesnt_end_a_stop_that_came_meanwhile(pool: PgPool) {
    let w = World::new(pool).await;
    let first = w.stopped_here().await;
    let since = w.all(&w.a.bob).await.stopped.unwrap();
    // Somebody presses again, while Alice is about to turn them on.
    let again: AgentsResponse = ok(w.stop_here(&w.a.bob).await).await;
    let again = again.stopped.unwrap();
    assert_ne!(again.stop, first);
    // They were stopped all along.
    assert_eq!((again.since, &again.by), (since.since, &since.by));
    let r = w.go_on(&w.a.alice, first).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    assert!(w.is_told().await.lasts);
    let _: Value = ok(w.go_on(&w.a.alice, again.stop).await).await;
    // Twice is the same as once.
    let _: Value = ok(w.go_on(&w.a.alice, again.stop).await).await;
    assert_eq!(w.a.log(AuditAction::AgentsTurnedOn).await.len(), 1);
}

/// A computer that slept through both gets the stop all the same.
#[sqlx::test]
async fn one_that_was_away_gets_it_after_they_were_turned_on(pool: PgPool) {
    let w = World::new(pool).await;
    let stop = w.stopped_here().await;
    let _: Value = ok(w.go_on(&w.a.alice, stop).await).await;
    let order = w.order().await;
    let told = w.is_told().await;
    assert_eq!((told.id, told.lasts), (stop, false));
    w.answers(stop).await;
    assert_eq!(w.hears(0).await, [order]);
}

#[sqlx::test]
async fn of_both_kinds_at_once_it_gets_each_and_answers_each(pool: PgPool) {
    let w = World::new(pool).await;
    w.stops_mine(&w.a.bob).await;
    let here = w.stopped_here().await;
    let mine = w.mine().await.stop.unwrap().id;
    assert_eq!(w.is_told().await.id, mine);
    w.answers(mine).await;
    assert_eq!(w.mine().await.stop.unwrap().how, AgentStopHow::SaysStopped);
    let its = w.all(&w.a.bob).await.agents.remove(0).stop.unwrap();
    assert_eq!(its.how, AgentStopHow::Asked);
    assert_eq!(w.is_told().await.id, here);
    // The owner's holds nothing open against the workspace's.
    w.stops_mine(&w.a.bob).await;
    is_shut(w.posts("on with it").await).await;
}

/// A message of the agent's that's being written holds the stop up until it's there. None lands after
/// the stop was answered.
#[sqlx::test]
async fn nothing_lands_after_the_stop_was_answered(pool: PgPool) {
    let w = World::new(pool).await;
    for _ in 0..8 {
        let write = async {
            let mut landed = Vec::new();
            for _ in 0..6 {
                landed.push(w.posts("one more").await.status());
            }
            landed
        };
        let stop = async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let stop = w.stopped_here().await;
            let there: i64 = count(&w).await;
            (stop, there)
        };
        let (landed, (stop, there)) = tokio::join!(write, stop);
        assert_eq!(count(&w).await, there, "{landed:?}");
        w.is_told().await;
        w.answers(stop).await;
        let _: Value = ok(w.go_on(&w.a.alice, stop).await).await;
    }
}

async fn count(w: &World) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE author_id = $1")
        .bind(w.agent.bot().as_uuid())
        .fetch_one(&w.a.c.pool)
        .await
        .unwrap()
}

/// The stop waits for a write that's under way, and the write that comes after waits for the stop.
#[sqlx::test]
async fn a_write_is_done_before_the_stop_or_not_at_all(pool: PgPool) {
    let w = World::new(pool).await;
    // As a write of the agent's does, right before it stores anything.
    let mut under_way = w.a.c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR SHARE")
        .bind(w.a.ws().as_uuid())
        .execute(&mut *under_way)
        .await
        .unwrap();
    let goes = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(w.all(&w.a.bob).await.stopped.is_none(), "it waits");
        under_way.commit().await.unwrap();
    };
    let (_, ()) = tokio::join!(w.stopped_here(), goes);

    let stop = w.all(&w.a.bob).await.stopped.unwrap().stop;
    let _: Value = ok(w.go_on(&w.a.alice, stop).await).await;
    // The other way round: the stop is there, and not answered yet.
    let mut stopping = w.a.c.pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE workspaces SET agents_stop_id = gen_random_uuid(), agents_stopped_at = now() \
         WHERE id = $1",
    )
    .bind(w.a.ws().as_uuid())
    .execute(&mut *stopping)
    .await
    .unwrap();
    let goes = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        stopping.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(w.posts("just in time?"), goes);
    is_shut(r).await;
}

/// A stop isn't used up by other changes, and asks for no password.
#[sqlx::test]
async fn nothing_else_uses_it_up(pool: PgPool) {
    let config = Config {
        changes: (1, Duration::from_secs(600)),
        ..quick()
    };
    let a = Agents::with(pool, config).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let general = a.c.s.a_general;
    let w = World { a, agent, general };
    let another = json!({ "name": "Forge", "scopes": ["docs:read"] });
    let r = w.a.make(&w.a.bob, another).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    w.stops_mine(&w.a.bob).await;
    let _: Value = ok(w.stop_here(&w.a.bob).await).await;
}
