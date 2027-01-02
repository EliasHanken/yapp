//! What an agent's owner may choose with an order (`agents.ways.v1`, ADR-0022, 18): who sees what there
//! is, when it's gone, and whose choice reaches which program.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/apps.rs"]
mod app_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use agent_support::{Agents, Linked, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agents::AgentDto;
use yapp_server::testing::add_channel_member;

const WAYS: &str = "agents.ways.v1";

/// All there is to choose, in `channel`.
fn all(channel: ChannelId) -> Value {
    json!({ "channel": channel, "ways": ["ask", "plan", "build"],
        "models": [
            { "id": "opus", "name": "Opus", "usual_effort": "low",
                "efforts": [{ "id": "low", "name": "Low" }, { "id": "high", "name": "High" }] },
            { "id": "haiku", "name": "Haiku" },
            { "id": "fable", "name": "Fable", "usual_effort": "max",
                "efforts": [{ "id": "low", "name": "Low" }, { "id": "max", "name": "Max" }] },
        ],
        "usual_model": "opus", "quick_model": "haiku", "deep_model": "fable",
        "computer": "Mac mini" })
}

fn offers_nothing(agent: &AgentDto) -> bool {
    agent.ways.is_empty()
        && agent.models.is_empty()
        && agent.usual_model.is_none()
        && agent.quick_model.is_none()
        && agent.deep_model.is_none()
        && agent.computer.is_none()
}

impl Agents {
    async fn offer(&self, token: &str, offer: Value) -> Response {
        self.ask(Method::PUT, token, "/v1/bot/offer", Some(offer))
            .await
    }

    async fn offers(&self, agent: &Linked, offer: Value) {
        let r = self.offer(&agent.token, offer).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    }

    /// The channel as `agent`'s program reads it, which knows of a choice or doesn't.
    async fn read_by(&self, agent: &Linked, channel: ChannelId, knows: bool) -> Vec<Value> {
        let url = self.c.url(&format!("/v1/bot/channels/{channel}/messages"));
        let mut ask = self.c.http.get(url).bearer_auth(&agent.token);
        if knows {
            ask = ask.header("yapp-features", WAYS);
        }
        let page: Value = ok(ask.send().await.unwrap()).await;
        page["messages"].as_array().unwrap().clone()
    }

    /// `agent` with the token of another computer.
    async fn on_another(&self, owner: &str, agent: &Linked) -> Linked {
        let code: Value = ok(self.code_for(owner, agent.bot(), support::PW).await).await;
        let traded: Value = ok(self.trade(code["code"].as_str().unwrap()).await).await;
        Linked {
            token: traded["token"].as_str().unwrap().to_owned(),
            dto: agent.dto.clone(),
        }
    }
}

#[sqlx::test]
async fn its_owner_sees_all_of_it_and_others_only_the_channel(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let me: Value = ok(a.c.get(&agent.token, "/v1/bot/me").await).await;
    assert!(me["features"].as_array().unwrap().contains(&json!(WAYS)));
    let private = a.c.s.a_private;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    add_channel_member(&a.c.pool, private, a.c.s.bob).await;
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    assert!(offers_nothing(&a.seen(&a.bob, agent.bot()).await));

    a.offers(&agent, all(private)).await;
    let bobs = a.seen(&a.bob, agent.bot()).await;
    assert_eq!(bobs.channel, Some(private));
    assert_eq!(bobs.ways, [AgentWay::Ask, AgentWay::Plan, AgentWay::Build]);
    let models: Vec<_> = bobs.models.iter().map(|m| (&*m.id, &*m.name)).collect();
    assert_eq!(
        models,
        [("opus", "Opus"), ("haiku", "Haiku"), ("fable", "Fable")]
    );
    assert_eq!(bobs.usual_model.as_deref(), Some("opus"));
    let efforts: Vec<_> = bobs.models[0].efforts.iter().map(|one| &*one.id).collect();
    assert_eq!(efforts, ["low", "high"]);
    assert_eq!(bobs.models[0].usual_effort.as_deref(), Some("low"));
    assert!(bobs.models[1].efforts.is_empty());
    let picks = (bobs.quick_model.as_deref(), bobs.deep_model.as_deref());
    assert_eq!(picks, (Some("haiku"), Some("fable")));
    assert_eq!(bobs.computer.as_deref(), Some("Mac mini"));
    // Alice reads it, and owns the community. Cy doesn't read it.
    for (who, channel) in [(&a.alice, Some(private)), (&cy, None)] {
        let seen = a.seen(who, agent.bot()).await;
        assert!(offers_nothing(&seen), "{seen:?}");
        assert_eq!(seen.channel, channel);
    }
    // The last word is all of it.
    let general = a.c.s.a_general;
    a.offers(&agent, json!({ "channel": general, "ways": ["ask"] }))
        .await;
    let bobs = a.seen(&a.bob, agent.bot()).await;
    assert_eq!(
        (bobs.channel, &bobs.ways[..]),
        (Some(general), &[AgentWay::Ask][..])
    );
    assert!(bobs.models.is_empty() && bobs.computer.is_none());
    assert_eq!(a.seen(&cy, agent.bot()).await.channel, Some(general));
}

#[sqlx::test]
async fn only_an_agent_says_it_and_only_what_people_can_read(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let general = a.c.s.a_general;
    let with = |what: &str, is: Value| {
        let mut offer = all(general);
        offer[what] = is;
        offer
    };
    let model = |id: &str, name: &str| json!({ "id": id, "name": name });
    let many: Vec<_> = (0..9).map(|n| model(&n.to_string(), "One")).collect();
    let with_effort = |is: Value| {
        let mut offer = all(general);
        for (what, is) in is.as_object().unwrap() {
            offer["models"][0][what] = is.clone();
        }
        offer
    };
    for wrong in [
        with("ways", json!([])),
        with("ways", json!(["burn"])),
        with("models", json!([])),
        with("models", json!(many)),
        with(
            "models",
            json!([model("opus", "Opus"), model("opus", "Two")]),
        ),
        with("models", json!([model("opus", "")])),
        with("models", json!([model("opus", "Op\u{202e}us")])),
        with("models", json!([model("opus", &"O".repeat(41))])),
        with("models", json!([model("op\nus", "Opus")])),
        with("usual_model", json!("sonnet")),
        with("usual_model", Value::Null),
        with("quick_model", json!("sonnet")),
        with("deep_model", json!("sonnet")),
        with("deep_model", json!("haiku")),
        with("models", json!([model("opus", "Opus")])),
        with_effort(json!({ "usual_effort": "max" })),
        with_effort(json!({ "usual_effort": null })),
        with_effort(json!({ "efforts": [] })),
        with_effort(json!({ "efforts": [model("low", "Low"), model("low", "Two")] })),
        with_effort(json!({ "efforts": [model("low", "L\u{202e}ow")] })),
        with_effort(json!({ "efforts": many })),
        with("computer", json!("a\nb")),
        with("computer", json!("a".repeat(41))),
        with("owner", json!("me")),
    ] {
        let r = a.offer(&agent.token, wrong.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{wrong}");
    }
    // A channel that it doesn't read, and a bot that's nobody's agent.
    let r = a.offer(&agent.token, all(a.c.s.a_private)).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    let bot =
        (a.c.bot_app(&a.alice, "com.example.bot", &["messages:read"], "")).await;
    let r = a.offer(&bot.token, all(general)).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
    assert!(offers_nothing(&a.seen(&a.bob, agent.bot()).await));
    // A way that's newer than this server is left out.
    a.offers(&agent, with("ways", json!(["plan", "dream", "ask", "ask"])))
        .await;
    let ways = a.seen(&a.bob, agent.bot()).await.ways;
    assert_eq!(ways, [AgentWay::Ask, AgentWay::Plan]);
}

#[sqlx::test]
async fn its_gone_with_the_program_that_said_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.offers(&agent, all(general)).await;
    a.read_by(&agent, general, true).await;
    assert!(!offers_nothing(&a.seen(&a.bob, agent.bot()).await));
    // An older program runs there now.
    a.read_by(&agent, general, false).await;
    let gone = a.seen(&a.bob, agent.bot()).await;
    assert!(offers_nothing(&gone) && gone.channel.is_none(), "{gone:?}");

    // Another computer has it, which said nothing yet.
    a.offers(&agent, all(general)).await;
    let again = a.on_another(&a.bob, &agent).await;
    let gone = a.seen(&a.bob, agent.bot()).await;
    assert!(offers_nothing(&gone) && gone.channel.is_none(), "{gone:?}");
    let r = a.offer(&agent.token, all(general)).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    a.offers(&again, all(general)).await;
    assert!(!offers_nothing(&a.seen(&a.bob, agent.bot()).await));

    // Taken out of the community, nothing of it stays.
    let installation = agent.dto.installation_id;
    let path = format!("/v1/installations/{installation}");
    let r = a.ask(Method::DELETE, &a.alice, &path, None).await;
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM agent_offers");
    assert_eq!(left.fetch_one(&a.c.pool).await.unwrap(), 0);
}

const REFUSED: &str = "only choose this for one agent of your own";

impl Agents {
    /// `token`'s person writes `body` in `channel`, with more fields in `with`.
    async fn write(&self, token: &str, channel: ChannelId, body: &str, with: &Value) -> Response {
        let mut message = json!({ "client_message_id": ClientMessageId::new(), "body": body });
        for (name, is) in with.as_object().unwrap() {
            message[name] = is.clone();
        }
        let path = format!("/v1/channels/{channel}/messages");
        self.c.post_json(token, &path, &message).await
    }

    async fn wrote(&self, token: &str, channel: ChannelId, body: &str, with: &Value) -> Value {
        let r = self.write(token, channel, body, with).await;
        created(r).await
    }

    async fn chosen(&self) -> i64 {
        let count = sqlx::query_scalar("SELECT count(*) FROM agent_orders");
        count.fetch_one(&self.c.pool).await.unwrap()
    }
}

async fn created(r: Response) -> Value {
    let (status, text) = (r.status(), r.text().await.unwrap());
    assert_eq!(status, StatusCode::CREATED, "{text}");
    serde_json::from_str(&text).unwrap()
}

async fn is_refused(r: Response) {
    let (status, text) = (r.status(), r.text().await.unwrap());
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains(REFUSED), "{text}");
}

/// `message` among those that were `read`.
fn found(read: &[Value], message: &Value) -> Value {
    let its = read.iter().find(|one| one["id"] == message["id"]);
    its.unwrap().clone()
}

#[sqlx::test]
async fn an_order_has_its_choice_for_that_agents_program_alone(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let (agent, other) = (
        a.linked(&a.bob, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.offers(&agent, all(general)).await;
    let ask = json!({ "way": "ask", "model": "fable", "effort": "max" });
    let order = a.wrote(&a.bob, general, "@skipper is it blue?", &ask).await;
    let has_none = |one: &Value| {
        ["way", "model", "effort"]
            .iter()
            .all(|is| one[is].is_null())
    };
    // Nobody else is told, and its author's app neither.
    assert!(has_none(&order));
    let plain = a
        .wrote(&a.bob, general, "@skipper paint it", &json!({}))
        .await;

    let read = a.read_by(&agent, general, true).await;
    let its = found(&read, &order);
    assert_eq!(
        (&its["way"], &its["model"], &its["effort"]),
        (&json!("ask"), &json!("fable"), &json!("max"))
    );
    assert_eq!(its["body"], "@skipper is it blue?");
    assert!(found(&read, &plain)["way"].is_null());
    let others = found(&a.read_by(&other, general, true).await, &order);
    assert!(has_none(&others), "{others}");

    // An edit changes the words only, and has no field for more.
    let path = format!(
        "/v1/channels/{general}/messages/{}",
        order["id"].as_str().unwrap()
    );
    let edit = |body: Value| a.ask(Method::PATCH, &a.bob, &path, Some(body));
    for more in [json!({ "way": "build" }), json!({ "effort": "low" })] {
        let mut body = more;
        body["body"] = json!("@skipper paint it");
        assert_eq!(edit(body).await.status(), StatusCode::BAD_REQUEST);
    }
    let _: Value = ok(edit(json!({ "body": "@skipper paint it" })).await).await;
    let its = found(&a.read_by(&agent, general, true).await, &order);
    assert_eq!(
        (&its["way"], &its["effort"], &its["body"]),
        (&json!("ask"), &json!("max"), &json!("@skipper paint it"))
    );
    assert!(its["edited_at"].is_string());

    // A forwarded copy has none of it.
    let copy = json!({ "client_message_id": ClientMessageId::new(),
        "channel_id": general, "message_id": order["id"] });
    let to = format!("/v1/channels/{general}/forwards");
    let copy = created(a.c.post_json(&a.bob, &to, &copy).await).await;
    let its = found(&a.read_by(&agent, general, true).await, &copy);
    assert!(has_none(&its) && its["forwarded"] == true, "{its}");

    // Once it's deleted nobody reads it any more.
    let r = a.ask(Method::DELETE, &a.bob, &path, None).await;
    assert!(r.status().is_success());
    let its = found(&a.read_by(&agent, general, true).await, &order);
    assert!(has_none(&its) && its["deleted"] == true, "{its}");
}

/// An Ask that reached an older program would be done as any order: it could build.
#[sqlx::test]
async fn an_older_program_gets_no_order_with_a_choice(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.offers(&agent, all(general)).await;
    let ask = json!({ "way": "ask" });
    let order = a.wrote(&a.bob, general, "@skipper is it blue?", &ask).await;
    let plain = a
        .wrote(&a.bob, general, "@skipper paint it", &json!({}))
        .await;
    let read = a.read_by(&agent, general, false).await;
    let its = found(&read, &order);
    assert_eq!((&its["deleted"], &its["body"]), (&json!(true), &json!("")));
    assert!(its["way"].is_null() && its["seq"] == order["seq"]);
    assert_eq!(found(&read, &plain)["body"], "@skipper paint it");
    // And there's nothing to choose from now on.
    is_refused(a.write(&a.bob, general, "@skipper is it red?", &ask).await).await;
}

/// Each gets the same answer, whatever the agent offers, and nothing is posted.
#[sqlx::test]
async fn a_choice_is_its_owners_for_one_agent_that_offers_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (general, private) = (a.c.s.a_general, a.c.s.a_private);
    let agent = a.linked(&a.bob, "Skipper").await;
    let (silent, alices) = (
        a.linked(&a.bob, "Forge").await,
        a.linked(&a.alice, "Atlas").await,
    );
    let mut offer = all(general);
    offer["ways"] = json!(["ask", "plan"]);
    a.offers(&agent, offer).await;
    a.offers(&alices, all(general)).await;
    add_channel_member(&a.c.pool, private, agent.bot()).await;
    add_channel_member(&a.c.pool, private, a.c.s.bob).await;
    let (_, cy) = a.c.joined("cy", a.ws(), "member").await;
    let said = json!({ "client_message_id": ClientMessageId::new(), "body": "Painted." });
    let posts = format!("/v1/bot/channels/{general}/messages");
    let said = created(a.ask(Method::POST, &agent.token, &posts, Some(said)).await).await;
    let root = a.wrote(&a.bob, general, "The shop", &json!({})).await;
    let ask = json!({ "way": "ask" });
    let before = a.read_by(&agent, general, true).await.len();

    let mut got_in = Vec::new();
    for (who, channel, body, with) in [
        // Somebody else, with what it offers and what it doesn't.
        (&a.alice, general, "@skipper go", &json!({ "way": "build" })),
        (&a.alice, general, "@skipper go", &ask),
        (&cy, general, "@skipper go", &json!({ "model": "opus" })),
        (&cy, general, "@skipper go", &json!({ "effort": "low" })),
        (
            &cy,
            general,
            "go",
            &json!({ "way": "ask", "reply_to": said["id"] }),
        ),
        (&a.bob, general, "@atlas go", &ask),
        // Two, one that offers nothing, and none.
        (&a.bob, general, "@skipper @forge go", &ask),
        (&a.bob, general, "@skipper @atlas go", &ask),
        (
            &a.bob,
            general,
            "@forge go",
            &json!({ "way": "ask", "reply_to": said["id"] }),
        ),
        (&a.bob, general, "@forge go", &ask),
        (&a.bob, general, "go", &ask),
        // What it doesn't offer, or not there.
        (&a.bob, general, "@skipper go", &json!({ "way": "build" })),
        (&a.bob, general, "@skipper go", &json!({ "way": "dream" })),
        (
            &a.bob,
            general,
            "@skipper go",
            &json!({ "model": "sonnet" }),
        ),
        (
            &a.bob,
            general,
            "@skipper go",
            &json!({ "way": "ask", "model": "sonnet" }),
        ),
        (&a.bob, private, "@skipper go", &ask),
        // Its program reads no threads.
        (
            &a.bob,
            general,
            "@skipper go",
            &json!({ "way": "ask", "thread_root": root["id"] }),
        ),
    ] {
        let r = a.write(who, channel, body, with).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        if status != StatusCode::BAD_REQUEST || !text.contains(REFUSED) {
            got_in.push(format!("{body} {with}: {status} {text}"));
        }
    }
    assert!(got_in.is_empty(), "{got_in:#?}");
    assert_eq!(a.read_by(&agent, general, true).await.len(), before);
    assert_eq!(a.chosen().await, 0);

    // An answer to what it said is an order to it too, and so is one in a thread and the channel.
    let plan = json!({ "way": "plan", "reply_to": said["id"] });
    let order = a.wrote(&a.bob, general, "go", &plan).await;
    let its = found(&a.read_by(&agent, general, true).await, &order);
    assert_eq!(
        (&its["way"], &its["reply_to"]),
        (&json!("plan"), &said["id"])
    );
    let both = json!({ "way": "ask", "thread_root": root["id"], "also_in_channel": true });
    a.wrote(&a.bob, general, "@skipper go", &both).await;
    // Of a token that another computer has now, nothing counts.
    a.on_another(&a.bob, &agent).await;
    is_refused(a.write(&a.bob, general, "@skipper go", &ask).await).await;
    drop(silent);
}

/// Each model has efforts of its own, and without a word it's the usual one.
#[sqlx::test]
async fn an_effort_is_one_of_the_models_own(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let (agent, other) = (
        a.linked(&a.bob, "Skipper").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.offers(&agent, all(general)).await;
    let mut got_in = Vec::new();
    for with in [
        json!({ "effort": "max" }),
        json!({ "effort": "ultra" }),
        json!({ "model": "haiku", "effort": "low" }),
        json!({ "model": "fable", "effort": "high" }),
        json!({ "way": "ask", "model": "sonnet", "effort": "low" }),
    ] {
        let r = a.write(&a.bob, general, "@skipper go", &with).await;
        let (status, text) = (r.status(), r.text().await.unwrap());
        if status != StatusCode::BAD_REQUEST || !text.contains(REFUSED) {
            got_in.push(format!("{with}: {status} {text}"));
        }
    }
    assert!(got_in.is_empty(), "{got_in:#?}");
    assert_eq!(a.chosen().await, 0);

    let hard = json!({ "effort": "high" });
    let order = a.wrote(&a.bob, general, "@skipper go", &hard).await;
    let its = found(&a.read_by(&agent, general, true).await, &order);
    assert_eq!(
        (&its["way"], &its["effort"]),
        (&Value::Null, &hard["effort"])
    );
    let others = found(&a.read_by(&other, general, true).await, &order);
    assert!(others["effort"].is_null());
}

/// The same message once more is the same one, and with another choice it's none.
#[sqlx::test]
async fn sent_again_its_choice_is_as_it_was(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.offers(&agent, all(general)).await;
    let ask = json!({ "way": "ask", "effort": "high" });
    let order = a.wrote(&a.bob, general, "@skipper go", &ask).await;
    let again = |with: Value| {
        let mut with = with;
        with["client_message_id"] = order["client_message_id"].clone();
        let a = &a;
        async move { a.write(&a.bob, general, "@skipper go", &with).await }
    };
    let same: Value = ok(again(ask.clone()).await).await;
    assert_eq!(same["id"], order["id"]);
    for other in [
        json!({}),
        json!({ "way": "ask" }),
        json!({ "way": "build", "effort": "high" }),
        json!({ "way": "ask", "model": "opus", "effort": "high" }),
        json!({ "way": "ask", "effort": "low" }),
    ] {
        let r = again(other).await;
        refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    let its = found(&a.read_by(&agent, general, true).await, &order);
    assert_eq!(its["way"], "ask");
}

/// Held, it would be posted later without its choice.
#[sqlx::test]
async fn with_a_choice_its_blocked_and_never_held(pool: PgPool) {
    let a = Agents::new(pool).await;
    let general = a.c.s.a_general;
    let agent = a.linked(&a.bob, "Skipper").await;
    a.offers(&agent, all(general)).await;
    a.role(a.c.s.bob, "member").await;
    let filter = json!({ "pattern": "spoiler", "action": "hold" });
    let path = format!("/v1/workspaces/{}/word-filter", a.ws());
    let r = a.c.post_json(&a.alice, &path, &filter).await;
    assert!(r.status().is_success(), "{}", r.status());
    let ask = json!({ "way": "ask" });
    let r = a.write(&a.bob, general, "@skipper spoiler", &ask).await;
    assert!(r.status().is_client_error(), "{}", r.status());
    let held = || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM held_messages");
    assert_eq!(held().fetch_one(&a.c.pool).await.unwrap(), 0);
    // Nor is one that's held already sent again with one.
    let key = json!({ "client_message_id": ClientMessageId::new() });
    a.write(&a.bob, general, "@skipper spoiler", &key).await;
    assert_eq!(held().fetch_one(&a.c.pool).await.unwrap(), 1);
    let mut with = key;
    with["way"] = json!("ask");
    let r = a.write(&a.bob, general, "@skipper spoiler", &with).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
}

/// Each name and id is as long as it may be, and together they're more than is kept.
#[sqlx::test(migrations = "./migrations")]
async fn an_offer_thats_too_large_is_refused_and_the_one_before_stays(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Skipper").await;
    let general = a.c.s.a_general;
    a.offers(&agent, all(general)).await;
    let of = |n: usize| {
        let id = format!("{n}{}", "x".repeat(99));
        json!({ "id": id, "name": "\u{1f600}".repeat(40) })
    };
    let models: Vec<Value> = (0..8)
        .map(|n| {
            let mut model = of(n);
            model["efforts"] = (0..8).map(of).collect();
            model["usual_effort"] = of(0)["id"].clone();
            model
        })
        .collect();
    let most = json!({ "channel": general, "ways": ["ask"], "models": models,
        "usual_model": of(0)["id"] });
    let r = a.offer(&agent.token, most).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    let kept = "SELECT offer->>'usual_model' FROM agent_offers";
    let kept: String = (sqlx::query_scalar(kept).fetch_one(&a.c.pool).await).unwrap();
    assert_eq!(kept, "opus");
}
