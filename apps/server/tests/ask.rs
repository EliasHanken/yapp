//! Asking a bot aloud in a call (`voice.ask.v1`, T174): everyone who sees the call sees that
//! somebody speaks to a bot, and to which, for as long as their app says so and they may speak.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/media.rs"]
mod media;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use media::{FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use voice::{VOICE_APP, state_where};
use yapp_domain::{ChannelId, UserId};
use yapp_server::app::Config;

const ASK: &str = "/v1/voice/ask";
const NEVER: Duration = Duration::from_secs(3600);

/// Alice in a call, where Bob looks on, and a bot that reads the room.
struct Call {
    c: Ctx,
    room: ChannelId,
    alice: String,
    ws: Ws,
    bob: Ws,
    bot: UserId,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        let config = Config {
            voice_recheck: NEVER,
            ..FakeMedia::new().config(NEVER)
        };
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let room = c.room(&alice, c.s.ws_a, "lounge", "public").await;
        let bot = (c.bot_app(&alice, "com.example.atlas", &["messages:read"], "")).await;
        let ws = c.gateway_with(&alice, VOICE_APP).await;
        let bob = c.gateway_with(&bob, VOICE_APP).await;
        c.sit(&alice, room).await;
        Call {
            bot: bot.installation.bot.id,
            c,
            room,
            alice,
            ws,
            bob,
        }
    }

    async fn begin(&self, to: UserId) -> Response {
        let body = json!({ "to": to });
        self.c.ask(&self.alice, Method::PUT, ASK, &body).await
    }

    async fn end(&self) -> Response {
        let nothing = json!({});
        self.c.ask(&self.alice, Method::DELETE, ASK, &nothing).await
    }

    fn asking(&self) -> Option<UserId> {
        self.c.seat(self.room, self.c.s.alice)?.asking
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn others_see_that_someone_asks_a_bot_until_they_are_done(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bot) = (call.c.s.alice, call.bot);
    assert_eq!(call.begin(bot).await.status(), StatusCode::NO_CONTENT);
    state_where(&mut call.bob, alice, "she asks", |s| s.asking == Some(bot)).await;
    assert_eq!(call.end().await.status(), StatusCode::NO_CONTENT);
    state_where(&mut call.bob, alice, "she's done", |s| s.asking.is_none()).await;
    let again = call.end().await;
    assert_eq!(again.status(), StatusCode::NO_CONTENT, "fine twice");
}

/// The answer is the same for a person, for nobody, and for a bot that isn't in the room.
#[sqlx::test(migrations = "./migrations")]
async fn only_a_bot_that_reads_the_room_can_be_asked(pool: PgPool) {
    let call = Call::start(pool).await;
    let hidden = call.c.room(&call.alice, call.c.s.ws_a, "attic", "private");
    let hidden = hidden.await;
    for to in [call.c.s.bob, UserId::new(), call.c.s.alice] {
        let r = call.begin(to).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{to}");
        assert_eq!(error_code(r).await, "not_found");
    }
    // A new private room closed the connection.
    let _ws = call.c.gateway_with(&call.alice, VOICE_APP).await;
    call.c.sit(&call.alice, hidden).await;
    assert_eq!(call.begin(call.bot).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(call.asking(), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn it_takes_a_seat_and_ends_with_it(pool: PgPool) {
    let call = Call::start(pool).await;
    assert_eq!(call.begin(call.bot).await.status(), StatusCode::NO_CONTENT);
    // Sitting down again is a new seat.
    call.c.sit(&call.alice, call.room).await;
    assert_eq!(call.asking(), None);
    assert_eq!(call.begin(call.bot).await.status(), StatusCode::NO_CONTENT);
    let nothing = json!({});
    let left = (call.c).ask(&call.alice, Method::DELETE, "/v1/voice", &nothing);
    assert_eq!(left.await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call.begin(call.bot).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(call.end().await.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn it_ends_as_the_connection_goes_and_when_you_may_not_speak(pool: PgPool) {
    let mut call = Call::start(pool).await;
    assert_eq!(call.begin(call.bot).await.status(), StatusCode::NO_CONTENT);
    let connections = call.c.srv.state().hub.connection_count();
    // Gone, noticed, and back.
    drop(call.ws);
    assert!(eventually(|| call.c.srv.state().hub.connection_count() < connections).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    call.ws = call.c.gateway_with(&call.alice, VOICE_APP).await;
    let seat = call.c.seat(call.room, call.c.s.alice).expect("still there");
    assert_eq!(seat.asking, None);

    // Bob, who may be muted by Alice.
    let bob = call.c.login("bob").await;
    let _bobs = call.c.gateway_with(&bob, VOICE_APP).await;
    call.c.sit(&bob, call.room).await;
    let body = json!({ "to": call.bot });
    let r = call.c.ask(&bob, Method::PUT, ASK, &body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let (ws, who) = (call.c.s.ws_a, call.c.s.bob);
    let path = format!("/v1/workspaces/{ws}/voice-mutes/{who}");
    let for_a_while = json!({ "minutes": 15 });
    let muted = call.c.ask(&call.alice, Method::PUT, &path, &for_a_while);
    let status = muted.await.status();
    assert!(status.is_success(), "{status}");
    assert_eq!(call.c.seat(call.room, who).unwrap().asking, None);
    let r = call.c.ask(&bob, Method::PUT, ASK, &body).await;
    assert!(r.status().is_client_error(), "nor can he begin");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_know_it_is_answered_as_on_an_unknown_route(pool: PgPool) {
    let call = Call::start(pool).await;
    for method in [Method::PUT, Method::DELETE] {
        let r = (call.c.http)
            .request(method, call.c.url(ASK))
            .bearer_auth(&call.alice)
            .header("yapp-features", VOICE_APP.join(","))
            .json(&json!({ "to": call.bot }))
            .send()
            .await
            .unwrap();
        assert_eq!(error_code(r).await, "unknown_endpoint");
    }
}
