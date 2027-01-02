//! Commands, buttons and a select (M3 slice 5, ADR-0016 section 7): a person uses an
//! app's slash command or clicks its bot's button, the bot gets an `interaction` event
//! through the outbox, and answers it once, in the channel or only to that person.
//! Only people who may post in the channel interact, only with apps installed in its
//! workspace whose bot can read it; only that installation's bot answers, once, in time.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use bot_ws::{ack, event, gateway, next};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::{ChannelId, InteractionId, UserId};
use yapp_protocol::apps::InstallAppResponse;
use yapp_protocol::bot::BotMessageDto;
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{HistoryResponse, MessageDto};
use yapp_protocol::interactions::{
    BotAnswerResponse, ButtonDto, ButtonStyle, CommandsResponse, ComponentDto, InteractResponse,
    InteractionAction, InteractionData, InteractionOutcome, OptionKindDto, OptionValue,
};
use yapp_protocol::version::ANSWER_LATER;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;

const POLL: &str = "[[commands]]\nname = \"poll\"\ndescription = \"Start a poll\"\n\
                    usage = \"<question>\"\n";
const ROLL: &str = "[[commands]]\nname = \"roll\"\ndescription = \"Roll a die\"\n";

/// How long a bot has to answer under [`patient`], and in all once it asked for more time. A busy
/// database doesn't take that long. What has to be over goes by [`time_passes`] and not by the clock.
const AT_FIRST: Duration = Duration::from_secs(10);
const IN_ALL: Duration = Duration::from_secs(30);

/// Fast polling, development webhooks so a test webhook on 127.0.0.1 is allowed, and
/// bot limits no test here reaches.
fn quick() -> Config {
    Config {
        delivery: DeliveryConfig {
            retry_after: vec![Duration::from_millis(50)],
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
        bot_limits: Budget {
            writes_per_minute: 10_000,
            reads_per_minute: 10_000,
            writes_per_day: 10_000,
            channel_writes_per_second: 10_000,
            ..Budget::default()
        },
        ..Config::default()
    }
}

/// [`quick`], with [`AT_FIRST`] and [`IN_ALL`].
fn patient() -> Config {
    let mut config = quick();
    config.delivery.interaction_timeout = AT_FIRST;
    config.delivery.later_timeout = IN_ALL;
    config
}

/// `time` passes for the answer to `id`: it's due that much sooner.
async fn time_passes(pool: &PgPool, id: InteractionId, time: Duration) {
    let passes = "UPDATE app_interactions \
                  SET expires_at = expires_at - make_interval(secs => $2) WHERE id = $1";
    let passes = sqlx::query(passes)
        .bind(id.as_uuid())
        .bind(time.as_secs_f64());
    assert_eq!(passes.execute(pool).await.unwrap().rows_affected(), 1);
}

impl Ctx {
    /// alice's app `id` with the `commands` scope (and `more` scopes), declaring `toml`'s
    /// commands, installed into `ws_a`; events come by the bot gateway.
    async fn command_app(
        &self,
        alice: &str,
        id: &str,
        more: &[&str],
        toml: &str,
    ) -> InstallAppResponse {
        let mut scopes = vec!["commands"];
        scopes.extend_from_slice(more);
        self.bot_app(alice, id, &scopes, toml).await
    }

    async fn commands(&self, token: &str, channel: ChannelId) -> reqwest::Response {
        self.get(token, &format!("/v1/channels/{channel}/commands"))
            .await
    }

    async fn command_names(&self, token: &str, channel: ChannelId) -> Vec<String> {
        let r = self.commands(token, channel).await;
        assert_eq!(r.status(), StatusCode::OK);
        let list: CommandsResponse = r.json().await.unwrap();
        list.commands.into_iter().map(|c| c.name).collect()
    }

    async fn interact(&self, token: &str, channel: ChannelId, body: Value) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/channels/{channel}/interactions"),
            &body,
        )
        .await
    }

    /// `token`'s person uses `/name text` of `installed` in `channel`.
    async fn use_command(
        &self,
        token: &str,
        channel: ChannelId,
        installed: &InstallAppResponse,
        name: &str,
        text: &str,
    ) -> reqwest::Response {
        self.interact(
            token,
            channel,
            json!({
                "type": "command",
                "installation_id": installed.installation.id,
                "name": name,
                "text": text,
            }),
        )
        .await
    }

    async fn used(&self, token: &str, installed: &InstallAppResponse, name: &str) -> InteractionId {
        let r = self
            .use_command(token, self.s.a_general, installed, name, "")
            .await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        r.json::<InteractResponse>().await.unwrap().interaction_id
    }

    async fn answer(&self, bot_token: &str, id: InteractionId, body: Value) -> reqwest::Response {
        self.post_json(
            bot_token,
            &format!("/v1/bot/interactions/{id}/answer"),
            &body,
        )
        .await
    }

    /// The bot posts `body` with `components` in `a_general`.
    async fn bot_posts(&self, bot_token: &str, body: &str, components: Value) -> reqwest::Response {
        self.post_json(
            bot_token,
            &format!("/v1/bot/channels/{}/messages", self.s.a_general),
            &json!({ "client_message_id": Uuid::now_v7(), "body": body, "components": components }),
        )
        .await
    }

    async fn history(&self, token: &str, channel: ChannelId) -> Vec<MessageDto> {
        let r = self
            .get(token, &format!("/v1/channels/{channel}/messages"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<HistoryResponse>().await.unwrap().messages
    }
}

fn buttons() -> Value {
    json!([
        { "type": "button", "custom_id": "vote:pizza", "label": "Pizza", "style": "primary" },
        { "type": "button", "custom_id": "vote:sushi", "label": "Sushi" },
        { "type": "select", "custom_id": "size", "placeholder": "How hungry?",
          "options": [ { "value": "small", "label": "A bit" }, { "value": "large", "label": "Very" } ] },
    ])
}

/// The interaction in `e`.
fn interaction(e: &EventEnvelope) -> &InteractionData {
    match &e.event {
        Event::Interaction(data) => data,
        other => panic!("expected an interaction, got {other:?}"),
    }
}

/// The next interaction on the bot's connection, acked.
async fn next_interaction(ws: &mut Ws) -> InteractionData {
    loop {
        let e = event(ws).await;
        ack(ws, e.delivery_id).await;
        if let Event::Interaction(data) = e.event {
            return data;
        }
    }
}

async fn answered(ws: &mut Ws) -> InteractionId {
    next_matching(ws, "interaction.answered", |f| match f {
        ServerFrame::InteractionAnswered { interaction_id, .. } => Some(interaction_id),
        _ => None,
    })
    .await
}

/// Whether any frame `pick` takes comes within `within`.
async fn any_within(ws: &mut Ws, within: Duration, pick: impl Fn(&ServerFrame) -> bool) -> bool {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let deadline = tokio::time::Instant::now() + within;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = msg
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
            && pick(&frame)
        {
            return true;
        }
    }
    false
}

#[sqlx::test(migrations = "./migrations")]
async fn commands_are_offered_where_their_bot_can_read(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    // Commands declared, but the scope not asked for: none offered.
    c.bot_app(&alice, "com.example.quiet", &["messages:write"], "")
        .await;

    let r = c.commands(&bob, c.s.a_general).await;
    assert_eq!(r.status(), StatusCode::OK);
    let list: CommandsResponse = r.json().await.unwrap();
    assert_eq!(list.commands.len(), 1);
    let poll_command = &list.commands[0];
    assert_eq!(poll_command.name, "poll");
    assert_eq!(poll_command.description, "Start a poll");
    assert_eq!(poll_command.usage.as_deref(), Some("<question>"));
    assert_eq!(poll_command.installation_id, poll.installation.id);
    assert_eq!(poll_command.bot.display_name, "Poll");
    assert_eq!(poll_command.bot.username, "poll-bot");

    // Not in a private channel the bot wasn't added to.
    assert!(c.command_names(&alice, c.s.a_private).await.is_empty());
    // Someone outside the workspace learns nothing.
    let carol = c.login("carol").await;
    assert_eq!(
        c.commands(&carol, c.s.a_general).await.status(),
        StatusCode::NOT_FOUND
    );
    // A disabled installation offers nothing.
    c.act(&alice, poll.installation.id, "disable").await;
    assert!(c.command_names(&bob, c.s.a_general).await.is_empty());
}

/// A manifest stored by a newer server (read after a rollback) may have fields this one
/// doesn't know: the commands it can read are still offered, one it can't is left out,
/// and the list never fails for it.
#[sqlx::test(migrations = "./migrations")]
async fn a_stored_manifest_from_a_newer_server_still_lists_what_it_can(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let newer =
        r#"[{"name":"zap","description":"Zap","options":[{"name":"x","kind":"hologram"}]}]"#;
    sqlx::query(
        "UPDATE app_versions SET manifest = jsonb_set(
             jsonb_set(manifest::jsonb || '{\"newer\": true}', '{commands,0,later}', '1'),
             '{commands}', (manifest::jsonb -> 'commands') || $1::jsonb)::text",
    )
    .bind(newer)
    .execute(&c.pool)
    .await
    .unwrap();

    assert_eq!(c.command_names(&alice, c.s.a_general).await, ["poll"]);
    let r = c
        .get(&alice, &format!("/v1/workspaces/{}/apps", c.s.ws_a))
        .await;
    assert_eq!(r.status(), StatusCode::OK, "the workspace's apps too");
    let r = c
        .get(&alice, &format!("/v1/workspaces/{}/apps/summary", c.s.ws_a))
        .await;
    assert_eq!(r.status(), StatusCode::OK, "and what they offer");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_command_reaches_its_bot_whose_answer_posts_in_the_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let mut bot = gateway(&c, &poll.token).await;
    let mut bobs = c.gateway(&bob).await;

    let r = c
        .use_command(&bob, c.s.a_general, &poll, "poll", "  Lunch? ")
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let started: InteractResponse = r.json().await.unwrap();

    let got = next_interaction(&mut bot).await;
    assert_eq!(got.interaction_id, started.interaction_id);
    assert_eq!(got.expires_at, started.expires_at);
    assert_eq!(got.channel_id, c.s.a_general);
    assert_eq!(got.user.id, c.s.bob);
    assert_eq!(got.user.username, "bob");
    assert!(!got.user.bot);
    assert_eq!(
        got.action,
        InteractionAction::Command {
            name: "poll".into(),
            text: "Lunch?".into(),
            options: vec![],
        }
    );

    // Answering needs only `commands`: the answer is the bot's message in the channel.
    let r = c
        .answer(
            &poll.token,
            got.interaction_id,
            json!({ "body": "Lunch? Pick one", "components": buttons() }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let posted: BotAnswerResponse = r.json().await.unwrap();
    let posted: BotMessageDto = posted.message.expect("posted in the channel");
    assert_eq!(posted.components.len(), 3);

    let live = next_matching(&mut bobs, "the answer", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(live.id, posted.id);
    assert_eq!(live.author.username, "poll-bot");
    assert_eq!(
        live.components[0],
        ComponentDto::Button(ButtonDto {
            custom_id: "vote:pizza".into(),
            label: "Pizza".into(),
            style: ButtonStyle::Primary,
        })
    );
    assert_eq!(answered(&mut bobs).await, started.interaction_id);
    let stored = c.history(&alice, c.s.a_general).await;
    assert_eq!(
        stored.last().unwrap().components.len(),
        3,
        "kept with the message"
    );
}

/// What people paste into a command that takes no options arrives as it was, line by line:
/// a puzzle's result, say.
#[sqlx::test(migrations = "./migrations")]
async fn a_command_without_options_gets_every_line_pasted_after_it(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let mut bot = gateway(&c, &poll.token).await;

    let pasted = "Look!\r\n\r\nSomegame 1\u{202f}234 3/6*\n\n⬛🟨⬛⬛🟩\n🟩🟩🟩🟩🟩\n";
    let r = c
        .use_command(&bob, c.s.a_general, &poll, "poll", pasted)
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = next_interaction(&mut bot).await;
    assert_eq!(
        got.action,
        InteractionAction::Command {
            name: "poll".into(),
            text: "Look!\n\nSomegame 1\u{202f}234 3/6*\n\n⬛🟨⬛⬛🟩\n🟩🟩🟩🟩🟩".into(),
            options: vec![],
        }
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_ephemeral_answer_reaches_only_the_person_and_isnt_stored(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let mut bot = gateway(&c, &poll.token).await;
    let mut alices = c.gateway(&alice).await;
    let mut bobs = c.gateway(&bob).await;

    let id = c.used(&bob, &poll, "poll").await;
    assert_eq!(next_interaction(&mut bot).await.interaction_id, id);
    let r = c
        .answer(
            &poll.token,
            id,
            json!({ "body": "Only you", "ephemeral": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let answer: BotAnswerResponse = r.json().await.unwrap();
    assert_eq!(answer.message, None, "nothing posted");

    let shown = next_matching(&mut bobs, "message.ephemeral", |f| match f {
        ServerFrame::EphemeralMessage(e) => Some(e),
        _ => None,
    })
    .await;
    assert_eq!(shown.interaction_id, id);
    assert_eq!(shown.message.body, "Only you");
    assert_eq!(shown.message.channel_id, c.s.a_general);
    assert_eq!(shown.message.author.username, "poll-bot");
    assert_eq!(shown.message.seq, None);
    assert_eq!(answered(&mut bobs).await, id);

    assert!(
        !any_within(&mut alices, Duration::from_millis(300), |f| matches!(
            f,
            ServerFrame::EphemeralMessage(_) | ServerFrame::MessageCreated { .. }
        ))
        .await,
        "nobody else hears of it"
    );
    assert!(
        c.history(&bob, c.s.a_general).await.is_empty(),
        "and it isn't stored"
    );

    // Text only: a button on it couldn't be checked when clicked.
    let id = c.used(&bob, &poll, "poll").await;
    let r = c
        .answer(
            &poll.token,
            id,
            json!({ "body": "x", "ephemeral": true, "components": buttons() }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_interaction_is_answered_once_by_its_own_bot_in_time(pool: PgPool) {
    let c = Ctx::with_config(pool, patient()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let other = c
        .command_app(&alice, "com.example.other", &["messages:write"], ROLL)
        .await;

    let id = c.used(&bob, &poll, "poll").await;
    // Another installation's bot can't answer it, nor can a person.
    let r = c
        .answer(&other.token, id, json!({ "body": "mine now" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.answer(&bob, id, json!({ "body": "me" })).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // Acknowledged without a message: nothing posted, and it's used up.
    let r = c.answer(&poll.token, id, json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(c.history(&bob, c.s.a_general).await.is_empty());
    let r = c.answer(&poll.token, id, json!({ "body": "again" })).await;
    assert_eq!(r.status(), StatusCode::GONE);
    assert_eq!(error_code(r).await, "interaction_expired");

    // Too late.
    let id = c.used(&bob, &poll, "poll").await;
    time_passes(&c.pool, id, AT_FIRST).await;
    let r = c.answer(&poll.token, id, json!({ "body": "late" })).await;
    assert_eq!(r.status(), StatusCode::GONE);

    // Unknown ids are not found.
    let r = c
        .answer(&poll.token, InteractionId::new(), json!({ "body": "?" }))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_people_who_may_post_use_commands_of_apps_there(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let carol = c.login("carol").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let quiet = c
        .bot_app(&alice, "com.example.quiet", &["messages:write"], "")
        .await;

    let status = |r: reqwest::Response| r.status();
    // Someone outside the workspace; a private channel bob isn't in.
    assert_eq!(
        status(
            c.use_command(&carol, c.s.a_general, &poll, "poll", "")
                .await
        ),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(c.use_command(&bob, c.s.a_private, &poll, "poll", "").await),
        StatusCode::NOT_FOUND
    );
    // alice may post in the private channel, but the bot can't read it.
    assert_eq!(
        status(
            c.use_command(&alice, c.s.a_private, &poll, "poll", "")
                .await
        ),
        StatusCode::NOT_FOUND
    );
    // A command it doesn't have; an app without the `commands` scope.
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &poll, "roll", "").await),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &quiet, "roll", "").await),
        StatusCode::NOT_FOUND
    );
    // Another workspace's installation, used in this one.
    let r = c
        .register(
            &carol,
            &app_support::manifest_for("com.example.b", "1.0.0", &["commands"], POLL),
        )
        .await;
    let b_app: yapp_protocol::apps::RegisterAppResponse = r.json().await.unwrap();
    let r = c
        .install(&carol, c.s.ws_b, b_app.app.id, "1.0.0", &["commands"])
        .await;
    let in_b: InstallAppResponse = r.json().await.unwrap();
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &in_b, "poll", "").await),
        StatusCode::NOT_FOUND
    );
    // Disabled, then switched off on the instance.
    c.act(&alice, poll.installation.id, "disable").await;
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &poll, "poll", "").await),
        StatusCode::NOT_FOUND
    );
    c.act(&alice, poll.installation.id, "enable").await;
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &poll, "poll", "").await),
        StatusCode::ACCEPTED
    );
    c.make_instance_admin("alice").await;
    c.set_killed(&alice, poll.installation.app_id, true).await;
    assert_eq!(
        status(c.use_command(&bob, c.s.a_general, &poll, "poll", "").await),
        StatusCode::NOT_FOUND
    );
    // Text past a message's limit.
    c.set_killed(&alice, poll.installation.app_id, false).await;
    let long = "x".repeat(5_000);
    assert_eq!(
        status(
            c.use_command(&bob, c.s.a_general, &poll, "poll", &long)
                .await
        ),
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_command_goes_to_the_installation_named_not_another_with_the_same_name(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    // Another app claims the same name.
    let other = c.command_app(&alice, "com.example.other", &[], POLL).await;
    let r = c.commands(&bob, c.s.a_general).await;
    let list: CommandsResponse = r.json().await.unwrap();
    let mut offered: Vec<_> = list
        .commands
        .iter()
        .map(|cmd| {
            (
                cmd.name.as_str(),
                cmd.installation_id,
                cmd.bot.username.as_str(),
            )
        })
        .collect();
    offered.sort();
    let mut expected = vec![
        ("poll", poll.installation.id, "poll-bot"),
        ("poll", other.installation.id, "other-bot"),
    ];
    expected.sort();
    assert_eq!(offered, expected, "both, each with its own bot");

    for (installed, used) in [(&poll, &other), (&other, &poll)] {
        sqlx::query("DELETE FROM app_interactions")
            .execute(&c.pool)
            .await
            .unwrap();
        let r = c
            .use_command(&bob, c.s.a_general, installed, "poll", "secret plan")
            .await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let went: Vec<Uuid> = sqlx::query_scalar(
            "SELECT e.installation_id FROM app_events e \
             JOIN app_interactions x ON x.id = e.id",
        )
        .fetch_all(&c.pool)
        .await
        .unwrap();
        assert_eq!(
            went,
            [installed.installation.id.as_uuid()],
            "only the one named"
        );
        assert_ne!(installed.installation.id, used.installation.id);
    }
    // A name an installation doesn't declare isn't sent to it, even if another has it.
    let roll = c.command_app(&alice, "com.example.roll", &[], ROLL).await;
    assert_eq!(
        c.use_command(&bob, c.s.a_general, &roll, "poll", "")
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_click_reaches_the_bot_whose_message_it_was_on(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let mut bot = gateway(&c, &poll.token).await;
    let r = c.bot_posts(&poll.token, "Lunch?", buttons()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let posted: BotMessageDto = r.json().await.unwrap();

    let click = |custom_id: &str| json!({ "type": "button", "message_id": posted.id, "custom_id": custom_id });
    let r = c.interact(&bob, c.s.a_general, click("vote:sushi")).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = next_interaction(&mut bot).await;
    assert_eq!(
        got.action,
        InteractionAction::Button {
            message_id: posted.id,
            custom_id: "vote:sushi".into()
        }
    );
    let r = c
        .interact(
            &bob,
            c.s.a_general,
            json!({ "type": "select", "message_id": posted.id, "custom_id": "size", "value": "large" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    assert_eq!(
        next_interaction(&mut bot).await.action,
        InteractionAction::Select {
            message_id: posted.id,
            custom_id: "size".into(),
            value: "large".into()
        }
    );

    // Only what the message carries.
    let status = |r: reqwest::Response| r.status();
    assert_eq!(
        status(c.interact(&bob, c.s.a_general, click("vote:tacos")).await),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(c.interact(&bob, c.s.a_general, click("size")).await),
        StatusCode::NOT_FOUND,
        "a select isn't a button"
    );
    let r = c
        .interact(
            &bob,
            c.s.a_general,
            json!({ "type": "select", "message_id": posted.id, "custom_id": "size", "value": "huge" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // A person's message, the message in another channel, a deleted message.
    let r = c
        .post(
            &alice,
            c.s.a_general,
            json!({ "client_message_id": Uuid::now_v7(), "body": "hi" }),
        )
        .await;
    let own: MessageDto = r.json().await.unwrap();
    let r = c
        .interact(
            &bob,
            c.s.a_general,
            json!({ "type": "button", "message_id": own.id, "custom_id": "vote:pizza" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        status(c.interact(&alice, c.s.a_private, click("vote:pizza")).await),
        StatusCode::NOT_FOUND
    );
    let r = c
        .http
        .delete(c.url(&format!(
            "/v1/bot/channels/{}/messages/{}",
            c.s.a_general, posted.id
        )))
        .bearer_auth(&poll.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        status(c.interact(&bob, c.s.a_general, click("vote:pizza")).await),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn components_are_checked_strictly(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let button =
        |id: &str, label: &str| json!({ "type": "button", "custom_id": id, "label": label });
    let six: Vec<Value> = (0..6).map(|i| button(&format!("b{i}"), "B")).collect();
    let many_options: Vec<Value> = (0..26)
        .map(|i| json!({ "value": format!("v{i}"), "label": "V" }))
        .collect();
    let bad = [
        json!(six),
        json!([button("a", &"x".repeat(41))]),
        json!([button("a", "")]),
        json!([button("a", "two\nlines")]),
        json!([button("a", "zero\u{200b}width")]),
        json!([button("has space", "A")]),
        json!([button(&"x".repeat(101), "A")]),
        json!([button("", "A")]),
        json!([button("é", "A")]),
        json!([button("same", "A"), button("same", "B")]),
        json!([{ "type": "button", "custom_id": "a", "label": "A", "style": "glowing" }]),
        json!([{ "type": "slider", "custom_id": "a" }]),
        json!([{ "type": "select", "custom_id": "s", "options": [] }]),
        json!([{ "type": "select", "custom_id": "s", "options": many_options }]),
        json!([{ "type": "select", "custom_id": "s",
                 "options": [{ "value": "v", "label": "A" }, { "value": "v", "label": "B" }] }]),
        json!([{ "type": "select", "custom_id": "s", "placeholder": "x".repeat(41),
                 "options": [{ "value": "v", "label": "A" }] }]),
        json!([
            { "type": "select", "custom_id": "s", "options": [{ "value": "v", "label": "A" }] },
            { "type": "select", "custom_id": "t", "options": [{ "value": "v", "label": "A" }] },
        ]),
    ];
    for components in bad {
        let r = c.bot_posts(&poll.token, "x", components.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{components}");
    }
    let r = c.bot_posts(&poll.token, "fine", buttons()).await;
    assert_eq!(r.status(), StatusCode::CREATED);

    // Buttons need someone to answer them: `commands`.
    let plain = c
        .bot_app(&alice, "com.example.plain", &["messages:write"], "")
        .await;
    let r = c.bot_posts(&plain.token, "x", buttons()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "missing_scope");
    let r = c.bot_posts(&plain.token, "no buttons", json!([])).await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_edits_its_buttons_away(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let posted: BotMessageDto = c
        .bot_posts(&poll.token, "Lunch?", buttons())
        .await
        .json()
        .await
        .unwrap();
    let edit = |body: Value| {
        c.http
            .patch(c.url(&format!(
                "/v1/bot/channels/{}/messages/{}",
                c.s.a_general, posted.id
            )))
            .bearer_auth(&poll.token)
            .json(&body)
            .send()
    };
    // Left out: kept.
    let r = edit(json!({ "body": "Lunch? (2 votes)" })).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let kept: BotMessageDto = r.json().await.unwrap();
    assert_eq!(kept.components.len(), 3);
    let r = edit(json!({ "body": "Closed", "components": [] }))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let closed: BotMessageDto = r.json().await.unwrap();
    assert!(closed.components.is_empty());
    let r = edit(json!({ "body": "x", "components": [{ "type": "button", "custom_id": "a b", "label": "A" }] }))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// A webhook on 127.0.0.1 that answers `500` to everything and counts what it got.
async fn failing_hook() -> (Arc<Mutex<Vec<Value>>>, SocketAddr) {
    let got: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = Arc::clone(&got);
    let app = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |body: Bytes| {
            let seen = Arc::clone(&seen);
            async move {
                seen.lock()
                    .unwrap()
                    .push(serde_json::from_slice(&body).unwrap());
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (got, addr)
}

#[sqlx::test(migrations = "./migrations")]
async fn an_interaction_goes_by_webhook_once_and_is_never_retried(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let (got, addr) = failing_hook().await;
    let r = c
        .register(
            &alice,
            &app_support::manifest_for("com.example.hooked", "1.0.0", &["commands"], POLL),
        )
        .await;
    let app: yapp_protocol::apps::RegisterAppResponse = r.json().await.unwrap();
    let r = c
        .http
        .put(c.url(&format!("/v1/apps/{}/webhook", app.app.id)))
        .bearer_auth(&alice)
        .json(
            &json!({ "url": format!("http://{addr}/hook"), "proof": { "password": support::PW } }),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .install(&alice, c.s.ws_a, app.app.id, "1.0.0", &["commands"])
        .await;
    let installed: InstallAppResponse = r.json().await.unwrap();

    let id = c.used(&bob, &installed, "poll").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while got.lock().unwrap().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "the webhook got it");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    let got = got.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "a failed interaction isn't tried again");
    assert_eq!(got[0]["type"], "interaction");
    assert_eq!(got[0]["data"]["interaction_id"], json!(id));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM app_events")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "nor kept as a dead letter");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_interaction_doesnt_wait_behind_the_channels_events(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(
            &alice,
            "com.example.poll",
            &["messages:read"],
            &format!("events = [\"message.created\"]\n{POLL}"),
        )
        .await;
    let mut bot = gateway(&c, &poll.token).await;
    let r = c
        .post(
            &alice,
            c.s.a_general,
            json!({ "client_message_id": Uuid::now_v7(), "body": "first" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let first = event(&mut bot).await;
    assert_eq!(first.event.type_name(), "message.created");
    // Not acked: the channel's lane waits. The interaction doesn't.
    let id = c.used(&bob, &poll, "poll").await;
    let e = event(&mut bot).await;
    assert_eq!(interaction(&e).interaction_id, id);
    assert!(next(&mut bot, Duration::from_millis(100)).await.is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn using_commands_is_limited_per_person(pool: PgPool) {
    let config = Config {
        sends_per_user: (2, Duration::from_secs(60)),
        ..quick()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    for _ in 0..2 {
        c.used(&bob, &poll, "poll").await;
    }
    let r = c.use_command(&bob, c.s.a_general, &poll, "poll", "").await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "interactions");
    // Messages are counted apart.
    let r = c
        .post(
            &bob,
            c.s.a_general,
            json!({ "client_message_id": Uuid::now_v7(), "body": "still here" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

/// A bare "got it" is one a press, and people's own limit holds presses: it leaves the
/// bot's writes for what it posts and edits.
#[sqlx::test(migrations = "./migrations")]
async fn a_bare_acknowledgement_uses_none_of_the_bots_writes(pool: PgPool) {
    let config = Config {
        bot_limits: Budget {
            writes_per_minute: 1,
            writes_per_day: 1,
            ..quick().bot_limits
        },
        ..quick()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    for _ in 0..3 {
        let id = c.used(&bob, &poll, "poll").await;
        let r = c.answer(&poll.token, id, json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
    }
    // The write is still there, and then it's gone: words are writes, private ones too.
    let id = c.used(&bob, &poll, "poll").await;
    let quiet = json!({ "body": "Only you", "ephemeral": true });
    let r = c.answer(&poll.token, id, quiet.clone()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let id = c.used(&bob, &poll, "poll").await;
    let r = c.answer(&poll.token, id, quiet).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // Out of writes, a press can still be taken.
    let r = c.answer(&poll.token, id, json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// An acknowledgement of nothing costs the database a look, so those run out.
#[sqlx::test(migrations = "./migrations")]
async fn acknowledging_what_isnt_there_runs_out(pool: PgPool) {
    let config = Config {
        bot_limits: Budget {
            failed_acks_per_minute: 2,
            ..quick().bot_limits
        },
        ..quick()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let done = c.used(&alice, &poll, "poll").await;
    c.answer(&poll.token, done, json!({})).await;
    let r = c.answer(&poll.token, done, json!({})).await;
    assert_eq!(r.status(), StatusCode::GONE, "once");
    let r = c.answer(&poll.token, InteractionId::new(), json!({})).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.answer(&poll.token, InteractionId::new(), json!({})).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// What's typed into a command reaches a bot that may post it, so the word filter reads
/// it as it reads a message.
#[sqlx::test(migrations = "./migrations")]
async fn the_word_filter_reads_what_is_typed_into_a_command(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let remind = c
        .command_app(&alice, "com.example.remind", &[], REMIND)
        .await;
    for (pattern, action) in [("darn", "block"), ("heck", "hold")] {
        let r = c
            .post_json(
                &alice,
                &format!("/v1/workspaces/{}/word-filter", c.s.ws_a),
                &json!({ "pattern": pattern, "action": action }),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    // Nothing can wait for a moderator here, so what would be held is refused too.
    for text in ["Darn?", "what the heck"] {
        let r = c
            .use_command(&bob, c.s.a_general, &poll, "poll", text)
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{text}");
        assert_eq!(error_code(r).await, "filtered");
    }
    // Typed into an option of its own, it's read there.
    let filled = |what: &str| {
        json!({
            "type": "command",
            "installation_id": remind.installation.id,
            "name": "remind",
            "options": [
                { "name": "who", "value": "alice" },
                { "name": "when", "value": "in 1 hour" },
                { "name": "what", "value": what },
            ],
        })
    };
    let r = c.interact(&bob, c.s.a_general, filled("darn it")).await;
    assert_eq!(error_code(r).await, "filtered");
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM app_interactions")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "no bot heard any of it");

    let r = c.interact(&bob, c.s.a_general, filled("stretch")).await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    // Those who may set slow mode are exempt, as in a message.
    let r = c
        .use_command(&alice, c.s.a_general, &poll, "poll", "darn")
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_that_failed_to_post_can_be_tried_again(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let id = c.used(&bob, &poll, "poll").await;
    // The post fails (the database refuses it) after the answer was claimed.
    sqlx::query(
        "CREATE FUNCTION refuse_answer() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN IF NEW.body = 'Results soon' THEN RAISE EXCEPTION 'refused'; END IF; \
         RETURN NEW; END $$",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER refuse_answer BEFORE INSERT ON messages \
         FOR EACH ROW EXECUTE FUNCTION refuse_answer()",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c
        .answer(&poll.token, id, json!({ "body": "Results soon" }))
        .await;
    assert!(r.status().is_server_error(), "{}", r.status());

    sqlx::query("DROP TRIGGER refuse_answer ON messages")
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c
        .answer(&poll.token, id, json!({ "body": "Results soon" }))
        .await;
    assert_eq!(r.status(), StatusCode::OK, "the retry posts");
    let answered: BotAnswerResponse = r.json().await.unwrap();
    assert_eq!(answered.message.unwrap().body, "Results soon");
    // Answered now: once.
    let r = c
        .answer(&poll.token, id, json!({ "body": "Results soon" }))
        .await;
    assert_eq!(r.status(), StatusCode::GONE);
    let posted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE body = 'Results soon'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(posted, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_after_the_installation_is_disabled_is_refused(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let id = c.used(&bob, &poll, "poll").await;
    c.act(&alice, poll.installation.id, "disable").await;
    let r = c
        .answer(&poll.token, id, json!({ "body": "Too late" }))
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "app_disabled");
    let posted: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE body = 'Too late'")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(posted, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn interactions_go_with_their_installation_or_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM app_interactions")
            .fetch_one(&c.pool)
            .await
            .unwrap()
    };
    // A channel deleted (no API deletes one yet: the database's rule is what's tested).
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let lunch = yapp_server::testing::insert_channel(&c.pool, c.s.ws_a, "lunch", "public").await;
    let r = c.use_command(&bob, lunch, &poll, "poll", "").await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    assert_eq!(count().await, 1);
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(lunch.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(count().await, 0);
    // Uninstalled.
    c.used(&bob, &poll, "poll").await;
    assert_eq!(count().await, 1);
    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{}", poll.installation.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "uninstall: {}", r.status());
    assert_eq!(count().await, 0);
}

const REMIND: &str = r#"
[[commands]]
name = "remind"
description = "Remind someone"
options = [
  { name = "who", kind = "person", required = true },
  { name = "when", kind = "time", required = true },
  { name = "what", kind = "text" },
]

[[commands]]
name = "pick"
description = "Everything else"
options = [
  { name = "count", kind = "number", required = true },
  { name = "size", kind = "choice", choices = ["Small", "Large"] },
  { name = "where", kind = "channel" },
]
"#;

/// The options' values the bot got for interaction `data`, by name, as JSON.
fn option_values(data: &InteractionData) -> Vec<(String, Value)> {
    match &data.action {
        InteractionAction::Command { options, .. } => options
            .iter()
            .map(|o| (o.name.clone(), serde_json::to_value(&o.value).unwrap()))
            .collect(),
        _ => panic!("not a command: {:?}", data.action),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_commands_options_are_listed_with_a_usage_said_from_them(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    c.command_app(&alice, "com.example.remind", &[], REMIND)
        .await;
    let r = c.commands(&alice, c.s.a_general).await;
    let list: CommandsResponse = r.json().await.unwrap();
    let remind = &list.commands[0];
    assert_eq!(remind.usage.as_deref(), Some("<who> <when> [what]"));
    let kinds: Vec<OptionKindDto> = remind.options.iter().map(|o| o.kind).collect();
    assert_eq!(
        kinds,
        [
            OptionKindDto::Person,
            OptionKindDto::Time,
            OptionKindDto::Text
        ]
    );
    assert_eq!(list.commands[1].options[1].choices, ["Small", "Large"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_gets_its_options_checked_and_resolved(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let app = c
        .command_app(&alice, "com.example.remind", &[], REMIND)
        .await;
    let mut bot = gateway(&c, &app.token).await;

    // Filled in by the person's app, by name.
    let r = c
        .interact(
            &bob,
            c.s.a_general,
            json!({
                "type": "command",
                "installation_id": app.installation.id,
                "name": "pick",
                "options": [
                    { "name": "where", "value": "#General" },
                    { "name": "count", "value": "3" },
                    { "name": "size", "value": "large" },
                ],
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = next_interaction(&mut bot).await;
    assert_eq!(
        option_values(&got),
        [
            ("count".to_owned(), json!({ "kind": "number", "number": 3 })),
            (
                "size".to_owned(),
                json!({ "kind": "choice", "choice": "Large" })
            ),
            (
                "where".to_owned(),
                json!({ "kind": "channel", "channel": { "id": c.s.a_general, "name": "general" } })
            ),
        ]
    );

    // Typed as one line: a word each, the time as long as it reads, the rest as text.
    let r = c
        .use_command(
            &bob,
            c.s.a_general,
            &app,
            "remind",
            "@alice in 2 hours stretch a bit",
        )
        .await;
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let got = next_interaction(&mut bot).await;
    let values = option_values(&got);
    assert_eq!(values[0].1["user"]["id"], json!(c.s.alice));
    assert_eq!(values[0].1["kind"], "person");
    assert_eq!(values[1].1["kind"], "time");
    assert_eq!(
        values[2].1,
        json!({ "kind": "text", "text": "stretch a bit" })
    );
    let InteractionAction::Command { options, .. } = &got.action else {
        unreachable!()
    };
    let OptionValue::Time { at } = options[1].value else {
        panic!("a time")
    };
    let ahead = at - time::OffsetDateTime::now_utc();
    assert!(ahead > time::Duration::minutes(119) && ahead <= time::Duration::hours(2));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_value_that_doesnt_check_never_reaches_the_bot(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let app = c
        .command_app(&alice, "com.example.remind", &[], REMIND)
        .await;
    let roll = c.command_app(&alice, "com.example.roll", &[], ROLL).await;
    let cases: Vec<(&str, Value, &str)> = vec![
        // Someone in another workspace isn't anyone here.
        (
            "remind",
            json!({ "text": "@carol in 1 hour" }),
            "who isn't anyone in this workspace",
        ),
        (
            "remind",
            json!({ "text": "@nobody in 1 hour" }),
            "who isn't anyone in this workspace",
        ),
        ("remind", json!({ "text": "@alice" }), "when is missing"),
        ("remind", json!({ "text": "" }), "who is missing"),
        (
            "remind",
            json!({ "text": "@alice 2020-01-01T00:00:00Z" }),
            "when has passed",
        ),
        (
            "remind",
            json!({ "text": "@alice someday" }),
            "when isn't a time",
        ),
        ("pick", json!({ "text": "two" }), "count isn't a number"),
        (
            "pick",
            json!({ "text": "2 huge" }),
            "size must be one of Small, Large",
        ),
        // bob can't read alice's private channel: it answers as one that isn't there.
        (
            "pick",
            json!({ "text": "2 Small #private" }),
            "where isn't a channel you can see here",
        ),
        (
            "pick",
            json!({ "text": "2 Small #nowhere" }),
            "where isn't a channel you can see here",
        ),
        (
            "pick",
            json!({ "options": [{ "name": "colour", "value": "red" }] }),
            "/pick has no option called colour",
        ),
        (
            "pick",
            json!({ "options": [{ "name": "count", "value": "1" }, { "name": "count", "value": "2" }] }),
            "count is given twice",
        ),
        (
            "remind",
            json!({ "text": "@alice in 1 hour", "utc_offset_minutes": 900 }),
            "utc_offset_minutes is out of range",
        ),
        (
            "pick",
            json!({ "options": [{ "name": "count", "value": "1", "extra": true }] }),
            "",
        ),
    ];
    for (name, extra, said) in cases {
        let mut body = json!({
            "type": "command",
            "installation_id": app.installation.id,
            "name": name,
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let r = c.interact(&bob, c.s.a_general, body.clone()).await;
        let status = r.status();
        let text = r.text().await.unwrap();
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {status} {text}"
        );
        assert!(text.contains(said), "{body}: {text}");
    }
    // Options for a command that takes none.
    let r = c
        .interact(
            &bob,
            c.s.a_general,
            json!({
                "type": "command",
                "installation_id": roll.installation.id,
                "name": "roll",
                "options": [{ "name": "dice", "value": "2d6" }],
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

/// Rooms may have any name, a channel's too, and a private one's isn't told to anyone.
#[sqlx::test(migrations = "./migrations")]
async fn a_channel_named_is_the_channel_and_only_one_the_person_reads(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let app = c.command_app(&alice, "com.example.pick", &[], REMIND).await;
    let mut bot = gateway(&c, &app.token).await;
    let room = async |maker: &str, kind: &str, name: &str| -> uuid::Uuid {
        sqlx::query_scalar(
            "WITH made AS (INSERT INTO channels (id, workspace_id, name, kind, is_room) \
              VALUES (gen_random_uuid(), $1, $3, $4, true) RETURNING id) \
             INSERT INTO temporary_rooms (channel_id, workspace_id, made_by) \
             SELECT made.id, $1, u.id FROM made, users u \
             WHERE u.username = $2 RETURNING channel_id",
        )
        .bind(c.s.ws_a.as_uuid())
        .bind(maker)
        .bind(name)
        .bind(kind)
        .fetch_one(&c.pool)
        .await
        .unwrap()
    };
    room("carol", "public", "general").await;
    room("bob", "private", "den").await;
    let open = room("alice", "public", "den").await;
    for (name, expected) in [("general", c.s.a_general.as_uuid()), ("den", open)] {
        let r = c
            .use_command(
                &alice,
                c.s.a_general,
                &app,
                "pick",
                &format!("3 small {name}"),
            )
            .await;
        assert_eq!(r.status(), StatusCode::ACCEPTED, "{name}");
        let got = next_interaction(&mut bot).await;
        let values = option_values(&got);
        assert_eq!(values[2].1["channel"]["id"], json!(expected), "{name}");
    }
}

// ---- Answering later (`answer.later.v1`) -----------------------------------------------

/// The frames about interaction `id` until it's answered, or `within` is over.
async fn heard(ws: &mut Ws, id: InteractionId, within: Duration) -> Vec<&'static str> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let mut heard = Vec::new();
    let until = tokio::time::Instant::now() + within;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(until, ws.next()).await {
        let Message::Text(text) = frame else {
            continue;
        };
        let Ok(Some(frame)) = ServerFrame::decode(&text) else {
            continue;
        };
        heard.push(match frame {
            ServerFrame::InteractionWaiting { interaction_id, .. } if interaction_id == id => {
                "waiting"
            }
            ServerFrame::EphemeralMessage(e) if e.interaction_id == id => "only you",
            ServerFrame::MessageCreated { .. } => "message",
            ServerFrame::InteractionAnswered { interaction_id, .. } if interaction_id == id => {
                "answered"
            }
            _ => continue,
        });
        if heard.last() == Some(&"answered") {
            break;
        }
    }
    heard
}

/// The bot people write with the SDK asks for more time by itself. `/poll 12` is answered when twelve
/// seconds have passed, which they have as soon as there's more time.
#[sqlx::test(migrations = "./migrations")]
async fn a_slow_bot_has_two_minutes_and_not_more(pool: PgPool) {
    let c = Ctx::with_config(pool, patient()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let token = yapp_bot::BotToken::new(poll.token.clone()).unwrap();
    let client = yapp_bot::Client::new(&format!("http://{}", c.srv.addr), token).unwrap();
    let (replied, mut replies) = tokio::sync::mpsc::unbounded_channel();
    let db = c.pool.clone();
    let bot = yapp_bot::Bot::new(client).command("poll", move |i| {
        let (replied, db) = (replied.clone(), db.clone());
        async move {
            let (id, at_first) = (i.id(), i.expires_at());
            let took = i.text().parse().unwrap();
            if took > 0 {
                while i.expires_at() == at_first {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                time_passes(&db, id, Duration::from_secs(took)).await;
            }
            let said = i.reply(format!("That took {took}")).await.map(drop);
            let too_late = matches!(said, Err(yapp_bot::Error::Expired));
            replied.send((id, too_late)).unwrap();
            said
        }
    });
    let running = tokio::spawn(bot.run());
    let mut bobs = c.gateway_with(&bob, &[ANSWER_LATER]).await;
    let use_it = async |takes: Duration| {
        let takes = takes.as_secs().to_string();
        let r = c
            .use_command(&bob, c.s.a_general, &poll, "poll", &takes)
            .await;
        let started: InteractResponse = r.json().await.unwrap();
        started.interaction_id
    };
    let mut reply = async || {
        let reply = tokio::time::timeout(IN_ALL, replies.recv()).await;
        reply.expect("the bot replies").unwrap()
    };
    let long = Duration::from_secs(2);

    // The bot may still be connecting: it gets this once it has.
    let quick = use_it(Duration::ZERO).await;
    assert_eq!(reply().await, (quick, false));
    assert_eq!(heard(&mut bobs, quick, long).await, ["message", "answered"]);

    // Beside each other, as the bot waits two seconds before it asks.
    let slow = use_it(AT_FIRST + Duration::from_secs(2)).await;
    let late = use_it(IN_ALL).await;
    let mut both = [reply().await, reply().await];
    both.sort_by_key(|(_, too_late)| *too_late);
    assert_eq!(both, [(slow, false), (late, true)]);
    assert_eq!(
        heard(&mut bobs, slow, long).await,
        ["waiting", "message", "answered"]
    );
    assert_eq!(c.outcome(&bob, late).await, InteractionOutcome::NotAnswered);
    let said = c.history(&bob, c.s.a_general).await;
    let said: Vec<_> = said.iter().map(|said| said.body.as_str()).collect();
    assert_eq!(said, ["That took 0", "That took 12"]);
    running.abort();
}

#[sqlx::test(migrations = "./migrations")]
async fn later_is_said_once_by_the_bot_itself_and_in_time(pool: PgPool) {
    let c = Ctx::with_config(pool, patient()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let other = c.command_app(&alice, "com.example.other", &[], ROLL).await;
    let later = json!({ "later": true });
    // An app from before this, and one that knows it.
    let mut old = c.gateway(&bob).await;
    let mut new = c.gateway_with(&bob, &[ANSWER_LATER]).await;
    let mut alices = c.gateway_with(&alice, &[ANSWER_LATER]).await;

    let r = c.use_command(&bob, c.s.a_general, &poll, "poll", "").await;
    let started: InteractResponse = r.json().await.unwrap();
    let id = started.interaction_id;
    let r = c.answer(&other.token, id, later.clone()).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "another's");
    let both = json!({ "later": true, "body": "Soon", "ephemeral": true });
    let r = c.answer(&poll.token, id, both).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "nothing with it");

    let until = async || {
        let r = c.answer(&poll.token, id, later.clone()).await;
        assert_eq!(r.status(), StatusCode::OK);
        let answer: BotAnswerResponse = r.json().await.unwrap();
        answer.expires_at.expect("a new time")
    };
    let first = until().await;
    assert_eq!(first - started.expires_at, IN_ALL - AT_FIRST);
    time_passes(&c.pool, id, AT_FIRST).await;
    let again = until().await;
    assert_eq!(again, first - AT_FIRST, "said again, it adds nothing");

    let r = c
        .answer(
            &poll.token,
            id,
            json!({ "body": "Here", "ephemeral": true }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK, "after its first time was over");
    let long = Duration::from_secs(2);
    assert_eq!(
        heard(&mut new, id, long).await,
        ["waiting", "only you", "answered"]
    );
    assert_eq!(heard(&mut old, id, long).await, ["only you", "answered"]);
    let others = |f: &ServerFrame| matches!(f, ServerFrame::InteractionWaiting { .. });
    assert!(!any_within(&mut alices, Duration::from_millis(300), others).await);

    let r = c.answer(&poll.token, id, later.clone()).await;
    assert_eq!(r.status(), StatusCode::GONE, "it's answered");
    let id = c.used(&bob, &poll, "poll").await;
    time_passes(&c.pool, id, AT_FIRST).await;
    let r = c.answer(&poll.token, id, later).await;
    assert_eq!(r.status(), StatusCode::GONE, "too late to ask");
}

/// Whoever said `later` has the interaction: it isn't sent again, also not when the bot
/// connects anew before it's done.
#[sqlx::test(migrations = "./migrations")]
async fn an_interaction_being_worked_on_isnt_sent_again(pool: PgPool) {
    let c = Ctx::with_config(pool, patient()).await;
    let alice = c.login("alice").await;
    let bob = c.login("bob").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let mut bot = gateway(&c, &poll.token).await;
    let id = c.used(&bob, &poll, "poll").await;
    assert_eq!(next_interaction(&mut bot).await.interaction_id, id);
    let r = c.answer(&poll.token, id, json!({ "later": true })).await;
    assert_eq!(r.status(), StatusCode::OK);
    // Gone before it could acknowledge the event.
    drop(bot);
    let mut bot = gateway(&c, &poll.token).await;
    let second = c.used(&bob, &poll, "poll").await;
    assert_eq!(next_interaction(&mut bot).await.interaction_id, second);
    let r = c.answer(&poll.token, id, json!({})).await;
    assert_eq!(r.status(), StatusCode::OK, "and may still be answered");
}

/// Two minutes are long: whoever used the app may be timed out or gone by then, and the bot
/// out of the channel.
#[sqlx::test(migrations = "./migrations")]
async fn a_late_answer_is_said_only_if_it_still_may_be(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let later = json!({ "later": true });
    let everyone = json!({ "body": "Counted, everyone" });
    let only_you = json!({ "body": "Counted", "ephemeral": true });

    // Timed out since: nothing in the channel for them, but they may read their answer.
    let id = c.used(&bob, &poll, "poll").await;
    let r = c.answer(&poll.token, id, later.clone()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let path = format!("/v1/workspaces/{}/timeouts/{}", c.s.ws_a, c.s.bob);
    let r = c.http.put(c.url(&path)).bearer_auth(&alice);
    let r = r.json(&json!({ "minutes": 5 })).send().await.unwrap();
    assert!(r.status().is_success());
    let r = c.answer(&poll.token, id, everyone.clone()).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(r).await, "private_only");
    assert!(c.history(&alice, c.s.a_general).await.is_empty());
    let r = c.answer(&poll.token, id, only_you.clone()).await;
    assert_eq!(r.status(), StatusCode::OK);

    // A private channel, which whoever asked or the bot was taken out of since.
    let (private, bot) = (c.s.a_private, poll.installation.bot.id);
    let joins = "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) \
                 ON CONFLICT DO NOTHING";
    let leaves = "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2";
    let set = async |what: &'static str, who: UserId| {
        let done = sqlx::query(what)
            .bind(private.as_uuid())
            .bind(who.as_uuid());
        done.execute(&c.pool).await.unwrap();
    };
    for (gone, answer) in [
        (bot, only_you.clone()),
        (c.s.alice, only_you),
        (c.s.alice, everyone),
    ] {
        set(joins, bot).await;
        set(joins, c.s.alice).await;
        let r = c.use_command(&alice, private, &poll, "poll", "").await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let id = r.json::<InteractResponse>().await.unwrap();
        let id = id.interaction_id;
        let r = c.answer(&poll.token, id, later.clone()).await;
        assert_eq!(r.status(), StatusCode::OK);
        set(leaves, gone).await;
        let r = c.answer(&poll.token, id, answer.clone()).await;
        assert!(r.status().is_client_error(), "{answer} after {gone} left");
    }
    let said: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel_id = $1")
        .bind(private.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(said, 0);
}

// ---- What became of a use (`answer.kept.v1`) -------------------------------------------

impl Ctx {
    /// What the server tells `token`'s person of use `id` in `channel`, as it says it.
    async fn told(&self, token: &str, channel: ChannelId, id: InteractionId) -> Value {
        let path = format!("/v1/channels/{channel}/interactions/{id}");
        let r = self.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// Likewise, in `a_general`.
    async fn outcome(&self, token: &str, id: InteractionId) -> InteractionOutcome {
        serde_json::from_value(self.told(token, self.s.a_general, id).await).unwrap()
    }
}

/// The words, if `outcome` is an answer that has some.
fn words(outcome: InteractionOutcome) -> Option<String> {
    match outcome {
        InteractionOutcome::Answered { message } => message.map(|m| m.body),
        other => panic!("not answered: {other:?}"),
    }
}

/// Nobody is connected when the bot answers: whoever used it asks, as often as they like.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_nobody_was_there_for_is_told_to_whoever_asks_for_theirs(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c
        .command_app(&alice, "com.example.poll", &["messages:write"], POLL)
        .await;
    let id = c.used(&bob, &poll, "poll").await;
    match c.outcome(&bob, id).await {
        InteractionOutcome::Waiting { seconds, at_work } => {
            assert!((1..=3).contains(&seconds), "{seconds}");
            assert!(!at_work);
        }
        other => panic!("{other:?}"),
    }
    c.answer(&poll.token, id, json!({ "later": true })).await;
    match c.outcome(&bob, id).await {
        InteractionOutcome::Waiting { seconds, at_work } => {
            assert!((100..=120).contains(&seconds), "{seconds}");
            assert!(at_work);
        }
        other => panic!("{other:?}"),
    }
    let only_you = json!({ "body": "Counted for bob", "ephemeral": true });
    let r = c.answer(&poll.token, id, only_you.clone()).await;
    assert_eq!(r.status(), StatusCode::OK);
    for _ in 0..2 {
        let InteractionOutcome::Answered { message: Some(m) } = c.outcome(&bob, id).await else {
            panic!("answered, with its words");
        };
        assert_eq!(m.body, "Counted for bob");
        assert_eq!((m.channel_id, m.seq), (c.s.a_general, None));
        assert_eq!(m.author.username, "poll-bot");
    }
    // A second answer is refused, and changes nothing.
    let other = json!({ "body": "Counted twice", "ephemeral": true });
    let r = c.answer(&poll.token, id, other).await;
    assert_eq!(r.status(), StatusCode::GONE);
    assert_eq!(
        words(c.outcome(&bob, id).await).as_deref(),
        Some("Counted for bob")
    );

    // It's in no table: neither as a message nor with the use.
    assert!(c.history(&bob, c.s.a_general).await.is_empty());
    let kept: String =
        sqlx::query_scalar("SELECT string_agg(x::text, ' ') FROM app_interactions x")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert!(!kept.contains("Counted"), "{kept}");

    // One in the channel, and a bare one, have no words of their own.
    for said in [json!({ "body": "Everyone!" }), json!({})] {
        let id = c.used(&bob, &poll, "poll").await;
        let r = c.answer(&poll.token, id, said).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(words(c.outcome(&bob, id).await), None);
    }
}

/// Whoever may not know is told the same as for a use that never was.
#[sqlx::test(migrations = "./migrations")]
async fn a_private_answer_is_told_to_nobody_else(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let carol = c.login("carol").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let only_you = json!({ "body": "Only bob", "ephemeral": true });
    let id = c.used(&bob, &poll, "poll").await;
    let nothing = c.told(&bob, c.s.a_general, InteractionId::new()).await;
    assert_eq!(nothing, json!({ "outcome": "unknown" }));

    for answered in [false, true] {
        if answered {
            let r = c.answer(&poll.token, id, only_you.clone()).await;
            assert_eq!(r.status(), StatusCode::OK);
        }
        // alice runs the workspace and the app, carol is in neither.
        for other in [&alice, &carol] {
            assert_eq!(c.told(other, c.s.a_general, id).await, nothing);
        }
        assert_eq!(c.told(&bob, c.s.b_general, id).await, nothing);
    }
    // Not the bot either, nor someone who isn't signed in.
    let path = format!("/v1/channels/{}/interactions/{id}", c.s.a_general);
    for token in [poll.token.as_str(), "nobody"] {
        let r = c.get(token, &path).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        words(c.outcome(&bob, id).await).as_deref(),
        Some("Only bob")
    );

    // bob is taken out of the workspace: from then on it's nothing to him either.
    let member = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    let r = c.http.delete(c.url(&member)).bearer_auth(&alice);
    assert!(r.send().await.unwrap().status().is_success());
    assert_eq!(c.told(&bob, c.s.a_general, id).await, nothing);
}

/// In a private channel, by someone who leaves it.
#[sqlx::test(migrations = "./migrations")]
async fn a_private_answer_isnt_told_once_you_cant_read_the_channel(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let alice = c.login("alice").await;
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let private = c.s.a_private;
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(private.as_uuid())
        .bind(poll.installation.bot.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.use_command(&alice, private, &poll, "poll", "").await;
    let id = r.json::<InteractResponse>().await.unwrap().interaction_id;
    let only_you = json!({ "body": "Only alice", "ephemeral": true });
    let r = c.answer(&poll.token, id, only_you).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.told(&alice, private, id).await["outcome"], "answered");

    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
        .bind(private.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        c.told(&alice, private, id).await,
        json!({ "outcome": "unknown" })
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_use_whose_time_ran_out_is_told_as_not_answered(pool: PgPool) {
    let mut config = quick();
    config.delivery.interaction_timeout = Duration::from_millis(300);
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let id = c.used(&bob, &poll, "poll").await;
    let ran_out =
        support::comes_true(async || c.outcome(&bob, id).await == InteractionOutcome::NotAnswered);
    assert!(ran_out.await);
}

/// The words are in memory alone. What the database knows is still told.
#[sqlx::test(migrations = "./migrations")]
async fn after_a_restart_an_answer_is_told_without_its_words(pool: PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let (answered, open) = (
        c.used(&bob, &poll, "poll").await,
        c.used(&bob, &poll, "poll").await,
    );
    c.answer(&poll.token, open, json!({ "later": true })).await;
    let only_you = json!({ "body": "Only you", "ephemeral": true });
    c.answer(&poll.token, answered, only_you.clone()).await;
    let c = c.restarted_as(quick()).await;
    assert_eq!(words(c.outcome(&bob, answered).await), None);
    assert!(matches!(
        c.outcome(&bob, open).await,
        InteractionOutcome::Waiting { at_work: true, .. }
    ));
    // It goes on as if nothing had been.
    c.answer(&poll.token, open, only_you).await;
    assert_eq!(
        words(c.outcome(&bob, open).await).as_deref(),
        Some("Only you")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_what_became_of_a_use_is_limited_per_person(pool: PgPool) {
    let config = Config {
        outcomes_asked_per_user: (2, Duration::from_secs(60)),
        ..quick()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let poll = c.command_app(&alice, "com.example.poll", &[], POLL).await;
    let id = c.used(&bob, &poll, "poll").await;
    for _ in 0..2 {
        c.outcome(&bob, id).await;
    }
    let path = format!("/v1/channels/{}/interactions/{id}", c.s.a_general);
    let r = c.get(&bob, &path).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // Others aren't held up by it, nor are his own uses.
    c.outcome(&alice, id).await;
    c.used(&bob, &poll, "poll").await;
}
