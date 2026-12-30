//! Agents in the app's core (`agents.v1`, docs/plans/2026-12-29-agents-server.md), against the
//! real server: made by their owner, who alone lets them in; and what an answer that isn't
//! theirs reads like.

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::{ClientError, ConnectionState};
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
