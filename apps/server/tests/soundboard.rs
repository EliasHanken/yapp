//! The soundboard (`soundboard.v1`, T98): who may add a workspace's sounds and what a sound
//! may be; who may play one in a call, how often, and whose device hears of it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/recordings.rs"]
mod recordings;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use futures_util::StreamExt;
use recordings::{RATE, recording, recording_of};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, MAX_SOUNDS_PER_WORKSPACE, SoundId, SoundName, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, ListWorkspacesResponse, OpenDirectResponse,
};
use yapp_protocol::soundboard::{MAX_BYTES, SoundDto, SoundListResponse};
use yapp_server::app::Config;

/// An app that plays sounds.
const APP: &[&str] = &["resume.v1", "directory.v1", "voice.v1", "soundboard.v1"];
/// Long enough for a frame that was sent to have come.
const QUIET: Duration = Duration::from_millis(400);

/// As many sounds as a test likes from one person, still one at a time in a room.
fn often() -> Config {
    Config {
        sounds_per_user: (1000, Duration::from_secs(10)),
        sounds_per_room: (1000, Duration::from_secs(60)),
        ..Config::default()
    }
}

impl Ctx {
    async fn upload(
        &self,
        token: &str,
        ws: WorkspaceId,
        label: &[(&str, &str)],
        file: Vec<u8>,
    ) -> Response {
        self.http
            .post(self.url(&format!("/v1/workspaces/{ws}/sounds")))
            .query(label)
            .header("yapp-features", "soundboard.v1")
            .bearer_auth(token)
            .body(file)
            .send()
            .await
            .unwrap()
    }

    /// A sound of 40 ms called `name`, so that nobody waits for it to be over.
    async fn blip(&self, token: &str, ws: WorkspaceId, name: &str) -> SoundDto {
        let file = recording(RATE / 25);
        added(self.upload(token, ws, &[("name", name)], file).await).await
    }

    async fn sounds(&self, token: &str, ws: WorkspaceId) -> Response {
        let path = format!("/v1/workspaces/{ws}/sounds");
        self.ask(token, Method::GET, &path, &Value::Null).await
    }

    async fn sound_names(&self, token: &str, ws: WorkspaceId) -> Vec<String> {
        let r = self.sounds(token, ws).await;
        assert_eq!(r.status(), StatusCode::OK);
        let list: SoundListResponse = r.json().await.unwrap();
        let names = list.sounds.iter().map(|s| s.name.to_string());
        names.collect()
    }

    async fn sound_file(&self, token: &str, id: SoundId) -> Response {
        let path = format!("/v1/sounds/{id}");
        self.ask(token, Method::GET, &path, &Value::Null).await
    }

    async fn rename(&self, token: &str, sound: &SoundDto, label: Value) -> Response {
        let path = format!("/v1/workspaces/{}/sounds/{}", sound.workspace_id, sound.id);
        self.ask(token, Method::PATCH, &path, &label).await
    }

    async fn take_down(&self, token: &str, sound: &SoundDto) -> StatusCode {
        let path = format!("/v1/workspaces/{}/sounds/{}", sound.workspace_id, sound.id);
        let r = self.ask(token, Method::DELETE, &path, &Value::Null).await;
        r.status()
    }

    async fn turn(&self, token: &str, ws: WorkspaceId, on: bool) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/soundboard");
        let body = json!({ "enabled": on });
        self.ask(token, Method::PUT, &path, &body).await.status()
    }

    async fn play(&self, token: &str, sound: SoundId) -> Response {
        let body = json!({ "sound_id": sound });
        self.ask(token, Method::POST, "/v1/voice/sound", &body)
            .await
    }

    async fn plays(&self, token: &str, sound: SoundId) {
        let r = self.play(token, sound).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// What the audit log says of sounds, oldest first.
    async fn sound_log(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String)> {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/audit")).await;
        let log: AuditLogResponse = r.json().await.unwrap();
        let about_sounds = [
            AuditAction::SoundAdded,
            AuditAction::SoundRenamed,
            AuditAction::SoundRemoved,
            AuditAction::SoundboardChanged,
        ];
        let entries = log.entries.into_iter().rev();
        entries
            .filter(|e| about_sounds.contains(&e.action))
            .map(|e| (e.action, e.detail))
            .collect()
    }
}

async fn added(r: Response) -> SoundDto {
    assert_eq!(r.status(), StatusCode::CREATED);
    r.json().await.unwrap()
}

/// The next sound `ws` is told to play: where, by whom, which.
async fn told(ws: &mut Ws) -> (ChannelId, UserId, SoundId) {
    next_matching(ws, "voice.sound", |f| match f {
        ServerFrame::VoiceSound {
            channel_id,
            by,
            sound_id,
        } => Some((channel_id, by, sound_id)),
        _ => None,
    })
    .await
}

/// `ws` isn't told to play anything.
async fn not_told(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = frame
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
        {
            assert!(!matches!(frame, ServerFrame::VoiceSound { .. }), "{why}");
        }
    }
}

/// Alice's workspace with the soundboard on and a sound of hers, and she and bob in its
/// lounge, each with an app that plays sounds.
struct Party {
    c: Ctx,
    ws: WorkspaceId,
    lounge: ChannelId,
    horn: SoundDto,
    alice: String,
    bob: String,
    alices: Ws,
    bobs: Ws,
}

impl Party {
    async fn with(pool: PgPool, config: Config) -> Party {
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let lounge = c.room(&alice, ws, "lounge", "public").await;
        assert_eq!(c.turn(&alice, ws, true).await, StatusCode::NO_CONTENT);
        let horn = c.blip(&alice, ws, "Airhorn").await;
        let alices = c.gateway_with(&alice, APP).await;
        let bobs = c.gateway_with(&bob, APP).await;
        c.sit(&alice, lounge).await;
        c.sit(&bob, lounge).await;
        Party {
            c,
            ws,
            lounge,
            horn,
            alice,
            bob,
            alices,
            bobs,
        }
    }
}

/// Until a [`Ctx::blip`] is over.
async fn its_over() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspaces_sounds_are_kept_by_those_who_keep_its_emoji(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let (_, mira) = c.joined("mira", ws, "moderator").await;

    let bytes = recording(RATE * 3 / 2);
    let label = [("name", " Airhorn "), ("emoji", "📯")];
    let horn = added(c.upload(&ada, ws, &label, bytes.clone()).await).await;
    assert_eq!(
        (horn.name.as_str(), horn.duration_ms, horn.created_by),
        ("Airhorn", 1_500, Some(ada_id)),
        "the length is the server's own"
    );
    assert_eq!(horn.emoji.as_ref().unwrap().as_str(), "📯");

    // Members read them; outsiders learn nothing.
    let list: SoundListResponse = c.sounds(&bob, ws).await.json().await.unwrap();
    assert_eq!(list.sounds, std::slice::from_ref(&horn));
    let file = c.sound_file(&bob, horn.id).await;
    assert_eq!(file.headers()["content-type"], "application/octet-stream");
    assert_eq!(file.headers()["x-content-type-options"], "nosniff");
    assert_eq!(file.bytes().await.unwrap().as_ref(), bytes);
    assert_eq!(c.sounds(&carol, ws).await.status(), StatusCode::NOT_FOUND);
    let theirs = c.sound_file(&carol, horn.id).await;
    let nobodys = c.sound_file(&carol, SoundId::new()).await;
    assert_eq!(theirs.status(), StatusCode::NOT_FOUND);
    assert_eq!(theirs.text().await.unwrap(), nobodys.text().await.unwrap());

    // Neither members, moderators nor outsiders change them.
    let new_name = json!({ "name": "Horn" });
    for (who, refusal) in [
        (&bob, StatusCode::FORBIDDEN),
        (&mira, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        let r = c.upload(who, ws, &[("name", "Mine")], bytes.clone()).await;
        assert_eq!(r.status(), refusal);
        let r = c.rename(who, &horn, new_name.clone()).await;
        assert_eq!(r.status(), refusal);
        assert_eq!(c.take_down(who, &horn).await, refusal);
    }
    assert_eq!(c.sound_names(&bob, ws).await, ["Airhorn"]);

    let renamed: SoundDto = c
        .rename(&alice, &horn, new_name.clone())
        .await
        .json()
        .await
        .unwrap();
    let expected = SoundDto {
        name: SoundName::parse("Horn").unwrap(),
        emoji: None,
        ..horn.clone()
    };
    assert_eq!(renamed, expected, "still ada's");
    c.rename(&alice, &horn, new_name).await;
    assert_eq!(c.take_down(&alice, &horn).await, StatusCode::NO_CONTENT);
    assert_eq!(c.take_down(&alice, &horn).await, StatusCode::NOT_FOUND);
    let gone = c.sound_file(&bob, horn.id).await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let log = c.sound_log(&alice, ws).await;
    let expected = [
        (AuditAction::SoundAdded, "Airhorn"),
        (AuditAction::SoundRenamed, "Airhorn to Horn"),
        (AuditAction::SoundRemoved, "Horn"),
    ];
    assert_eq!(
        log,
        expected.map(|(what, detail)| (what, detail.to_owned()))
    );
}

/// "Add emoji, stickers and sounds" may be everyone's: it changes your own and those of
/// people below you, and whoever manages the workspace changes any.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_that_adds_emoji_adds_sounds_and_keeps_to_its_own(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (_, ada) = c.joined("ada", ws, "admin").await;
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let (kim_id, kim) = c.joined("kim", ws, "member").await;
    let everyone_adds = async |switches: &[&str]| {
        let sql = "UPDATE workspace_roles SET switches = $2 \
                   WHERE workspace_id = $1 AND builtin = 'everyone'";
        let q = sqlx::query(sql).bind(ws.as_uuid()).bind(switches);
        q.execute(&c.pool).await.unwrap();
    };
    everyone_adds(&["add_emoji"]).await;

    let kims = c.blip(&kim, ws, "Kim's").await;
    let renamed = c.rename(&kim, &kims, json!({ "name": "Boing" })).await;
    assert_eq!(renamed.status(), StatusCode::OK, "her own");
    for (maker, who, may) in [
        (&alice, &kim, false),
        (&mira, &kim, false),
        (&ada, &mira, false),
        (&kim, &mira, true),
        (&alice, &ada, true),
    ] {
        let made = c.blip(maker, ws, "Made").await;
        let renamed = c.rename(who, &made, json!({ "name": "Else" })).await;
        let removed = c.take_down(who, &made).await;
        let answers = (renamed.status(), removed);
        let expected = match may {
            true => (StatusCode::OK, StatusCode::NO_CONTENT),
            false => (StatusCode::FORBIDDEN, StatusCode::FORBIDDEN),
        };
        assert_eq!(answers, expected);
    }

    // Whoever manages the workspace keeps them all, also without the switch for emoji.
    everyone_adds(&["manage_workspace"]).await;
    let made = c.blip(&alice, ws, "Alice's").await;
    let renamed = c.rename(&kim, &made, json!({ "name": "Else" })).await;
    assert_eq!(renamed.status(), StatusCode::OK);
    assert_eq!(c.take_down(&kim, &made).await, StatusCode::NO_CONTENT);
    let adding = c
        .upload(&kim, ws, &[("name", "New")], recording(RATE))
        .await;
    assert_eq!(adding.status(), StatusCode::FORBIDDEN, "but adds none");

    // As with emoji: without the switch not even her own, and nothing once she's gone.
    everyone_adds(&[]).await;
    assert_eq!(c.take_down(&kim, &kims).await, StatusCode::FORBIDDEN);
    everyone_adds(&["add_emoji"]).await;
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(kim_id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.take_down(&kim, &kims).await, StatusCode::NOT_FOUND);
    assert_eq!(c.take_down(&mira, &kims).await, StatusCode::NO_CONTENT);
}

/// What was taken from someone while their request waited its turn is gone.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_is_made_a_member_meanwhile_changes_no_sound(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, ws) = (c.login("alice").await, c.s.ws_a);
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let horn = c.blip(&alice, ws, "Horn").await;
    let renaming = c.rename(&ada, &horn, json!({ "name": "Late" }));
    let r = c.demoted_meanwhile(ws, ada_id, renaming).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(c.sound_names(&alice, ws).await, ["Horn"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_is_a_few_seconds_of_opus_and_no_more(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        objects_dir: dir.path().to_owned(),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, ws) = (c.login("alice").await, c.s.ws_a);
    let name = [("name", "Long")];
    let long = added(c.upload(&alice, ws, &name, recording(5 * RATE)).await).await;
    assert_eq!(long.duration_ms, 5_000);
    assert_eq!(c.take_down(&alice, &long).await, StatusCode::NO_CONTENT);

    let mut cut_short = recording(RATE);
    cut_short.truncate(cut_short.len() - 20);
    let bad_files = [
        ("a moment over five seconds", recording(5 * RATE + 1)),
        ("not Opus", b"RIFF, and then some WAV".to_vec()),
        ("nothing", Vec::new()),
        ("cut short", cut_short),
    ];
    for (what, file) in bad_files {
        let r = c.upload(&alice, ws, &name, file).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
    }
    let large = recording_of(5 * RATE, 300);
    assert!(large.len() as u64 > MAX_BYTES);
    let r = c.upload(&alice, ws, &name, large).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);

    for (what, label) in [
        ("no name", vec![]),
        ("a blank name", vec![("name", " ")]),
        (
            "a long name",
            vec![("name", "123456789012345678901234567890123")],
        ),
        ("a hidden character", vec![("name", "Air\u{200b}horn")]),
        ("words for an emoji", vec![("name", "a"), ("emoji", "horn")]),
        ("a custom emoji", vec![("name", "a"), ("emoji", ":parrot:")]),
    ] {
        let r = c.upload(&alice, ws, &label, recording(RATE)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{what}");
        assert_eq!(error_code(r).await, "invalid_request", "{what}");
    }
    assert!(c.sound_names(&alice, ws).await.is_empty());
    assert_eq!(files_under(dir.path()), 0, "nothing refused is kept");
}

/// The files anywhere under `dir`.
fn files_under(dir: &std::path::Path) -> usize {
    let entries = std::fs::read_dir(dir).unwrap();
    entries
        .map(|e| e.unwrap().path())
        .map(|p| if p.is_dir() { files_under(&p) } else { 1 })
        .sum()
}

#[sqlx::test(migrations = "./migrations")]
async fn the_last_place_goes_to_one_of_two_added_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, ws) = (c.login("alice").await, c.s.ws_a);
    sqlx::query(
        "INSERT INTO sounds (id, workspace_id, name, size, duration_ms) \
         SELECT gen_random_uuid(), $1, 'Sound ' || n, 1, 1 FROM generate_series(1, $2) n",
    )
    .bind(ws.as_uuid())
    .bind(MAX_SOUNDS_PER_WORKSPACE as i32 - 1)
    .execute(&c.pool)
    .await
    .unwrap();
    let add = |name: &'static str| {
        let (c, alice) = (&c, &alice);
        async move {
            let label = [("name", name)];
            c.upload(alice, ws, &label, recording(RATE)).await.status()
        }
    };
    let (one, two) = tokio::join!(add("One"), add("Two"));
    let mut answers = [one, two];
    answers.sort();
    assert_eq!(answers, [StatusCode::CREATED, StatusCode::BAD_REQUEST]);
    assert_eq!(
        c.sound_names(&alice, ws).await.len(),
        MAX_SOUNDS_PER_WORKSPACE
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_is_banned_meanwhile_adds_no_sound(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, ws) = (c.login("alice").await, c.s.ws_a);
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let upload = c.upload(&ada, ws, &[("name", "Late")], recording(RATE));
    let r = c.banned_meanwhile(ws, ada_id, upload).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(c.sound_names(&alice, ws).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sound_reaches_the_devices_in_that_call_only(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    // Bob's laptop, dan in another room, kim reading along, and eve's older app.
    let laptop = c.login("bob").await;
    let mut laptops = c.gateway_with(&laptop, APP).await;
    let (_, dan) = c.joined("dan", p.ws, "member").await;
    let (_, kim) = c.joined("kim", p.ws, "member").await;
    let (_, eve) = c.joined("eve", p.ws, "member").await;
    let den = c.room(&p.alice, p.ws, "den", "public").await;
    let mut dans = c.gateway_with(&dan, APP).await;
    let mut kims = c.gateway_with(&kim, APP).await;
    let mut eves = c.gateway_with(&eve, &["resume.v1", "voice.v1"]).await;
    c.sit(&dan, den).await;
    c.sit(&eve, p.lounge).await;

    c.plays(&p.alice, p.horn.id).await;
    let played = (p.lounge, c.s.alice, p.horn.id);
    assert_eq!(told(&mut p.bobs).await, played);
    assert_eq!(told(&mut p.alices).await, played, "she hears her own");
    not_told(&mut laptops, "bob's call is on his other device").await;
    not_told(&mut dans, "dan is in another room").await;
    not_told(&mut kims, "kim is in no call").await;
    not_told(&mut eves, "eve's app doesn't know sounds").await;
    not_told(&mut p.bobs, "once is all").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_sound_of_the_rooms_workspace_from_the_device_in_it(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    let not_found = StatusCode::NOT_FOUND;

    let laptop = c.login("alice").await;
    let _laptops = c.gateway_with(&laptop, APP).await;
    let r = c.play(&laptop, p.horn.id).await;
    assert_eq!(r.status(), not_found, "the call is on her other device");
    let r = c.play(&p.alice, SoundId::new()).await;
    assert_eq!(r.status(), not_found, "no such sound");

    let carol = c.login("carol").await;
    let carols = c.blip(&carol, c.s.ws_b, "Carol's").await;
    let r = c.play(&p.alice, carols.id).await;
    assert_eq!(r.status(), not_found, "another workspace's");
    let _carols = c.gateway_with(&carol, APP).await;
    let r = c.play(&carol, carols.id).await;
    assert_eq!(r.status(), not_found, "carol is in no call");

    assert_eq!(c.turn(&p.alice, p.ws, false).await, StatusCode::NO_CONTENT);
    let r = c.play(&p.alice, p.horn.id).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "it's off");
    c.turn(&p.alice, p.ws, true).await;

    let old_app = c
        .post_json(
            &p.alice,
            "/v1/voice/sound",
            &json!({ "sound_id": p.horn.id }),
        )
        .await;
    assert_eq!(error_code(old_app).await, "unknown_endpoint");

    // A conversation has a call and no workspace.
    let body = json!({ "user_ids": [c.s.bob] });
    let r = c.post_json(&p.alice, "/v1/dms", &body).await;
    let dm: OpenDirectResponse = r.json().await.unwrap();
    c.sit(&p.alice, dm.direct.id).await;
    let r = c.play(&p.alice, p.horn.id).await;
    assert_eq!(r.status(), not_found, "a conversation's call has no sounds");
    not_told(&mut p.bobs, "nothing refused was played").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_speak_there_now_may_play(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let (c, bob) = (&p.c, p.c.s.bob);
    let quiet = json!({ "self_mute": true });
    assert!(c.sound(&p.bob, quiet).await.status().is_success());
    c.plays(&p.bob, p.horn.id).await;
    let played = (p.lounge, bob, p.horn.id);
    assert_eq!(told(&mut p.alices).await, played, "muted by himself");
    its_over().await;

    let refused = async |code: &str| {
        let r = c.play(&p.bob, p.horn.id).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{code}");
        assert_eq!(error_code(r).await, code);
    };
    let mute = format!("/v1/workspaces/{}/voice-mutes/{bob}", p.ws);
    let for_an_hour = json!({ "minutes": 60 });
    let r = c.ask(&p.alice, Method::PUT, &mute, &for_an_hour).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    refused("voice_muted").await;
    c.ask(&p.alice, Method::DELETE, &mute, &Value::Null).await;

    let done = c.time_out(&p.alice, p.ws, bob, 60).await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    refused("timed_out").await;
    // Written past the server, as nothing tells it: it reads who may speak at each press.
    sqlx::query("DELETE FROM member_timeouts")
        .execute(&c.pool)
        .await
        .unwrap();
    not_told(&mut p.alices, "nothing refused was played").await;
    c.plays(&p.bob, p.horn.id).await;
    assert_eq!(told(&mut p.alices).await, played);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_is_kept_out_of_the_room_neither_plays_nor_hears_there(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    let bob = c.s.bob;
    c.plays(&p.bob, p.horn.id).await;
    assert_eq!(told(&mut p.bobs).await, (p.lounge, bob, p.horn.id));
    assert_eq!(told(&mut p.alices).await, (p.lounge, bob, p.horn.id));
    its_over().await;

    let ban = c
        .http
        .put(c.url(&format!("/v1/channels/{}/bans/{bob}", p.lounge)))
        .header("yapp-features", "channel.bans.v1")
        .bearer_auth(&p.alice)
        .json(&json!({ "reason": "noise" }));
    assert_eq!(ban.send().await.unwrap().status(), StatusCode::NO_CONTENT);
    let r = c.play(&p.bob, p.horn.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    c.plays(&p.alice, p.horn.id).await;
    assert_eq!(
        told(&mut p.alices).await.1,
        c.s.alice,
        "not bob's before it"
    );
    not_told(&mut p.bobs, "bob is kept out").await;
}

/// The ban as it is a moment before the call hears of it: stored, and bob still seated.
#[sqlx::test(migrations = "./migrations")]
async fn a_press_goes_by_the_ban_and_not_by_the_seat(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    sqlx::query("INSERT INTO channel_bans (channel_id, user_id, reason) VALUES ($1, $2, '')")
        .bind(p.lounge.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.play(&p.bob, p.horn.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    not_told(&mut p.alices, "bob is kept out").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_keeps_sounds_apart_both_ways(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    let (kim_id, kim) = c.joined("kim", p.ws, "member").await;
    let mut kims = c.gateway_with(&kim, APP).await;
    c.sit(&kim, p.lounge).await;
    let block = format!("/v1/account/blocks/{}", c.s.bob);
    let r = c.ask(&p.alice, Method::PUT, &block, &Value::Null).await;
    assert!(r.status().is_success());

    c.plays(&p.alice, p.horn.id).await;
    assert_eq!(told(&mut kims).await.1, c.s.alice);
    assert_eq!(told(&mut p.alices).await.1, c.s.alice);
    not_told(&mut p.bobs, "she blocked him").await;
    c.plays(&p.bob, p.horn.id).await;
    assert_eq!(told(&mut kims).await.1, c.s.bob);
    assert_eq!(told(&mut p.bobs).await.1, c.s.bob, "he isn't told why not");
    not_told(&mut p.alices, "nor does she hear him").await;
    c.plays(&kim, p.horn.id).await;
    assert_eq!(told(&mut p.alices).await.1, kim_id);
    assert_eq!(told(&mut p.bobs).await.1, kim_id);
}

/// The answer says to wait, and how long.
async fn wait_of(r: Response) -> u64 {
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = r.headers()["retry-after"].to_str().unwrap().parse();
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "sounds");
    wait.unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn one_sound_at_a_time_and_one_each_ten_seconds(pool: PgPool) {
    let mut p = Party::with(pool, Config::default()).await;
    let c = &p.c;
    let label = [("name", "Long")];
    let long = c.upload(&p.alice, p.ws, &label, recording(2 * RATE)).await;
    let long = added(long).await;

    let (one, two) = tokio::join!(c.play(&p.alice, long.id), c.play(&p.bob, long.id));
    let (first, waits) = match one.status() {
        StatusCode::NO_CONTENT => (c.s.alice, two),
        _ => (c.s.bob, one),
    };
    assert_eq!(wait_of(waits).await, 2, "until it's over");
    assert_eq!(told(&mut p.bobs).await.1, first);
    not_told(&mut p.bobs, "two presses at once play one").await;

    // Whoever had to wait for it hasn't used up their turn; the other has.
    tokio::time::sleep(Duration::from_millis(1_700)).await;
    let (played, waited) = match first == c.s.alice {
        true => (&p.alice, &p.bob),
        false => (&p.bob, &p.alice),
    };
    assert!(wait_of(c.play(played, p.horn.id).await).await > 2);
    c.plays(waited, p.horn.id).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_room_has_so_many_a_minute_whoever_plays_them(pool: PgPool) {
    let config = Config {
        sounds_per_room: (2, Duration::from_secs(60)),
        ..often()
    };
    let p = Party::with(pool, config).await;
    let c = &p.c;
    c.plays(&p.alice, p.horn.id).await;
    its_over().await;
    c.plays(&p.bob, p.horn.id).await;
    its_over().await;
    assert!(wait_of(c.play(&p.alice, p.horn.id).await).await > 50);
    // Leaving and coming back doesn't start the minute over; another room has its own.
    c.ask(&p.alice, Method::DELETE, "/v1/voice", &Value::Null)
        .await;
    c.sit(&p.alice, p.lounge).await;
    assert!(wait_of(c.play(&p.alice, p.horn.id).await).await > 50);
    let den = c.room(&p.alice, p.ws, "den", "public").await;
    c.sit(&p.alice, den).await;
    c.plays(&p.alice, p.horn.id).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn the_switch_is_the_admins_and_starts_as_the_template_says(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, ws) = (c.login("alice").await, c.login("bob").await, c.s.ws_a);
    let on = async |token: &str, name: &str| {
        let list: ListWorkspacesResponse =
            c.get(token, "/v1/workspaces").await.json().await.unwrap();
        list.workspaces
            .iter()
            .find(|w| w.name == name)
            .unwrap()
            .soundboard
    };
    for (template, expected) in [
        ("friends", true),
        ("gaming", true),
        ("study", false),
        ("open_source", false),
        ("blank", false),
    ] {
        let body = json!({ "name": template, "template": template });
        let r = c.ask(&alice, Method::POST, "/v1/workspaces", &body).await;
        assert!(r.status().is_success(), "{template}");
        assert_eq!(on(&alice, template).await, expected, "{template}");
    }

    let (_, ada) = c.joined("ada", ws, "admin").await;
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let carol = c.login("carol").await;
    assert_eq!(c.turn(&bob, ws, true).await, StatusCode::FORBIDDEN);
    assert_eq!(c.turn(&mira, ws, true).await, StatusCode::FORBIDDEN);
    assert_eq!(c.turn(&carol, ws, true).await, StatusCode::NOT_FOUND);
    let mut bobs = c.gateway_with(&bob, APP).await;
    for enabled in [true, true, false] {
        assert_eq!(c.turn(&ada, ws, enabled).await, StatusCode::NO_CONTENT);
    }
    next_matching(&mut bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    let log = c.sound_log(&alice, ws).await;
    let changed = |to: &str| (AuditAction::SoundboardChanged, to.to_owned());
    assert_eq!(log, [changed("on"), changed("off")]);
}

#[sqlx::test(migrations = "./migrations")]
async fn members_are_told_when_the_sounds_change(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, ws) = (c.login("alice").await, c.login("bob").await, c.s.ws_a);
    let mut bobs = c.gateway_with(&bob, APP).await;
    let mut changed = async |what: &str| {
        let which = next_matching(&mut bobs, what, |f| match f {
            ServerFrame::SoundsChanged { workspace_id } => Some(workspace_id),
            _ => None,
        });
        assert_eq!(which.await, ws, "{what}");
    };
    let horn = c.blip(&alice, ws, "Airhorn").await;
    changed("one added").await;
    let r = c.rename(&alice, &horn, json!({ "name": "Horn" })).await;
    assert_eq!(r.status(), StatusCode::OK);
    changed("renamed").await;
    assert_eq!(c.take_down(&alice, &horn).await, StatusCode::NO_CONTENT);
    changed("taken down").await;
}
