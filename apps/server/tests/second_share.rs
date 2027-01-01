//! A second window or screen beside the first (`share.second.v1`): each starts, stops and is
//! watched without the other, and both need the same right.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/media.rs"]
mod media;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::sync::Arc;
use std::time::Duration;

use media::FakeMedia;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::WatchedShareDto;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareKind;

const FIRST: &str = "/v1/voice/share";
const SECOND: &str = "/v1/voice/second-share";
const WATCHING: &str = "/v1/voice/watching";

/// Alice (the owner) and bob in a room, on apps that speak everything.
struct Call {
    c: Ctx,
    room: ChannelId,
    alice: String,
    bob: String,
    _connected: [Ws; 2],
    _media: Arc<FakeMedia>,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        let media = FakeMedia::new();
        let config = media.config(Duration::from_secs(3600));
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let room = c.room(&alice, c.s.ws_a, "lounge", "public").await;
        let mut connected = Vec::new();
        for token in [&alice, &bob] {
            connected.push(
                c.gateway_with(token, yapp_protocol::version::FEATURES)
                    .await,
            );
            c.sit(token, room).await;
        }
        let connected = connected.try_into().map_err(|_| "two").unwrap();
        Call {
            c,
            room,
            alice,
            bob,
            _connected: connected,
            _media: media,
        }
    }

    async fn says(&self, token: &str, method: Method, path: &str, body: Value) -> StatusCode {
        self.c.ask(token, method, path, &body).await.status()
    }

    async fn shares(&self, path: &str, kind: &str) {
        let said = self.says(&self.alice, Method::PUT, path, json!({ "kind": kind }));
        assert_eq!(said.await, StatusCode::NO_CONTENT);
    }

    async fn stops(&self, path: &str) {
        let said = self.says(&self.alice, Method::DELETE, path, json!({}));
        assert_eq!(said.await, StatusCode::NO_CONTENT);
    }

    /// Bob watches alice's first or second, or no longer does.
    async fn bob_watches(&self, method: Method, second: bool) -> StatusCode {
        let body = json!({ "channel_id": self.room, "user_id": self.c.s.alice, "second": second });
        self.says(&self.bob, method, WATCHING, body).await
    }

    fn alices(&self) -> VoiceStateDto {
        self.c.seat(self.room, self.c.s.alice).unwrap()
    }

    /// What alice shares now: her first, and her second.
    fn kinds(&self) -> [Option<ShareKind>; 2] {
        let seat = self.alices();
        [seat.sharing, seat.second_share].map(|share| share.and_then(|s| s.kind))
    }

    /// Who watches alice's first, and who her second.
    fn watchers(&self) -> [Vec<UserId>; 2] {
        let now = self.c.srv.state().hub.voice_company(self.room);
        let of = |shares: Vec<WatchedShareDto>| {
            let hers = shares.into_iter().find(|s| s.user_id == self.c.s.alice);
            hers.map(|s| s.watchers).unwrap_or_default()
        };
        [of(now.shares), of(now.second_shares)]
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn each_of_two_shares_starts_and_stops_without_the_other(pool: PgPool) {
    let call = Call::start(pool).await;
    let (window, screen) = (Some(ShareKind::Window), Some(ShareKind::Screen));
    call.shares(FIRST, "window").await;
    let began = call.alices().sharing;
    call.shares(SECOND, "screen").await;
    assert_eq!(call.kinds(), [window, screen]);
    assert_eq!(call.alices().sharing, began, "the first goes on as it was");

    call.stops(FIRST).await;
    assert_eq!(call.kinds(), [None, screen], "the second stays the second");
    call.shares(FIRST, "screen").await;
    call.stops(SECOND).await;
    assert_eq!(call.kinds(), [screen, None]);

    // They end with the seat.
    call.shares(SECOND, "window").await;
    call.c.sit(&call.alice, call.room).await;
    assert_eq!(call.kinds(), [None, None]);
}

/// Others read it before they open the share (`share.sound.v1`).
#[sqlx::test(migrations = "./migrations")]
async fn a_share_says_whether_it_has_sound_and_stays_the_same_share(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares(FIRST, "window").await;
    let silent = call.alices().sharing.unwrap();
    assert!(!silent.sound, "an app that says nothing of it");
    let with = async |path, sound: bool| {
        let body = json!({ "kind": "window", "sound": sound });
        let said = call.says(&call.alice, Method::PUT, path, body).await;
        assert_eq!(said, StatusCode::NO_CONTENT);
    };
    with(FIRST, true).await;
    let heard = call.alices().sharing.unwrap();
    assert!(heard.sound);
    assert_eq!(heard.since, silent.since, "nobody has to open it again");
    with(FIRST, false).await;
    assert_eq!(call.alices().sharing, Some(silent));

    with(SECOND, true).await;
    let second = call.alices().second_share.unwrap();
    assert!(!second.sound, "only the first can have any");
}

/// Someone without a seat can't have a share said to have sound either.
#[sqlx::test(migrations = "./migrations")]
async fn sound_is_said_only_by_whoever_shares(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares(FIRST, "window").await;
    call.says(&call.bob, Method::DELETE, "/v1/voice", json!({}))
        .await;
    let body = json!({ "kind": "window", "sound": true });
    let said = call.says(&call.bob, Method::PUT, FIRST, body).await;
    assert_eq!(said, StatusCode::NOT_FOUND);
    assert!(!call.alices().sharing.unwrap().sound);
}

#[sqlx::test(migrations = "./migrations")]
async fn watching_one_of_two_shares_isnt_watching_the_other(pool: PgPool) {
    let call = Call::start(pool).await;
    let bob = call.c.s.bob;
    call.shares(FIRST, "window").await;
    assert_eq!(
        call.bob_watches(Method::PUT, true).await,
        StatusCode::NOT_FOUND,
        "she has no second"
    );
    call.shares(SECOND, "window").await;
    assert_eq!(
        call.bob_watches(Method::PUT, true).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(call.watchers(), [vec![], vec![bob]]);
    call.bob_watches(Method::PUT, false).await;
    assert_eq!(call.watchers(), [vec![bob], vec![bob]]);

    call.bob_watches(Method::DELETE, true).await;
    assert_eq!(call.watchers(), [vec![bob], vec![]]);
    call.bob_watches(Method::PUT, true).await;
    call.stops(FIRST).await;
    assert_eq!(call.watchers(), [vec![], vec![bob]], "that one ended alone");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_second_share_needs_the_right_to_share_and_a_seat(pool: PgPool) {
    let call = Call::start(pool).await;
    call.shares(FIRST, "window").await;
    call.shares(SECOND, "window").await;
    let limits = json!([{ "what": "share", "roles": [] }]);
    let path = format!("/v1/channels/{}/access", call.room);
    let bobs = json!({ "kind": "window" });
    assert_eq!(
        call.says(&call.bob, Method::PUT, SECOND, bobs.clone())
            .await,
        StatusCode::NO_CONTENT
    );
    let body = json!({ "from": 1, "everyone": true, "limits": limits });
    let limited = call.says(&call.alice, Method::PUT, &path, body).await;
    assert_eq!(limited, StatusCode::OK);
    let bobs_ended = || {
        let seat = call.c.seat(call.room, call.c.s.bob).unwrap();
        !seat.shares_a_screen()
    };
    for _ in 0..200 {
        if bobs_ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bobs_ended(), "it ends once he may not");
    let again = call.says(&call.bob, Method::PUT, SECOND, bobs.clone());
    assert_eq!(again.await, StatusCode::FORBIDDEN);

    call.says(&call.bob, Method::DELETE, "/v1/voice", json!({}))
        .await;
    let seatless = call.says(&call.bob, Method::PUT, SECOND, bobs);
    assert_eq!(seatless.await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_know_second_shares_finds_no_such_route(pool: PgPool) {
    let call = Call::start(pool).await;
    for method in [Method::PUT, Method::DELETE] {
        let asking = call.c.http.request(method, call.c.url(SECOND));
        let r = asking.bearer_auth(&call.alice).json(&json!({})).send();
        let r = r.await.unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(r).await, "unknown_endpoint");
    }
    assert_eq!(call.kinds(), [None, None]);
}
