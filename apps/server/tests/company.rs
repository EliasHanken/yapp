//! Who watches a shared screen in a call (`voice.company.v1`), and who shares only sound and
//! who listens (`voice.listen.v1`, T136): everyone in the call sees it, nobody outside it
//! does, and a name is gone the moment it's no longer true.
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

use futures_util::StreamExt;
use media::FakeMedia;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::VoiceCompanyDto;
use yapp_protocol::gateway::ServerFrame;
use yapp_server::app::Config;

const OLD_APP: &[&str] = &["resume.v1", "voice.v1", "voice.host.v1"];
const APP: &[&str] = &[
    "resume.v1",
    "voice.v1",
    "voice.host.v1",
    "voice.company.v1",
    "voice.listen.v1",
];
/// Rooms aren't checked against the seats meanwhile.
const NEVER: Duration = Duration::from_secs(3600);
/// Long enough for a frame that was coming to have come.
const QUIET: Duration = Duration::from_millis(300);

const SOUND: &str = "/v1/voice/only-sound";
const LISTENING: &str = "/v1/voice/listening";

struct Person {
    id: UserId,
    token: String,
    ws: Ws,
}

impl Person {
    async fn new(c: &Ctx, id: UserId, token: String) -> Person {
        let ws = c.gateway_with(&token, APP).await;
        Person { id, token, ws }
    }

    /// The next word on who is with whom in `room` that says `what`.
    async fn hears(
        &mut self,
        room: ChannelId,
        what: &str,
        is: impl Fn(&VoiceCompanyDto) -> bool,
    ) -> VoiceCompanyDto {
        next_matching(&mut self.ws, what, |f| match f {
            ServerFrame::VoiceCompany(company) if company.channel_id == room && is(&company) => {
                Some(company)
            }
            _ => None,
        })
        .await
    }

    /// The next word on it that says something else than `before`, whatever that is.
    async fn hears_next(&mut self, before: &VoiceCompanyDto) -> VoiceCompanyDto {
        let room = before.channel_id;
        self.hears(room, "a change", |now| now != before).await
    }
}

/// Who watches `whose` screen, as `company` says.
fn watchers(company: &VoiceCompanyDto, whose: UserId) -> Vec<UserId> {
    let mut shares = company.shares.iter();
    let of = shares.find(|s| s.user_id == whose);
    of.map(|s| s.watchers.clone()).unwrap_or_default()
}

/// Who listens to `whose` sound, as `company` says; `None` if they share none.
fn listeners(company: &VoiceCompanyDto, whose: UserId) -> Option<Vec<UserId>> {
    let mut sounds = company.sounds.iter();
    let of = sounds.find(|s| s.user_id == whose);
    of.map(|s| s.listeners.clone())
}

fn sorted(mut users: Vec<UserId>) -> Vec<UserId> {
    users.sort();
    users
}

/// Alice (the owner), bob and kim in the lounge of workspace A. Mira, a moderator, can read
/// it and isn't in the call.
struct Call {
    c: Ctx,
    room: ChannelId,
    other: ChannelId,
    _media: Arc<FakeMedia>,
    alice: Person,
    bob: Person,
    kim: Person,
    mira: Person,
}

impl Call {
    async fn start(pool: PgPool) -> Call {
        let media = FakeMedia::new();
        let config = Config {
            voice_recheck: NEVER,
            voice_changes_per_user: (1000, Duration::from_secs(10)),
            ..media.config(NEVER)
        };
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let owner = c.login("alice").await;
        let room = c.room(&owner, ws, "lounge", "public").await;
        let other = c.room(&owner, ws, "studio", "public").await;
        let alice = Person::new(&c, c.s.alice, owner).await;
        let bob = Person::new(&c, c.s.bob, c.login("bob").await).await;
        let (id, token) = c.joined("kim", ws, "member").await;
        let kim = Person::new(&c, id, token).await;
        let (id, token) = c.joined("mira", ws, "moderator").await;
        let mira = Person::new(&c, id, token).await;
        for person in [&alice, &bob, &kim] {
            c.sit(&person.token, room).await;
        }
        Call {
            c,
            room,
            other,
            _media: media,
            alice,
            bob,
            kim,
            mira,
        }
    }

    async fn ask(&self, who: &Person, method: Method, path: &str, body: Value) -> Response {
        self.c.ask(&who.token, method, path, &body).await
    }

    async fn does(&self, who: &Person, method: Method, path: &str, body: Value) {
        let r = self.ask(who, method, path, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn watch(&self, who: &Person, whose: &Person) -> Response {
        let path = format!("/v1/voice/share/{}/watch", whose.id);
        self.ask(who, Method::PUT, &path, json!({})).await
    }

    async fn watches(&self, who: &Person, whose: &Person) {
        assert_eq!(
            self.watch(who, whose).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    async fn unwatches(&self, who: &Person, whose: &Person) {
        let path = format!("/v1/voice/share/{}/watch", whose.id);
        self.does(who, Method::DELETE, &path, json!({})).await;
    }

    async fn shares_screen(&self, who: &Person) {
        assert_eq!(
            self.c.share(&who.token).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    async fn shares_sound(&self, who: &Person, from: &str) {
        let body = json!({ "from": from });
        self.does(who, Method::PUT, SOUND, body).await;
    }

    async fn listen(&self, who: &Person, whose: &Person) -> Response {
        let body = json!({ "user_id": whose.id });
        self.ask(who, Method::PUT, LISTENING, body).await
    }

    async fn listens(&self, who: &Person, whose: &Person) {
        assert_eq!(
            self.listen(who, whose).await.status(),
            StatusCode::NO_CONTENT
        );
    }

    async fn leaves(&self, who: &Person) {
        self.does(who, Method::DELETE, "/v1/voice", json!({})).await;
    }

    async fn blocks(&self, who: &Person, whom: &Person) {
        let path = format!("/v1/account/blocks/{}", whom.id);
        self.does(who, Method::PUT, &path, json!({})).await;
    }

    /// What a device coming into the call is told now.
    fn now(&self) -> VoiceCompanyDto {
        self.c.srv.state().hub.voice_company(self.room)
    }
}

/// No word on who is with whom comes for a moment.
async fn hears_nothing(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(text) = frame {
            assert!(!text.contains("voice.company"), "{why}: got {text}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_in_the_call_sees_who_watches_and_nobody_outside_it(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let mut elsewhere = call.c.gateway_with(&call.c.login("bob").await, APP).await;
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.watches(&call.kim, &call.alice).await;
    let both = sorted(vec![bob, kim]);
    for person in [&mut call.alice, &mut call.bob, &mut call.kim] {
        let seen = person
            .hears(room, "both watch", |c| watchers(c, alice) == both)
            .await;
        assert!(seen.silent.is_empty() && seen.sounds.is_empty());
    }
    call.unwatches(&call.bob, &call.alice).await;
    assert_eq!(watchers(&call.now(), alice), [kim], "at once");
    let without_bob = |c: &VoiceCompanyDto| watchers(c, alice) == [kim];
    call.alice.hears(room, "bob stopped", without_bob).await;

    hears_nothing(&mut call.mira.ws, "she isn't in the call").await;
    hears_nothing(&mut elsewhere, "bob's other device isn't in it").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn watching_takes_a_seat_and_a_share_there(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let refused = async |r: Response| (r.status(), error_code(r).await);
    let not_found = (StatusCode::NOT_FOUND, "not_found".to_owned());
    assert_eq!(
        refused(call.watch(&call.bob, &call.alice).await).await,
        not_found
    );
    call.shares_screen(&call.alice).await;
    assert_eq!(
        refused(call.watch(&call.mira, &call.alice).await).await,
        not_found
    );
    assert_eq!(
        refused(call.watch(&call.alice, &call.alice).await).await,
        not_found
    );
    call.c.sit(&call.mira.token, call.other).await;
    assert_eq!(
        refused(call.watch(&call.mira, &call.alice).await).await,
        not_found,
        "another room"
    );
    // An app from before this.
    let path = format!("/v1/voice/share/{}/watch", call.alice.id);
    for (method, path) in [
        (Method::PUT, path.as_str()),
        (Method::DELETE, &path),
        (Method::PUT, SOUND),
        (Method::DELETE, SOUND),
        (Method::PUT, LISTENING),
        (Method::DELETE, LISTENING),
    ] {
        let old = call.c.http.request(method, call.c.url(path));
        let old = old.bearer_auth(&call.bob.token).json(&json!({
            "user_id": call.alice.id
        }));
        assert_eq!(
            error_code(old.send().await.unwrap()).await,
            "unknown_endpoint"
        );
    }
    let nothing = VoiceCompanyDto::none(call.room);
    assert_eq!(call.now(), nothing);
    let as_she_came_in = |c: &VoiceCompanyDto| *c == nothing;
    call.alice.hears(call.room, "nothing", as_she_came_in).await;
    hears_nothing(&mut call.alice.ws, "nobody watches").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_goes_with_the_share_and_with_its_person(pool: PgPool) {
    let call = Call::start(pool).await;
    let alice = call.alice.id;
    let watching = |call: &Call| watchers(&call.now(), alice).len();
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    // Another window, the same share.
    call.shares_screen(&call.alice).await;
    assert_eq!(watching(&call), 1);

    let stop = "/v1/voice/share";
    call.does(&call.alice, Method::DELETE, stop, json!({}))
        .await;
    assert_eq!(watching(&call), 0);
    call.shares_screen(&call.alice).await;
    assert_eq!(watching(&call), 0, "nobody opened her next one");

    call.watches(&call.bob, &call.alice).await;
    call.leaves(&call.bob).await;
    assert_eq!(watching(&call), 0, "he left");
    call.c.sit(&call.bob.token, call.room).await;
    assert_eq!(watching(&call), 0, "back, he hasn't opened it");

    call.watches(&call.bob, &call.alice).await;
    call.c.sit(&call.bob.token, call.other).await;
    assert_eq!(watching(&call), 0, "he's in another room");
    call.watches(&call.kim, &call.alice).await;
    call.leaves(&call.alice).await;
    assert_eq!(call.now(), VoiceCompanyDto::none(call.room));
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_comes_in_or_back_is_told_how_it_is(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, room) = (call.alice.id, call.bob.id, call.room);
    call.shares_screen(&call.alice).await;
    call.watches(&call.bob, &call.alice).await;
    call.c.sit(&call.mira.token, room).await;
    let bobs = |c: &VoiceCompanyDto| watchers(c, alice) == [bob];
    call.mira.hears(room, "bob watches", bobs).await;

    // Bob's connection drops: his app may still receive the picture, so his name stays.
    call.bob.ws.close(None).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert!(bobs(&call.now()));
    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    call.bob.hears(room, "that he watches", bobs).await;

    // Told also that there's nothing: what it held may be old.
    call.unwatches(&call.bob, &call.alice).await;
    call.kim.ws = call.c.gateway_with(&call.kim.token, APP).await;
    let nothing = VoiceCompanyDto::none(room);
    call.kim.hears(room, "nobody", |c| *c == nothing).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_say_what_it_watches_is_named(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (mira, room) = (call.mira.id, call.room);
    let before = call.now();
    call.mira.ws = call.c.gateway_with(&call.mira.token, OLD_APP).await;
    call.c.sit(&call.mira.token, room).await;
    let seen = call.alice.hears_next(&before).await;
    assert_eq!(seen.silent, [mira]);
    hears_nothing(&mut call.mira.ws, "her app doesn't know it").await;

    // Updated, it says so.
    call.mira.ws = call.c.gateway_with(&call.mira.token, APP).await;
    let nobody = |c: &VoiceCompanyDto| c.silent.is_empty();
    call.alice.hears(room, "nobody is silent", nobody).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_is_shared_and_listened_to_one_at_a_time(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let (alice, bob, kim, room) = (call.alice.id, call.bob.id, call.kim.id, call.room);
    let status = async |r: Response| r.status();
    assert_eq!(
        status(call.listen(&call.kim, &call.alice).await).await,
        StatusCode::NOT_FOUND,
        "she shares none"
    );
    call.shares_sound(&call.alice, "  Music ").await;
    let shared = |c: &VoiceCompanyDto| listeners(c, alice) == Some(vec![]);
    let seen = call.kim.hears(room, "her sound", shared).await;
    assert_eq!(seen.sounds[0].from.as_deref(), Some("Music"));
    let seat = call.c.seat(room, alice).unwrap();
    assert!(seat.sharing.is_none(), "no screen, and nothing for outside");

    call.listens(&call.kim, &call.alice).await;
    let hers = |c: &VoiceCompanyDto| listeners(c, alice) == Some(vec![kim]);
    call.alice.hears(room, "kim listens", hers).await;
    call.shares_sound(&call.bob, "Player").await;
    call.listens(&call.kim, &call.bob).await;
    assert_eq!(listeners(&call.now(), alice), Some(vec![]), "one at a time");
    assert_eq!(listeners(&call.now(), bob), Some(vec![kim]));

    // Another program: the same sharing.
    let since = seen.sounds[0].since;
    call.shares_sound(&call.alice, "Browser").await;
    let now = call.now();
    let hers = now.sounds.iter().find(|s| s.user_id == alice).unwrap();
    assert_eq!((hers.from.as_deref(), hers.since), (Some("Browser"), since));

    call.does(&call.kim, Method::DELETE, LISTENING, json!({}))
        .await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![]));
    call.listens(&call.kim, &call.bob).await;
    call.does(&call.bob, Method::DELETE, SOUND, json!({})).await;
    assert_eq!(listeners(&call.now(), bob), None);
    call.shares_sound(&call.bob, "Player").await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![]), "a new one");
    hears_nothing(&mut call.mira.ws, "she isn't in the call").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_programs_name_is_a_name_or_nothing(pool: PgPool) {
    let call = Call::start(pool).await;
    let long = "x".repeat(61);
    for bad in ["", "  ", &long, "Mu\nsic", "Mu\u{202e}sic", "Mu\u{200b}sic"] {
        let body = json!({ "from": bad });
        let r = call.ask(&call.alice, Method::PUT, SOUND, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert!(call.now().sounds.is_empty());
    call.shares_sound(&call.alice, &"é".repeat(60)).await;
    let unnamed = json!({});
    call.does(&call.bob, Method::PUT, SOUND, unnamed).await;
    let now = call.now();
    let bobs = now.sounds.iter().find(|s| s.user_id == call.bob.id);
    assert_eq!(bobs.unwrap().from, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_ends_with_its_seat_and_not_with_a_mute(pool: PgPool) {
    let mut call = Call::start(pool).await;
    let alice = call.alice.id;
    let bob = call.bob.id;
    let shares = |call: &Call, who| listeners(&call.now(), who).is_some();
    call.shares_sound(&call.bob, "Music").await;
    call.listens(&call.kim, &call.bob).await;

    // A break in the connection isn't the end of it.
    call.bob.ws.close(None).await.unwrap();
    tokio::time::sleep(QUIET).await;
    call.bob.ws = call.c.gateway_with(&call.bob.token, APP).await;
    assert_eq!(listeners(&call.now(), bob), Some(vec![call.kim.id]));

    // Muted for everyone, it's silent at the media server and goes on. A new one is refused.
    let ws = call.c.s.ws_a;
    let path = format!("/v1/workspaces/{ws}/voice-mutes/{bob}");
    call.does(&call.alice, Method::PUT, &path, json!({ "minutes": 60 }))
        .await;
    assert!(shares(&call, bob), "it goes on");
    call.does(&call.bob, Method::DELETE, SOUND, json!({})).await;
    let r = call.ask(&call.bob, Method::PUT, SOUND, json!({})).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(!shares(&call, bob));

    call.shares_sound(&call.alice, "Music").await;
    call.listens(&call.kim, &call.alice).await;
    call.c.sit(&call.alice.token, call.other).await;
    assert_eq!(call.now(), VoiceCompanyDto::none(call.room), "she moved");
    call.c.sit(&call.alice.token, call.room).await;
    assert!(!shares(&call, alice), "it doesn't come back by itself");

    // Timed out, kim may share nothing.
    call.shares_sound(&call.kim, "Music").await;
    let out = call.c.time_out(&call.alice.token, ws, call.kim.id, 5).await;
    assert_eq!(out, StatusCode::NO_CONTENT);
    assert!(!shares(&call, call.kim.id));
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_listens_across_a_block(pool: PgPool) {
    let call = Call::start(pool).await;
    let alice = call.alice.id;
    call.shares_sound(&call.alice, "Music").await;
    call.listens(&call.bob, &call.alice).await;
    call.listens(&call.kim, &call.alice).await;
    call.blocks(&call.alice, &call.bob).await;
    assert_eq!(listeners(&call.now(), alice), Some(vec![call.kim.id]));
    for (who, whose) in [(&call.bob, &call.alice), (&call.alice, &call.bob)] {
        if whose.id == call.bob.id {
            call.shares_sound(whose, "Player").await;
        }
        let r = call.listen(who, whose).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "either way");
    }
}
