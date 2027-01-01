//! Calls outlive a restart of the server (`voice.reclaim.v1`, ADR-0013). The media server
//! goes on while this one is away; back, it lets those still in a room take their seats
//! back for a moment, checks afresh whether they may be there and what they may send, and
//! takes out whoever hasn't. The media server is a fake that keeps its rooms through the
//! restart (`support/media.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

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

use media::{ALL, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use voice::state_where;
use yapp_domain::{ChannelId, ChannelUse, SoundId, Switch, UserId};
use yapp_protocol::direct_calls::DirectOffer;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{CallRecordDto, JoinVoiceResponse, MediaGrantDto, OpenDirectResponse};
use yapp_protocol::rooms::StartRoomResponse;
use yapp_protocol::share::{MediaSource, ShareDto, ShareKind};
use yapp_protocol::terminal::TerminalShareDto;
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::media::{Suspects, reconcile};
use yapp_server::testing::add_member;

/// Rooms aren't checked against the seats, but for what the restart itself does.
const NEVER: Duration = Duration::from_secs(3600);
/// Time enough to take a seat back on a slow machine.
const LONG: Duration = Duration::from_secs(60);
/// The same, where what comes after is looked at too.
const SHORT: Duration = Duration::from_secs(8);
const APP: &[&str] = &[
    "resume.v1",
    "voice.v1",
    "calls.v1",
    "moderation.v1",
    "voice.host.v1",
    "voice.reclaim.v1",
    "terminal.v1",
    "voice.aside.v1",
];
/// An app from before sounds without a picture.
const BEFORE_SOUNDS: &str = "resume.v1,voice.v1,voice.host.v1,voice.reclaim.v1";

/// Alice (the owner of workspace A) and bob, and a server that can restart under them.
struct Night {
    c: Ctx,
    media: Arc<FakeMedia>,
    alice: String,
    bob: String,
}

impl Night {
    async fn new(pool: PgPool) -> Night {
        let media = FakeMedia::new();
        let c = Ctx::with_config(pool, media.config(NEVER)).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        Night {
            c,
            media,
            alice,
            bob,
        }
    }

    async fn room(&self, kind: &str) -> ChannelId {
        self.c
            .room(&self.alice, self.c.s.ws_a, "lounge", kind)
            .await
    }

    async fn room_named(&self, name: &str) -> ChannelId {
        let c = &self.c;
        c.room(&self.alice, c.s.ws_a, name, "public").await
    }

    /// `token`'s app connects, and sits in `room` with its call up.
    async fn sits(&self, token: &str, room: ChannelId) -> (Ws, MediaGrantDto) {
        let ws = self.c.gateway_with(token, APP).await;
        let pass = self.c.sit(token, room).await.media.expect("a pass");
        assert!(self.media.enter(&pass));
        (ws, pass)
    }

    /// The server stops, `meanwhile` happens to the database, and a new one starts, which
    /// lets seats be taken back for `moment`.
    async fn restarts(self, moment: Duration, meanwhile: &[&str]) -> Night {
        let config = Config {
            voice_reclaim: moment,
            ..self.media.config(NEVER)
        };
        self.restarts_as(config, meanwhile).await
    }

    /// [`Self::restarts`], with the new one set up as `config` says.
    async fn restarts_as(self, config: Config, meanwhile: &[&str]) -> Night {
        let Ctx { srv, http, s, pool } = self.c;
        srv.shutdown().await.unwrap();
        for sql in meanwhile {
            sqlx::raw_sql(sqlx::AssertSqlSafe(
                sql.replace(":bob", &format!("'{}'", s.bob)),
            ))
            .execute(&pool)
            .await
            .unwrap();
        }
        let state = AppState::with_config(pool.clone(), config);
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let c = Ctx { srv, http, s, pool };
        Night { c, ..self }
    }

    async fn reclaim(&self, token: &str, room: ChannelId, sound: Value) -> Response {
        let path = format!("/v1/channels/{room}/voice/reclaim");
        self.c.ask(token, Method::PUT, &path, &sound).await
    }

    /// `token`'s app comes back and asks for its seat in `room`, unmuted.
    async fn comes_back(&self, token: &str, room: ChannelId) -> (Ws, StatusCode) {
        let ws = self.c.gateway_with(token, APP).await;
        let asked = self.reclaim(token, room, json!({})).await;
        (ws, asked.status())
    }

    async fn hangs_up(&self, token: &str) {
        let path = "/v1/voice";
        self.c.ask(token, Method::DELETE, path, &json!({})).await;
    }

    fn bob_may_send(&self, room: ChannelId) -> Option<Vec<MediaSource>> {
        self.media.may_send(self.c.s.bob, room)
    }

    fn seat_of(&self, user: UserId) -> Option<ChannelId> {
        self.c.srv.state().hub.voice_channel_of(user)
    }
}

/// Whether `check` comes true within some twenty seconds: what is looked at every few
/// seconds, and well before a moment of [`LONG`] is over.
async fn before_long(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..2 {
        if eventually(&mut check).await {
            return true;
        }
    }
    false
}

async fn run_of(c: &Ctx, token: &str, features: &[&str]) -> Option<String> {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = json!({"t": "hello", "d": {"protocol": 1, "token": token, "features": features}});
    ws.send(Message::text(hello.to_string())).await.unwrap();
    while let Some(Ok(frame)) = ws.next().await {
        if let Message::Text(t) = frame
            && let Ok(Some(ServerFrame::Ready(ready))) = ServerFrame::decode(&t)
        {
            return ready.run;
        }
    }
    panic!("no ready");
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_still_in_the_call_takes_their_seat_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let before = run_of(&night.c, &night.alice, APP).await.expect("named");
    let night = night.restarts(LONG, &[]).await;

    let after = run_of(&night.c, &night.alice, APP).await.expect("named");
    assert_ne!(before, after, "an app sees that it restarted");
    let old_app = run_of(&night.c, &night.alice, &["resume.v1", "voice.v1"]).await;
    assert_eq!(old_app, None, "only those that asked are told");
    let bob = night.c.s.bob;
    assert_eq!(night.seat_of(bob), None, "seats aren't kept");
    assert_eq!(
        night.bob_may_send(room).as_deref(),
        Some(&ALL[..]),
        "let be"
    );

    let mut alice_ws = night.c.gateway_with(&night.alice, APP).await;
    let _bob_ws = night.c.gateway_with(&night.bob, APP).await;
    // As he was: muted.
    let muted = json!({ "self_mute": true, "self_deaf": false });
    for again in ["the first time", "again, as the answer got lost"] {
        let back = night.reclaim(&night.bob, room, muted.clone()).await;
        assert_eq!(back.status(), StatusCode::OK, "{again}");
        let back: JoinVoiceResponse = back.json().await.unwrap();
        assert_eq!(back.states.len(), 1);
        assert!(back.states[0].self_mute && !back.states[0].self_deaf);
        assert!(back.media.is_none(), "he's in the room already");
    }
    assert_eq!(night.seat_of(bob), Some(room));
    state_where(&mut alice_ws, bob, "bob back, muted", |s| s.self_mute).await;
    let left_alone = night.media.asked_about(bob, room);
    assert!(left_alone.is_empty(), "no gap: {left_alone:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_hasnt_said_so_when_the_moment_is_over_is_taken_out(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let night = night.restarts(Duration::from_secs(3), &[]).await;
    // Bob's app is an older one: it hears it has no seat, and never asks.
    let (_alice_ws, back) = night.comes_back(&night.alice, room).await;
    assert_eq!(back, StatusCode::OK);

    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    let alice = night.media.may_send(night.c.s.alice, room);
    assert_eq!(alice.as_deref(), Some(&ALL[..]), "she stays");
    let (_bob_ws, late) = night.comes_back(&night.bob, room).await;
    assert_eq!(late, StatusCode::NOT_FOUND);
    assert_eq!(night.seat_of(night.c.s.bob), None);
}

/// Someone who may not be there any more: out at once, without waiting for the moment to
/// end, and not let back.
#[sqlx::test(migrations = "./migrations")]
async fn losing_the_room_during_the_restart_ends_it(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("private").await;
    let adds = "INSERT INTO channel_members (channel_id, user_id) SELECT id, :bob FROM channels \
                WHERE kind = 'private'";
    let adds = adds.replace(":bob", &format!("'{}'", night.c.s.bob));
    sqlx::raw_sql(sqlx::AssertSqlSafe(adds))
        .execute(&night.c.pool)
        .await
        .unwrap();
    let _bob = night.sits(&night.bob, room).await;

    let gone = "DELETE FROM channel_members WHERE user_id = :bob";
    let night = night.restarts(LONG, &[gone]).await;
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::NOT_FOUND);
    assert_eq!(night.seat_of(night.c.s.bob), None);
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
}

/// Kept out of this one room, still a member of everything else.
#[sqlx::test(migrations = "./migrations")]
async fn someone_kept_out_of_the_room_during_the_restart_is_out(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let ban = "INSERT INTO channel_bans (channel_id, user_id) \
               SELECT id, :bob FROM channels WHERE medium = 'voice'";
    let night = night.restarts(LONG, &[ban]).await;
    let (_bob_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::NOT_FOUND, "for good");
    assert_eq!(night.seat_of(night.c.s.bob), None);
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    let (_alice_ws, back) = night.comes_back(&night.alice, room).await;
    assert_eq!(back, StatusCode::OK, "the others go on");
}

/// A room only a role may join: with the role gone he's out at once, and not let back.
#[sqlx::test(migrations = "./migrations")]
async fn losing_the_role_that_let_him_in_ends_it(pool: PgPool) {
    let night = Night::new(pool).await;
    let (c, bob) = (&night.c, night.c.s.bob);
    let raider = c.role(&night.alice, "Raider", &[]).await;
    let given = c.give(&night.alice, bob, raider).await;
    assert_eq!(given, StatusCode::NO_CONTENT);
    let room = night.room("public").await;
    let only = json!([{ "what": ChannelUse::Join, "roles": [raider] }]);
    let wanted = json!({ "from": 1, "everyone": true, "limits": only });
    let path = format!("/v1/channels/{room}/access");
    let set = c.ask(&night.alice, Method::PUT, &path, &wanted).await;
    assert_eq!(set.status(), StatusCode::OK);
    let _bob = night.sits(&night.bob, room).await;

    let night = night.restarts(LONG, &[]).await;
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK, "with the role");

    let taken = "DELETE FROM member_roles WHERE user_id = :bob";
    let night = night.restarts(LONG, &[taken]).await;
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::NOT_FOUND);
    assert_eq!(night.seat_of(bob), None);
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
}

/// Signed out, a device takes no seat back, and its call ends with the moment.
#[sqlx::test(migrations = "./migrations")]
async fn a_device_signed_out_meanwhile_isnt_let_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let signed_out = "UPDATE sessions SET revoked_at = now() WHERE user_id = :bob";
    let night = night.restarts(SHORT, &[signed_out]).await;
    let asked = night.reclaim(&night.bob, room, json!({})).await;
    assert_eq!(asked.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(night.seat_of(night.c.s.bob), None);
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
}

/// He signs his laptop out from his phone before the laptop has its seat back: the media
/// server knows him and not his devices, so whoever is in the room for him goes.
#[sqlx::test(migrations = "./migrations")]
async fn signing_a_device_out_before_its_back_ends_the_call(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _laptop = night.sits(&night.bob, room).await;
    let phone = night.c.login("bob").await;
    let night = night.restarts(LONG, &[]).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(night.bob_may_send(room).is_some(), "waited for");

    let others = night.c.get(&phone, "/v1/sessions").await;
    let others: Value = others.json().await.unwrap();
    let mut others = others["sessions"].as_array().unwrap().iter();
    let laptop = others.find(|s| s["current"] == false).unwrap()["id"].clone();
    let path = format!("/v1/sessions/{}", laptop.as_str().unwrap());
    let out = night.c.ask(&phone, Method::DELETE, &path, &json!({})).await;
    assert!(out.status().is_success(), "{}", out.status());
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    assert_eq!(night.seat_of(night.c.s.bob), None);
}

/// Signed out everywhere while the server was away: no device of his can come back.
#[sqlx::test(migrations = "./migrations")]
async fn someone_with_no_device_left_is_out_before_the_moment_ends(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _alice = night.sits(&night.alice, room).await;
    let _bob = night.sits(&night.bob, room).await;
    let signed_out = "UPDATE sessions SET revoked_at = now() WHERE user_id = :bob";
    let night = night.restarts(LONG, &[signed_out]).await;
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    let alice = night.media.may_send(night.c.s.alice, room);
    assert!(alice.is_some(), "she is still waited for");
}

/// The server restarts twice in a row: those waited for by the first are waited for by the
/// second, and nobody is taken out as the first one stops.
#[sqlx::test(migrations = "./migrations")]
async fn stopping_before_everyone_is_back_takes_nobody_out(pool: PgPool) {
    let mut night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    for restart in 1..=3 {
        night = night.restarts(LONG, &[]).await;
        // What the one that stopped left running has had time to do harm.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(night.bob_may_send(room).is_some(), "restart {restart}");
    }
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
}

/// The media server is slow, bob's app stops waiting for his seat, and he leaves: the seat
/// that was asked for first isn't given to him after that.
#[sqlx::test(migrations = "./migrations")]
async fn leaving_stands_when_the_seat_asked_back_comes_after_it(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    night.media.look.hold_next();
    let asks = night.reclaim(&night.bob, room, json!({}));
    let meanwhile = async {
        night.media.look.reached().await;
        night.hangs_up(&night.bob).await;
        night.media.look.let_go();
    };
    let (back, ()) = tokio::join!(asks, meanwhile);
    assert_eq!(back.status(), StatusCode::NOT_FOUND);
    assert_eq!(night.seat_of(night.c.s.bob), None);
}

/// It asked again meanwhile, and that one was answered first: the older one neither unmutes
/// him nor brings back a seat that ended since.
#[sqlx::test(migrations = "./migrations")]
async fn asking_for_a_seat_twice_leaves_it_to_the_later_one(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let mut night = night;
    for leaves in [false, true] {
        night = night.restarts(LONG, &[]).await;
        let bob = night.c.s.bob;
        let _ws = night.c.gateway_with(&night.bob, APP).await;
        night.media.look.hold_next();
        let older = night.reclaim(&night.bob, room, json!({}));
        let meanwhile = async {
            night.media.look.reached().await;
            let muted = json!({ "self_mute": true });
            let back = night.reclaim(&night.bob, room, muted).await;
            assert_eq!(back.status(), StatusCode::OK);
            if leaves {
                night.hangs_up(&night.bob).await;
            }
            night.media.look.let_go();
        };
        let (older, ()) = tokio::join!(older, meanwhile);
        assert_eq!(older.status(), StatusCode::NOT_FOUND, "leaves: {leaves}");
        let seat = night.c.seat(room, bob);
        assert_eq!(seat.map(|s| s.self_mute), (!leaves).then_some(true));
    }
}

/// Still without his seat, bob may send data, and is told not to. Before that arrives he's
/// back and timed out: what was found out about him before doesn't undo it.
#[sqlx::test(migrations = "./migrations")]
async fn what_was_looked_up_before_the_seat_undoes_nothing_after(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[]).await;
    let bob = night.c.s.bob;
    night.media.change.hold_next();
    night.media.let_send_data(bob, room);
    night.media.change.reached().await;

    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
    let timed_out = night.c.time_out(&night.alice, night.c.s.ws_a, bob, 5).await;
    assert!(timed_out.is_success(), "{timed_out}");
    let silent = || night.bob_may_send(room).is_some_and(|may| may.is_empty());
    assert!(eventually(silent).await);

    let told = night.media.asked_about(bob, room).len();
    night.media.change.let_go();
    assert!(eventually(|| night.media.asked_about(bob, room).len() > told).await);
    assert!(eventually(silent).await, "{:?}", night.bob_may_send(room));
}

/// Losing this role closes no room: the seat comes back. But what the role spared bob holds
/// now, before he's back and after.
#[sqlx::test(migrations = "./migrations")]
async fn losing_the_role_that_spared_him_a_lockdown_quiets_him_through_the_restart(pool: PgPool) {
    let night = Night::new(pool).await;
    let (c, bob) = (&night.c, night.c.s.bob);
    let steward = c.role(&night.alice, "Steward", &[Switch::SlowDown]).await;
    let given = c.give(&night.alice, bob, steward).await;
    assert_eq!(given, StatusCode::NO_CONTENT);
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let locked = c.lock_down(&night.alice, c.s.ws_a).await;
    assert!(locked.status().is_success());

    let night = night.restarts(LONG, &[]).await;
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
    assert!(!night.c.seat(room, bob).unwrap().self_mute, "still spared");
    assert_eq!(night.bob_may_send(room).as_deref(), Some(&ALL[..]));

    let taken = "DELETE FROM member_roles WHERE user_id = :bob";
    let night = night.restarts(LONG, &[taken]).await;
    let silent = || night.bob_may_send(room).is_some_and(|may| may.is_empty());
    assert!(before_long(silent).await, "before he's back");
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
    assert!(night.c.seat(room, bob).unwrap().self_mute);
    assert!(silent());
}

/// A terminal isn't shared across a restart: who may see it was known only to the server.
/// Bob may send none of it any more, back in his seat or not, and shares it again if he
/// wants to.
#[sqlx::test(migrations = "./migrations")]
async fn a_shared_terminal_ends_with_the_restart(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let (alice, bob) = (night.c.s.alice, night.c.s.bob);
    let none = json!({});
    let share = async |night: &Night| -> TerminalShareDto {
        let path = "/v1/voice/terminal";
        let r = night.c.ask(&night.bob, Method::PUT, path, &none).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    };
    let watch = async |night: &Night| {
        let path = format!("/v1/voice/terminal/{bob}/watch");
        let r = night.c.ask(&night.alice, Method::PUT, &path, &none).await;
        r.status()
    };
    let sends_data = |night: &Night| night.media.may_send_data(bob, room);
    let before = share(&night).await;
    assert_eq!(watch(&night).await, StatusCode::NO_CONTENT);
    assert_eq!(sends_data(&night), Some(true));

    let night = night.restarts(LONG, &[]).await;
    assert_eq!(sends_data(&night), Some(false), "it was over as it stopped");
    let (_alice_ws, back) = night.comes_back(&night.alice, room).await;
    assert_eq!(back, StatusCode::OK);

    // A server that crashed told nobody: it's taken back before he's back,
    night.media.let_send_data(bob, room);
    let taken_back = before_long(|| sends_data(&night) == Some(false)).await;
    assert!(taken_back, "before he's back");
    // or as he comes back, whichever is first.
    night.media.let_send_data(bob, room);
    let (_bob_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
    assert!(eventually(|| sends_data(&night) == Some(false)).await);
    assert_eq!(night.c.seat(room, bob).unwrap().terminal, None);
    assert_eq!(watch(&night).await, StatusCode::NOT_FOUND);
    let path = format!("/v1/voice/terminal/shares/{}", before.id);
    let go_on = night.c.ask(&night.bob, Method::PUT, &path, &none).await;
    assert_eq!(go_on.status(), StatusCode::NOT_FOUND, "the old one is over");

    assert_ne!(share(&night).await.id, before.id);
    assert_eq!(sends_data(&night), Some(true));
    assert_eq!(watch(&night).await, StatusCode::NO_CONTENT);
    assert!(night.c.seat(room, alice).is_some());
}

/// Who may hear it was on the seat, so it's chosen anew. The track itself may still be up:
/// that takes nobody out of a call that goes on, until they've had time to see to it.
#[sqlx::test(migrations = "./migrations")]
async fn talking_aside_ends_with_the_restart_and_ends_no_call(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let (alice, bob) = (night.c.s.alice, night.c.s.bob);
    let choose = async |night: &Night| {
        let (path, to) = ("/v1/voice/aside", json!({ "to": [alice] }));
        let r = night.c.ask(&night.bob, Method::PUT, path, &to).await;
        r.status()
    };
    assert_eq!(choose(&night).await, StatusCode::NO_CONTENT);
    let both = [MediaSource::Microphone; 2];
    night.media.publishes(bob, room, &both);

    let night = night.restarts(LONG, &[]).await;
    let _alice = night.comes_back(&night.alice, room).await;
    // Longer than it takes to look at who is still in a room.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(night.bob_may_send(room).is_some(), "he isn't back yet");
    let (_bob_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::OK);
    assert_eq!(night.c.seat(room, bob).unwrap().aside, None);
    let mut suspects = Suspects::default();
    let hub = &night.c.srv.state().hub;
    let check = async |suspects: &mut Suspects| {
        reconcile(night.media.as_ref(), hub, suspects)
            .await
            .unwrap();
        night.bob_may_send(room).is_some()
    };
    assert!(check(&mut suspects).await, "time to choose again");
    assert_eq!(choose(&night).await, StatusCode::NO_CONTENT);
    assert!(check(&mut suspects).await && check(&mut suspects).await);
}

/// A room nobody has been in for a while ends, but not while those who were in it may be
/// on their way back, however short that while is.
#[sqlx::test(migrations = "./migrations")]
async fn a_temporary_room_waits_for_those_coming_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let start = async |token: &str| {
        let path = format!("/v1/workspaces/{}/rooms", night.c.s.ws_a);
        let public = json!({ "private": false });
        let r = night.c.ask(token, Method::POST, &path, &public).await;
        let started: StartRoomResponse = r.json().await.unwrap();
        started.channel.id
    };
    let (his, hers) = (start(&night.bob).await, start(&night.alice).await);
    let _in_them = (
        night.sits(&night.bob, his).await,
        night.sits(&night.alice, hers).await,
    );
    let soon = Duration::from_millis(100);
    let config = Config {
        voice_reclaim: Duration::from_secs(6),
        room_empty_for: soon,
        rooms_every: soon / 5,
        ..night.media.config(NEVER)
    };
    let night = night.restarts_as(config, &[]).await;
    let open = async || -> Vec<uuid::Uuid> {
        let open = sqlx::query_scalar("SELECT channel_id FROM temporary_rooms");
        open.fetch_all(&night.c.pool).await.unwrap()
    };
    tokio::time::sleep(soon * 10).await;
    assert_eq!(open().await.len(), 2, "both may be on their way");
    let (_bob_ws, back) = night.comes_back(&night.bob, his).await;
    assert_eq!(back, StatusCode::OK);

    // Alice doesn't come back: hers ends once the moment is over, and his goes on.
    let give_up = tokio::time::Instant::now() + LONG;
    while open().await.len() > 1 && tokio::time::Instant::now() < give_up {
        tokio::time::sleep(soon).await;
    }
    tokio::time::sleep(soon * 5).await;
    assert_eq!(open().await, [his.as_uuid()]);
    assert_eq!(night.seat_of(night.c.s.bob), Some(his));
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_banned_in_that_moment_is_out_before_it_ends(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[]).await;
    assert!(night.bob_may_send(room).is_some());

    let (ws, bob) = (night.c.s.ws_a, night.c.s.bob);
    let path = format!("/v1/workspaces/{ws}/bans/{bob}");
    let none = json!({});
    let banned = night.c.ask(&night.alice, Method::PUT, &path, &none).await;
    assert!(banned.status().is_success(), "{}", banned.status());
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::NOT_FOUND);
}

const TIMED_OUT: &str = "INSERT INTO member_timeouts (workspace_id, user_id, until) \
    SELECT id, :bob, now() + interval '1 hour' FROM workspaces";
const MUTED: &str = "INSERT INTO voice_mutes (workspace_id, user_id, until) \
    SELECT id, :bob, now() + interval '1 hour' FROM workspaces";

/// A time-out and a mute for everyone are in the database: they hold for whoever takes
/// their seat back, whatever their app says, and for whoever hasn't yet.
#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_or_a_mute_holds_through_the_restart(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let (_ws, pass) = night.sits(&night.bob, room).await;

    let mut night = night.restarts(LONG, &[MUTED]).await;
    let bob = night.c.s.bob;
    let quiet = |may: Option<Vec<MediaSource>>| may.is_some_and(|m| !m.contains(&ALL[0]));
    assert!(
        before_long(|| quiet(night.bob_may_send(room))).await,
        "before he's back"
    );

    // Muted, he may still share and show his camera, without his voice or a share's sound.
    for (meanwhile, left) in [("SELECT 1", ALL.len() - 2), (TIMED_OUT, 0)] {
        night = night.restarts(LONG, &[meanwhile]).await;
        let mut alice_ws = night.c.gateway_with(&night.alice, APP).await;
        let (_ws, back) = night.comes_back(&night.bob, room).await;
        assert_eq!(back, StatusCode::OK);
        let seen = state_where(&mut alice_ws, bob, "bob", |_| true).await;
        assert!(seen.self_mute, "never shown unmuted");
        let held = eventually(|| night.bob_may_send(room).is_some_and(|m| m.len() == left)).await;
        assert!(held, "{:?}", night.bob_may_send(room));
        let unmute = json!({ "self_mute": false });
        let refused = night.c.sound(&night.bob, unmute).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    }
    // His pass from before says he may speak: coming back with it doesn't help him.
    night.media.leave(bob, room);
    assert!(night.media.enter(&pass));
    assert!(before_long(|| night.bob_may_send(room) != Some(ALL.to_vec())).await);
}

/// A sound goes from seat to seat: bob plays none before he's back in his, and a mute
/// from during the restart holds for sounds too.
#[sqlx::test(migrations = "./migrations")]
async fn sounds_wait_for_the_seat_and_go_by_its_rights(pool: PgPool) {
    let mut night = Night::new(pool).await;
    let room = night.room("public").await;
    let (_ws, _) = night.sits(&night.alice, room).await;
    let (_ws, _) = night.sits(&night.bob, room).await;
    let sound = SoundId::new();
    let a_sound = format!(
        "UPDATE workspaces SET soundboard = true WHERE id = '{ws}'; \
         INSERT INTO sounds (id, workspace_id, name, size, duration_ms) \
         VALUES ('{sound}', '{ws}', 'Blip', 1, 1)",
        ws = night.c.s.ws_a
    );
    let plays = async |night: &Night| {
        let body = json!({ "sound_id": sound });
        let path = "/v1/voice/sound";
        let r = night.c.ask(&night.bob, Method::POST, path, &body).await;
        r.status()
    };
    for (meanwhile, once_back) in [
        (a_sound.as_str(), StatusCode::NO_CONTENT),
        (MUTED, StatusCode::FORBIDDEN),
    ] {
        let config = Config {
            voice_reclaim: LONG,
            sounds_per_user: (1000, Duration::from_secs(10)),
            ..night.media.config(NEVER)
        };
        night = night.restarts_as(config, &[meanwhile]).await;
        assert_eq!(plays(&night).await, StatusCode::NOT_FOUND, "no seat yet");
        let (_ws, back) = night.comes_back(&night.bob, room).await;
        assert_eq!(back, StatusCode::OK);
        assert_eq!(plays(&night).await, once_back);
    }
}

/// He's muted, and sits down as if for the first time instead of asking for his seat back,
/// while his call from before is still up: its pass says he may speak, and ends all the same.
#[sqlx::test(migrations = "./migrations")]
async fn joining_afresh_keeps_no_pass_from_before_a_mute(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let (_ws, pass) = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[MUTED]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    night.c.sit(&night.bob, room).await;
    let muted = |may: Vec<MediaSource>| !may.contains(&MediaSource::Microphone);
    assert!(before_long(|| night.bob_may_send(room).is_some_and(muted)).await);

    // Straight away or a moment later: what he was held to comes first.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(night.bob_may_send(room).is_some_and(muted), "he listens on");
    assert!(night.media.enter(&pass));
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    assert!(!night.media.enter(&pass));
}

/// The end of a mute falls into the restart: the media server still holds bob to it, and
/// his app still says why he's muted. Back in his seat, both hear that he may speak.
#[sqlx::test(migrations = "./migrations")]
async fn a_mute_that_ends_around_the_restart_is_over(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[MUTED]).await;
    let held = |night: &Night| {
        night
            .bob_may_send(room)
            .is_some_and(|m| m.len() < ALL.len())
    };
    assert!(before_long(|| held(&night)).await);

    let night = night.restarts(LONG, &["DELETE FROM voice_mutes"]).await;
    let mut ws = night.c.gateway_with(&night.bob, APP).await;
    let muted = json!({ "self_mute": true });
    let back = night.reclaim(&night.bob, room, muted).await;
    assert_eq!(back.status(), StatusCode::OK);
    let told = next_matching(&mut ws, "his rights", |f| match f {
        ServerFrame::VoiceRights {
            sources, reason, ..
        } => Some((sources, reason)),
        _ => None,
    });
    assert_eq!(told.await, (ALL.to_vec(), None));
    assert!(eventually(|| !held(&night)).await, "and he's heard");
    let bob = night.c.s.bob;
    let state = night.c.srv.state().hub.voice_states(&[room])[0];
    assert!(state.user_id == bob && state.self_mute, "once he unmutes");
}

/// The database fails just after bob's rights were read: he's held to them, and keeps his
/// seat and his call.
#[sqlx::test(migrations = "./migrations")]
async fn a_failing_database_ends_no_call_that_comes_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[MUTED]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    // Between the two reads the media server is asked who is there.
    night.media.slow.store(1500, Ordering::SeqCst);
    let fails = async {
        assert!(eventually(|| night.media.looked_into(room)).await);
        sqlx::raw_sql("ALTER TABLE voice_mutes RENAME TO elsewhere")
            .execute(&night.c.pool)
            .await
            .unwrap();
    };
    let (back, ()) = tokio::join!(night.reclaim(&night.bob, room, json!({})), fails);
    assert_eq!(back.status(), StatusCode::OK);
    let back: JoinVoiceResponse = back.json().await.unwrap();
    assert!(back.states[0].self_mute, "no louder than was read");
    assert_eq!(night.seat_of(night.c.s.bob), Some(room));
    assert!(night.bob_may_send(room).is_some(), "still in the call");
}

/// The media server restarted too, and bob's app is back there a little later than it's
/// back here.
#[sqlx::test(migrations = "./migrations")]
async fn someone_not_back_in_the_room_yet_may_ask_again(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let (_ws, pass) = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[]).await;
    night.media.leave(night.c.s.bob, room);
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(night.seat_of(night.c.s.bob), None);
    assert!(night.media.enter(&pass));
    let back = night.reclaim(&night.bob, room, json!({})).await;
    assert_eq!(back.status(), StatusCode::OK);

    let night = night.restarts(Duration::ZERO, &[]).await;
    night.media.leave(night.c.s.bob, room);
    let over = || async { night.comes_back(&night.bob, room).await.1 };
    let mut answer = over().await;
    for _ in 0..50 {
        if answer == StatusCode::NOT_FOUND {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        answer = over().await;
    }
    panic!("the moment is over, and still {answer}");
}

/// A track that isn't what it says it is: holding bob to his rights doesn't take it down.
#[sqlx::test(migrations = "./migrations")]
async fn someone_sending_what_nobody_may_is_taken_out(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let (alice, bob) = (night.c.s.alice, night.c.s.bob);
    (night.media).publishes(alice, room, &[MediaSource::Microphone]);
    (night.media).publishes(bob, room, &[MediaSource::Unknown]);
    let night = night.restarts(LONG, &[]).await;
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    assert!(night.media.may_send(alice, room).is_some(), "she stays");
}

/// Asking over and over is held up: each time, the media server is asked too.
#[sqlx::test(migrations = "./migrations")]
async fn asking_without_end_is_limited(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let night = night.restarts(LONG, &[]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    let mut answers = Vec::new();
    for _ in 0..61 {
        let asked = night.reclaim(&night.bob, room, json!({})).await;
        answers.push(asked.status());
    }
    let (first, last) = answers.split_at(60);
    // Far more than an app asks within the moment.
    assert!(first.iter().all(|s| *s == StatusCode::SERVICE_UNAVAILABLE));
    assert_eq!(last, [StatusCode::TOO_MANY_REQUESTS]);
}

/// A share that went on comes back as the same one, since when it began, so those watching
/// it still are; not for someone who may not share any more.
#[sqlx::test(migrations = "./migrations")]
async fn a_share_that_went_on_keeps_its_time(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let began = OffsetDateTime::now_utc() - Duration::from_secs(600);
    let sharing = ShareDto {
        kind: Some(ShareKind::Window),
        since: began,
        sound: true,
    };
    let night = night.restarts(LONG, &[]).await;
    let mut ws = night.c.gateway_with(&night.bob, APP).await;
    let back = night.reclaim(
        &night.bob,
        room,
        json!({ "sharing": sharing, "second_share": sharing }),
    );
    let back: JoinVoiceResponse = back.await.json().await.unwrap();
    assert_eq!(back.states[0].sharing, Some(sharing));
    let second = ShareDto {
        sound: false,
        ..sharing
    };
    let why = "the second never has sound";
    assert_eq!(back.states[0].second_share, Some(second), "{why}");
    // Never told without it: his app would say it again, as a new one.
    let first = state_where(&mut ws, night.c.s.bob, "his seat", |_| true).await;
    assert_eq!(first.sharing, Some(sharing));
    // Said again as any app sharing does, it stays that.
    assert_eq!(
        night.c.share(&night.bob).await.status(),
        StatusCode::NO_CONTENT
    );
    let now = night.c.srv.state().hub.voice_states(&[room]);
    assert_eq!(now[0].sharing.map(|s| s.since), Some(began));

    // A time ahead of the server's isn't taken, nor a share he may not have any more.
    let ahead = OffsetDateTime::now_utc() + Duration::from_secs(600);
    let sharing = {
        let share = json!({ "since": ahead.format(&Rfc3339).unwrap() });
        json!({ "sharing": share, "second_share": share })
    };
    let mut night = night;
    for (meanwhile, shares) in [("SELECT 1", true), (TIMED_OUT, false)] {
        night = night.restarts(LONG, &[meanwhile]).await;
        let _ws = night.c.gateway_with(&night.bob, APP).await;
        let back = night.reclaim(&night.bob, room, sharing.clone()).await;
        let back: JoinVoiceResponse = back.json().await.unwrap();
        let since = back.states[0].sharing.map(|s| s.since);
        assert_eq!(since.is_some(), shares);
        assert_eq!(back.states[0].second_share.is_some(), shares);
        assert!(
            since.is_none_or(|at| at <= OffsetDateTime::now_utc()),
            "{since:?}"
        );
    }
}

/// Whoever isn't in the room has nothing to take back: they were disconnected or moved
/// away before, or never there. Joining is for them, with a press.
#[sqlx::test(migrations = "./migrations")]
async fn only_someone_in_the_room_takes_a_seat_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _in_it = (
        night.sits(&night.alice, room).await,
        night.sits(&night.bob, room).await,
    );
    let path = format!("/v1/channels/{room}/voice/{}", night.c.s.bob);
    let none = json!({});
    let out = night
        .c
        .ask(&night.alice, Method::DELETE, &path, &none)
        .await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);

    let night = night.restarts(LONG, &[]).await;
    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::SERVICE_UNAVAILABLE, "he isn't there");
    assert_eq!(night.seat_of(night.c.s.bob), None);
    let (_ws, elsewhere) = night.comes_back(&night.alice, night.c.s.a_general).await;
    assert_eq!(elsewhere, StatusCode::NOT_FOUND, "a text channel");
    // An app that didn't name the feature is answered as on an unknown route.
    let old = night
        .c
        .put_json(
            &night.alice,
            &format!("/v1/channels/{room}/voice/reclaim"),
            &json!({}),
        )
        .await;
    assert_eq!(old.status(), StatusCode::NOT_FOUND);
    assert_eq!(night.seat_of(night.c.s.alice), None);
}

/// He sits down in another room as his call in the first goes on: nobody is in two at once,
/// not even until the moment is over.
#[sqlx::test(migrations = "./migrations")]
async fn sitting_down_elsewhere_ends_the_call_from_before(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let studio = night.room_named("studio").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &[]).await;
    assert!(night.bob_may_send(room).is_some(), "waited for");
    let _bob = night.sits(&night.bob, studio).await;
    assert!(before_long(|| night.bob_may_send(room).is_none()).await);
    assert!(night.bob_may_send(studio).is_some(), "where he sits");
}

/// A seat that ends while the server finishes its last requests still reaches the media
/// server: the person would otherwise take it back after the restart.
#[sqlx::test(migrations = "./migrations")]
async fn a_seat_ended_as_the_server_stops_is_followed(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let state = night.c.srv.state().clone();
    state.shutdown.cancel();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(state.hub.disconnect(night.c.s.bob, room, night.c.s.alice));
    let night = night.restarts(LONG, &[]).await;
    assert_eq!(night.bob_may_send(room), None, "out before it stopped");
}

#[sqlx::test(migrations = "./migrations")]
async fn sitting_down_with_another_device_meanwhile_stands(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _phone = night.sits(&night.bob, room).await;
    let laptop = night.c.login("bob").await;
    let night = night.restarts(LONG, &[]).await;
    let _laptop = night.sits(&laptop, room).await;

    let (_ws, back) = night.comes_back(&night.bob, room).await;
    assert_eq!(back, StatusCode::NOT_FOUND);
    let hub = &night.c.srv.state().hub;
    let (_, device) = hub.voice_seat_of(night.c.s.bob).unwrap();
    let passed = night.c.media_pass(&laptop).await;
    assert_eq!(
        passed.status(),
        StatusCode::OK,
        "still the laptop's: {device}"
    );
}

/// The calls in conversations, recorded so far.
async fn records(night: &Night) -> Vec<CallRecordDto> {
    let sql = "SELECT call FROM messages WHERE call IS NOT NULL ORDER BY seq";
    let rows: Vec<(sqlx::types::Json<CallRecordDto>,)> =
        sqlx::query_as(sql).fetch_all(&night.c.pool).await.unwrap();
    rows.into_iter().map(|(r,)| r.0).collect()
}

async fn comes_to_records(night: &Night, n: usize) -> Vec<CallRecordDto> {
    for _ in 0..1000 {
        let now = records(night).await;
        if now.len() >= n {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no {n} records in time");
}

async fn conversation(night: &Night) -> ChannelId {
    let body = json!({ "user_ids": [night.c.s.bob] });
    let r = night.c.post_json(&night.alice, "/v1/dms", &body).await;
    r.json::<OpenDirectResponse>().await.unwrap().direct.id
}

async fn rings(ws: &mut Ws) -> bool {
    let ring = next_matching(ws, "a ring", |f| match f {
        ServerFrame::CallRinging(_) => Some(true),
        _ => None,
    });
    tokio::time::timeout(Duration::from_secs(1), ring)
        .await
        .unwrap_or(false)
}

/// One call, one record, from when it really started; and nobody is rung again.
#[sqlx::test(migrations = "./migrations")]
async fn a_conversations_call_goes_on_as_the_same_call(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let night = night.restarts(SHORT, &[]).await;
    let restarted = OffsetDateTime::now_utc();
    assert!(records(&night).await.is_empty(), "it isn't over");

    let mut bob_ws = night.c.gateway_with(&night.bob, APP).await;
    let (_alice_ws, back) = night.comes_back(&night.alice, dm).await;
    assert_eq!(back, StatusCode::OK);
    assert!(!rings(&mut bob_ws).await);
    let back = night.reclaim(&night.bob, dm, json!({})).await;
    assert_eq!(back.status(), StatusCode::OK);

    for token in [&night.alice, &night.bob] {
        night.hangs_up(token).await;
    }
    let [record] = comes_to_records(&night, 1).await[..] else {
        panic!("one record");
    };
    assert!(!record.missed && record.started_at < restarted);
    assert!(record.ended_at >= restarted, "{record:?}");
    assert_eq!(kept(&night).await, 0);
}

/// The first of three to be back goes again before the others are: that ends nothing for
/// them, however they went.
#[sqlx::test(migrations = "./migrations")]
async fn the_first_one_back_who_goes_again_ends_nothing_for_the_others(pool: PgPool) {
    let mut night = Night::new(pool).await;
    add_member(&night.c.pool, night.c.s.ws_a, night.c.s.carol, "member").await;
    let carol = night.c.login("carol").await;
    let lounge = night.room("public").await;
    let body = json!({ "user_ids": [night.c.s.bob, night.c.s.carol] });
    let r = night.c.post_json(&night.alice, "/v1/dms", &body).await;
    let group = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    for hangs_up in [true, false] {
        let mut in_it = Vec::new();
        for token in [&night.alice, &night.bob, &carol] {
            in_it.push(night.sits(token, group).await);
        }
        night = night.restarts(LONG, &[]).await;
        let before = records(&night).await.len();
        let (_alice_ws, back) = night.comes_back(&night.alice, group).await;
        assert_eq!(back, StatusCode::OK);
        match hangs_up {
            true => night.hangs_up(&night.alice).await,
            false => drop(night.c.sit(&night.alice, lounge).await),
        }
        for token in [&night.bob, &carol] {
            let (_ws, back) = night.comes_back(token, group).await;
            assert_eq!(back, StatusCode::OK, "hung up: {hangs_up}");
        }
        assert!(night.c.srv.state().hub.call_going(group));
        assert_eq!(records(&night).await.len(), before, "it goes on");
    }
}

/// And if nobody else comes, it ended as that one went: not with the restart, nor when the
/// moment for coming back was over.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_only_one_came_back_to_ended_when_they_went(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let night = night.restarts(SHORT, &[]).await;
    let restarted = OffsetDateTime::now_utc();
    let (_ws, back) = night.comes_back(&night.alice, dm).await;
    assert_eq!(back, StatusCode::OK);
    night.hangs_up(&night.alice).await;
    let went = OffsetDateTime::now_utc();
    assert!(records(&night).await.is_empty(), "bob may still come");
    let [record] = comes_to_records(&night, 1).await[..] else {
        panic!("one record");
    };
    assert!(!record.missed);
    assert!(
        restarted <= record.ended_at && record.ended_at <= went,
        "{record:?}"
    );
    assert!(!night.c.srv.state().hub.call_going(dm));
    assert_eq!(kept(&night).await, 0);
}

/// A crash during the moment leaves what was kept: the next start takes it up again, and
/// records it once, as it was.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_a_crash_left_kept_is_recorded_as_it_was(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let left = "INSERT INTO calls_kept (channel_id, caller_id, started_at, stopped_at) \
                SELECT id, :bob, now() - interval '9 minutes', now() - interval '4 minutes' \
                FROM channels WHERE kind = 'direct'";
    let started = OffsetDateTime::now_utc();
    let night = night.restarts(SHORT, &[left]).await;
    assert!(night.c.srv.state().hub.call_going(dm), "taken up");
    let [record] = comes_to_records(&night, 1).await[..] else {
        panic!("one record");
    };
    assert!(!record.missed && record.ended_at < started - Duration::from_secs(180));
    assert_eq!(
        record.ended_at - record.started_at,
        Duration::from_secs(300)
    );
    assert_eq!(kept(&night).await, 0);
    let night = night.restarts(Duration::from_secs(1), &[]).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(records(&night).await.len(), 1, "once");
}

/// A backup from days ago says a call was kept: nobody is in that one any more, so it's
/// recorded, and isn't shown as going on meanwhile.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_kept_days_ago_is_recorded_at_once(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let left = "INSERT INTO calls_kept (channel_id, caller_id, started_at, stopped_at) \
                SELECT id, :bob, now() - interval '27 hours', now() - interval '25 hours' \
                FROM channels WHERE kind = 'direct'";
    let night = night.restarts(LONG, &[left]).await;
    assert!(!night.c.srv.state().hub.call_going(dm));
    let [record] = records(&night).await[..] else {
        panic!("one record");
    };
    assert!(!record.missed);
    assert_eq!(
        record.ended_at - record.started_at,
        Duration::from_secs(2 * 3600)
    );
    assert_eq!(kept(&night).await, 0);
}

/// A block that lands during the restart ends a one-to-one call, as it does at any time.
#[sqlx::test(migrations = "./migrations")]
async fn a_block_during_the_restart_ends_their_call(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let block = "INSERT INTO user_blocks (blocker_id, blocked_id) \
                 SELECT id, :bob FROM users WHERE username = 'alice'";
    let night = night.restarts(LONG, &[block]).await;
    for (token, user) in [(&night.bob, night.c.s.bob), (&night.alice, night.c.s.alice)] {
        let (_ws, back) = night.comes_back(token, dm).await;
        assert_eq!(back, StatusCode::NOT_FOUND);
        assert_eq!(night.seat_of(user), None);
        let out = || night.media.may_send(user, dm).is_none();
        assert!(before_long(out).await, "out of the room too");
    }
}

async fn kept(night: &Night) -> i64 {
    let count = sqlx::query_scalar("SELECT count(*) FROM calls_kept");
    count.fetch_one(&night.c.pool).await.unwrap()
}

/// Past the moment, the call no longer counts as having ended with the restart: a crash
/// later would otherwise record it with that length.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_that_goes_on_is_no_longer_kept(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let night = night.restarts(Duration::from_secs(3), &[]).await;
    assert_eq!(kept(&night).await, 1);
    let (_ws, back) = night.comes_back(&night.alice, dm).await;
    assert_eq!(back, StatusCode::OK);
    let mut left = 1;
    for _ in 0..100 {
        left = kept(&night).await;
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(left, 0);
    assert!(night.c.srv.state().hub.call_going(dm));
    assert!(records(&night).await.is_empty(), "it goes on");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_call_nobody_comes_back_to_ended_when_the_server_stopped(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let night = night.restarts(Duration::from_secs(1), &[]).await;
    let restarted = OffsetDateTime::now_utc();
    let [record] = comes_to_records(&night, 1).await[..] else {
        panic!("one record");
    };
    assert!(!record.missed && record.ended_at < restarted, "{record:?}");
    assert!(!night.c.srv.state().hub.call_going(dm));
}

/// Nobody had picked up: the ring is gone, so the call is over, and its caller isn't left
/// waiting in it.
#[sqlx::test(migrations = "./migrations")]
async fn a_call_still_ringing_ends_with_the_restart(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _alice = night.sits(&night.alice, dm).await;
    let night = night.restarts(LONG, &[]).await;
    assert!(comes_to_records(&night, 1).await[0].missed);
    let (_ws, back) = night.comes_back(&night.alice, dm).await;
    assert_eq!(back, StatusCode::NOT_FOUND);
}

/// Both hung up while the server was away, and one calls again: that's a new call.
#[sqlx::test(migrations = "./migrations")]
async fn calling_again_after_the_restart_rings(pool: PgPool) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    let _in_it = (
        night.sits(&night.alice, dm).await,
        night.sits(&night.bob, dm).await,
    );
    let night = night.restarts(LONG, &[]).await;
    for user in [night.c.s.alice, night.c.s.bob] {
        night.media.leave(user, dm);
    }
    let mut bob_ws = night.c.gateway_with(&night.bob, APP).await;
    let _alice = night.sits(&night.alice, dm).await;
    assert!(rings(&mut bob_ws).await);
    let first = comes_to_records(&night, 1).await;
    assert!(
        !first[0].missed,
        "the one from before is recorded as it was"
    );
}

/// What an app that speaks direct calls is on the gateway for: nothing it isn't told here
/// comes in between.
const DIRECT: &[&str] = &["resume.v1", "voice.v1", "calls.v1", "calls.direct.v1"];

/// alice and bob, who both wrote in their conversation and go direct in its call, just as the
/// server restarts and `meanwhile` happens.
async fn direct_through_a_restart(pool: PgPool, meanwhile: &[&str]) -> (Night, ChannelId) {
    let night = Night::new(pool).await;
    let dm = conversation(&night).await;
    night.c.said(&night.alice, dm, "hi bob").await;
    night.c.said(&night.bob, dm, "hi alice").await;
    sqlx::query("UPDATE users SET direct_connections = 'talk'")
        .execute(&night.c.pool)
        .await
        .unwrap();
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    let _bob_ws = night.c.gateway_with(&night.bob, DIRECT).await;
    for token in [&night.alice, &night.bob] {
        let pass = night.c.sit(token, dm).await.media.expect("a pass");
        assert!(night.media.enter(&pass));
    }
    assert_eq!(told_of_direct(&mut alice_ws).await, OFFERED);
    (night.restarts(LONG, meanwhile).await, dm)
}

const OFFERED: Option<DirectOffer> = Some(DirectOffer::Offered);

/// What a device hears of a direct connection within a second.
async fn told_of_direct(ws: &mut Ws) -> Option<DirectOffer> {
    let told = next_matching(ws, "a word on it", |f| match f {
        ServerFrame::CallDirect { direct, .. } => Some(direct),
        _ => None,
    });
    let second = Duration::from_secs(1);
    tokio::time::timeout(second, told).await.ok()
}

impl Night {
    /// `token`'s app, back in the call: what it's told of a direct connection.
    async fn back_in(&self, token: &str, dm: ChannelId) -> Option<DirectOffer> {
        let back = self.reclaim(token, dm, json!({})).await;
        assert_eq!(back.status(), StatusCode::OK);
        back.json::<JoinVoiceResponse>().await.unwrap().direct
    }

    async fn signals(&self, token: &str, dm: ChannelId) -> StatusCode {
        let path = format!("/v1/calls/{dm}/signal");
        let signal = json!({ "signal": "an address" });
        self.c
            .ask(token, Method::POST, &path, &signal)
            .await
            .status()
    }
}

/// The new server offered nobody anything: whoever is back first hears so, and passes
/// nothing on. It's offered once both have their seats.
#[sqlx::test(migrations = "./migrations")]
async fn two_who_were_direct_are_offered_it_anew_once_both_are_back(pool: PgPool) {
    let (night, dm) = direct_through_a_restart(pool, &[]).await;
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    let mut bob_ws = night.c.gateway_with(&night.bob, DIRECT).await;
    assert_eq!(night.back_in(&night.alice, dm).await, None);
    assert_eq!(told_of_direct(&mut alice_ws).await, None);
    let alone = night.signals(&night.alice, dm).await;
    assert_eq!(alone, StatusCode::NOT_FOUND, "bob has no seat yet");

    assert_eq!(night.back_in(&night.bob, dm).await, OFFERED);
    assert_eq!(told_of_direct(&mut alice_ws).await, OFFERED);
    assert_eq!(told_of_direct(&mut bob_ws).await, None, "in his answer");
    let both = night.signals(&night.alice, dm).await;
    assert_eq!(both, StatusCode::NO_CONTENT);
}

/// The rule is asked anew, whatever held before the restart.
#[sqlx::test(migrations = "./migrations")]
async fn who_chose_never_during_the_restart_is_back_but_not_direct(pool: PgPool) {
    let never = "UPDATE users SET direct_connections = 'never' WHERE id = :bob";
    let (night, dm) = direct_through_a_restart(pool, &[never]).await;
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    let _bob_ws = night.c.gateway_with(&night.bob, DIRECT).await;
    assert_eq!(night.back_in(&night.alice, dm).await, None);
    assert_eq!(night.back_in(&night.bob, dm).await, None);
    assert_eq!(told_of_direct(&mut alice_ws).await, None);
    for token in [&night.alice, &night.bob] {
        let refused = night.signals(token, dm).await;
        assert_eq!(refused, StatusCode::NOT_FOUND);
    }
}

/// The answer to asking was lost, so the app asks again: a new seat, as when joining again.
/// Without an offer this time, the other one hears that the one before is over.
#[sqlx::test(migrations = "./migrations")]
async fn asking_twice_leaves_nobody_with_an_offer_that_is_over(pool: PgPool) {
    let (night, dm) = direct_through_a_restart(pool, &[]).await;
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    let _bob_ws = night.c.gateway_with(&night.bob, DIRECT).await;
    night.back_in(&night.alice, dm).await;
    for _ in 0..2 {
        assert_eq!(night.back_in(&night.bob, dm).await, OFFERED);
        assert_eq!(told_of_direct(&mut alice_ws).await, OFFERED);
    }
    sqlx::query("UPDATE users SET direct_connections = 'never' WHERE id = $1")
        .bind(night.c.s.bob.as_uuid())
        .execute(&night.c.pool)
        .await
        .unwrap();
    assert_eq!(night.back_in(&night.bob, dm).await, None);
    let over = told_of_direct(&mut alice_ws).await;
    assert_eq!(over, Some(DirectOffer::Withdrawn));
}

/// Alice's connection drops between the two seats: she's offered it as she connects again,
/// and bob with her. Whoever may not hears nothing, however often they connect.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_had_no_connection_as_the_other_came_back_is_offered_it_then(pool: PgPool) {
    let (night, dm) = direct_through_a_restart(pool, &[]).await;
    let alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    let mut bob_ws = night.c.gateway_with(&night.bob, DIRECT).await;
    assert_eq!(night.back_in(&night.alice, dm).await, None);
    drop(alice_ws);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(night.back_in(&night.bob, dm).await, None);

    let choose = async |choice: &str| {
        sqlx::query("UPDATE users SET direct_connections = $1")
            .bind(choice)
            .execute(&night.c.pool)
            .await
            .unwrap();
    };
    choose("never").await;
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    assert_eq!(told_of_direct(&mut alice_ws).await, None);
    assert_eq!(told_of_direct(&mut bob_ws).await, None);
    drop(alice_ws);
    choose("talk").await;
    let mut alice_ws = night.c.gateway_with(&night.alice, DIRECT).await;
    assert_eq!(told_of_direct(&mut alice_ws).await, OFFERED);
    assert_eq!(told_of_direct(&mut bob_ws).await, OFFERED);
}

/// The program's sound someone shares goes on through the restart, as what it was; who
/// watched and listened says so again.
#[sqlx::test(migrations = "./migrations")]
async fn a_sound_that_went_on_keeps_its_name_and_its_time(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let began = OffsetDateTime::now_utc() - Duration::from_secs(600);
    let ahead = OffsetDateTime::now_utc() + Duration::from_secs(600);
    let mut night = night;
    let said = |from: &str, since: OffsetDateTime| json!({ "only_sound": { "from": from, "since": since.format(&Rfc3339).unwrap() } });
    for (meanwhile, sound, name) in [
        ("SELECT 1", said("Music", began), Some(Some("Music"))),
        ("SELECT 1", said("Mu\nsic", ahead), Some(None)),
        (MUTED, said("Music", began), Some(Some("Music"))),
        (TIMED_OUT, said("Music", began), None),
    ] {
        night = night.restarts(LONG, &[meanwhile]).await;
        let _ws = night.c.gateway_with(&night.bob, APP).await;
        let back = night.reclaim(&night.bob, room, sound).await;
        assert_eq!(back.status(), StatusCode::OK);
        let now = night.c.srv.state().hub.voice_company(room).sounds;
        let shared = now.first().map(|s| s.from.as_deref());
        assert_eq!(shared, name, "{meanwhile}");
        assert!(now.iter().all(|s| s.since <= OffsetDateTime::now_utc()));
        if name == Some(Some("Music")) {
            assert_eq!(now[0].since, began);
        }
    }
}

/// Listed for a sound, its person could never be shown it nor stop it.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_know_sounds_brings_none_back(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let night = night.restarts(LONG, &["SELECT 1"]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    let since = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let path = format!("/v1/channels/{room}/voice/reclaim");
    let r = (night.c.http.put(night.c.url(&path)))
        .bearer_auth(&night.bob)
        .header("yapp-features", BEFORE_SOUNDS)
        .json(&json!({ "only_sound": { "from": "Music", "since": since } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let now = night.c.srv.state().hub.voice_company(room);
    assert!(now.sounds.is_empty(), "{now:?}");
}

/// Whoever may only listen there now, by their roles, has no sound to come back with.
#[sqlx::test(migrations = "./migrations")]
async fn a_sound_doesnt_come_back_where_its_person_may_not_speak(pool: PgPool) {
    let night = Night::new(pool).await;
    let room = night.room("public").await;
    let _bob = night.sits(&night.bob, room).await;
    let path = format!("/v1/channels/{room}/access");
    let limits = json!([{ "what": "speak", "roles": [] }]);
    let nobody_speaks = json!({ "from": 1, "everyone": true, "limits": limits });
    let r = night
        .c
        .ask(&night.alice, Method::PUT, &path, &nobody_speaks);
    assert_eq!(r.await.status(), StatusCode::OK);
    let night = night.restarts(LONG, &["SELECT 1"]).await;
    let _ws = night.c.gateway_with(&night.bob, APP).await;
    let since = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let sound = json!({ "only_sound": { "from": "Music", "since": since } });
    let back = night.reclaim(&night.bob, room, sound).await;
    assert_eq!(back.status(), StatusCode::OK);
    let now = night.c.srv.state().hub.voice_company(room);
    assert!(now.sounds.is_empty(), "{now:?}");
}
