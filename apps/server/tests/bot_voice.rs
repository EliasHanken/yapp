//! Bots that play sound in voice rooms (`bots.voice.v1`, T189): only where somebody allowed it, and
//! only while everything that let them in still holds. They can't hear the room: the tests hold
//! that on what the media server is asked, on what it says of who is there, and on every other
//! way in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/bot_gateway.rs"]
mod bot_gateway;
#[path = "support/media.rs"]
mod media;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod roles;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use apps::manifest_for;
use media::{Asked, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use yapp_domain::{AppId, ChannelId, ChannelUse, InstallationId, RoleId, Switch, UserId};
use yapp_protocol::apps::{BotTokenResponse, InstallAppResponse};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::bot_voice::{
    AppVoiceRoomsResponse, BotVoiceRooms, CantPlay, HereResponse, PlaceEnded, PlaceResponse,
};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, OpenDirectResponse};
use yapp_protocol::rooms::StartRoomResponse;
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::media::{MaySend, MediaRights, Occupant};

const NEVER: Duration = Duration::from_secs(3600);
const SOON: Duration = Duration::from_millis(100);
/// Long enough for something that was coming to have come.
const QUIET: Duration = Duration::from_millis(400);
const SPEAK: &[&str] = &["voice:speak"];

/// Alice, who owns the workspace, sits in the lounge; bob is a member. The bot may play there.
struct Lounge {
    c: Ctx,
    media: Arc<FakeMedia>,
    alice: String,
    bob: String,
    /// A person in a room needs a connection.
    _alice_ws: Ws,
    room: ChannelId,
    bot: Bot,
}

#[derive(Clone)]
struct Bot {
    id: UserId,
    app: AppId,
    installation: InstallationId,
    token: String,
}

impl From<InstallAppResponse> for Bot {
    fn from(app: InstallAppResponse) -> Self {
        Bot {
            id: app.installation.bot.id,
            app: app.installation.app_id,
            installation: app.installation.id,
            token: app.token,
        }
    }
}

/// Nothing is looked at by itself.
fn quiet(media: &Arc<FakeMedia>) -> Config {
    Config {
        voice_recheck: NEVER,
        changes: (10_000, Duration::from_secs(1)),
        role_changes_per_user: (10_000, Duration::from_secs(1)),
        ..media.config(NEVER)
    }
}

impl Lounge {
    async fn new(pool: PgPool) -> Lounge {
        Lounge::with(pool, |config| config).await
    }

    async fn with(pool: PgPool, change: impl FnOnce(Config) -> Config) -> Lounge {
        let media = FakeMedia::new();
        let c = Ctx::with_config(pool, change(quiet(&media))).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let room = c.room(&alice, c.s.ws_a, "lounge", "public").await;
        let alice_ws = c.gateway_with(&alice, &["resume.v1", "directory.v1"]).await;
        c.sit(&alice, room).await;
        let bot = c.bot_app(&alice, "com.example.music", SPEAK, "").await;
        let lounge = Lounge {
            bot: bot.into(),
            c,
            media,
            alice,
            bob,
            _alice_ws: alice_ws,
            room,
        };
        lounge.allow(&lounge.bot, room).await;
        lounge
    }

    async fn another_bot(&self, id: &str) -> Bot {
        let bot: Bot = self.c.bot_app(&self.alice, id, SPEAK, "").await.into();
        self.allow(&bot, self.room).await;
        bot
    }

    async fn set(&self, method: Method, who: &str, bot: &Bot, room: ChannelId) -> Response {
        let path = format!("/v1/installations/{}/voice-rooms/{room}", bot.installation);
        self.c.ask(who, method, &path, &json!({})).await
    }

    async fn allow(&self, bot: &Bot, room: ChannelId) {
        let r = self.set(Method::PUT, &self.alice, bot, room).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// `bot` asks to play in `room`.
    async fn play_as(&self, bot: &Bot, room: ChannelId, body: Value) -> Response {
        let path = format!("/v1/bot/voice/{room}");
        self.c.ask(&bot.token, Method::PUT, &path, &body).await
    }

    async fn play(&self) -> Response {
        self.play_as(&self.bot, self.room, json!({})).await
    }

    /// The bot comes in and connects.
    async fn plays(&self) -> PlaceResponse {
        self.plays_as(&self.bot, self.room).await
    }

    async fn plays_as(&self, bot: &Bot, room: ChannelId) -> PlaceResponse {
        let r = self.play_as(bot, room, json!({})).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        let placed: PlaceResponse = r.json().await.unwrap();
        let pass = placed.pass.as_ref().expect("a pass as it comes in");
        assert!(self.media.enter_as_speaker(&pass.token));
        placed
    }

    fn has_place(&self) -> bool {
        self.c.srv.state().hub.has_place(self.bot.id, self.room)
    }

    /// The bot isn't in the media server's room any more, and can't come by an older pass.
    async fn is_out(&self, placed: &PlaceResponse) {
        assert!(!self.has_place());
        let who = Occupant::of(self.bot.id, self.room);
        assert!(eventually(|| !self.media.is_in(&who)).await);
        let pass = placed.pass.as_ref().unwrap();
        assert!(!self.media.enter_as_speaker(&pass.token), "an older pass");
    }

    fn company(&self, room: ChannelId) -> VoiceCompanyDto {
        self.c.srv.state().hub.voice_company(room)
    }

    fn sound(&self) -> Option<OnlySoundDto> {
        self.company(self.room).sounds.into_iter().next()
    }

    /// Have the lounge seen and used as `wanted` says, from how it is now.
    async fn open_to(&self, wanted: Value) {
        self.open(self.room, wanted).await;
    }

    async fn open(&self, room: ChannelId, wanted: Value) {
        let version = "SELECT access_version FROM channels WHERE id = $1";
        let from: i32 = sqlx::query_scalar(version)
            .bind(room.as_uuid())
            .fetch_one(&self.c.pool)
            .await
            .unwrap();
        let mut wanted = wanted;
        wanted["from"] = json!(from);
        let path = format!("/v1/channels/{}/access", room);
        let r = self.c.ask(&self.alice, Method::PUT, &path, &wanted).await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn keep_out(&self, room: ChannelId, who: UserId) {
        let body = json!({ "minutes": null, "reason": "" });
        let path = format!("/v1/channels/{room}/bans/{who}");
        let r = self.c.ask(&self.alice, Method::PUT, &path, &body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn let_in(&self, room: ChannelId, who: UserId) {
        let path = format!("/v1/channels/{room}/bans/{who}");
        let r = self
            .c
            .ask(&self.alice, Method::DELETE, &path, &json!({}))
            .await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn listen(&self, token: &str, whose: UserId) -> Response {
        let body = json!({ "channel_id": self.room, "user_id": whose });
        let path = "/v1/voice/listening";
        self.c.ask(token, Method::PUT, path, &body).await
    }
}

/// Everyone sees it, and may do everything there.
fn open() -> Value {
    json!({ "everyone": true })
}

/// Everyone sees it; `what` is only for `roles`.
fn only(what: ChannelUse, roles: &[RoleId]) -> Value {
    json!({ "everyone": true, "limits": [{ "what": what, "roles": roles }] })
}

async fn refused(r: Response, status: StatusCode, code: &str) {
    assert_eq!(r.status(), status);
    assert_eq!(error_code(r).await, code);
}

/// The next word on a voice room that `bot`'s connection hears.
async fn hears(ws: &mut Ws) -> Option<BotServerFrame> {
    bot_gateway::next(ws, Duration::from_secs(3)).await
}

fn room_is(channel_id: ChannelId, allowed: bool, anyone: bool, listened: bool) -> BotServerFrame {
    BotServerFrame::VoiceRoom {
        channel_id,
        allowed,
        anyone,
        listened,
        // As these rooms are; nothing is said of one where it's over.
        everyone: allowed,
    }
}

// ---- Coming in ----

#[sqlx::test]
async fn a_bot_comes_in_and_plays_without_a_seat(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let me: Value = l.c.bot_me(&l.bot.token).await.json().await.unwrap();
    let features = me["features"].as_array().unwrap();
    assert!(features.contains(&json!("bots.voice.v1")));

    let body = json!({ "playing": "Paper lanterns" });
    let r = l.play_as(&l.bot, l.room, body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let placed: PlaceResponse = r.json().await.unwrap();
    let sound = l.sound().unwrap();
    assert_eq!((sound.user_id, sound.bot), (l.bot.id, true));
    assert_eq!(sound.from.as_deref(), Some("Paper lanterns"));
    assert_eq!(sound.since, placed.since);

    // It's no one in the call: no seat, and nothing people have there.
    let hub = &l.c.srv.state().hub;
    assert_eq!(hub.voice_channel_of(l.bot.id), None);
    let states = hub.voice_states(&[l.room]);
    assert_eq!(states.len(), 1, "{states:?}");

    // Other words: no pass, and the same sound.
    let r = l
        .play_as(&l.bot, l.room, json!({ "playing": "Rain" }))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let words: PlaceResponse = r.json().await.unwrap();
    assert_eq!(
        words,
        PlaceResponse {
            pass: None,
            ..placed
        }
    );
    assert_eq!(l.sound().unwrap().from.as_deref(), Some("Rain"));

    let path = format!("/v1/bot/voice/{}", l.room);
    for _ in 0..2 {
        let r = l.c.delete(&l.bot.token, &path).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(l.sound(), None);
}

/// Each thing that has to hold, taken away by itself.
#[sqlx::test]
async fn without_any_one_of_what_it_takes_there_is_no_pass(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (c, ws) = (&l.c, l.c.s.ws_a);
    let missing = "not_found";

    // The scope.
    let mute = c.bot_app(&l.alice, "com.example.poll", &["messages:read"], "");
    let mute: Bot = mute.await.into();
    let r = l.play_as(&mute, l.room, json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    let r = l.set(Method::PUT, &l.alice, &mute, l.room).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;

    // Somebody's yes, in this room.
    let studio = c.room(&l.alice, ws, "studio", "public").await;
    let r = l.play_as(&l.bot, studio, json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;

    // Its app runs.
    c.act(&l.alice, l.bot.installation, "disable").await;
    assert!(l.play().await.status().is_client_error());
    c.act(&l.alice, l.bot.installation, "enable").await;

    // It may join, and speak there.
    let role = c.role(&l.alice, "DJ", &[]).await;
    for what in [ChannelUse::Join, ChannelUse::Speak] {
        l.open_to(only(what, &[role])).await;
        refused(l.play().await, StatusCode::FORBIDDEN, "forbidden").await;
    }
    l.open_to(open()).await;

    // It sees the room. One it can't see is as one that isn't there, allowed or not.
    let den = c.room(&l.alice, ws, "den", "private").await;
    l.allow(&l.bot, den).await;
    refused(
        l.play_as(&l.bot, den, json!({})).await,
        StatusCode::NOT_FOUND,
        missing,
    )
    .await;
    let nowhere = l.play_as(&l.bot, ChannelId::new(), json!({})).await;
    refused(nowhere, StatusCode::NOT_FOUND, missing).await;

    // It's a voice room.
    let general = l.play_as(&l.bot, c.s.a_general, json!({})).await;
    refused(general, StatusCode::NOT_FOUND, missing).await;

    // Somebody is there.
    l.allow(&l.bot, studio).await;
    let r = l.play_as(&l.bot, studio, json!({})).await;
    refused(r, StatusCode::CONFLICT, "room_empty").await;

    assert_eq!(l.c.srv.state().hub.speakers(), []);
    assert_eq!(l.play().await.status(), StatusCode::CREATED);
}

/// Another workspace's room, and a friends' call: the bot is let in nowhere by a yes that can't be
/// given.
#[sqlx::test]
async fn only_a_workspaces_own_voice_rooms_can_be_allowed(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let carol = c.login("carol").await;
    let theirs = c.room(&carol, c.s.ws_b, "theirs", "public").await;
    let body = json!({ "user_ids": [c.s.bob] });
    let r = c.post_json(&l.alice, "/v1/dms", &body).await;
    let conversation = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    for room in [theirs, conversation, c.s.a_general] {
        let r = l.set(Method::PUT, &l.alice, &l.bot, room).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
        // Even with a row that shouldn't be there.
        sqlx::query("INSERT INTO bot_voice_rooms (installation_id, channel_id) VALUES ($1, $2)")
            .bind(l.bot.installation.as_uuid())
            .bind(room.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
        let r = l.play_as(&l.bot, room, json!({})).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
    }
}

#[sqlx::test]
async fn two_bots_play_in_a_room_and_one_in_four(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (second, third) = (
        l.another_bot("com.example.second").await,
        l.another_bot("com.example.third").await,
    );
    l.plays().await;
    l.plays_as(&second, l.room).await;
    let r = l.play_as(&third, l.room, json!({})).await;
    refused(r, StatusCode::CONFLICT, "bots_full").await;
    // The words of one that's in still change.
    assert_eq!(l.play().await.status(), StatusCode::OK);

    let mut people = Vec::new();
    for n in 0..4 {
        let name = format!("guest{n}");
        let (_, token) = l.c.joined(&name, l.c.s.ws_a, "member").await;
        let room = l.c.room(&l.alice, l.c.s.ws_a, &name, "public").await;
        l.allow(&l.bot, room).await;
        people.push(l.c.gateway(&token).await);
        l.c.sit(&token, room).await;
        let r = l.play_as(&l.bot, room, json!({})).await;
        match n {
            3 => refused(r, StatusCode::CONFLICT, "too_many_rooms").await,
            _ => assert_eq!(r.status(), StatusCode::CREATED, "room {}", n + 2),
        }
    }
}

#[sqlx::test]
async fn what_it_plays_is_held_to_the_rules_for_names(pool: PgPool) {
    let l = Lounge::new(pool).await;
    for playing in [json!(""), json!("a\nb"), json!("a".repeat(61)), json!(7)] {
        let r = l
            .play_as(&l.bot, l.room, json!({ "playing": playing }))
            .await;
        refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    let r = l.play_as(&l.bot, l.room, json!({ "listen": true })).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    assert!(!l.has_place());

    let filter = json!({ "pattern": "darn", "action": "block" });
    let path = format!("/v1/workspaces/{}/word-filter", l.c.s.ws_a);
    let r = l.c.post_json(&l.alice, &path, &filter).await;
    assert!(r.status().is_success(), "{:?}", r.text().await);
    let r = l
        .play_as(&l.bot, l.room, json!({ "playing": "darn song" }))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    assert_eq!(l.sound().unwrap().from, None, "left out, and it plays");
}

#[sqlx::test]
async fn coming_in_is_limited_whatever_becomes_of_it(pool: PgPool) {
    let l = Lounge::new(pool).await;
    for _ in 0..20 {
        let r = l.play_as(&l.bot, ChannelId::new(), json!({})).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    let r = l.play().await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test]
async fn a_bot_that_asked_for_too_much_can_still_leave(pool: PgPool) {
    let l = Lounge::new(pool).await;
    l.plays().await;
    let mut asked = 0;
    while l.c.get(&l.bot.token, "/v1/bot/voice").await.status() == StatusCode::OK {
        asked += 1;
        assert!(asked < 1_000, "it's limited");
    }
    let path = format!("/v1/bot/voice/{}", l.room);
    let r = (l.c.ask(&l.bot.token, Method::DELETE, &path, &json!({}))).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(!l.has_place());
}

#[sqlx::test]
async fn without_a_media_server_that_answers_there_is_no_pass(pool: PgPool) {
    let l = Lounge::new(pool).await;
    l.media.broken.store(true, Ordering::SeqCst);
    assert_eq!(l.play().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(!l.has_place());
    l.media.broken.store(false, Ordering::SeqCst);
    assert_eq!(l.play().await.status(), StatusCode::CREATED);
}

/// An older pass of the bot's, or whoever came by it, ends as a new place begins.
#[sqlx::test]
async fn a_new_place_ends_every_pass_from_before(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let first = l.plays().await;
    l.c.srv.state().hub.leave_place(l.bot.id, l.room);
    let second = l.plays().await;
    let token = &first.pass.unwrap().token;
    assert!(!l.media.enter_as_speaker(token));

    // The same place, after its connection was lost: another pass for it.
    let path = format!("/v1/bot/voice/{}?pass=true", l.room);
    let r = l.c.ask(&l.bot.token, Method::PUT, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let again: PlaceResponse = r.json().await.unwrap();
    assert_eq!(again.since, second.since);
    assert!(l.media.enter_as_speaker(&again.pass.unwrap().token));
    let path = format!("/v1/bot/voice/{}?listen=true", l.room);
    let r = l.c.ask(&l.bot.token, Method::PUT, &path, &json!({})).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
}

// ---- It can't hear ----

/// What tells the media server what someone may do lets them hear, too. Whatever changes about a
/// bot, that isn't used for it.
#[sqlx::test]
async fn nothing_that_changes_about_a_bot_lets_it_hear(pool: PgPool) {
    let l = Lounge::with(pool, |config| Config {
        media_reconcile: SOON,
        voice_recheck: SOON,
        ..config
    })
    .await;
    let c = &l.c;
    l.plays().await;
    l.media
        .publishes(l.bot.id, l.room, &[MediaSource::ScreenShareAudio]);
    tokio::time::sleep(QUIET).await;
    let hub = &c.srv.state().hub;
    c.srv.state().recheck_seats(&[l.bot.id]).await;
    c.srv.state().access_changed(&[l.bot.id]).await;
    hub.hold_to(l.bot.id, l.room, hub.rights_turn(), MediaRights::ALL);
    tokio::time::sleep(QUIET).await;
    assert!(l.has_place(), "it goes on");
    assert_eq!(l.media.may_hear(l.bot.id, l.room), Some(false));

    // It may not speak for a while, and then again.
    l.open_to(only(ChannelUse::Speak, &[])).await;
    assert!(eventually(|| !l.has_place()).await);
    l.open_to(open()).await;
    l.plays().await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(l.media.may_hear(l.bot.id, l.room), Some(false));
    let asked = l.media.asked_about(l.bot.id, l.room);
    let told = |a: &Asked| matches!(a, Asked::Restrict(..));
    assert!(!asked.iter().any(told), "{asked:?}");
}

/// A bot that does more than play its one sound, or that the media server lets do more, is out at
/// the first check, and stays out.
#[sqlx::test]
async fn a_bot_that_does_more_than_play_is_out(pool: PgPool) {
    use MediaSource::{Camera, Microphone, ScreenShare, ScreenShareAudio, Unknown};
    let l = Lounge::with(pool, |config| Config {
        media_reconcile: SOON,
        ..config
    })
    .await;
    type Does = fn(&Lounge, &Bot);
    let ways: [(&str, Does); 7] = [
        ("a second sound", |l, b| {
            let two = [ScreenShareAudio, ScreenShareAudio];
            l.media.publishes(b.id, l.room, &two);
        }),
        ("a microphone", |l, b| {
            l.media.publishes(b.id, l.room, &[Microphone]);
        }),
        ("a picture", |l, b| {
            l.media.publishes(b.id, l.room, &[ScreenShareAudio, Camera]);
        }),
        ("a screen", |l, b| {
            l.media.publishes(b.id, l.room, &[ScreenShare]);
        }),
        ("something that isn't what it says", |l, b| {
            l.media.publishes(b.id, l.room, &[Unknown]);
        }),
        ("it may hear", |l, b| l.media.let_hear(b.id, l.room)),
        ("it may send data", |l, b| {
            l.media.let_send_data(b.id, l.room);
        }),
    ];
    for (n, (what, does)) in ways.into_iter().enumerate() {
        let bot = l.another_bot(&format!("com.example.bot{n}")).await;
        l.plays_as(&bot, l.room).await;
        l.media.publishes(bot.id, l.room, &[ScreenShareAudio]);
        tokio::time::sleep(QUIET).await;
        let who = Occupant::of(bot.id, l.room);
        assert!(l.media.is_in(&who), "it plays as it may");
        does(&l, &bot);
        assert!(eventually(|| !l.media.is_in(&who)).await, "{what}");
        assert!(!l.c.srv.state().hub.has_place(bot.id, l.room), "{what}");
        let r = l.play_as(&bot, l.room, json!({})).await;
        refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    }
}

/// In the media server's room without a place here, as after this server lost it.
#[sqlx::test]
async fn a_bot_without_a_place_is_taken_out_and_never_told_what_it_may(pool: PgPool) {
    let l = Lounge::with(pool, |config| Config {
        media_reconcile: SOON,
        ..config
    })
    .await;
    let plays = MaySend {
        sources: vec![MediaSource::ScreenShareAudio],
        data: false,
    };
    let bot = Occupant::of(l.bot.id, l.room);
    // Something in a room that's no channel's doesn't keep the check from going on.
    let elsewhere = Occupant {
        room: "side-room".into(),
        identity: l.bot.id.to_string(),
    };
    l.media.put_in(elsewhere, plays.clone(), false);
    l.media.put_in(bot.clone(), plays, false);
    assert!(eventually(|| !l.media.is_in(&bot)).await);
    let asked = l.media.asked_about(l.bot.id, l.room);
    assert_eq!(asked, [Asked::Evict(bot)]);
}

/// After a restart people have a moment to take their seats back, and are held to their rights
/// meanwhile. That's not for bots: whoever holds them so lets them hear.
#[sqlx::test]
async fn a_restart_takes_a_bot_out_and_lets_it_hear_nothing(pool: PgPool) {
    let l = Lounge::new(pool).await;
    l.plays().await;
    let (media, bot, room) = (l.media.clone(), l.bot.clone(), l.room);
    let config = Config {
        voice_reclaim: Duration::from_secs(60),
        ..quiet(&media)
    };
    let _again = l.c.restarted_as(config).await;
    let who = Occupant::of(bot.id, room);
    assert!(eventually(|| !media.is_in(&who)).await);
    let asked = media.asked_about(bot.id, room);
    let told = |a: &Asked| matches!(a, Asked::Restrict(..));
    assert!(!asked.iter().any(told), "{asked:?}");
}

/// Where people join, and what being in a call lets them do: a bot's token is no session there, and
/// its place is no seat.
#[sqlx::test]
async fn a_bot_gets_nothing_that_people_in_the_call_have(pool: PgPool) {
    let l = Lounge::new(pool).await;
    l.plays().await;
    let (room, alice) = (l.room, l.c.s.alice);
    let routes = [
        (Method::PUT, format!("/v1/channels/{room}/voice")),
        (Method::POST, format!("/v1/channels/{room}/voice/reclaim")),
        (Method::POST, "/v1/voice/media-token".to_owned()),
        (Method::PATCH, "/v1/voice".to_owned()),
        (Method::PUT, "/v1/voice/share".to_owned()),
        (Method::PUT, "/v1/voice/camera".to_owned()),
        (Method::PUT, "/v1/voice/watching".to_owned()),
        (Method::PUT, "/v1/voice/only-sound".to_owned()),
        (Method::PUT, "/v1/voice/listening".to_owned()),
        (Method::PUT, "/v1/voice/aside".to_owned()),
        (Method::PUT, "/v1/voice/terminal".to_owned()),
    ];
    for (method, path) in routes {
        let r =
            l.c.ask(&l.bot.token, method.clone(), &path, &json!({}))
                .await;
        // 405: that path is there with another method, and none of them is the bot's.
        let shut = [StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND];
        let status = r.status();
        assert!(
            shut.contains(&status) || status == StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path}: {status}"
        );
    }
    let hub = &l.c.srv.state().hub;
    assert_eq!(hub.voice_channel_of(l.bot.id), None);
    assert!(hub.seat_rights(l.bot.id, room).is_none());
    assert!(hub.voice_seats().iter().all(|(user, _)| *user == alice));

    // Nobody moves it to another room, and with that to another pass.
    let studio = l.c.room(&l.alice, l.c.s.ws_a, "studio", "public").await;
    let body = json!({ "to": studio, "user_ids": [l.bot.id] });
    let path = format!("/v1/channels/{room}/voice/move");
    let r = l.c.ask(&l.alice, Method::POST, &path, &body).await;
    let moved: Value = r.json().await.unwrap();
    assert_eq!(moved["people"][0]["outcome"], "not_there");
}

// ---- What ends a place ----

#[sqlx::test]
async fn a_yes_taken_back_works_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let mut ws = bot_gateway::gateway(&l.c, &l.bot.token).await;
    assert_eq!(
        hears(&mut ws).await,
        Some(room_is(l.room, true, true, false))
    );
    let placed = l.plays().await;
    let r = l.set(Method::DELETE, &l.alice, &l.bot, l.room).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    l.is_out(&placed).await;
    let mut heard = [hears(&mut ws).await, hears(&mut ws).await];
    heard.sort_by_key(|frame| matches!(frame, Some(BotServerFrame::VoiceRoom { .. })));
    let ended = BotServerFrame::VoiceEnded {
        channel_id: l.room,
        why: PlaceEnded::NotAllowed,
    };
    assert_eq!(
        heard,
        [Some(ended), Some(room_is(l.room, false, false, false))]
    );
    refused(l.play().await, StatusCode::FORBIDDEN, "forbidden").await;
}

#[sqlx::test]
async fn an_app_that_stops_or_gets_a_new_token_is_out_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    for what in ["disable", "token"] {
        let placed = l.plays().await;
        let r = l.c.act(&l.alice, l.bot.installation, what).await;
        assert_eq!(r.status(), StatusCode::OK, "{what}");
        l.is_out(&placed).await;
        l.c.act(&l.alice, l.bot.installation, "enable").await;
    }
    let bot = l.another_bot("com.example.gone").await;
    l.plays_as(&bot, l.room).await;
    let path = format!("/v1/installations/{}", bot.installation);
    assert!(l.c.delete(&l.alice, &path).await.status().is_success());
    assert_eq!(l.c.srv.state().hub.speakers(), []);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM bot_voice_rooms")
        .fetch_one(&l.c.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1, "its yes went with it");
}

/// Its developer, whoever runs the server, or the app itself with a version that asks for less.
#[sqlx::test]
async fn an_app_that_is_stopped_for_everyone_is_out_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (c, app) = (&l.c, l.bot.app);
    for stopped in [true, false] {
        let placed = if stopped { Some(l.plays().await) } else { None };
        let r = c.patch_app(&l.alice, app, json!({ "paused": stopped }));
        assert_eq!(r.await.status(), StatusCode::OK);
        if let Some(placed) = placed {
            l.is_out(&placed).await;
        }
    }
    for killed in [true, false] {
        let placed = if killed { Some(l.plays().await) } else { None };
        let r = c.set_killed(&l.alice, app, killed).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        if let Some(placed) = placed {
            l.is_out(&placed).await;
        }
    }

    // A version that asks for less is on at once.
    let (id, scopes) = ("com.example.radio", ["messages:read", "voice:speak"]);
    let radio: Bot = c.bot_app(&l.alice, id, &scopes, "").await.into();
    l.allow(&radio, l.room).await;
    l.plays_as(&radio, l.room).await;
    let less = manifest_for(id, "2.0.0", &["messages:read"], "");
    let r = c.upload(&l.alice, radio.app, &less).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.srv.state().hub.speakers(), []);
    let r = l.play_as(&radio, l.room, json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
}

/// Limiting who may join or speak in the room, and the role by which it might: nobody changed
/// anything about the bot itself.
#[sqlx::test]
async fn a_bot_is_out_at_once_when_only_some_roles_may_speak(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let role = c.role(&l.alice, "DJ", &[]).await;
    for what in [ChannelUse::Speak, ChannelUse::Join] {
        let placed = l.plays().await;
        l.open_to(only(what, &[role])).await;
        l.is_out(&placed).await;
        l.open_to(open()).await;
    }

    // What it doesn't do may be limited, and it plays on; and with the role it may speak.
    let placed = l.plays().await;
    l.open_to(only(ChannelUse::Camera, &[role])).await;
    assert!(l.has_place());
    let given = c.give(&l.alice, l.bot.id, role).await;
    assert_eq!(given, StatusCode::NO_CONTENT);
    l.open_to(only(ChannelUse::Speak, &[role])).await;
    assert!(l.has_place());
    assert!(c.take(&l.alice, l.bot.id, role).await.is_success());
    l.is_out(&placed).await;

    // The role itself goes, and nobody is left who may.
    c.give(&l.alice, l.bot.id, role).await;
    let placed = l.plays().await;
    assert!(c.delete_role(&l.alice, role).await.is_success());
    l.is_out(&placed).await;
}

/// A room that's closed, and a private one it's taken out of.
#[sqlx::test]
async fn a_bot_that_doesnt_see_the_room_any_more_is_out_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let placed = l.plays().await;
    l.open_to(json!({ "everyone": false })).await;
    l.is_out(&placed).await;
    refused(l.play().await, StatusCode::NOT_FOUND, "not_found").await;

    // Added by name it plays, until someone takes it out.
    l.open_to(open()).await;
    l.plays().await;
    l.open_to(json!({ "everyone": false, "add": [l.bot.id] }))
        .await;
    assert!(l.has_place());
    let path = format!("/v1/channels/{}/members/{}", l.room, l.bot.id);
    let placed = l.play_as(&l.bot, l.room, json!({})).await;
    assert_eq!(placed.status(), StatusCode::OK);
    assert!(c.delete(&l.alice, &path).await.status().is_success());
    assert!(!l.has_place());

    // A change nobody told us of: the clock finds it.
    l.open_to(open()).await;
    l.plays().await;
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(l.room.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    yapp_server::apps::speaking::changed(c.srv.state()).await;
    assert!(!l.has_place());
}

/// The bot itself, and whoever holds its token: they'd play by it.
#[sqlx::test]
async fn a_bot_kept_out_or_whose_keeper_is_is_out_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (adam, admin) = l.c.joined("adam", l.c.s.ws_a, "admin").await;
    let bot = l.c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let bot: Bot = bot.into();
    l.allow(&bot, l.room).await;
    for who in [bot.id, adam] {
        l.plays_as(&bot, l.room).await;
        l.keep_out(l.room, who).await;
        assert_eq!(l.c.srv.state().hub.speakers(), []);
        let r = l.play_as(&bot, l.room, json!({})).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
        l.let_in(l.room, who).await;
    }
}

/// Whoever is banned and holds a bot's token would still learn by it who is in the room, and say
/// something there.
#[sqlx::test]
async fn a_bot_whose_keeper_is_banned_is_out_at_once(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (adam, admin) = l.c.joined("adam", l.c.s.ws_a, "admin").await;
    let bot = l.c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let bot: Bot = bot.into();
    l.allow(&bot, l.room).await;
    let gone = async || {
        let path = format!("/v1/installations/{}/voice-rooms", bot.installation);
        let list: AppVoiceRoomsResponse = l.c.get(&l.alice, &path).await.json().await.unwrap();
        let room = list.rooms.iter().find(|r| r.channel_id == l.room).unwrap();
        (list.token_holder_gone.map(|who| who.id), room.why_not)
    };
    assert_eq!(gone().await, (None, None));
    l.plays_as(&bot, l.room).await;

    let ban = format!("/v1/workspaces/{}/bans/{adam}", l.c.s.ws_a);
    let body = json!({ "reason": "" });
    let r = l.c.ask(&l.alice, Method::PUT, &ban, &body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(l.c.srv.state().hub.speakers(), []);
    let r = l.play_as(&bot, l.room, json!({})).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let path = format!("/v1/bot/voice/{}/here", l.room);
    let body = json!({ "ids": [l.c.s.alice] });
    let r = l.c.ask(&bot.token, Method::POST, &path, &body).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    assert_eq!(gone().await, (None, Some(CantPlay::KeptOut)));

    // A ban that's lifted lets the bot play, but not with the token they had.
    let r = l.c.ask(&l.alice, Method::DELETE, &ban, &json!({})).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(gone().await, (None, None));
    let r = l.play_as(&bot, l.room, json!({})).await;
    refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
    let r = l.c.act(&l.alice, bot.installation, "token").await;
    let new: BotTokenResponse = r.json().await.unwrap();
    let bot = Bot {
        token: new.token,
        ..bot
    };
    l.plays_as(&bot, l.room).await;
}

/// An agent can't ask for the scope. If one had it all the same, it wouldn't play.
#[sqlx::test]
async fn an_agent_never_plays(pool: PgPool) {
    let l = Lounge::new(pool).await;
    l.plays().await;
    for made in [
        "UPDATE apps SET made = true, agent = true \
         WHERE id = (SELECT app_id FROM app_installations WHERE id = $1) AND $2::uuid IS NOT NULL",
        "INSERT INTO agents (installation_id, bot_id, owner_id) \
         SELECT id, bot_id, $2 FROM app_installations WHERE id = $1",
    ] {
        let made = sqlx::query(made)
            .bind(l.bot.installation.as_uuid())
            .bind(l.c.s.alice.as_uuid());
        assert_eq!(made.execute(&l.c.pool).await.unwrap().rows_affected(), 1);
    }
    let studio = l.c.room(&l.alice, l.c.s.ws_a, "studio", "public").await;
    let r = l.set(Method::PUT, &l.alice, &l.bot, studio).await;
    refused(r, StatusCode::CONFLICT, "conflict").await;
    // Only routes that are made for agents let one in.
    refused(l.play().await, StatusCode::FORBIDDEN, "app_disabled").await;
    yapp_server::apps::speaking::changed(l.c.srv.state()).await;
    assert!(!l.has_place());
}

/// A temporary room that ends takes the bot's place, and the yes, with it.
#[sqlx::test]
async fn a_room_that_ends_takes_the_bots_place_with_it(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let path = format!("/v1/workspaces/{}/rooms", c.s.ws_a);
    let body = json!({ "private": false });
    let r = c.ask(&l.alice, Method::POST, &path, &body).await;
    assert_eq!(r.status(), StatusCode::OK);
    let room = r.json::<StartRoomResponse>().await.unwrap().channel.id;
    c.sit(&l.alice, room).await;
    l.allow(&l.bot, room).await;
    l.plays_as(&l.bot, room).await;
    let path = format!("/v1/rooms/{room}");
    let r = c.ask(&l.alice, Method::DELETE, &path, &json!({})).await;
    assert!(r.status().is_success());
    assert_eq!(c.srv.state().hub.speakers(), []);
    let who = Occupant::of(l.bot.id, room);
    assert!(eventually(|| !l.media.is_in(&who)).await);
}

/// As with people: those who came in the hour before it, or since, aren't heard.
#[sqlx::test]
async fn a_lockdown_ends_the_place_of_a_new_bot(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (c, ws) = (&l.c, l.c.s.ws_a);
    let placed = l.plays().await;
    assert!(c.lock_down(&l.alice, ws).await.status().is_success());
    l.is_out(&placed).await;
    refused(l.play().await, StatusCode::FORBIDDEN, "forbidden").await;
    assert!(c.lift_lockdown(&l.alice, ws).await.status().is_success());

    sqlx::query(
        "UPDATE memberships SET created_at = now() - interval '2 hours' \
         WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws.as_uuid())
    .bind(l.bot.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    l.plays().await;
    assert!(c.lock_down(&l.alice, ws).await.status().is_success());
    assert!(l.has_place(), "it was there long before");
}

/// The workspace let the bot in, not the one who made it: it stays when they leave, as its other
/// rights do. Whoever has its token may be kept out of the room, or gets no use of a new one.
#[sqlx::test]
async fn a_bot_plays_on_when_its_maker_leaves(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (adam, admin) = l.c.joined("adam", l.c.s.ws_a, "admin").await;
    let bot = l.c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let bot: Bot = bot.into();
    let r = l.set(Method::PUT, &admin, &bot, l.room).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let placed = l.plays_as(&bot, l.room).await;
    let path = format!("/v1/workspaces/{}/members/{adam}", l.c.s.ws_a);
    assert!(l.c.delete(&l.alice, &path).await.status().is_success());
    let hub = &l.c.srv.state().hub;
    assert!(hub.has_place(bot.id, l.room));

    // The new token is alice's.
    let r = l.c.act(&l.alice, bot.installation, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!hub.has_place(bot.id, l.room));
    let who = Occupant::of(bot.id, l.room);
    assert!(eventually(|| !l.media.is_in(&who)).await);
    assert!(!l.media.enter_as_speaker(&placed.pass.unwrap().token));
}

/// Whoever made a bot's token gets their account back: the token ends, and with it the bot's place.
#[sqlx::test]
async fn a_bot_is_out_at_once_when_its_token_ends_with_a_recovery(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (_, admin) = l.c.joined("adam", l.c.s.ws_a, "admin").await;
    let bot = l.c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let bot: Bot = bot.into();
    l.allow(&bot, l.room).await;
    l.plays().await;
    let placed = l.plays_as(&bot, l.room).await;

    let adam = yapp_domain::Username::parse("adam").unwrap();
    let made = yapp_server::recovery::by_operator::make(&l.c.pool, &adam).await;
    let body = json!({
        "username": "adam", "recovery_code": made.unwrap().shown,
        "new_password": "another long password",
    });
    let ask = l.c.http.post(l.c.url("/v1/account/recover")).json(&body);
    assert_eq!(ask.send().await.unwrap().status(), StatusCode::OK);

    assert!(!l.c.srv.state().hub.has_place(bot.id, l.room));
    let who = Occupant::of(bot.id, l.room);
    assert!(eventually(|| !l.media.is_in(&who)).await);
    assert!(!l.media.enter_as_speaker(&placed.pass.unwrap().token));
    assert!(l.has_place(), "alice made the other one's");
}

#[sqlx::test]
async fn whoever_may_disconnect_people_sends_a_bot_out(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let mut ws = bot_gateway::gateway(&l.c, &l.bot.token).await;
    hears(&mut ws).await;
    let placed = l.plays().await;
    let path = format!("/v1/channels/{}/voice/{}", l.room, l.bot.id);
    let r = l.c.ask(&l.bob, Method::DELETE, &path, &json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    assert!(l.has_place());
    let r = l.c.ask(&l.alice, Method::DELETE, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    l.is_out(&placed).await;
    let ended = BotServerFrame::VoiceEnded {
        channel_id: l.room,
        why: PlaceEnded::SentOut,
    };
    assert_eq!(hears(&mut ws).await, Some(ended));
    // Not for a while, and with no other token either.
    refused(l.play().await, StatusCode::FORBIDDEN, "forbidden").await;
    let log = l.c.audit(&l.alice, l.c.s.ws_a).await;
    assert_eq!(log[0], (AuditAction::VoiceDisconnected, "lounge".into()));
    let r = l.c.ask(&l.alice, Method::DELETE, &path, &json!({})).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
}

/// One that comes and goes can be sent out while it's gone.
#[sqlx::test]
async fn a_bot_that_just_left_can_be_sent_out(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let send_out = async || {
        let path = format!("/v1/channels/{}/voice/{}", l.room, l.bot.id);
        l.c.ask(&l.alice, Method::DELETE, &path, &json!({})).await
    };
    refused(send_out().await, StatusCode::NOT_FOUND, "not_found").await;
    l.plays().await;
    let path = format!("/v1/bot/voice/{}", l.room);
    let r = (l.c.ask(&l.bot.token, Method::DELETE, &path, &json!({}))).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(send_out().await.status(), StatusCode::NO_CONTENT);
    refused(l.play().await, StatusCode::FORBIDDEN, "forbidden").await;
}

/// A bot keeps no call open and no temporary room: once the last person left it's out soon.
#[sqlx::test]
async fn a_bot_left_alone_goes(pool: PgPool) {
    let l = Lounge::with(pool, |config| Config {
        bot_alone_for: Duration::from_millis(1500),
        ..config
    })
    .await;
    let placed = l.plays().await;
    let hub = l.c.srv.state().hub.clone();
    assert!(hub.anyone_in_voice(l.room));
    let r =
        l.c.ask(&l.alice, Method::DELETE, "/v1/voice", &json!({}))
            .await;
    assert!(r.status().is_success());
    assert!(!hub.anyone_in_voice(l.room), "a bot is nobody");
    assert!(l.has_place(), "it waits a little");
    l.c.sit(&l.alice, l.room).await;
    tokio::time::sleep(Duration::from_millis(2600)).await;
    assert!(l.has_place(), "somebody came back");
    let r =
        l.c.ask(&l.alice, Method::DELETE, "/v1/voice", &json!({}))
            .await;
    assert!(r.status().is_success());
    assert!(eventually(|| !l.has_place()).await);
    l.is_out(&placed).await;
}

/// The media server is asked who is there: a bot that left it has no place for long, and one that
/// may still be coming keeps its own.
#[sqlx::test]
async fn a_place_ends_with_its_connection(pool: PgPool) {
    let l = Lounge::with(pool, |config| Config {
        media_reconcile: SOON,
        ..config
    })
    .await;
    let r = l.play().await;
    assert_eq!(r.status(), StatusCode::CREATED);
    tokio::time::sleep(QUIET).await;
    assert!(l.has_place(), "it may still come");
    let placed: PlaceResponse = r.json().await.unwrap();
    assert!(l.media.enter_as_speaker(&placed.pass.unwrap().token));
    tokio::time::sleep(QUIET).await;
    assert!(l.has_place());

    // One the media server can't tell of stays.
    l.media.broken.store(true, Ordering::SeqCst);
    l.media.leave(l.bot.id, l.room);
    tokio::time::sleep(QUIET).await;
    assert!(l.has_place());
    l.media.broken.store(false, Ordering::SeqCst);
    assert!(eventually(|| !l.has_place()).await);
    // It may come back at once.
    l.plays().await;
}

// ---- Who knows of it ----

#[sqlx::test]
async fn people_choose_to_listen_and_a_block_counts(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let mut ws = bot_gateway::gateway(&l.c, &l.bot.token).await;
    assert_eq!(
        hears(&mut ws).await,
        Some(room_is(l.room, true, true, false))
    );
    let features = [
        "resume.v1",
        "voice.v1",
        "voice.company.v1",
        "voice.listen.v1",
    ];
    let mut bob_ws = l.c.gateway_with(&l.bob, &features).await;
    l.c.sit(&l.bob, l.room).await;
    l.plays().await;
    let told = next_matching(&mut bob_ws, "a bot's sound", |f| match f {
        ServerFrame::VoiceCompany(c) if !c.sounds.is_empty() => Some(c),
        _ => None,
    });
    let told = told.await;
    assert!(told.sounds[0].bot);
    assert_eq!(told.sounds[0].listeners, [], "nobody by itself");

    let r = l.listen(&l.bob, l.bot.id).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(l.sound().unwrap().listeners, [l.c.s.bob]);
    // It hears that somebody does, and not who.
    assert_eq!(
        hears(&mut ws).await,
        Some(room_is(l.room, true, true, true))
    );

    let path = format!("/v1/account/blocks/{}", l.bot.id);
    let r = l.c.ask(&l.bob, Method::PUT, &path, &json!({})).await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(l.sound().unwrap().listeners, []);
    assert_eq!(
        hears(&mut ws).await,
        Some(room_is(l.room, true, true, false))
    );
    let r = l.listen(&l.bob, l.bot.id).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    // Not of one in a room they aren't in.
    let r = l.listen(&l.bob, UserId::new()).await;
    refused(r, StatusCode::NOT_FOUND, "not_found").await;
}

/// Who is in a room is said only of who has to do with the bot: trying names tells it nothing.
#[sqlx::test]
async fn a_bot_learns_only_of_who_used_it_or_listens_whether_theyre_there(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let ask = async |room: ChannelId, ids: Vec<UserId>| {
        let path = format!("/v1/bot/voice/{room}/here");
        let body = json!({ "ids": ids });
        l.c.ask(&l.bot.token, Method::POST, &path, &body).await
    };
    let told = async |ids: Vec<UserId>| {
        let here: HereResponse = ask(l.room, ids).await.json().await.unwrap();
        here.ids
    };
    let (alice, bob) = (l.c.s.alice, l.c.s.bob);
    assert_eq!(
        told(vec![bob, alice]).await,
        [],
        "alice is there, and it's not told"
    );

    // Both used it just now, and only alice is there.
    for who in [alice, bob] {
        used(&l, who, "3 seconds").await;
    }
    assert_eq!(told(vec![bob, alice]).await, [alice]);
    assert_eq!(told(vec![bob]).await, [], "nor who else is");
    // A while ago, or another bot.
    sqlx::query("DELETE FROM app_interactions")
        .execute(&l.c.pool)
        .await
        .unwrap();
    used(&l, alice, "-2 minutes").await;
    let other = l.another_bot("com.example.other").await;
    used_bot(&l, &other, alice, "3 seconds").await;
    assert_eq!(told(vec![alice]).await, []);

    // Who listens to it there.
    l.plays().await;
    assert_eq!(told(vec![alice]).await, []);
    l.listen(&l.alice, l.bot.id).await;
    assert_eq!(told(vec![bob, alice]).await, [alice]);
    // Not of one who blocked it, though they just used it.
    used(&l, alice, "3 seconds").await;
    let block = format!("/v1/account/blocks/{}", l.bot.id);
    let r = l.c.ask(&l.alice, Method::PUT, &block, &json!({})).await;
    assert!(r.status().is_success());
    assert_eq!(told(vec![alice]).await, []);

    let r = ask(l.room, vec![bob; 101]).await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    let studio = l.c.room(&l.alice, l.c.s.ws_a, "studio", "public").await;
    refused(
        ask(studio, vec![bob]).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    )
    .await;
    let den = l.c.room(&l.alice, l.c.s.ws_a, "den", "private").await;
    refused(
        ask(den, vec![bob]).await,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;

    let mut asked = 0;
    while ask(l.room, vec![alice]).await.status() == StatusCode::OK {
        asked += 1;
        assert!(asked < 30, "it's limited");
    }
}

/// `who` used the bot, and it can answer for so long from now.
async fn used(l: &Lounge, who: UserId, answer_within: &str) {
    used_bot(l, &l.bot, who, answer_within).await;
}

async fn used_bot(l: &Lounge, bot: &Bot, who: UserId, answer_within: &str) {
    sqlx::query(
        "INSERT INTO app_interactions (id, installation_id, user_id, channel_id, scope, expires_at) \
         VALUES ($1, $2, $3, $4, 'commands', now() + $5::interval)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(bot.installation.as_uuid())
    .bind(who.as_uuid())
    .bind(l.c.s.a_general.as_uuid())
    .bind(answer_within)
    .execute(&l.c.pool)
    .await
    .unwrap();
}

/// A private room is named to nobody who can't see it: not to the bot, and not to someone who
/// manages apps.
#[sqlx::test]
async fn a_private_room_is_named_to_nobody_who_cant_see_it(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let (_, admin) = c.joined("adam", c.s.ws_a, "admin").await;
    let den = c.room(&l.alice, c.s.ws_a, "secret-den", "private").await;
    l.allow(&l.bot, den).await;

    let rooms: BotVoiceRooms = c
        .get(&l.bot.token, "/v1/bot/voice")
        .await
        .json()
        .await
        .unwrap();
    let names: Vec<_> = rooms.rooms.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["lounge"]);
    assert!(rooms.rooms[0].anyone);
    let mut ws = bot_gateway::gateway(c, &l.bot.token).await;
    assert_eq!(
        hears(&mut ws).await,
        Some(room_is(l.room, true, true, false))
    );
    assert_eq!(bot_gateway::next(&mut ws, QUIET).await, None);

    let path = format!("/v1/installations/{}/voice-rooms", l.bot.installation);
    let seen = async |token: &str| {
        let rooms: AppVoiceRoomsResponse = c.get(token, &path).await.json().await.unwrap();
        rooms.rooms
    };
    let owners = seen(&l.alice).await;
    let of_den = owners.iter().find(|r| r.channel_id == den).unwrap();
    assert_eq!((of_den.allowed, of_den.bot_can_enter), (true, false));
    let admins = seen(&admin).await;
    assert!(admins.iter().all(|r| r.channel_id != den), "{admins:?}");
    for method in [Method::PUT, Method::DELETE] {
        let r = l.set(method, &admin, &l.bot, den).await;
        refused(r, StatusCode::NOT_FOUND, "not_found").await;
    }

    let allowed = (AuditAction::AppVoiceAllowed, "secret-den".to_owned());
    assert_eq!(c.audit(&l.alice, c.s.ws_a).await[0], allowed);
    let log = c.audit(&admin, c.s.ws_a).await;
    assert!(!log.contains(&allowed), "{log:?}");
    assert!(log.contains(&(AuditAction::AppVoiceAllowed, "lounge".into())));
}

/// A bot with a page beside another chat tells there what plays only in a room that all may see. It
/// hears of a change at once, playing or not, so that the page doesn't go on naming the room.
#[sqlx::test]
async fn a_bot_learns_whether_everybody_sees_a_room(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let c = &l.c;
    let (carl, _) = c.joined("carl", c.s.ws_a, "member").await;
    let other = l.another_bot("com.example.second").await;
    let listed = async || {
        let r = c.get(&l.bot.token, "/v1/bot/voice").await;
        let rooms: BotVoiceRooms = r.json().await.unwrap();
        rooms.rooms[0].everyone
    };
    let mut ws = bot_gateway::gateway(c, &l.bot.token).await;
    let is = |everyone| {
        let mut frame = room_is(l.room, true, true, false);
        if let BotServerFrame::VoiceRoom { everyone: says, .. } = &mut frame {
            *says = everyone;
        }
        Some(frame)
    };
    assert_eq!(hears(&mut ws).await, is(true));
    assert!(listed().await);

    // Closed, with the bot in it.
    let closed = json!({ "everyone": false, "add": [l.bot.id] });
    l.open_to(closed).await;
    assert_eq!(hears(&mut ws).await, is(false));
    assert!(!listed().await);
    l.open_to(open()).await;
    assert_eq!(hears(&mut ws).await, is(true));
    assert!(listed().await);

    // One person is kept out, and it isn't said who.
    l.keep_out(l.room, carl).await;
    assert_eq!(hears(&mut ws).await, is(false));
    assert!(!listed().await);
    l.let_in(l.room, carl).await;
    assert_eq!(hears(&mut ws).await, is(true));

    // Another bot kept out is nobody, and a limit on who speaks hides nothing.
    l.keep_out(l.room, other.id).await;
    let role = c.role(&l.alice, "DJ", &[]).await;
    l.open_to(only(ChannelUse::Camera, &[role])).await;
    assert!(listed().await);
    assert_eq!(bot_gateway::next(&mut ws, QUIET).await, None);
}

#[sqlx::test]
async fn only_who_manages_apps_allows_it(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let carol = l.c.login("carol").await;
    let path = format!("/v1/installations/{}/voice-rooms", l.bot.installation);
    let wants = [
        (&l.bob, StatusCode::FORBIDDEN, "forbidden"),
        (&carol, StatusCode::NOT_FOUND, "not_found"),
    ];
    for (who, status, code) in wants {
        refused(l.c.get(who, &path).await, status, code).await;
        for method in [Method::PUT, Method::DELETE] {
            refused(l.set(method, who, &l.bot, l.room).await, status, code).await;
        }
    }
    // Said twice it's in the log once.
    l.allow(&l.bot, l.room).await;
    let log = l.c.audit(&l.alice, l.c.s.ws_a).await;
    let yes = |(action, _): &&(AuditAction, String)| *action == AuditAction::AppVoiceAllowed;
    assert_eq!(log.iter().filter(yes).count(), 1);
}

/// The list says of each room what keeps the bot from playing there.
#[sqlx::test]
async fn the_list_says_why_a_bot_cant_play(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (c, ws) = (&l.c, l.c.s.ws_a);
    let role = c.role(&l.alice, "DJ", &[]).await;
    let den = c.room(&l.alice, ws, "den", "private").await;
    let studio = c.room(&l.alice, ws, "studio", "public").await;
    l.keep_out(studio, l.bot.id).await;
    let path = format!("/v1/installations/{}/voice-rooms", l.bot.installation);
    let why = async |room: ChannelId| {
        let rooms: AppVoiceRoomsResponse = c.get(&l.alice, &path).await.json().await.unwrap();
        let of = rooms.rooms.into_iter().find(|r| r.channel_id == room);
        let of = of.unwrap();
        assert_eq!(of.bot_can_enter, of.why_not.is_none());
        of.why_not
    };
    assert_eq!(why(l.room).await, None);
    assert_eq!(why(den).await, Some(CantPlay::Private));
    assert_eq!(why(studio).await, Some(CantPlay::KeptOut));
    for what in [ChannelUse::Join, ChannelUse::Speak] {
        l.open_to(only(what, &[role])).await;
        assert_eq!(why(l.room).await, Some(CantPlay::Role), "{what:?}");
    }
    l.open_to(open()).await;
    assert!(c.lock_down(&l.alice, ws).await.status().is_success());
    assert_eq!(why(l.room).await, Some(CantPlay::Lockdown));
}

/// A token that ended is nobody's, also when whoever had it isn't here any more.
#[sqlx::test]
async fn nobody_holds_a_token_that_ended(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (adam, admin) = l.c.joined("adam", l.c.s.ws_a, "admin").await;
    let bot = l.c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let bot: Bot = bot.into();
    let gone = async || {
        let path = format!("/v1/installations/{}/voice-rooms", bot.installation);
        let list: AppVoiceRoomsResponse = l.c.get(&l.alice, &path).await.json().await.unwrap();
        list.token_holder_gone.map(|who| who.id)
    };
    let path = format!("/v1/workspaces/{}/members/{adam}", l.c.s.ws_a);
    assert!(l.c.delete(&l.alice, &path).await.status().is_success());
    assert_eq!(gone().await, Some(adam));
    // As when they get their account back.
    sqlx::query("DELETE FROM bot_tokens WHERE installation_id = $1")
        .bind(bot.installation.as_uuid())
        .execute(&l.c.pool)
        .await
        .unwrap();
    assert_eq!(gone().await, None);
}

/// Who is kept out of a room or banned is for those who may see both. Somebody else who manages
/// apps is told only that the bot can't play, as when its roles keep it from that: a word for bans
/// alone would tell of them.
#[sqlx::test]
async fn the_list_tells_of_a_ban_only_who_may_see_bans(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let (c, ws, bob) = (&l.c, l.c.s.ws_a, l.c.s.bob);
    let (adam, admin) = c.joined("adam", ws, "admin").await;
    let radio = c.bot_app(&admin, "com.example.radio", SPEAK, "").await;
    let radio: Bot = radio.into();
    let studio = c.room(&l.alice, ws, "studio", "public").await;
    let den = c.room(&l.alice, ws, "den", "private").await;
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(den.as_uuid())
        .bind(bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let list = async |who: &str, bot: &Bot| {
        let path = format!("/v1/installations/{}/voice-rooms", bot.installation);
        let r = c.get(who, &path).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<AppVoiceRoomsResponse>().await.unwrap()
    };
    let rooms = |said: &AppVoiceRoomsResponse| -> Vec<_> {
        let each = said.rooms.iter();
        each.map(|r| (r.channel_id, r.bot_can_enter, r.why_not))
            .collect()
    };
    let gone = |said: &AppVoiceRoomsResponse| said.token_holder_gone.as_ref().map(|who| who.id);

    let apps = c.role(&l.alice, "Apps", &[Switch::ManageApps]).await;
    assert!(c.give(&l.alice, bob, apps).await.is_success());
    for room in [studio, den] {
        l.keep_out(room, l.bot.id).await;
    }
    // Adam made the app; eve, who then leaves, its token, which a ban of adam doesn't end.
    let (eve, hers) = c.joined("eve", ws, "admin").await;
    let r = c.act(&hers, radio.installation, "token").await;
    assert_eq!(r.status(), StatusCode::OK);
    let path = format!("/v1/workspaces/{ws}/members/{eve}");
    assert!(c.delete(&l.alice, &path).await.status().is_success());
    let ban = format!("/v1/workspaces/{ws}/bans/{adam}");
    let body = json!({ "reason": "" });
    let r = c.ask(&l.alice, Method::PUT, &ban, &body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let hall = c.room(&l.alice, ws, "hall", "public").await;
    let dj = c.role(&l.alice, "DJ", &[]).await;
    l.open(hall, only(ChannelUse::Speak, &[dj])).await;

    // The room it isn't in is still that; of the others it's only said that it can't.
    let private = (den, false, Some(CantPlay::Private));
    let unsaid = |room| (room, false, None);
    let music = [private, unsaid(hall), (l.room, true, None), unsaid(studio)];
    let radios = [private, unsaid(hall), unsaid(l.room), unsaid(studio)];
    let extra = [Switch::KeepOut, Switch::RemovePeople];
    for more in [None, Some(extra[0]), Some(extra[1])] {
        let on: Vec<Switch> = [Switch::ManageApps].into_iter().chain(more).collect();
        let change = json!({ "switches": on });
        assert!(c.edit_role(&l.alice, apps, change).await.is_success());
        assert_eq!(rooms(&list(&l.bob, &l.bot).await), music, "{more:?}");
        let said = list(&l.bob, &radio).await;
        assert_eq!(rooms(&said), radios, "{more:?}");
        assert_eq!(gone(&said), None, "beside those rooms that says who");
    }
    // Saying yes is answered as for any room.
    for room in [studio, l.room, den] {
        let r = l.set(Method::PUT, &l.bob, &radio, room).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    // Who may see both is told.
    let on = [Switch::ManageApps, Switch::KeepOut, Switch::RemovePeople];
    let change = json!({ "switches": on });
    assert!(c.edit_role(&l.alice, apps, change).await.is_success());
    for who in [&l.alice, &l.bob] {
        let said = list(who, &radio).await;
        let kept_out = |room| (room, false, Some(CantPlay::KeptOut));
        assert_eq!(rooms(&said), [den, hall, l.room, studio].map(kept_out));
        assert_eq!(gone(&said), Some(eve));
        let said = rooms(&list(who, &l.bot).await);
        assert_eq!(said[1], (hall, false, Some(CantPlay::Role)));
    }

    // A lockdown everybody hears of, so it's named to anybody, whatever else there is.
    let change = json!({ "switches": [Switch::ManageApps] });
    assert!(c.edit_role(&l.alice, apps, change).await.is_success());
    assert!(c.lock_down(&l.alice, ws).await.status().is_success());
    let held = |room| (room, false, Some(CantPlay::Lockdown));
    let said = rooms(&list(&l.bob, &radio).await);
    assert_eq!(said, [private, held(hall), held(l.room), held(studio)]);
}

/// A version that wants more has to be approved, and the yes in a room comes after that.
#[sqlx::test]
async fn an_app_that_gets_the_scope_later_may_then_be_allowed(pool: PgPool) {
    let l = Lounge::new(pool).await;
    let id = "com.example.later";
    let app = l.c.bot_app(&l.alice, id, &["messages:read"], "").await;
    let app_id = app.installation.app_id;
    let bot: Bot = app.into();
    let scopes = ["messages:read", "voice:speak"];
    let next = manifest_for(id, "2.0.0", &scopes, "");
    assert_eq!(l.c.upload(&l.alice, app_id, &next).await.status(), 200);
    let r = l.play_as(&bot, l.room, json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    let r =
        l.c.approve(&l.alice, bot.installation, "2.0.0", &scopes)
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = l.play_as(&bot, l.room, json!({})).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    l.allow(&bot, l.room).await;
    l.plays_as(&bot, l.room).await;
}
