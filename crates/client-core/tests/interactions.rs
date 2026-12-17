//! Using apps from the client (M3 slice 5): the commands a channel offers, a command
//! waiting for its bot, the bot's answer only you see, and buttons on a bot's message
//! kept in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, PW, eventually};
use uuid::Uuid;
use yapp_client_core::interactions::{InteractionState, InteractionTarget};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_protocol::interactions::ComponentDto;

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// Plain HTTP for playing the admin and the bot (reqwest is built without a default
/// crypto provider, so it gets one).
fn http() -> reqwest::Client {
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        yapp_server::tls::crypto_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .build()
        .unwrap()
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
                "scopes": ["commands", "messages:write"] }),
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
        json!({ "app_id": app["app"]["id"], "version": "1.0.0", "scopes": ["widgets"] }),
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

    bob.press_widget(ch, &widgets[0], "vote", "Vote")
        .await
        .unwrap();
    let target = InteractionTarget::WidgetButton {
        channel: ch,
        installation: widgets[0].installation_id,
        widget: "poll".into(),
        custom_id: "vote".into(),
    };
    assert_eq!(
        bob.interaction(&target).map(|p| p.state),
        Some(InteractionState::Waiting)
    );
}
