//! Using apps from the client (M3 slice 5): the commands a channel offers, a command
//! waiting for its bot, the bot's answer only you see, and buttons on a bot's message
//! kept in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, back_online, cut_off, eventually, gone_offline, http};
use uuid::Uuid;
use yapp_client_core::interactions::{
    FAILED_SHOWN, InteractionState, InteractionTarget, PendingView, WAIT_FOR_ANSWER, WidgetButton,
};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_protocol::interactions::ComponentDto;
use yapp_protocol::version::{ANSWER_KEPT, app_features};
use yapp_server::app::Config;

const T: Duration = support::PATIENCE;

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

async fn post(http: &reqwest::Client, env: &Env, token: &str, path: &str, body: Value) -> Value {
    let r = http
        .post(format!("http://{}{path}", env.addr))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{path}: {}", r.status());
    r.json().await.unwrap_or(Value::Null)
}

/// alice (an instance admin: only they register apps, ADR-0016 §1) registers and
/// installs a poll app with `/poll`, and gets its bot's token.
async fn poll_bot(env: &Env, http: &reqwest::Client) -> String {
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let login = post(
        http,
        env,
        "",
        "/v1/sessions",
        json!({ "username": "alice", "password": PW }),
    )
    .await;
    let alice = login["token"].as_str().unwrap().to_owned();
    let manifest = "manifest = 1\nid = \"com.example.poll\"\nname = \"Poll\"\n\
                    version = \"1.0.0\"\nhost_api = \"^1\"\n\
                    scopes = [\"commands\", \"messages:write\"]\n\
                    [[commands]]\nname = \"poll\"\ndescription = \"Start a poll\"\n";
    let app = post(
        http,
        env,
        &alice,
        "/v1/apps",
        json!({ "manifest": manifest }),
    )
    .await;
    let installed = post(
        http,
        env,
        &alice,
        &format!("/v1/workspaces/{}/apps", env.s.ws_a),
        json!({ "app_id": app["app"]["id"], "version": "1.0.0",
                "scopes": ["commands", "messages:write"], "proof": { "password": support::PW } }),
    )
    .await;
    installed["token"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_command_waits_for_its_bot_whose_answer_only_you_see(pool: PgPool) {
    let env = Env::new(pool).await;
    let http = http();
    let bot = poll_bot(&env, &http).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;

    let commands = bob.commands(ch).await.unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].bot.display_name, "Poll");
    let target = InteractionTarget::Command { channel: ch };
    bob.use_command(ch, &commands[0], "Lunch?", vec![], 0)
        .await
        .unwrap();
    let waiting = bob.interaction(&target).unwrap();
    assert_eq!(
        (waiting.bot.as_str(), waiting.state),
        ("Poll", InteractionState::Waiting)
    );

    let id: Uuid = sqlx::query_scalar("SELECT id FROM app_interactions")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    post(
        &http,
        &env,
        &bot,
        &format!("/v1/bot/interactions/{id}/answer"),
        json!({ "body": "Only you", "ephemeral": true }),
    )
    .await;
    assert!(eventually(T, || async { bob.answer_cards(ch, false).len() == 1 }).await);
    assert!(
        eventually(T, || async { bob.interaction(&target).is_none() }).await,
        "answered: no longer waiting"
    );
    let shown = bob.answer_cards(ch, false).remove(0);
    assert_eq!(shown.message.body, "Only you");
    assert_eq!(shown.cause.as_deref(), Some("You used /poll Lunch?"));
    bob.dismiss_ephemeral(shown.interaction_id);
    assert!(bob.answer_cards(ch, false).is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bots_buttons_are_kept_and_a_click_waits_for_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let http = http();
    let bot = poll_bot(&env, &http).await;
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let held = || bob.open_channel(ch).map(|v| v.len()).unwrap_or(0);

    let posted = post(
        &http,
        &env,
        &bot,
        &format!("/v1/bot/channels/{ch}/messages"),
        json!({ "client_message_id": Uuid::now_v7(), "body": "Lunch?", "components": [
            { "type": "button", "custom_id": "vote:pizza", "label": "Pizza" } ] }),
    )
    .await;
    assert!(eventually(T, || async { held() == 1 }).await);
    let row = bob.open_channel(ch).unwrap().rows(0..1).unwrap().remove(0);
    assert!(matches!(&row.components[..], [ComponentDto::Button(b)] if b.label == "Pizza"));

    let message = row.id.unwrap();
    assert_eq!(posted["id"], json!(message));
    bob.click(ch, message, "Poll", "vote:pizza", "Pizza")
        .await
        .unwrap();
    let target = InteractionTarget::Component {
        message,
        custom_id: "vote:pizza".into(),
    };
    assert_eq!(
        bob.interaction(&target).map(|p| p.state),
        Some(InteractionState::Waiting)
    );
    // A button that isn't there fails at once.
    assert!(
        bob.click(ch, message, "Poll", "vote:tacos", "Tacos")
            .await
            .is_err()
    );
    let gone = InteractionTarget::Component {
        message,
        custom_id: "vote:tacos".into(),
    };
    assert_eq!(
        bob.interaction(&gone).map(|p| p.state),
        Some(InteractionState::Failed)
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_widget_is_fetched_when_it_changes_and_its_button_waits_for_the_bot(pool: PgPool) {
    let env = Env::new(pool).await;
    let http = http();
    let login = post(
        &http,
        &env,
        "",
        "/v1/sessions",
        json!({ "username": "alice", "password": PW }),
    )
    .await;
    let alice = login["token"].as_str().unwrap().to_owned();
    // Only instance admins register apps (ADR-0016 §1).
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let manifest = "manifest = 1\nid = \"com.example.poll\"\nname = \"Poll\"\n\
                    version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"widgets\"]\n\
                    [[widgets]]\nid = \"poll\"\nslot = \"channel.details\"\n\
                    title = \"Current poll\"\n";
    let app = post(
        &http,
        &env,
        &alice,
        "/v1/apps",
        json!({ "manifest": manifest }),
    )
    .await;
    let installed = post(
        &http,
        &env,
        &alice,
        &format!("/v1/workspaces/{}/apps", env.s.ws_a),
        json!({ "app_id": app["app"]["id"], "version": "1.0.0", "scopes": ["widgets"], "proof": { "password": support::PW } }),
    )
    .await;
    let bot = installed["token"].as_str().unwrap().to_owned();
    let bob = env.client("bob").await;
    online(&bob).await;
    let ch = env.s.a_general;
    let mut events = bob.events();
    assert!(bob.widgets(ch).await.unwrap().is_empty());

    let r = http
        .put(format!(
            "http://{}/v1/bot/channels/{ch}/widgets/poll",
            env.addr
        ))
        .bearer_auth(&bot)
        .json(&json!({ "content": [
            { "type": "heading", "text": "Lunch?" },
            { "type": "button", "custom_id": "vote", "label": "Vote" } ] }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let told = tokio::time::timeout(T, async {
        loop {
            if let Ok(yapp_client_core::ClientEvent::WidgetsChanged { channel_id }) =
                events.recv().await
            {
                return channel_id;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(told, ch);
    let widgets = bob.widgets(ch).await.unwrap();
    assert_eq!(widgets.len(), 1);
    assert_eq!(widgets[0].title, "Current poll");

    let button = WidgetButton {
        channel: ch,
        installation: widgets[0].installation_id,
        widget: "poll".into(),
        custom_id: "vote".into(),
        row: None,
    };
    bob.press_widget(button.clone(), "Poll", "Vote")
        .await
        .unwrap();
    let target = InteractionTarget::WidgetButton(button);
    assert_eq!(
        bob.interaction(&target).map(|p| p.state),
        Some(InteractionState::Waiting)
    );
}

// ---- Offline when the bot answers (`answer.kept.v1`, #954) -----------------------------

/// bob's device behind a proxy, alice's poll app, and `/poll` as bob uses it.
struct Offline {
    env: Env,
    http: reqwest::Client,
    bot: String,
    proxy: FaultProxy,
}

/// Bots have longer than three seconds here: a slow computer takes that to notice a cut.
fn patient() -> Config {
    let mut config = support::server_config();
    config.delivery.interaction_timeout = T;
    config
}

impl Offline {
    async fn new(pool: PgPool) -> Offline {
        Offline::with_config(pool, patient()).await
    }

    async fn with_config(pool: PgPool, config: Config) -> Offline {
        let env = Env::with_config(pool, config).await;
        let http = http();
        let bot = poll_bot(&env, &http).await;
        let proxy = FaultProxy::start(env.addr).await;
        Offline {
            env,
            http,
            bot,
            proxy,
        }
    }

    /// bob's device, of an app that knows `features` and no others.
    async fn bob_with(&self, features: Vec<&'static str>) -> ClientHandle {
        let origin = url::Url::parse(&format!("http://{}", self.proxy.addr())).unwrap();
        let mut config = self.env.config(origin, "bob");
        config.features = features;
        ClientHandle::login(config, "bob", PW, None).await.unwrap()
    }

    fn target(&self) -> InteractionTarget {
        InteractionTarget::Command {
            channel: self.env.s.a_general,
        }
    }

    /// `bob` uses `/poll Lunch?`.
    async fn poll(&self, bob: &ClientHandle) -> Uuid {
        let ch = self.env.s.a_general;
        let commands = bob.commands(ch).await.unwrap();
        bob.use_command(ch, &commands[0], "Lunch?", vec![], 0)
            .await
            .unwrap();
        // Ids go up with time.
        sqlx::query_scalar("SELECT id FROM app_interactions ORDER BY id DESC LIMIT 1")
            .fetch_one(&self.env.pool)
            .await
            .unwrap()
    }

    async fn answer(&self, id: Uuid, body: Value) {
        let path = format!("/v1/bot/interactions/{id}/answer");
        post(&self.http, &self.env, &self.bot, &path, body).await;
    }

    /// The bot needs longer, and `bob` knows.
    async fn later(&self, bob: &ClientHandle, id: Uuid) {
        self.answer(id, json!({ "later": true })).await;
        let at_work = || async { self.shown(bob).is_some_and(|p| p.at_work) };
        assert!(eventually(T, at_work).await, "at work");
    }

    async fn only_you(&self, id: Uuid) {
        let body = json!({ "body": "Only you", "ephemeral": true });
        self.answer(id, body).await;
    }

    async fn back(&self, bob: &ClientHandle) {
        self.proxy.set_accepting(true);
        back_online(&[bob]).await;
    }

    /// What shows of bob's command.
    fn shown(&self, bob: &ClientHandle) -> Option<PendingView> {
        bob.interaction(&self.target())
    }

    async fn stops_showing(&self, bob: &ClientHandle) {
        assert!(eventually(T, || async { self.shown(bob).is_none() }).await);
    }

    /// The answers only bob sees.
    fn cards(&self, bob: &ClientHandle) -> Vec<String> {
        let cards = bob.answer_cards(self.env.s.a_general, false);
        cards.into_iter().map(|c| c.message.body).collect()
    }

    fn asked(&self, id: Uuid) -> usize {
        self.proxy.asked_for(&format!("/interactions/{id}"))
    }
}

/// The issue itself: the connection is down between the press and the answer.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_that_came_while_you_were_offline_shows_once_youre_back(pool: PgPool) {
    let o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    // The bot answers at once, and after saying that it needs longer.
    for later in [false, true] {
        online(&bob).await;
        let id = o.poll(&bob).await;
        if later {
            o.later(&bob, id).await;
        }
        cut_off(&o.proxy, &bob).await;
        o.only_you(id).await;
        assert!(o.cards(&bob).is_empty());
        o.back(&bob).await;
        assert!(eventually(T, || async { o.cards(&bob) == ["Only you"] }).await);
        o.stops_showing(&bob).await;
        let card = bob.answer_cards(o.env.s.a_general, false).remove(0);
        assert_eq!(card.cause.as_deref(), Some("You used /poll Lunch?"));

        // Once: not again after the next cut either.
        bob.dismiss_ephemeral(card.interaction_id);
        let asked = o.asked(id);
        cut_off(&o.proxy, &bob).await;
        o.back(&bob).await;
        let next = o.poll(&bob).await;
        o.answer(next, json!({})).await;
        o.stops_showing(&bob).await;
        assert!(o.cards(&bob).is_empty());
        assert_eq!(o.asked(id), asked, "it's known what became of it");
    }
}

/// The app was still connecting for the first time when the bot answered.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_from_before_the_first_connection_shows_too(pool: PgPool) {
    let o = Offline::new(pool).await;
    o.proxy.hold_gateway(true);
    let bob = o.bob_with(app_features()).await;
    let id = o.poll(&bob).await;
    o.only_you(id).await;
    tokio::time::sleep(WAIT_FOR_ANSWER + Duration::from_millis(500)).await;
    let state = o.shown(&bob).map(|p| p.state);
    assert_eq!(state, Some(InteractionState::Waiting), "it can't know yet");
    o.proxy.hold_gateway(false);
    assert!(eventually(T, || async { o.cards(&bob) == ["Only you"] }).await);
    o.stops_showing(&bob).await;
}

/// The gateway stands still without a word, so the app asks when the bot's time is over; then
/// the same answer comes live after all.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_that_comes_live_and_by_asking_shows_once(pool: PgPool) {
    let o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    online(&bob).await;
    o.proxy.hold_gateway(true);
    let id = o.poll(&bob).await;
    o.only_you(id).await;
    assert!(eventually(T, || async { o.cards(&bob) == ["Only you"] }).await);
    o.stops_showing(&bob).await;
    assert!(o.asked(id) > 0);

    // The next one's answer comes after the first one's on the same line.
    o.proxy.hold_gateway(false);
    let next = o.poll(&bob).await;
    o.answer(next, json!({ "body": "Next", "ephemeral": true }))
        .await;
    let both = || async { o.cards(&bob).len() >= 2 };
    assert!(eventually(T, both).await);
    assert_eq!(o.cards(&bob), ["Only you", "Next"]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_nothing_says_that_the_bot_didnt_answer(pool: PgPool) {
    let o = Offline::with_config(pool, support::server_config()).await;
    let bob = o.bob_with(app_features()).await;
    online(&bob).await;
    o.poll(&bob).await;
    cut_off(&o.proxy, &bob).await;
    // Longer than it would be waited for online, until it would have stopped showing.
    let past = (WAIT_FOR_ANSWER + FAILED_SHOWN).as_millis() / 250 + 2;
    for _ in 0..past {
        let state = o.shown(&bob).map(|p| p.state);
        assert_eq!(state, Some(InteractionState::Waiting));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // Back, it's known: it really didn't.
    o.back(&bob).await;
    let failed = || async {
        o.shown(&bob)
            .is_some_and(|p| p.state == InteractionState::Failed)
    };
    assert!(eventually(T, failed).await);
    o.stops_showing(&bob).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn removed_from_the_channel_meanwhile_you_get_no_answer(pool: PgPool) {
    let o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    online(&bob).await;
    let id = o.poll(&bob).await;
    cut_off(&o.proxy, &bob).await;
    o.only_you(id).await;
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(o.env.s.bob.as_uuid())
        .execute(&o.env.pool)
        .await
        .unwrap();
    o.back(&bob).await;
    o.stops_showing(&bob).await;
    assert!(o.asked(id) > 0);
    assert!(o.cards(&bob).is_empty());
}

/// Words are gone with the server that had them. What it was asked goes on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restart_of_the_server_loses_the_words_and_claims_nothing(pool: PgPool) {
    let mut o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    online(&bob).await;
    let id = o.poll(&bob).await;
    o.later(&bob, id).await;
    cut_off(&o.proxy, &bob).await;
    o.only_you(id).await;
    o.env.stop_server().await;
    o.env.start_server_with(patient()).await;
    o.back(&bob).await;
    o.stops_showing(&bob).await;
    assert!(o.cards(&bob).is_empty());

    let id = o.poll(&bob).await;
    o.later(&bob, id).await;
    o.env.stop_server().await;
    gone_offline(&[&bob]).await;
    o.env.start_server_with(patient()).await;
    back_online(&[&bob]).await;
    assert!(eventually(T, || async { o.asked(id) > 0 }).await);
    assert!(o.shown(&bob).is_some_and(|p| p.at_work), "still at work");
    o.only_you(id).await;
    assert!(eventually(T, || async { o.cards(&bob) == ["Only you"] }).await);
    o.stops_showing(&bob).await;
}

/// Signed out, nothing goes on: whoever signs in next, the same person too, starts anew.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_ends_the_waiting(pool: PgPool) {
    let o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    online(&bob).await;
    let id = o.poll(&bob).await;
    bob.logout().await.unwrap();
    o.only_you(id).await;
    let alice = o.env.client_via(&o.proxy, "alice").await;
    let bob = o.bob_with(app_features()).await;
    for next in [&alice, &bob] {
        online(next).await;
        assert!(o.shown(next).is_none());
    }
    tokio::time::sleep(WAIT_FOR_ANSWER + Duration::from_millis(500)).await;
    assert_eq!(o.asked(id), 0);
    assert!(o.cards(&alice).is_empty() && o.cards(&bob).is_empty());
}

/// Another device of the same person: it used nothing, so it asks nothing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_device_goes_on_as_before(pool: PgPool) {
    let o = Offline::new(pool).await;
    let bob = o.bob_with(app_features()).await;
    let origin = o.env.origin();
    let laptop = o.env.config(origin, "bobs-laptop");
    let laptop = ClientHandle::login(laptop, "bob", PW, None).await.unwrap();
    back_online(&[&bob, &laptop]).await;
    let id = o.poll(&bob).await;
    cut_off(&o.proxy, &bob).await;
    o.only_you(id).await;
    assert!(eventually(T, || async { o.cards(&laptop) == ["Only you"] }).await);
    let card = laptop.answer_cards(o.env.s.a_general, false).remove(0);
    assert_eq!(card.cause, None, "it doesn't know what was pressed");
    o.back(&bob).await;
    assert!(eventually(T, || async { o.cards(&bob) == ["Only you"] }).await);
    assert_eq!(o.cards(&laptop), ["Only you"], "once here too");
}

/// To a server without the feature it's as it was: nothing is asked, and what a bot was at
/// work on stops showing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn with_an_older_server_nothing_is_asked(pool: PgPool) {
    let o = Offline::new(pool).await;
    let mut features = app_features();
    features.retain(|f| *f != ANSWER_KEPT);
    let bob = o.bob_with(features).await;
    online(&bob).await;
    let id = o.poll(&bob).await;
    let failed = || async {
        o.shown(&bob)
            .is_some_and(|p| p.state == InteractionState::Failed)
    };
    assert!(eventually(T, failed).await, "after four seconds, as ever");
    o.stops_showing(&bob).await;

    let slow = o.poll(&bob).await;
    o.later(&bob, slow).await;
    cut_off(&o.proxy, &bob).await;
    o.only_you(slow).await;
    o.back(&bob).await;
    assert!(o.shown(&bob).is_none());
    let last = o.poll(&bob).await;
    o.only_you(last).await;
    assert!(eventually(T, || async { !o.cards(&bob).is_empty() }).await);
    assert_eq!(o.cards(&bob).len(), 1, "the one sent meanwhile is lost");
    assert_eq!(o.asked(id) + o.asked(slow) + o.asked(last), 0);
}
