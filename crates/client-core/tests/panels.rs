//! Panels from the client (`panels.v1`): the list, a page and that it's still the same, a
//! press with its row, and what's gone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Env, PW, eventually, http};
use time::OffsetDateTime;
use yapp_client_core::error::ClientError;
use yapp_client_core::interactions::{InteractionState, InteractionTarget, WidgetButton};
use yapp_client_core::panels::{PanelKey, PanelShows};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::UserId;
use yapp_protocol::panels::PanelState;

const T: Duration = support::PATIENCE;

/// Ask `what` of the server as whoever has `token`.
async fn ask(env: &Env, token: &str, what: (reqwest::Method, String), body: Value) -> Value {
    let (method, path) = what;
    let r = http()
        .request(method, format!("http://{}{path}", env.addr))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{path}: {}", r.status());
    r.json().await.unwrap_or(Value::Null)
}

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_panel_is_listed_read_pressed_and_gone(pool: PgPool) {
    use reqwest::Method;
    let env = Env::new(pool).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE username = 'alice'")
        .execute(&env.pool)
        .await
        .unwrap();
    let post = |path: &str| (Method::POST, path.to_owned());
    let login = json!({ "username": "alice", "password": PW });
    let login = ask(&env, "", post("/v1/sessions"), login).await;
    let alice = login["token"].as_str().unwrap().to_owned();
    let manifest = "manifest = 1\nid = \"com.example.game\"\nname = \"Game night\"\n\
                    version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"widgets\", \"messages:write\"]\n\
                    [[widgets]]\nid = \"scores\"\nslot = \"channel.panel\"\n\
                    title = \"Scores\"\n";
    let app = json!({ "manifest": manifest });
    let app = ask(&env, &alice, post("/v1/apps"), app).await;
    let install = json!({ "app_id": app["app"]["id"], "version": "1.0.0", "scopes": ["widgets", "messages:write"], "proof": { "password": support::PW } });
    let path = format!("/v1/workspaces/{}/apps", env.s.ws_a);
    let installed = ask(&env, &alice, post(&path), install).await;
    let bot = installed["token"].as_str().unwrap().to_owned();

    let bob = env.client("bob").await;
    online(&bob).await;
    assert!(bob.server_has_panels());
    let ch = env.s.a_general;
    assert!(bob.panels(ch).await.unwrap().is_empty());

    // Whoever manages the channel tries it first, then shows it to everyone.
    let owner = env.client("alice").await;
    online(&owner).await;
    let could = owner.available_panels(ch).await.unwrap();
    assert_eq!((could.panels.len(), could.left), (1, 5));
    assert!(could.panels[0].bot_reads);
    let scores = PanelKey {
        installation: could.panels[0].installation_id,
        panel: could.panels[0].panel_id.clone(),
    };
    let mine = owner.try_panel(ch, &scores).await.unwrap();
    assert_eq!(mine.state, PanelState::Trying);
    assert!(bob.panels(ch).await.unwrap().is_empty(), "not for others");
    let again = owner.try_panel(ch, &scores).await;
    let Err(ClientError::Refused(why)) = again else {
        panic!("{again:?}")
    };
    assert_eq!(why, "this panel is in the channel already");
    assert!(bob.available_panels(ch).await.is_err());
    assert!(bob.show_panel(ch, &scores).await.is_err());
    let now = owner.show_panel(ch, &scores).await.unwrap();
    assert_eq!(now.state, PanelState::Shown);
    let listed = bob.panels(ch).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Scores");
    let key = PanelKey::from(&listed[0]);
    let read = async |rev| bob.panel(ch, &key, rev).await;
    // On a computer whose clock is an hour slow.
    let hour = time::Duration::hours(1);
    let after =
        |answer, before| PanelShows::after(answer, before, OffsetDateTime::now_utc() - hour);
    let nothing = after(read(None).await.unwrap(), None);
    assert_eq!(nothing, Some(PanelShows::Nothing));

    let page = json!({ "content": [{ "type": "rows", "rows": [
        { "id": "ada", "person": UserId::new(), "value": "14",
          "button": { "custom_id": "cheer", "label": "Cheer" } } ] }] });
    let set = format!("/v1/bot/channels/{ch}/panels/scores");
    ask(&env, &bot, (Method::PUT, set), page).await;
    let shown = after(read(None).await.unwrap(), nothing).unwrap();
    let rev = shown.page().unwrap().rev;
    let off = shown.page().unwrap().ahead - hour;
    assert!(off.abs() < time::Duration::minutes(1), "{off}");
    let again = after(read(Some(rev)).await.unwrap(), Some(shown.clone()));
    assert_eq!(
        again,
        Some(shown),
        "the same, without its content being sent"
    );

    let button = WidgetButton {
        channel: ch,
        installation: key.installation,
        widget: key.panel.clone(),
        custom_id: "cheer".into(),
        row: Some("ada".into()),
    };
    bob.press_widget(button.clone(), "Game night", "Cheer")
        .await
        .unwrap();
    let target = InteractionTarget::WidgetButton(button.clone());
    let state = bob.interaction(&target).map(|p| p.state);
    assert_eq!(state, Some(InteractionState::Waiting));
    let elsewhere = WidgetButton {
        row: Some("bo".into()),
        ..button.clone()
    };
    let not_there = bob
        .press_widget(elsewhere.clone(), "Game night", "Cheer")
        .await;
    assert!(matches!(not_there, Err(ClientError::NotFound)));
    let asked = bob.interaction(&InteractionTarget::WidgetButton(elsewhere));
    assert_eq!(asked, None, "its bot didn't fail to answer");

    // The answer takes this device to its message, with nothing else to tell.
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM app_interactions")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let mut events = bob.events();
    let answer = json!({ "body": "Who's in?", "take_there": true });
    let path = format!("/v1/bot/interactions/{id}/answer");
    let posted = ask(&env, &bot, post(&path), answer).await;
    let taken = tokio::time::timeout(T, async {
        loop {
            if let Ok(ClientEvent::TakeThere { panel, message, .. }) = events.recv().await {
                return (panel, message.to_string());
            }
        }
    });
    let (panel, message) = taken.await.unwrap();
    assert_eq!(panel, key);
    assert_eq!(Some(message.as_str()), posted["message"]["id"].as_str());

    assert!(bob.remove_panel(ch, &key).await.is_err());
    owner.remove_panel(ch, &key).await.unwrap();
    assert!(matches!(read(Some(rev)).await, Err(ClientError::NotFound)));
    assert!(bob.panels(ch).await.unwrap().is_empty());
}
