//! Voice seats and the media server (M2a slice 2), through the media port: whichever
//! backend carries the audio, taking a seat hands out a short-lived pass into that
//! channel's room only, and ending the seat for any reason (leaving, losing access)
//! takes you out of the room. A backend that records what it's asked stands in here;
//! `media_livekit.rs` tests the LiveKit adapter's formats.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::SinkExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use time::OffsetDateTime;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::gateway::{ClientFrame, Hello};
use yapp_protocol::http::{CreateChannelResponse, JoinVoiceResponse, MediaEngine, MediaGrantDto};
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::media::{
    BoxFuture, Connection, Credential, MaySend, MediaBackend, Occupant, Pass, Present, SpeakerPass,
    Suspects, reconcile,
};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A media backend that records what it's asked, with rooms the test fills in.
#[derive(Debug, Default)]
struct Recording {
    passes: Mutex<Vec<Pass>>,
    evicted: Mutex<Vec<Occupant>>,
    present: Mutex<Vec<Occupant>>,
    /// Of those present, who publishes a camera.
    cameras: Mutex<Vec<Occupant>>,
    /// The screens they share, one for each track.
    screens: Mutex<Vec<(Occupant, MediaSource)>>,
    /// Who publishes something that isn't what it says it is.
    misnamed: Mutex<Vec<Occupant>>,
    /// Taking these out fails.
    stuck: Mutex<Vec<Occupant>>,
    /// From when on passes are good, if not at once.
    passes_from: Mutex<Option<OffsetDateTime>>,
}

impl Recording {
    fn evicted(&self) -> Vec<Occupant> {
        self.evicted.lock().unwrap().clone()
    }
}

impl MediaBackend for Recording {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, pass: &Pass) -> Credential {
        self.passes.lock().unwrap().push(pass.clone());
        Credential {
            url: "media://test".into(),
            token: format!("token-for-{}", pass.user),
        }
    }

    fn admit_speaker(&self, _: &SpeakerPass) -> Credential {
        unreachable!("no bot plays here")
    }

    fn passes_from<'a>(&'a self, _: &'a Occupant) -> BoxFuture<'a, OffsetDateTime> {
        let from = *self.passes_from.lock().unwrap();
        Box::pin(async move { from.unwrap_or_else(OffsetDateTime::now_utc) })
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            let cameras = self.cameras.lock().unwrap();
            let screens = self.screens.lock().unwrap();
            let misnamed = self.misnamed.lock().unwrap();
            let present = self.present.lock().unwrap();
            let present = present.iter().map(|who| {
                let camera = cameras.contains(who).then_some(MediaSource::Camera);
                let screens = screens.iter().filter(|(of, _)| of == who);
                let screens = screens.map(|(_, source)| *source);
                let misnamed = misnamed.contains(who).then_some(MediaSource::Unknown);
                Present {
                    who: who.clone(),
                    connection: Connection(who.identity.clone()),
                    may_send: None,
                    only_sends: None,
                    sends: camera.into_iter().chain(screens).chain(misnamed).collect(),
                }
            });
            Ok(present.collect())
        })
    }

    fn restrict<'a>(
        &'a self,
        _: &'a Occupant,
        _: &'a MaySend,
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
        Box::pin(async { Ok(None) })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            anyhow::ensure!(!self.stuck.lock().unwrap().contains(who), "stuck");
            self.present.lock().unwrap().retain(|p| p != who);
            self.evicted.lock().unwrap().push(who.clone());
            Ok(())
        })
    }
}

fn with_backend(backend: &Arc<Recording>) -> Config {
    Config {
        media: Some(backend.clone()),
        // Nobody is in a call from before: rooms are checked from the start.
        voice_reclaim: Duration::ZERO,
        ..Config::default()
    }
}

/// Keep a gateway connection open (a voice seat needs one).
async fn connect(c: &Ctx, token: &str) -> Ws {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: vec!["voice.v1".into()],
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    // Registered once the server has answered.
    use futures_util::StreamExt as _;
    let _ready = ws.next().await;
    ws
}

impl Ctx {
    async fn voice_room(&self, token: &str, ws: WorkspaceId, kind: &str) -> ChannelId {
        let body = json!({"name": "room", "kind": kind, "medium": "voice"});
        let r = self
            .post_json(token, &format!("/v1/workspaces/{ws}/channels"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    async fn join(&self, token: &str, ch: ChannelId) -> JoinVoiceResponse {
        let r = self
            .http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn media_token(&self, token: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/voice/media-token"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    support::comes_true(async || check()).await
}

#[sqlx::test(migrations = "./migrations")]
async fn a_seat_comes_with_a_pass_into_that_room_only(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_backend(&backend)).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    assert_eq!(
        c.media_token(&alice).await.status(),
        StatusCode::NOT_FOUND,
        "no seat, no pass"
    );
    let _ws = connect(&c, &alice).await;

    let grant: MediaGrantDto = c.join(&alice, room).await.media.expect("a media pass");
    assert_eq!(grant.engine, MediaEngine::LiveKit);
    assert_eq!(grant.url, "media://test");
    assert_eq!(grant.room, room.to_string());
    assert_eq!(grant.token, format!("token-for-{}", c.s.alice));
    assert!(
        !format!("{grant:?}").contains(&grant.token),
        "never in debug output"
    );
    let pass = backend.passes.lock().unwrap()[0].clone();
    assert_eq!((pass.user, pass.channel), (c.s.alice, room));
    let speak_and_share = vec![
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
        MediaSource::Camera,
        MediaSource::SecondScreen,
    ];
    assert_eq!(
        pass.sources, speak_and_share,
        "anyone who may join may speak, share and be seen, for now (M2b decision 3)"
    );
    assert_eq!(
        grant.sources, pass.sources,
        "the app is told what it may send"
    );
    assert_eq!(grant.share_max_kbps, Some(20_000), "unless set otherwise");
    let lasts = pass.expires_at - pass.not_before;
    assert!(
        lasts > time::Duration::ZERO && lasts <= time::Duration::seconds(60),
        "only for connecting: once the seat ends, an unused pass must not get anyone back in"
    );
    assert_eq!(grant.expires_at, pass.expires_at);

    let other_device = c.login("alice").await;
    assert_eq!(
        c.media_token(&other_device).await.status(),
        StatusCode::NOT_FOUND,
        "only the device holding the seat"
    );
    let r = c.media_token(&alice).await;
    assert_eq!(r.status(), StatusCode::OK);
    let fresh: MediaGrantDto = r.json().await.unwrap();
    assert_eq!(fresh.room, room.to_string(), "for the room you're in");
    assert_eq!(fresh.sources, speak_and_share);
}

/// What whoever runs the server set, with a seat's first pass and with each later one.
#[sqlx::test(migrations = "./migrations")]
async fn a_pass_says_how_much_a_share_may_use(pool: PgPool) {
    let config = Config {
        most_share_mbit: 12,
        ..with_backend(&Arc::default())
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    let first = c.join(&alice, room).await.media.expect("a media pass");
    let later: MediaGrantDto = c.media_token(&alice).await.json().await.unwrap();
    assert_eq!(first.share_max_kbps, Some(12_000));
    assert_eq!(later.share_max_kbps, Some(12_000));
}

/// Joining right after leaving: the passes from before were just voided.
#[sqlx::test(migrations = "./migrations")]
async fn a_pass_is_good_from_when_the_media_server_says(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_backend(&backend)).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    let from = OffsetDateTime::now_utc() + time::Duration::seconds(1);
    *backend.passes_from.lock().unwrap() = Some(from);
    c.join(&alice, room).await.media.expect("a media pass");
    assert_eq!(c.media_token(&alice).await.status(), StatusCode::OK);
    let passes = backend.passes.lock().unwrap();
    let from_when: Vec<_> = passes.iter().map(|pass| pass.not_before).collect();
    assert_eq!(
        from_when,
        [from, from],
        "with the seat, and asked for later"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_media_service_there_is_no_pass(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    assert!(c.join(&alice, room).await.media.is_none());
    assert_eq!(c.media_token(&alice).await.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn leaving_or_losing_access_takes_you_out_of_the_room(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let c = Ctx::with_config(pool, with_backend(&backend)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.voice_room(&alice, c.s.ws_a, "private").await;
    let add = c
        .http
        .put(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success());
    let (_a, _b) = (connect(&c, &alice).await, connect(&c, &bob).await);
    c.join(&alice, room).await;
    c.join(&bob, room).await;
    assert!(backend.evicted().is_empty(), "joining takes no one out");

    let left = c
        .http
        .delete(c.url("/v1/voice"))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(left.status().is_success());
    let alice_out = Occupant::of(c.s.alice, room);
    assert!(eventually(|| backend.evicted() == vec![alice_out.clone()]).await);

    let removed = c
        .http
        .delete(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(removed.status().is_success());
    let bob_out = Occupant::of(c.s.bob, room);
    assert!(eventually(|| backend.evicted() == vec![alice_out.clone(), bob_out.clone()]).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn anyone_in_a_room_without_a_seat_there_is_taken_out(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_millis(100),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    c.join(&alice, room).await;
    // Alice is seated; bob got in with a pass from an earlier seat (or a removal was
    // lost), and someone else is in a room for no channel at all.
    let stranger = Occupant {
        room: "not-a-channel".into(),
        identity: "not-a-user".into(),
    };
    let bob = Occupant::of(c.s.bob, room);
    *backend.present.lock().unwrap() =
        vec![Occupant::of(c.s.alice, room), bob.clone(), stranger.clone()];

    assert!(
        eventually(|| {
            let out = backend.evicted();
            out.contains(&bob) && out.contains(&stranger)
        })
        .await,
        "taken out: {:?}",
        backend.evicted()
    );
    assert!(
        !backend.evicted().contains(&Occupant::of(c.s.alice, room)),
        "the seated stay"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn one_who_cannot_be_taken_out_does_not_keep_the_next_in(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_millis(100),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let (stuck, next) = (
        Occupant::of(c.s.alice, c.s.a_general),
        Occupant::of(c.s.bob, c.s.a_general),
    );
    *backend.stuck.lock().unwrap() = vec![stuck.clone()];
    *backend.present.lock().unwrap() = vec![stuck.clone(), next.clone()];
    assert!(eventually(|| backend.evicted().contains(&next)).await);
    // And it's tried again every time.
    backend.stuck.lock().unwrap().clear();
    assert!(eventually(|| backend.evicted().contains(&stuck)).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_camera_published_without_saying_so_is_taken_out(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_millis(100),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let (_alice_ws, _bob_ws) = (connect(&c, &alice).await, connect(&c, &bob).await);
    c.join(&alice, room).await;
    c.join(&bob, room).await;
    // Bob says his camera is on, as the app does before publishing it; alice's app was
    // changed to publish one without saying so, past the room's cap.
    let said = c
        .http
        .put(c.url("/v1/voice/camera"))
        .header("yapp-features", "voice.v1, camera.v1")
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap();
    assert_eq!(said.status(), StatusCode::NO_CONTENT);
    let (alice_in, bob_in) = (Occupant::of(c.s.alice, room), Occupant::of(c.s.bob, room));
    *backend.present.lock().unwrap() = vec![alice_in.clone(), bob_in.clone()];
    *backend.cameras.lock().unwrap() = vec![alice_in.clone(), bob_in.clone()];

    assert!(
        eventually(|| backend.evicted().contains(&alice_in)).await,
        "an unannounced camera is taken out"
    );
    assert!(
        !backend.evicted().contains(&bob_in),
        "an announced one stays"
    );
}

/// One track for each share that's on, whichever of the two it is.
#[sqlx::test(migrations = "./migrations")]
async fn a_share_nobody_was_told_of_is_taken_out(pool: PgPool) {
    use MediaSource::{ScreenShare, SecondScreen};
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_secs(3600),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _alice_ws = connect(&c, &alice).await;
    let alice_in = Occupant::of(c.s.alice, room);
    // What is said to be on, what is sent, and whether that's in order.
    for (said, sent, fine) in [
        (vec!["share"], vec![ScreenShare], true),
        (
            vec!["share", "second-share"],
            vec![ScreenShare, SecondScreen],
            true,
        ),
        (vec!["share", "second-share"], vec![], true),
        (vec![], vec![ScreenShare], false),
        (vec!["share"], vec![SecondScreen], false),
        (vec!["share"], vec![ScreenShare, SecondScreen], false),
        (
            vec!["share", "second-share"],
            vec![ScreenShare, SecondScreen, SecondScreen],
            false,
        ),
        (vec!["share"], vec![ScreenShare, ScreenShare], false),
    ] {
        // Sitting down again starts without a share.
        c.join(&alice, room).await;
        for share in &said {
            let on = c.http.put(c.url(&format!("/v1/voice/{share}")));
            let on = on.header("yapp-features", "voice.v1, share.v1, share.second.v1");
            let on = on
                .bearer_auth(&alice)
                .json(&serde_json::json!({ "kind": "screen" }));
            assert_eq!(on.send().await.unwrap().status(), StatusCode::NO_CONTENT);
        }
        backend.evicted.lock().unwrap().clear();
        *backend.present.lock().unwrap() = vec![alice_in.clone()];
        *backend.screens.lock().unwrap() = sent
            .iter()
            .map(|source| (alice_in.clone(), *source))
            .collect();
        let mut suspects = Suspects::default();
        for check in 1..=2 {
            let hub = &c.srv.state().hub;
            reconcile(backend.as_ref(), hub, &mut suspects)
                .await
                .unwrap();
            let out = !backend.evicted().is_empty();
            // Once may be a moment's gap.
            assert_eq!(
                out,
                check == 2 && !fine,
                "{said:?}, {sent:?}, check {check}"
            );
        }
    }
}

/// Even with every right there is.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_sends_what_isnt_what_it_says_is_taken_out(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_millis(100),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let (_alice_ws, _bob_ws) = (connect(&c, &alice).await, connect(&c, &bob).await);
    c.join(&alice, room).await;
    c.join(&bob, room).await;
    let (alice_in, bob_in) = (Occupant::of(c.s.alice, room), Occupant::of(c.s.bob, room));
    *backend.present.lock().unwrap() = vec![alice_in.clone(), bob_in.clone()];
    *backend.misnamed.lock().unwrap() = vec![alice_in.clone()];

    assert!(eventually(|| backend.evicted().contains(&alice_in)).await);
    assert!(!backend.evicted().contains(&bob_in), "who doesn't, stays");
}

/// An honest app's camera may be seen just before it's said, whenever its connection to us
/// comes back. Seen in order in between, that starts afresh.
#[sqlx::test(migrations = "./migrations")]
async fn a_camera_seen_in_order_in_between_is_no_longer_suspected(pool: PgPool) {
    let backend = Arc::new(Recording::default());
    let config = Config {
        media_reconcile: Duration::from_secs(3600),
        ..with_backend(&backend)
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _bob_ws = connect(&c, &bob).await;
    c.join(&bob, room).await;
    let bob_in = Occupant::of(c.s.bob, room);
    let mut suspects = Suspects::default();
    let mut check = async |unsaid: bool| {
        *backend.present.lock().unwrap() = vec![bob_in.clone()];
        *backend.cameras.lock().unwrap() = match unsaid {
            true => vec![bob_in.clone()],
            false => Vec::new(),
        };
        let hub = &c.srv.state().hub;
        reconcile(backend.as_ref(), hub, &mut suspects)
            .await
            .unwrap();
        !backend.evicted().is_empty()
    };
    for _ in 0..3 {
        assert!(!check(true).await, "once may be a moment's gap");
        assert!(!check(false).await);
    }
    assert!(!check(true).await);
    assert!(check(true).await, "twice in a row isn't");
}
