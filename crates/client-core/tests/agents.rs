//! Agents in the app's core (`agents.v1`, docs/plans/2026-12-29-agents-server.md), against the
//! real server: made by their owner, who alone lets them in; and what an answer that isn't
//! theirs reads like.

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::{AgentChoice, ClientError, ConnectionState, SendOptions};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agents::{AgentMay, LinkAgentRequest, MakeAgentRequest};
use yapp_server::app::Config;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_agent_is_made_and_let_into_a_page_by_its_owner_alone(pool: PgPool) {
    let config = Config {
        mcp: true,
        ..server_config()
    };
    let env = Env::with_config(pool, config).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    for c in [&alice, &bob] {
        let up = eventually(support::PATIENCE, || async {
            c.connection() == ConnectionState::Online
        });
        assert!(up.await);
        assert!(c.server_has_agents());
    }
    let ws = env.s.ws_a;
    alice.set_workspace_ai_tools(ws, true).await.unwrap();
    let page = alice.new_doc(ws, None, "Checkout", "").await.unwrap();
    let page = page.summary.id;

    let atlas = MakeAgentRequest {
        name: "Atlas".into(),
        computer_label: None,
        scopes: vec!["docs:read".into()],
        password: "not my password".into(),
        code: None,
    };
    let refused = alice.make_agent(ws, atlas.clone()).await;
    assert!(
        matches!(refused, Err(ClientError::WrongPassword)),
        "{refused:?}"
    );
    let password = support::PW.to_owned();
    let atlas = MakeAgentRequest {
        password: password.clone(),
        ..atlas
    };
    let made = alice.make_agent(ws, atlas).await.unwrap();
    let request = LinkAgentRequest {
        password: password.clone(),
        code: None,
    };
    let agent = made.agent.bot.id;
    let again = alice.new_agent_code(agent, request.clone()).await.unwrap();
    assert_ne!(again.code, made.link.code);
    let refused = bob.new_agent_code(agent, request).await;
    assert!(
        matches!(refused, Err(ClientError::Forbidden)),
        "{refused:?}"
    );
    let atlas = made.agent.bot.id;
    assert_eq!(made.agent.owner.id, alice.user().id);
    assert!(made.agent.places.is_empty(), "nowhere until it's let in");
    assert_eq!(bob.agents(ws).await.unwrap().len(), 1);

    let refused = bob.let_agent_in(atlas, page, AgentMay::Read).await;
    assert!(refused.is_err(), "it's alice's: {refused:?}");
    assert!(alice.doc_access(page).await.unwrap().agents.is_empty());

    let agent = alice
        .let_agent_in(atlas, page, AgentMay::Read)
        .await
        .unwrap();
    assert_eq!(agent.places.len(), 1);
    let seen = &bob.agents(ws).await.unwrap()[0];
    assert_eq!(seen.places.len(), 1, "who sees the page sees who reads it");
    let here = alice.doc_access(page).await.unwrap().agents;
    assert_eq!(here.len(), 1);
    assert_eq!((here[0].bot.id, here[0].may), (atlas, AgentMay::Read));
    assert_eq!(here[0].owner.id, alice.user().id);

    // It was made to read.
    assert!(alice.server_agents_write());
    assert_eq!(agent.scopes, ["docs:read"]);
    let refused = alice.let_agent_in(atlas, page, AgentMay::Write).await;
    assert!(refused.is_err(), "{refused:?}");
    let writer = MakeAgentRequest {
        name: "Forge".into(),
        computer_label: None,
        scopes: vec!["docs:read".into(), "docs:write".into()],
        password,
        code: None,
    };
    let forge = alice.make_agent(ws, writer).await.unwrap().agent.bot.id;
    let agent = alice.let_agent_in(forge, page, AgentMay::Write).await;
    assert_eq!(agent.unwrap().places[0].may, AgentMay::Write);
    alice.take_agent_out(forge, page).await.unwrap();

    let agent = alice.take_agent_out(atlas, page).await.unwrap();
    assert!(agent.places.is_empty());
    assert!(alice.doc_access(page).await.unwrap().agents.is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_without_agents_says_so(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let up = eventually(support::PATIENCE, || async {
        alice.connection() == ConnectionState::Online
    });
    assert!(up.await);
    assert!(!alice.server_has_agents() && !alice.server_agents_write());
    let none = alice.agents(env.s.ws_a).await;
    assert!(matches!(none, Err(ClientError::ServerOutdated)), "{none:?}");
}

/// What you choose goes with the order, and stays with it when it's sent again after a refusal: as an
/// order without a choice it could build.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_orders_choice_stays_with_it(pool: PgPool) {
    let config = Config {
        mcp: true,
        ..server_config()
    };
    let env = Env::with_config(pool, config).await;
    let alice = env.client("alice").await;
    let general = env.s.a_general;
    let up = eventually(support::PATIENCE, || async {
        alice.connection() == ConnectionState::Online
    });
    assert!(up.await && alice.server_agents_ways());
    alice
        .set_workspace_ai_tools(env.s.ws_a, true)
        .await
        .unwrap();
    let atlas = MakeAgentRequest {
        name: "Atlas".into(),
        computer_label: None,
        scopes: vec!["messages:read".into(), "messages:write".into()],
        password: support::PW.to_owned(),
        code: None,
    };
    let made = alice.make_agent(env.s.ws_a, atlas).await.unwrap();
    let at = |path: &str| env.origin().join(path).unwrap();
    let code = serde_json::json!({ "code": made.link.code, "computer": "ATTIC" });
    let linked = support::http().post(at("/v1/app-links")).json(&code);
    let linked: serde_json::Value = linked.send().await.unwrap().json().await.unwrap();
    let token = linked["token"].as_str().unwrap();
    let offers = async |ways: &[&str]| {
        let efforts = serde_json::json!([{ "id": "low", "name": "Low" }]);
        let model = serde_json::json!({ "id": "opus", "name": "Opus", "efforts": efforts,
            "usual_effort": "low" });
        let offer = serde_json::json!({ "channel": general, "ways": ways, "models": [model],
            "usual_model": "opus" });
        let said = support::http().put(at("/v1/bot/offer")).bearer_auth(token);
        let said = said.json(&offer).send().await.unwrap();
        assert!(said.status().is_success());
    };
    offers(&["plan"]).await;
    let choice = AgentChoice {
        way: Some(AgentWay::Ask),
        model: None,
        effort: Some("low".into()),
    };
    let text = "@atlas is it blue?";
    // It goes at once: there's no Undo that could bring the words back without their choice.
    let held = SendOptions {
        hold: Some(std::time::Duration::from_secs(30)),
        ..SendOptions::default()
    };
    let order = alice.send_order(general, text, Vec::new(), held, choice);
    assert_eq!(order.await.unwrap().undo_until, None);
    let state = || {
        let all = alice.open_channel(general).unwrap();
        let its = all.rows(0..1).unwrap().remove(0);
        (its.local_id, its.state)
    };
    let refused = || async {
        let now = state().1;
        matches!(now, DeliveryState::Failed { reason } if reason.contains("one agent of your own"))
    };
    assert!(eventually(support::PATIENCE, refused).await);
    offers(&["ask"]).await;
    alice.retry(state().0).await.unwrap();
    let sent = || async { matches!(state().1, DeliveryState::Sent) };
    assert!(eventually(support::PATIENCE, sent).await);

    let path = format!("/v1/bot/channels/{general}/messages");
    let read = support::http().get(at(&path)).bearer_auth(token);
    let read = read.header("yapp-features", "agents.ways.v1").send().await;
    let read: serde_json::Value = read.unwrap().json().await.unwrap();
    let its = &read["messages"][0];
    assert_eq!(
        (
            its["way"].as_str(),
            its["effort"].as_str(),
            its["body"].as_str()
        ),
        (Some("ask"), Some("low"), Some(text))
    );

    // A plan waits for its "Build it", and no longer once that was said.
    offers(&["ask", "plan", "build"]).await;
    let chosen = |way| AgentChoice {
        way: Some(way),
        ..AgentChoice::default()
    };
    let newest = || {
        let all = alice.open_channel(general).unwrap();
        let count = all.len();
        all.rows(count - 1..count).unwrap().remove(0)
    };
    let order = alice.send_order(
        general,
        "@atlas paint it",
        Vec::new(),
        SendOptions::default(),
        chosen(AgentWay::Plan),
    );
    order.await.unwrap();
    assert!(eventually(support::PATIENCE, || async { newest().id.is_some() }).await);
    let order = newest().id.unwrap();
    let plan = serde_json::json!({ "client_message_id": yapp_domain::ClientMessageId::new(),
        "body": "I'd paint it.\n1. Paint it", "reply_to": order });
    let said = support::http().post(at(&path)).bearer_auth(token);
    let said = said.json(&plan).send().await.unwrap();
    assert!(said.status().is_success(), "{}", said.text().await.unwrap());
    let is_here = || async { newest().body.starts_with("I'd paint") };
    assert!(eventually(support::PATIENCE, is_here).await);
    let plan = newest().id.unwrap();
    assert!(alice.is_open_plan(order, plan));
    assert!(
        !alice.is_open_plan(plan, order),
        "nothing was asked with that"
    );
    let yes = SendOptions {
        reply_to: Some(plan),
        ..SendOptions::default()
    };
    let build = chosen(AgentWay::Build);
    let yes = alice.send_order(general, "@atlas Build it", Vec::new(), yes, build);
    yes.await.unwrap();
    assert!(
        !alice.is_open_plan(order, plan),
        "also while it's on its way"
    );
}
