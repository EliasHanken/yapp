//! What someone may send in a call follows what they may do now (T66): timed out while
//! in it, or read-only in a lockdown, they stop being heard and seen at once, whatever
//! was already on, and may listen on. When it ends they may again, and nothing opens by
//! itself: they unmute. The media server is a fake that keeps to what it's told
//! (`support/media.rs`); `crates/media-livekit/tests/time_out.rs` asks a real one.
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

use media::{ALL, Asked, FakeMedia, SIGNED, eventually};
use reqwest::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use voice::{VOICE_APP, state_where};
use yapp_domain::{ChannelId, Switch, UserId};
use yapp_protocol::http::MediaGrantDto;
use yapp_protocol::share::MediaSource;
use yapp_server::app::Config;
use yapp_server::media::Occupant;

/// Rooms aren't checked against the seats during a test that doesn't wait for it.
const NEVER: Duration = Duration::from_secs(3600);
const OFTEN: Duration = Duration::from_millis(50);

/// Alice (the owner) and bob in a room of workspace A, both heard: bob shares a window
/// and has his camera on.
struct Call {
    c: Ctx,
    media: Arc<FakeMedia>,
    room: ChannelId,
    alice: String,
    bob: String,
    alice_ws: Ws,
    _bob_ws: Ws,
}

impl Call {
    async fn start(pool: PgPool, reconcile: Duration) -> Call {
        Call::with(pool, reconcile, NEVER).await
    }

    /// With the rooms checked every `reconcile`, and everyone's rights read again every
    /// `recheck`.
    async fn with(pool: PgPool, reconcile: Duration, recheck: Duration) -> Call {
        Call::set_up(pool, reconcile, |config| config.voice_recheck = recheck).await
    }

    /// With a server that looks at older passes only when the media server says something.
    async fn told_by_the_media_server(pool: PgPool, change: impl FnOnce(&mut Config)) -> Call {
        Call::set_up(pool, NEVER, |config| {
            config.voice_recheck = NEVER;
            config.older_passes_look = NEVER;
            change(config);
        })
        .await
    }

    async fn set_up(pool: PgPool, reconcile: Duration, change: impl FnOnce(&mut Config)) -> Call {
        let media = FakeMedia::new();
        let mut config = media.config(reconcile);
        change(&mut config);
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let room = c.room(&alice, c.s.ws_a, "lounge", "public").await;
        let alice_ws = c.gateway_with(&alice, VOICE_APP).await;
        let bob_ws = c.gateway_with(&bob, VOICE_APP).await;
        for token in [&alice, &bob] {
            let pass = c.sit(token, room).await.media.expect("a pass");
            assert!(media.enter(&pass));
        }
        assert_eq!(c.share(&bob).await.status(), StatusCode::NO_CONTENT);
        assert_eq!(c.camera_on(&bob).await.status(), StatusCode::NO_CONTENT);
        Call {
            c,
            media,
            room,
            alice,
            bob,
            alice_ws,
            _bob_ws: bob_ws,
        }
    }

    fn bob_id(&self) -> UserId {
        self.c.s.bob
    }

    /// A message to where the media server sends its own, `signed` so.
    async fn message(&self, signed: &str, body: String) -> StatusCode {
        let to = self.c.http.post(self.c.url("/v1/media/events"));
        let sent = to.header("authorization", signed).body(body).send();
        sent.await.unwrap().status()
    }

    /// The media server says that bob came into the room.
    async fn says_bob_came(&self) -> StatusCode {
        let body = format!("{} {}", self.room, self.bob_id());
        self.message(SIGNED, body).await
    }

    /// Bob is timed out, and has a pass from before it.
    async fn bob_with_an_older_pass(&self) -> MediaGrantDto {
        let kept = self.c.media_pass(&self.bob).await.json().await.unwrap();
        self.time_bob_out().await;
        assert!(self.bob_is_silenced().await);
        kept
    }

    async fn time_bob_out(&self) {
        let (c, ws) = (&self.c, self.c.s.ws_a);
        let done = c.time_out(&self.alice, ws, self.bob_id(), 60).await;
        assert_eq!(done, StatusCode::NO_CONTENT);
    }

    fn bob_is_muted(&self) -> bool {
        self.c.seat(self.room, self.bob_id()).unwrap().self_mute
    }

    async fn lift(&self) {
        let (c, ws) = (&self.c, self.c.s.ws_a);
        let done = c.lift_timeout(&self.alice, ws, self.bob_id()).await;
        assert_eq!(done, StatusCode::NO_CONTENT);
    }

    /// Alice publishes `rules`; none when empty.
    async fn set_rules(&self, rules: &str) {
        let path = format!("/v1/workspaces/{}/welcome", self.c.s.ws_a);
        let body = json!({ "description": "", "rules": rules });
        let saved = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    }

    /// What the media server lets bob publish.
    fn bob_may_send(&self) -> Option<Vec<MediaSource>> {
        self.media.may_send(self.bob_id(), self.room)
    }

    async fn bob_is_silenced(&self) -> bool {
        eventually(|| self.bob_may_send() == Some(Vec::new())).await
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_reaches_someone_already_in_the_call(pool: PgPool) {
    let mut call = Call::start(pool, NEVER).await;
    let bob = call.bob_id();
    state_where(&mut call.alice_ws, bob, "bob's camera", |s| s.camera).await;

    call.time_bob_out().await;

    // Everyone sees him muted, sharing nothing, with his camera off, and still there.
    let seen = state_where(&mut call.alice_ws, bob, "bob silenced", |s| !s.camera).await;
    assert!(seen.self_mute && seen.sharing.is_none(), "{seen:?}");
    assert_eq!(seen.channel_id, call.room);
    // And the media server takes nothing from him, whatever his app does.
    assert!(call.bob_is_silenced().await, "{:?}", call.bob_may_send());
    let kept_in = Asked::Restrict(Occupant::of(bob, call.room), Vec::new());
    assert_eq!(call.media.asked_about(bob, call.room), [kept_in]);
    let alice_may = call.media.may_send(call.c.s.alice, call.room);
    assert_eq!(alice_may.as_deref(), Some(&ALL[..]), "nobody else");

    // Unmuting is refused and says why; so are a new share and the camera.
    let unmute = json!({ "self_mute": false, "self_deaf": false });
    let refused = call.c.sound(&call.bob, unmute.clone()).await;
    assert_eq!(error_code(refused).await, "timed_out");
    assert_eq!(
        call.c.share(&call.bob).await.status(),
        StatusCode::FORBIDDEN
    );
    let camera = call.c.camera_on(&call.bob).await;
    assert_eq!(camera.status(), StatusCode::FORBIDDEN);
    // Going quieter always works, and hearing again too, without unmuting him.
    for deaf in [true, false] {
        let body = json!({ "self_mute": false, "self_deaf": deaf });
        let r = call.c.sound(&call.bob, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let seat = call.c.seat(call.room, bob).unwrap();
        assert_eq!((seat.self_mute, seat.self_deaf), (true, deaf));
    }
    // A pass he asks for now sends nothing.
    let pass = call.c.media_pass(&call.bob).await;
    let pass: yapp_protocol::http::MediaGrantDto = pass.json().await.unwrap();
    assert!(pass.sources.is_empty());
}

/// Only some roles may do it from now on (`channel.access.v1`): what's on ends, and the rest
/// goes on.
#[sqlx::test(migrations = "./migrations")]
async fn a_limit_ends_what_was_already_on(pool: PgPool) {
    let mut call = Call::start(pool, NEVER).await;
    let (bob, room) = (call.bob_id(), call.room);
    state_where(&mut call.alice_ws, bob, "bob's camera", |s| s.camera).await;
    let limited = async |from: i32, uses: &[&str]| {
        let limit = |what: &&str| json!({ "what": what, "roles": [] });
        let limits: Vec<_> = uses.iter().map(limit).collect();
        let body = json!({ "from": from, "everyone": true, "limits": limits });
        let path = format!("/v1/channels/{room}/access");
        let r = call.c.ask(&call.alice, Method::PUT, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    let kept_to =
        |sources: &[MediaSource]| Asked::Restrict(Occupant::of(bob, room), sources.into());

    limited(1, &["share"]).await;
    let sent = [MediaSource::Microphone, MediaSource::Camera];
    assert!(eventually(|| call.bob_may_send().as_deref() == Some(&sent[..])).await);
    let seat = call.c.seat(room, bob).unwrap();
    assert!(
        seat.sharing.is_none() && seat.camera && !seat.self_mute,
        "{seat:?}"
    );

    limited(2, &["share", "camera"]).await;
    let sent = &sent[..1];
    assert!(eventually(|| call.bob_may_send().as_deref() == Some(sent)).await);
    let seat = call.c.seat(room, bob).unwrap();
    assert!(!seat.camera && !seat.self_mute, "{seat:?}");

    limited(3, &["share", "camera", "speak"]).await;
    assert!(call.bob_is_silenced().await, "{:?}", call.bob_may_send());
    let asked = call.media.asked_about(bob, room);
    let each = [
        vec![MediaSource::Microphone, MediaSource::Camera],
        sent.to_vec(),
        vec![],
    ];
    assert_eq!(asked, each.map(|s| kept_to(&s)));
    // The others see each of it end, and that he stays.
    let seen = state_where(&mut call.alice_ws, bob, "bob only listening", |s| {
        s.self_mute
    })
    .await;
    assert!(seen.sharing.is_none() && !seen.camera, "{seen:?}");
    assert_eq!(seen.channel_id, room);
    // The owner passes every limit.
    let alice_may = call.media.may_send(call.c.s.alice, room);
    assert_eq!(alice_may.as_deref(), Some(&ALL[..]));
}

#[sqlx::test(migrations = "./migrations")]
async fn lifting_it_gives_the_right_back_and_opens_nothing(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let bob = call.bob_id();
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);

    call.lift().await;

    // The media server took his microphone's track down, and his app publishes one only
    // when it connects: it's let go so that it connects again, with a pass for all.
    let let_go = eventually(|| call.bob_may_send().is_none()).await;
    assert!(let_go, "{:?}", call.media.asked_about(bob, call.room));
    let seat = call.c.seat(call.room, bob).expect("he kept his seat");
    assert!(seat.self_mute, "still muted: he unmutes himself");
    assert!(!seat.camera && seat.sharing.is_none());
    let pass = call.c.media_pass(&call.bob).await;
    assert!(call.media.enter(&pass.json().await.unwrap()));
    assert_eq!(call.bob_may_send().as_deref(), Some(&ALL[..]));
    let unmute = json!({ "self_mute": false, "self_deaf": false });
    let done = call.c.sound(&call.bob, unmute).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert!(!call.c.seat(call.room, bob).unwrap().self_mute);
}

/// In so many seconds a time-out ends by itself here: later than a busy machine needs to show that
/// it began.
const ENDS_IN: f64 = 5.0;

/// Bob is timed out until `seconds` from now, however that came about, and the server
/// looks at him again as after any change.
async fn timed_out_for(call: &Call, seconds: f64) {
    sqlx::query(
        "INSERT INTO member_timeouts (workspace_id, user_id, until) \
         VALUES ($1, $2, now() + make_interval(secs => $3))",
    )
    .bind(call.c.s.ws_a.as_uuid())
    .bind(call.bob_id().as_uuid())
    .bind(seconds)
    .execute(&call.c.pool)
    .await
    .unwrap();
    yapp_server::voice::recheck(call.c.srv.state(), &[call.bob_id()]).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn it_comes_back_when_the_time_out_ends_on_its_own(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    timed_out_for(&call, ENDS_IN).await;
    assert!(call.bob_is_silenced().await);

    let let_go = eventually(|| call.bob_may_send().is_none()).await;
    assert!(let_go, "nobody had to do anything");
    assert_eq!(
        call.c.share(&call.bob).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(call.c.seat(call.room, call.bob_id()).unwrap().self_mute);
}

/// What `during` comes to while nobody can read who is timed out.
async fn unreadable<T>(call: &Call, during: impl Future<Output = T>) -> T {
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        let renamed = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&call.c.pool);
        renamed.await.unwrap();
    };
    rename("member_timeouts", "elsewhere").await;
    let done = during.await;
    rename("elsewhere", "member_timeouts").await;
    done
}

/// A read that fails as a time-out ends takes nobody out of their call: they're held to
/// what was read last until it can be read again.
#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_that_ends_while_the_database_fails_ends_no_call(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    timed_out_for(&call, ENDS_IN).await;
    assert!(call.bob_is_silenced().await);
    unreadable(
        &call,
        tokio::time::sleep(Duration::from_secs_f64(ENDS_IN + 1.5)),
    )
    .await;
    assert!(call.c.seat(call.room, call.bob_id()).is_some(), "he stays");
    let let_go = eventually(|| call.bob_may_send().is_none()).await;
    assert!(let_go, "and may speak once it's read");
    assert!(call.c.seat(call.room, call.bob_id()).is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn unmuting_while_the_database_fails_ends_no_call(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    call.time_bob_out().await;
    let unmute = || call.c.sound(&call.bob, json!({ "self_mute": false }));
    let failed = unreadable(&call, unmute()).await;
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(call.bob_is_muted(), "still there, still muted");
    assert_eq!(error_code(unmute().await).await, "timed_out");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_lockdown_quiets_the_last_hours_joiners_and_lifting_it_lets_them_speak(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let (c, ws, bob) = (&call.c, call.c.s.ws_a, call.bob_id());
    // Bob joined just now; make alice's other friend an old hand to compare with.
    let (old, old_token) = c.joined("olga", ws, "member").await;
    sqlx::query("UPDATE memberships SET created_at = now() - interval '2 days' WHERE user_id = $1")
        .bind(old.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let _olga_ws = c.gateway_with(&old_token, VOICE_APP).await;
    c.sit(&old_token, call.room).await;

    assert!(c.lock_down(&call.alice, ws).await.status().is_success());
    assert!(call.bob_is_silenced().await, "{:?}", call.bob_may_send());
    assert!(c.seat(call.room, bob).unwrap().self_mute);
    assert!(!c.seat(call.room, old).unwrap().self_mute, "here for days");

    assert!(c.lift_lockdown(&call.alice, ws).await.status().is_success());
    let unmute = json!({ "self_mute": false });
    let done = c.sound(&call.bob, unmute).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
}

/// Those who may start a lockdown speak in one however new they are, and only for as long
/// as they may.
#[sqlx::test(migrations = "./migrations")]
async fn losing_the_role_that_spared_them_a_lockdown_quiets_them_at_once(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let (c, bob) = (&call.c, call.bob_id());
    let steward = c.role(&call.alice, "Steward", &[Switch::SlowDown]).await;
    const DONE: StatusCode = StatusCode::NO_CONTENT;
    assert_eq!(c.give(&call.alice, bob, steward).await, DONE);
    let locked = c.lock_down(&call.alice, c.s.ws_a).await;
    assert!(locked.status().is_success());
    assert!(!call.bob_is_muted());
    assert_eq!(call.bob_may_send().as_deref(), Some(&ALL[..]));

    assert_eq!(c.take(&call.alice, bob, steward).await, StatusCode::OK);
    assert!(call.bob_is_muted(), "by the time it's answered");
    assert!(call.bob_is_silenced().await, "{:?}", call.bob_may_send());
}

/// What someone joining may send is read once they have their seat: a time-out after that
/// finds them there, and one before it is in what's read.
#[sqlx::test(migrations = "./migrations")]
async fn timed_out_while_joining_leaves_no_way_to_speak(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let (c, bob) = (&call.c, call.bob_id());
    c.srv.state().hub.leave_voice(bob);
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE member_timeouts IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let timing_out = async {
        c.someone_waits().await;
        assert!(c.seat(call.room, bob).is_some(), "seated, then read");
        sqlx::query(
            "INSERT INTO member_timeouts (workspace_id, user_id, until) \
             VALUES ($1, $2, now() + interval '1 hour')",
        )
        .bind(c.s.ws_a.as_uuid())
        .bind(bob.as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();
        held.commit().await.unwrap();
    };
    let (joined, ()) = tokio::join!(c.sit(&call.bob, call.room), timing_out);
    assert!(joined.media.unwrap().sources.is_empty());
    assert!(call.bob_is_muted());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_media_server_that_doesnt_answer_holds_nobody_up_and_hears_of_it_later(pool: PgPool) {
    let call = Call::start(pool, OFTEN).await;
    call.media.broken.store(true, Ordering::SeqCst);
    call.time_bob_out().await;
    let seat = call.c.seat(call.room, call.bob_id()).unwrap();
    assert!(seat.self_mute && !seat.camera && seat.sharing.is_none());
    tokio::time::sleep(OFTEN * 3).await;
    assert_eq!(call.bob_may_send().as_deref(), Some(&ALL[..]), "it failed");

    call.media.broken.store(false, Ordering::SeqCst);
    assert!(call.bob_is_silenced().await, "told again until it's done");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_media_server_that_hangs_doesnt_hold_up_the_time_out(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    call.media.silent.store(true, Ordering::SeqCst);
    let soon = tokio::time::timeout(Duration::from_secs(2), call.time_bob_out()).await;
    assert!(soon.is_ok(), "the moderator isn't kept waiting");
    assert!(call.c.seat(call.room, call.bob_id()).unwrap().self_mute);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_pass_from_before_the_time_out_gets_nobody_heard_for_long(pool: PgPool) {
    let call = Call::start(pool, OFTEN).await;
    let bob = call.bob_id();
    let kept = call.c.media_pass(&call.bob).await;
    let kept: yapp_protocol::http::MediaGrantDto = kept.json().await.unwrap();
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);

    // A changed app comes back with it, over and over.
    let voided = eventually(|| !call.media.enter(&kept)).await;
    assert!(voided, "{:?}", call.media.asked_about(bob, call.room));
    assert!(call.c.seat(call.room, bob).is_some(), "his seat stays");
}

#[sqlx::test(migrations = "./migrations")]
async fn agreeing_to_the_rules_lets_you_speak_without_joining_again(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let (c, ws, bob) = (&call.c, call.c.s.ws_a, call.bob_id());
    sqlx::query("UPDATE workspaces SET rules = 'Be kind', rules_version = 1 WHERE id = $1")
        .bind(ws.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    c.srv.state().hub.leave_voice(bob);
    c.sit(&call.bob, call.room).await;
    assert!(c.seat(call.room, bob).unwrap().self_mute, "listening only");

    let accept = format!("/v1/workspaces/{ws}/welcome/accept");
    let body = json!({ "rules_version": 1 });
    let r = c
        .ask(&call.bob, reqwest::Method::POST, &accept, &body)
        .await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(c.share(&call.bob).await.status(), StatusCode::NO_CONTENT);
    let done = c.sound(&call.bob, json!({ "self_mute": false })).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn new_rules_reach_the_call_and_wait_for_everyone_to_agree(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let (c, ws, bob) = (&call.c, call.c.s.ws_a, call.bob_id());

    call.set_rules("Be kind").await;
    assert!(call.bob_is_silenced().await, "{:?}", call.bob_may_send());
    let seat = c.seat(call.room, bob).expect("he listens on");
    assert!(seat.self_mute && !seat.camera && seat.sharing.is_none());
    let refused = c.sound(&call.bob, json!({ "self_mute": false })).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(refused).await, "rules_not_accepted");
    // Who writes the rules has nothing to agree to.
    assert!(!c.seat(call.room, c.s.alice).unwrap().self_mute);
    let may = call.media.may_send(c.s.alice, call.room);
    assert_eq!(may.as_deref(), Some(&ALL[..]));

    let accept = format!("/v1/workspaces/{ws}/welcome/accept");
    let body = json!({ "rules_version": 1 });
    let agreed = c.post_json(&call.bob, &accept, &body).await;
    assert!(agreed.status().is_success(), "{}", agreed.status());
    let done = c.sound(&call.bob, json!({ "self_mute": false })).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn taking_the_rules_away_lets_those_who_never_agreed_speak(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    call.set_rules("Be kind").await;
    assert!(call.bob_is_silenced().await);

    call.set_rules("").await;
    let let_go = eventually(|| call.bob_may_send() != Some(Vec::new())).await;
    assert!(let_go, "without him asking");
    let unmute = json!({ "self_mute": false });
    let done = call.c.sound(&call.bob, unmute).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_holds_though_whoever_asked_for_it_hung_up(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    call.c.hang_up_on(call.time_bob_out()).await;
    assert!(eventually(|| call.bob_is_muted()).await);
    assert!(call.bob_is_silenced().await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_lockdown_holds_though_whoever_asked_for_it_hung_up(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let locking = call.c.lock_down(&call.alice, call.c.s.ws_a);
    call.c.hang_up_on(locking).await;
    assert!(eventually(|| call.bob_is_muted()).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn whatever_was_missed_the_call_follows_the_database_soon(pool: PgPool) {
    let call = Call::with(pool, NEVER, OFTEN).await;
    let (c, ws, bob) = (&call.c, call.c.s.ws_a, call.bob_id());
    // Straight into the database: nobody tells the call.
    sqlx::query(
        "INSERT INTO member_timeouts (workspace_id, user_id, until) \
         VALUES ($1, $2, now() + interval '1 hour')",
    )
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    assert!(call.bob_is_silenced().await);
    assert!(call.bob_is_muted());

    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws.as_uuid())
        .bind(bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(eventually(|| c.seat(call.room, bob).is_none()).await);
    assert!(eventually(|| call.bob_may_send().is_none()).await);
    assert!(c.seat(call.room, c.s.alice).is_some(), "alice stays");
}

/// Longer than an older pass may be of use to someone who left or came back.
const SOON: Duration = Duration::from_millis(3500);

#[sqlx::test(migrations = "./migrations")]
async fn older_passes_end_once_their_holder_leaves_the_room(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let kept = call.c.media_pass(&call.bob).await;
    let kept: yapp_protocol::http::MediaGrantDto = kept.json().await.unwrap();
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);

    call.media.leave(call.bob_id(), call.room);
    tokio::time::sleep(SOON).await;
    assert!(!call.media.enter(&kept));
    // His seat stands, and a pass of today lets him listen.
    let fresh = call.c.media_pass(&call.bob).await.json().await.unwrap();
    assert!(call.media.enter(&fresh));
    tokio::time::sleep(SOON).await;
    assert_eq!(call.bob_may_send(), Some(Vec::new()), "and stay");
}

#[sqlx::test(migrations = "./migrations")]
async fn coming_back_with_an_older_pass_ends_it_without_waiting_for_a_check(pool: PgPool) {
    let call = Call::start(pool, NEVER).await;
    let kept = call.c.media_pass(&call.bob).await;
    let kept: yapp_protocol::http::MediaGrantDto = kept.json().await.unwrap();
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);

    assert!(call.media.enter(&kept));
    tokio::time::sleep(SOON).await;
    assert_eq!(call.bob_may_send(), None);
    assert!(!call.media.enter(&kept));
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_who_stays_connected_is_never_taken_out(pool: PgPool) {
    let call = Call::start(pool, OFTEN).await;
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);
    tokio::time::sleep(SOON).await;
    let asked = call.media.asked_about(call.bob_id(), call.room);
    let evicted = |a: &Asked| matches!(a, Asked::Evict(_));
    assert!(!asked.iter().any(evicted), "{asked:?}");
    assert_eq!(call.bob_may_send(), Some(Vec::new()), "he hears on");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_older_pass_ends_as_soon_as_the_media_server_says_who_came(pool: PgPool) {
    let call = Call::told_by_the_media_server(pool, |_| {}).await;
    let kept = call.bob_with_an_older_pass().await;
    assert!(call.media.enter(&kept));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(call.bob_may_send().as_deref(), Some(&ALL[..]), "unseen yet");

    assert_eq!(call.says_bob_came().await, StatusCode::NO_CONTENT);
    assert!(eventually(|| call.bob_may_send().is_none()).await);
    assert!(!call.media.enter(&kept));

    // Late, or once more: a pass of today lets him listen, and he stays.
    let fresh = call.c.media_pass(&call.bob).await.json().await.unwrap();
    assert!(call.media.enter(&fresh));
    for _ in 0..3 {
        assert_eq!(call.says_bob_came().await, StatusCode::NO_CONTENT);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(call.bob_may_send(), Some(Vec::new()));
}

/// The message says to look, never what to do.
#[sqlx::test(migrations = "./migrations")]
async fn a_message_about_someone_who_stayed_connected_takes_nobody_out(pool: PgPool) {
    let call = Call::told_by_the_media_server(pool, |_| {}).await;
    call.time_bob_out().await;
    assert!(call.bob_is_silenced().await);
    assert_eq!(call.says_bob_came().await, StatusCode::NO_CONTENT);
    for body in ["", "a b", "nothing"] {
        let heard = call.message(SIGNED, body.into()).await;
        assert_eq!(heard, StatusCode::NO_CONTENT);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = call.media.asked_about(call.bob_id(), call.room);
    let evicted = |a: &Asked| matches!(a, Asked::Evict(_));
    assert!(!asked.iter().any(evicted), "{asked:?}");
    assert_eq!(call.bob_may_send(), Some(Vec::new()), "he hears on");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_media_server_is_heard_and_not_without_end(pool: PgPool) {
    let call = Call::told_by_the_media_server(pool, |config| {
        config.media_events_per_address = (5, Duration::from_secs(60));
    })
    .await;
    let kept = call.bob_with_an_older_pass().await;
    assert!(call.media.enter(&kept));
    let about_bob = format!("{} {}", call.room, call.bob_id());
    // Nor bob himself, signed in.
    for signed in ["", "someone else", &format!("Bearer {}", call.bob)] {
        let heard = call.message(signed, about_bob.clone()).await;
        assert_eq!(heard, StatusCode::UNAUTHORIZED, "{signed}");
    }
    let long = "x".repeat(64 * 1024 + 1);
    let heard = call.message(SIGNED, long).await;
    assert_eq!(heard, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(!call.media.looked_into(call.room), "nobody looked");

    assert_eq!(call.says_bob_came().await, StatusCode::NO_CONTENT);
    let one_more = call.says_bob_came().await;
    assert_eq!(one_more, StatusCode::TOO_MANY_REQUESTS, "five in all");
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_media_server_there_is_nowhere_to_send_a_message(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let sent = c.http.post(c.url("/v1/media/events")).body("a b").send();
    assert_eq!(sent.await.unwrap().status(), StatusCode::NOT_FOUND);
}
