//! "Stop all my agents" (`agents.stop.v1`, ADR-0022, 6): whose it reaches, what each says of it, and
//! that nobody is told an agent has stopped before that one said so.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::shared::agent_support;

use agent_support::{Agents, Linked, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_domain::{AgentStopId, UserId};
use yapp_protocol::agent_stop::{AgentStopDto, AgentStopState, AgentStopsResponse, BotStopDto};
use yapp_protocol::bot::BotHistoryResponse;

const MINE: &str = "/v1/account/agents/stop";
const KNOWS: &str = "agents.ways.v1,agents.stop.v1";

impl Agents {
    async fn stop_all(&self, person: &str) -> Vec<AgentStopDto> {
        let r = self.ask(Method::POST, person, MINE, None).await;
        ok::<AgentStopsResponse>(r).await.agents
    }

    async fn stops(&self, person: &str) -> Vec<AgentStopDto> {
        ok::<AgentStopsResponse>(self.c.get(person, MINE).await)
            .await
            .agents
    }

    /// What `agent`'s program is told of a Stop as it reads, if it `knows` such a thing.
    async fn told(&self, agent: &Linked, knows: &str) -> Option<BotStopDto> {
        let path = format!("/v1/bot/channels/{}/messages", self.c.s.a_general);
        let ask = self.c.http.get(self.c.url(&path)).bearer_auth(&agent.token);
        let r = ask.header("yapp-features", knows).send().await.unwrap();
        ok::<BotHistoryResponse>(r).await.stop
    }

    async fn says_stop(&self, token: &str, id: AgentStopId, over: bool) -> Response {
        let body = json!({ "id": id, "over": over });
        self.ask(Method::PUT, token, "/v1/bot/stop", Some(body))
            .await
    }
}

fn states(agents: &[AgentStopDto]) -> Vec<(UserId, AgentStopState)> {
    agents.iter().map(|one| (one.bot.id, one.state)).collect()
}

#[sqlx::test]
async fn it_reaches_all_of_your_own_and_nobody_elses(pool: PgPool) {
    use AgentStopState::{Asked, Stopped, Stopping};
    let a = Agents::new(pool).await;
    let (one, two) = (a.linked(&a.bob, "One").await, a.linked(&a.bob, "Two").await);
    let hers = a.linked(&a.alice, "Hers").await;
    let me: Value = ok(a.c.get(&one.token, "/v1/bot/me").await).await;
    let features = me["features"].as_array().unwrap();
    assert!(features.contains(&json!("agents.stop.v1")));
    assert_eq!(a.told(&one, KNOWS).await, None);
    assert!(a.stops(&a.bob).await.is_empty());

    let asked = a.stop_all(&a.bob).await;
    assert_eq!(states(&asked), [(one.bot(), Asked), (two.bot(), Asked)]);
    assert!(asked.iter().all(|one| one.workspace_id == a.ws()));
    assert_eq!(a.told(&hers, KNOWS).await, None);
    assert!(a.stops(&a.alice).await.is_empty());

    // Told again and again, until it says that it's over.
    let stop = a.told(&one, KNOWS).await.expect("a Stop");
    assert_eq!(a.told(&one, KNOWS).await, Some(stop));
    let r = a.says_stop(&one.token, stop.id, false).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(a.told(&one, KNOWS).await, Some(stop));
    let now = states(&a.stops(&a.bob).await);
    assert_eq!(now, [(one.bot(), Stopping), (two.bot(), Asked)]);
    let r = a.says_stop(&one.token, stop.id, true).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(a.told(&one, KNOWS).await, None);
    // A word that comes late takes nothing back.
    a.says_stop(&one.token, stop.id, false).await;
    let now = states(&a.stops(&a.bob).await);
    assert_eq!(now, [(one.bot(), Stopped), (two.bot(), Asked)]);
    // Having read of it isn't having stopped.
    assert!(a.told(&two, KNOWS).await.is_some());
    assert_eq!(a.stops(&a.bob).await[1].state, Asked);
}

/// Pressed again, it's for what was asked of it in between too.
#[sqlx::test]
async fn a_second_stop_is_a_new_one(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.stop_all(&a.bob).await;
    let first = a.told(&agent, KNOWS).await.unwrap();
    a.says_stop(&agent.token, first.id, true).await;
    let again = a.stop_all(&a.bob).await;
    assert_eq!(again[0].state, AgentStopState::Asked);
    let second = a.told(&agent, KNOWS).await.unwrap();
    assert!(second.id != first.id && second.at > first.at);
    // What it says of the first isn't said of the second.
    let r = a.says_stop(&agent.token, first.id, true).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(a.stops(&a.bob).await[0].state, AgentStopState::Asked);
}

/// An older program would read over it, so it isn't told, and nobody hears that it stopped.
#[sqlx::test]
async fn an_older_program_is_shown_as_not_stopped(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.stop_all(&a.bob).await;
    assert_eq!(a.told(&agent, "agents.ways.v1").await, None);
    let now = a.stops(&a.bob).await;
    assert_eq!(now[0].state, AgentStopState::Asked);
    assert!(now[0].heard_at.is_some());
}

#[sqlx::test]
async fn a_code_that_waits_for_a_computer_is_gone(pool: PgPool) {
    let a = Agents::new(pool).await;
    let waits = a.made(&a.bob, "Waits").await;
    let linked = a.linked(&a.bob, "Linked").await;
    let another: Value = {
        let pw = crate::shared::support::PW;
        ok(a.code_for(&a.bob, linked.bot(), pw).await).await
    };
    let hers = a.made(&a.alice, "Hers").await;
    let asked = states(&a.stop_all(&a.bob).await);
    let expected = [
        (waits.agent.bot.id, AgentStopState::NoComputer),
        (linked.bot(), AgentStopState::Asked),
    ];
    assert_eq!(asked, expected);
    for code in [&*waits.link.code, another["code"].as_str().unwrap()] {
        assert!(!a.trade(code).await.status().is_success());
    }
    assert!(a.trade(&hers.link.code).await.status().is_success());
}

/// Also for an owner who may not have agents any more, and for one that somebody switched off, of
/// which the server hears nothing.
#[sqlx::test]
async fn its_owner_needs_no_right_for_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    a.role(a.c.s.bob, "member").await;
    assert_eq!(a.stop_all(&a.bob).await.len(), 1);
    a.role(a.c.s.bob, "admin").await;
    let path = format!("/v1/installations/{}/disable", agent.dto.installation_id);
    let off = a.ask(Method::POST, &a.alice, &path, None).await;
    assert!(off.status().is_success());
    let asked = a.stop_all(&a.bob).await;
    assert_eq!(asked[0].state, AgentStopState::Off);
}

#[sqlx::test]
async fn only_people_ask_and_only_the_agent_answers(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Claude").await;
    let hers = a.linked(&a.alice, "Hers").await;
    for method in [Method::POST, Method::GET] {
        let r = a.ask(method, &agent.token, MINE, None).await;
        refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    }
    a.stop_all(&a.bob).await;
    let id = a.told(&agent, KNOWS).await.unwrap().id;
    // Neither its owner nor another agent says for it that it has.
    let r = a.says_stop(&a.bob, id, true).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let r = a.says_stop(&hers.token, id, true).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert_eq!(a.stops(&a.bob).await[0].state, AgentStopState::Asked);
}
