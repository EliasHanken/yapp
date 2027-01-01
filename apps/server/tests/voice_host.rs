//! Hosting voice (`voice.host.v1`, T84): moving people between a workspace's voice rooms,
//! disconnecting them and muting them for everyone. A move needs a seat that exists, two
//! rooms both people may join, and an app that can say who did it; mute and deafen travel
//! with the person, share and camera don't.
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

use media::{ALL, Asked, FakeMedia, eventually};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, database_now, error_code, next_matching};
use voice::VOICE_APP;
use yapp_domain::{ChannelId, MAX_VOICE_PARTICIPANTS, SessionId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, WorkspaceDto};
use yapp_protocol::share::MediaSource;
use yapp_protocol::voice_host::{HeldBackBy, MoveOutcome, MovePeopleResponse};
use yapp_server::app::Config;
use yapp_server::hub::{Arrival, EncodedFrame, Hub, KillSwitch, Registration};
use yapp_server::media::Occupant;

const HOST_APP: &[&str] = &[
    "resume.v1",
    "directory.v1",
    "voice.v1",
    "moderation.v1",
    "voice.host.v1",
];
const NEVER: Duration = Duration::from_secs(3600);
/// What someone may show who may not be heard: no microphone, and no sound of a share.
const SHOWN: [MediaSource; 3] = [
    MediaSource::ScreenShare,
    MediaSource::Camera,
    MediaSource::SecondScreen,
];

impl Ctx {
    /// Ask to move `people` from one room to another, and the raw answer.
    async fn ask_to_move(
        &self,
        token: &str,
        (from, to): (ChannelId, ChannelId),
        people: &[UserId],
    ) -> reqwest::Response {
        let body = json!({ "to": to, "user_ids": people });
        let path = format!("/v1/channels/{from}/voice/move");
        self.ask(token, Method::POST, &path, &body).await
    }

    /// Move one person, and what became of it.
    async fn move_one(
        &self,
        token: &str,
        rooms: (ChannelId, ChannelId),
        person: UserId,
    ) -> MoveOutcome {
        let r = self.ask_to_move(token, rooms, &[person]).await;
        assert_eq!(r.status(), StatusCode::OK);
        let people = r.json::<MovePeopleResponse>().await.unwrap().people;
        assert_eq!((people.len(), people[0].user_id), (1, person));
        people[0].outcome
    }

    async fn disconnect(&self, token: &str, room: ChannelId, user: UserId) -> StatusCode {
        let path = format!("/v1/channels/{room}/voice/{user}");
        let r = self.ask(token, Method::DELETE, &path, &json!({})).await;
        r.status()
    }

    async fn mute(&self, token: &str, ws: WorkspaceId, user: UserId, minutes: u32) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/voice-mutes/{user}");
        let body = json!({ "minutes": minutes });
        self.ask(token, Method::PUT, &path, &body).await.status()
    }

    async fn unmute(&self, token: &str, ws: WorkspaceId, user: UserId) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/voice-mutes/{user}");
        let r = self.ask(token, Method::DELETE, &path, &json!({})).await;
        r.status()
    }

    async fn everyone_moves(&self, token: &str, ws: WorkspaceId, on: bool) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/voice-settings");
        let body = json!({ "everyone_moves": on });
        self.ask(token, Method::PUT, &path, &body).await.status()
    }

    /// The audit log's voice entries as `token` reads them, oldest first.
    async fn voice_log(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String)> {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/audit")).await;
        assert_eq!(r.status(), StatusCode::OK);
        let log = r.json::<AuditLogResponse>().await.unwrap().entries;
        let voice = [
            AuditAction::VoiceMoved,
            AuditAction::VoiceDisconnected,
            AuditAction::VoiceMuted,
            AuditAction::VoiceUnmuted,
            AuditAction::VoiceSettingsChanged,
        ];
        let mut entries: Vec<_> = log
            .into_iter()
            .filter(|e| voice.contains(&e.action))
            .map(|e| (e.action, e.detail))
            .collect();
        entries.reverse();
        entries
    }
}

/// Someone in the workspace, with an app connected.
struct Person {
    id: UserId,
    token: String,
    ws: Ws,
}

/// Workspace A with two rooms: alice owns it, mira moderates, bob and kim are members.
struct Hall {
    c: Ctx,
    media: Arc<FakeMedia>,
    lounge: ChannelId,
    studio: ChannelId,
    alice: Person,
    mira: Person,
    bob: Person,
    kim: Person,
}

impl Hall {
    async fn open(pool: PgPool) -> Hall {
        Hall::with(pool, |_| {}).await
    }

    async fn with(pool: PgPool, change: impl FnOnce(&mut Config)) -> Hall {
        let media = FakeMedia::new();
        let mut config = media.config(NEVER);
        change(&mut config);
        let c = Ctx::with_config(pool, config).await;
        let ws = c.s.ws_a;
        let alice = person(&c, c.s.alice, c.login("alice").await, HOST_APP).await;
        let bob = person(&c, c.s.bob, c.login("bob").await, HOST_APP).await;
        let (id, token) = c.joined("mira", ws, "moderator").await;
        let mira = person(&c, id, token, HOST_APP).await;
        let (id, token) = c.joined("kim", ws, "member").await;
        let kim = person(&c, id, token, HOST_APP).await;
        let lounge = c.room(&alice.token, ws, "lounge", "public").await;
        let studio = c.room(&alice.token, ws, "studio", "public").await;
        Hall {
            c,
            media,
            lounge,
            studio,
            alice,
            mira,
            bob,
            kim,
        }
    }

    /// From the lounge to the studio.
    fn over(&self) -> (ChannelId, ChannelId) {
        (self.lounge, self.studio)
    }

    fn where_is(&self, person: &Person) -> Option<ChannelId> {
        self.c.srv.state().hub.voice_channel_of(person.id)
    }

    /// `person` sits in `room`, connected to its media room.
    async fn seat(&self, person: &Person, room: ChannelId) {
        let pass = self.c.sit(&person.token, room).await.media.expect("a pass");
        assert!(self.media.enter(&pass));
    }
}

async fn person(c: &Ctx, id: UserId, token: String, app: &[&str]) -> Person {
    let ws = c.gateway_with(&token, app).await;
    Person { id, token, ws }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_move_keeps_mute_and_ends_share_and_camera(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    h.seat(&h.bob, h.lounge).await;
    let quiet = json!({ "self_mute": true, "self_deaf": true });
    assert!(h.c.sound(&h.bob.token, quiet).await.status().is_success());
    assert!(h.c.share(&h.bob.token).await.status().is_success());
    assert!(h.c.camera_on(&h.bob.token).await.status().is_success());

    let outcome = h.c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    assert_eq!(outcome, MoveOutcome::Moved);

    assert!(h.c.seat(h.lounge, h.bob.id).is_none());
    let seat = h.c.seat(h.studio, h.bob.id).expect("in the studio");
    assert!(seat.self_mute && seat.self_deaf, "both travel with him");
    assert!(
        !seat.camera && seat.sharing.is_none(),
        "a new room: his to decide"
    );
    // His app hears who, from where and to where, before its seat changes.
    let first = next_matching(&mut h.bob.ws, "the move", |f| match f {
        ServerFrame::VoiceSeat {
            channel_id: Some(room),
        } if room == h.studio => Some(None),
        ServerFrame::VoiceMoved { by, from, to } => Some(Some((by, from, to))),
        _ => None,
    })
    .await;
    assert_eq!(first, Some((h.mira.id, h.lounge, h.studio)));
    next_matching(&mut h.bob.ws, "his new seat", |f| match f {
        ServerFrame::VoiceSeat { channel_id } => (channel_id == Some(h.studio)).then_some(()),
        _ => None,
    })
    .await;
    // Out of the old media room, and a fresh pass is for the new one.
    let out = eventually(|| h.media.may_send(h.bob.id, h.lounge).is_none()).await;
    assert!(out);
    let pass = h.c.media_pass(&h.bob.token).await;
    let pass: yapp_protocol::http::MediaGrantDto = pass.json().await.unwrap();
    assert_eq!(pass.room, h.studio.to_string());
    // An open microphone stays as he left it too.
    h.seat(&h.kim, h.lounge).await;
    h.c.move_one(&h.mira.token, h.over(), h.kim.id).await;
    assert!(!h.c.seat(h.studio, h.kim.id).unwrap().self_mute);
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_host_whom(pool: PgPool) {
    let h = Hall::with(pool, |c| {
        c.voice_hosting_per_user = (1000, Duration::from_secs(60));
        c.voice_moves_per_person = (1000, Duration::from_secs(60));
    })
    .await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    let (id, token) = c.joined("ada", ws, "admin").await;
    let ada = person(c, id, token, HOST_APP).await;
    let (id, token) = c.joined("max", ws, "moderator").await;
    let max = person(c, id, token, HOST_APP).await;
    let everyone = [
        (&h.alice, 3),
        (&ada, 2),
        (&h.mira, 1),
        (&max, 1),
        (&h.bob, 0),
        (&h.kim, 0),
    ];

    for everyone_moves in [false, true] {
        let set = c.everyone_moves(&h.alice.token, ws, everyone_moves).await;
        assert_eq!(set, StatusCode::NO_CONTENT);
        for (host, host_rank) in &everyone {
            for (target, target_rank) in &everyone {
                if host.id == target.id {
                    continue;
                }
                let what = format!("{host_rank} on {target_rank}, everyone {everyone_moves}");
                let reaches = host_rank >= target_rank;
                c.sit(&target.token, h.lounge).await;

                // Moving: moderators and up, or everyone; never someone above.
                let r = c.ask_to_move(&host.token, h.over(), &[target.id]).await;
                if *host_rank > 0 || everyone_moves {
                    let answer: MovePeopleResponse = r.json().await.unwrap();
                    let expected = match reaches {
                        true => MoveOutcome::Moved,
                        false => MoveOutcome::AboveYou,
                    };
                    assert_eq!(answer.people[0].outcome, expected, "{what}");
                } else {
                    assert_eq!(r.status(), StatusCode::FORBIDDEN, "{what}");
                }

                // Disconnecting and muting are never everyone's.
                let hosts = *host_rank > 0 && reaches;
                let expected = match hosts {
                    true => StatusCode::NO_CONTENT,
                    false => StatusCode::FORBIDDEN,
                };
                c.sit(&target.token, h.lounge).await;
                assert_eq!(
                    c.mute(&host.token, ws, target.id, 15).await,
                    expected,
                    "{what}"
                );
                let seat = c.seat(h.lounge, target.id).unwrap();
                assert_eq!(seat.muted_by_staff, hosts, "{what}");
                assert_eq!(
                    c.unmute(&host.token, ws, target.id).await,
                    expected,
                    "{what}"
                );
                let gone = c.disconnect(&host.token, h.lounge, target.id).await;
                assert_eq!(gone, expected, "{what}");
                assert_eq!(h.where_is(target).is_none(), hosts, "{what}");
            }
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_timed_out_host_hosts_nobody(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    c.everyone_moves(&h.alice.token, ws, true).await;
    h.seat(&h.kim, h.lounge).await;
    for host in [&h.mira, &h.bob] {
        let done = c.time_out(&h.alice.token, ws, host.id, 60).await;
        assert_eq!(done, StatusCode::NO_CONTENT);
        let r = c.ask_to_move(&host.token, h.over(), &[h.kim.id]).await;
        assert_eq!(error_code(r).await, "timed_out");
    }
    for refused in [
        c.disconnect(&h.mira.token, h.lounge, h.kim.id).await,
        c.mute(&h.mira.token, ws, h.kim.id, 15).await,
        c.unmute(&h.mira.token, ws, h.kim.id).await,
    ] {
        assert_eq!(refused, StatusCode::FORBIDDEN);
    }
    assert_eq!(h.where_is(&h.kim), Some(h.lounge));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_lockdowns_newcomers_move_nobody_where_everyone_may(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    c.everyone_moves(&h.alice.token, ws, true).await;
    h.seat(&h.kim, h.lounge).await;
    // Everyone here joined within the hour.
    assert!(c.lock_down(&h.alice.token, ws).await.status().is_success());
    let r = c.ask_to_move(&h.bob.token, h.over(), &[h.kim.id]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let moved = c.move_one(&h.mira.token, h.over(), h.kim.id).await;
    assert_eq!(moved, MoveOutcome::Moved, "a moderator still sorts them");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_is_moved_where_they_cant_join(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    let den = c.room(&h.alice.token, ws, "den", "private").await;
    h.seat(&h.bob, h.lounge).await;
    // Alice made the den and is in it; bob isn't.
    let refused = c.move_one(&h.alice.token, (h.lounge, den), h.bob.id).await;
    assert_eq!(refused, MoveOutcome::CannotJoin);
    assert_eq!(h.where_is(&h.bob), Some(h.lounge));

    // Mira can't see it: it isn't there for her, either way round, whether or not she
    // may move people at all, just like a room that never was.
    let nowhere = ChannelId::new();
    for token in [&h.mira.token, &h.kim.token] {
        for rooms in [
            (h.lounge, den),
            (den, h.lounge),
            (h.lounge, nowhere),
            (nowhere, h.lounge),
        ] {
            let r = c.ask_to_move(token, rooms, &[h.bob.id]).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
            assert_eq!(error_code(r).await, "not_found");
        }
        for room in [den, nowhere] {
            let gone = c.disconnect(token, room, h.bob.id).await;
            assert_eq!(gone, StatusCode::NOT_FOUND);
        }
    }

    // Only between two voice rooms of one workspace.
    let elsewhere = c
        .room(&h.alice.token, h.another_workspace().await, "hub", "public")
        .await;
    for to in [c.s.a_general, elsewhere, h.lounge] {
        let r = c
            .ask_to_move(&h.alice.token, (h.lounge, to), &[h.bob.id])
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    // One to a full room's worth of people at once.
    let crowd: Vec<UserId> = (0..26).map(|_| UserId::new()).collect();
    for people in [&crowd[..0], &crowd[..]] {
        let r = c.ask_to_move(&h.alice.token, h.over(), people).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
}

impl Hall {
    /// Another workspace of alice's.
    async fn another_workspace(&self) -> WorkspaceId {
        let body = json!({ "name": "Elsewhere" });
        let r = self
            .c
            .post_json(&self.alice.token, "/v1/workspaces", &body)
            .await;
        assert!(r.status().is_success());
        let made: Value = r.json().await.unwrap();
        serde_json::from_value(made["workspace"]["id"].clone()).unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_full_room_takes_nobody_more(pool: PgPool) {
    let h = Hall::open(pool).await;
    let hub = &h.c.srv.state().hub;
    let guests: Vec<_> = (0..MAX_VOICE_PARTICIPANTS)
        .map(|_| sit_a_guest(hub, h.studio))
        .collect();
    h.seat(&h.bob, h.lounge).await;
    let moved = h.c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    assert_eq!(moved, MoveOutcome::RoomFull);
    assert_eq!(h.where_is(&h.bob), Some(h.lounge), "he stays where he was");
    let log = h.c.voice_log(&h.alice.token, h.c.s.ws_a).await;
    assert_eq!(log, [], "nothing happened");
    drop(guests);
}

/// Someone made up sits in `room`: their connection, there as long as it's kept.
fn sit_a_guest(hub: &Hub, room: ChannelId) -> tokio::sync::mpsc::Receiver<EncodedFrame> {
    let (user, session) = (UserId::new(), SessionId::new());
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    hub.register(Registration {
        conn: hub.next_conn_id(),
        user,
        session,
        channels: vec![room],
        channels_as_of: std::time::Instant::now(),
        tx,
        kill: KillSwitch::new(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: true,
        wants_typing: false,
        wants_directory: true,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
        wants_youtube_cards: false,
    });
    let arrival = Arrival::new(hub.seat_turn(), false, false);
    hub.join_voice(user, session, room, arrival).unwrap();
    rx
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_call_looks_like_no_call(pool: PgPool) {
    let h = Hall::open(pool).await;
    let c = &h.c;
    // Bob calls kim in their conversation; mira is in no call, and nobody has the last id.
    let body = json!({ "user_ids": [h.kim.id] });
    let r = c.post_json(&h.bob.token, "/v1/dms", &body).await;
    assert!(r.status().is_success(), "{}", r.status());
    let dm: Value = r.json().await.unwrap();
    let dm: ChannelId = serde_json::from_value(dm["direct"]["id"].clone()).unwrap();
    c.sit(&h.bob.token, dm).await;
    c.sit(&h.kim.token, h.studio).await;

    let people = [h.bob.id, h.kim.id, h.mira.id, UserId::new()];
    let r = c.ask_to_move(&h.alice.token, h.over(), &people).await;
    let answer: MovePeopleResponse = r.json().await.unwrap();
    let outcomes: Vec<_> = answer.people.iter().map(|p| p.outcome).collect();
    assert_eq!(outcomes, [MoveOutcome::NotThere; 4]);
    assert_eq!(h.where_is(&h.bob), Some(dm), "his call goes on");
    assert_eq!(
        h.where_is(&h.kim),
        Some(h.studio),
        "a slow drag catches nobody"
    );
    for person in people {
        let gone = c.disconnect(&h.alice.token, h.lounge, person).await;
        assert_eq!(gone, StatusCode::NOT_FOUND);
    }
    // Nor can someone in it use the conversation as a room to move from.
    let r = c
        .ask_to_move(&h.bob.token, (dm, h.lounge), &[h.bob.id])
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_old_app_isnt_moved(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    let ws = h.c.s.ws_a;
    // Bob's app from before the feature is in the call; his new one only looks on.
    let (token, new) = (h.c.login("bob").await, h.bob.token.clone());
    let mut old = h.c.gateway_with(&token, VOICE_APP).await;
    h.c.sit(&token, h.lounge).await;
    let outcome = h.c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    assert_eq!(outcome, MoveOutcome::AppTooOld);
    assert_eq!(h.where_is(&h.bob), Some(h.lounge));

    // A mute and a disconnect work on it, without frames it wouldn't know.
    assert_eq!(
        h.c.mute(&h.mira.token, ws, h.bob.id, 15).await,
        StatusCode::NO_CONTENT
    );
    let gone = h.c.disconnect(&h.mira.token, h.lounge, h.bob.id).await;
    assert_eq!(gone, StatusCode::NO_CONTENT);
    next_matching(&mut old, "its seat going", |f| match f {
        ServerFrame::VoiceSeat { channel_id: None } => Some(()),
        ServerFrame::VoiceRights { .. } | ServerFrame::VoiceDisconnected { .. } => {
            panic!("a frame an old app never asked for: {f:?}")
        }
        _ => None,
    })
    .await;

    // The routes aren't there for an app that doesn't name the feature.
    let body = json!({ "to": h.studio, "user_ids": [h.bob.id] });
    let path = format!("/v1/channels/{}/voice/move", h.lounge);
    let r = h.c.post_json(&h.mira.token, &path, &body).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    for path in [
        format!("/v1/workspaces/{ws}/voice-mutes/{}", h.bob.id),
        format!("/v1/workspaces/{ws}/voice-settings"),
    ] {
        let body = json!({ "minutes": 15, "everyone_moves": true });
        let r = h.c.put_json(&h.alice.token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
    }

    // On his new device he can be.
    h.c.sit(&new, h.lounge).await;
    let outcome = h.c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    assert_eq!(outcome, MoveOutcome::Moved);
    next_matching(&mut h.bob.ws, "who moved him", |f| match f {
        ServerFrame::VoiceMoved { by, .. } => Some(by),
        _ => None,
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_losing_their_connection_stays_where_they_are(pool: PgPool) {
    let h = Hall::open(pool).await;
    h.seat(&h.bob, h.lounge).await;
    let hub = &h.c.srv.state().hub;
    let before = hub.connection_count();
    drop(h.bob.ws);
    assert!(eventually(|| hub.connection_count() < before).await);
    let outcome =
        h.c.move_one(&h.mira.token, (h.lounge, h.studio), h.bob.id)
            .await;
    assert_eq!(outcome, MoveOutcome::Reconnecting);
    assert_eq!(hub.voice_channel_of(h.bob.id), Some(h.lounge));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_whole_room_moves_at_once_yourself_included(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    for person in [&h.mira, &h.bob, &h.kim] {
        h.seat(person, h.lounge).await;
    }
    // Named twice is moved once.
    let people = [h.mira.id, h.bob.id, h.kim.id, h.bob.id];
    let r = h.c.ask_to_move(&h.mira.token, h.over(), &people).await;
    let answer: MovePeopleResponse = r.json().await.unwrap();
    let moved: Vec<_> = answer
        .people
        .iter()
        .map(|p| (p.user_id, p.outcome))
        .collect();
    let all = [h.mira.id, h.bob.id, h.kim.id].map(|p| (p, MoveOutcome::Moved));
    assert_eq!(moved, all);
    // Nobody tells mira she moved herself, and it isn't an act on anyone.
    next_matching(&mut h.mira.ws, "her new seat", |f| match f {
        ServerFrame::VoiceMoved { .. } => panic!("she knows"),
        ServerFrame::VoiceSeat { channel_id } => (channel_id == Some(h.studio)).then_some(()),
        _ => None,
    })
    .await;
    let log = h.c.voice_log(&h.alice.token, h.c.s.ws_a).await;
    assert_eq!(log.len(), 2, "one for bob and one for kim: {log:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn two_hosts_at_once_move_someone_once(pool: PgPool) {
    let h = Hall::open(pool).await;
    let attic =
        h.c.room(&h.alice.token, h.c.s.ws_a, "attic", "public")
            .await;
    for round in 0..10 {
        h.c.sit(&h.bob.token, h.lounge).await;
        let (one, two) = tokio::join!(
            h.c.move_one(&h.mira.token, h.over(), h.bob.id),
            h.c.move_one(&h.alice.token, (h.lounge, attic), h.bob.id),
        );
        let expected = match (one, two) {
            (MoveOutcome::Moved, MoveOutcome::NotThere) => h.studio,
            (MoveOutcome::NotThere, MoveOutcome::Moved) => attic,
            other => panic!("round {round}: {other:?}"),
        };
        assert_eq!(h.where_is(&h.bob), Some(expected));
        assert!(h.c.seat(h.lounge, h.bob.id).is_none());
    }
    let log = h.c.voice_log(&h.alice.token, h.c.s.ws_a).await;
    assert_eq!(log.len(), 10, "a move that didn't happen isn't in the log");
}

/// A host's account: their move stops on it when it's written down, just before the seat
/// moves, with where the person was and what they may do already read.
const HOST: &str = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";

#[sqlx::test(migrations = "./migrations")]
async fn moved_while_leaving_leaves(pool: PgPool) {
    let h = Hall::open(pool).await;
    let c = &h.c;
    c.sit(&h.bob.token, h.lounge).await;
    let held = c.hold(HOST, &[h.mira.id.as_uuid()]).await;
    let moving = c.move_one(&h.mira.token, h.over(), h.bob.id);
    let nothing = json!({});
    let leaving = c.ask(&h.bob.token, Method::DELETE, "/v1/voice", &nothing);
    let (outcome, left) = c.overtaken(held, moving, leaving).await;
    assert_eq!(left.status(), StatusCode::NO_CONTENT);
    assert_eq!(outcome, MoveOutcome::NotThere);
    assert_eq!(h.where_is(&h.bob), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn timed_out_while_being_moved_arrives_silenced(pool: PgPool) {
    let h = Hall::open(pool).await;
    let c = &h.c;
    c.sit(&h.bob.token, h.lounge).await;
    let held = c.hold(HOST, &[h.mira.id.as_uuid()]).await;
    let moving = c.move_one(&h.mira.token, h.over(), h.bob.id);
    let timing_out = c.time_out(&h.alice.token, c.s.ws_a, h.bob.id, 60);
    let (outcome, timed_out) = c.overtaken(held, moving, timing_out).await;
    assert_eq!(timed_out, StatusCode::NO_CONTENT);
    assert_eq!(outcome, MoveOutcome::Moved);
    // Nor can he unmute himself there.
    let unmute = json!({ "self_mute": false, "self_deaf": false });
    let refused = c.sound(&h.bob.token, unmute).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(refused).await, "timed_out");
    assert!(c.seat(h.studio, h.bob.id).unwrap().self_mute);
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_shut_out_while_being_moved_isnt_in_the_room(pool: PgPool) {
    let h = Hall::open(pool).await;
    let c = &h.c;
    let den = c.room(&h.alice.token, c.s.ws_a, "den", "private").await;
    yapp_server::testing::add_channel_member(&c.pool, den, h.bob.id).await;
    c.sit(&h.bob.token, h.lounge).await;
    let held = c.hold(HOST, &[h.alice.id.as_uuid()]).await;
    let moving = c.move_one(&h.alice.token, (h.lounge, den), h.bob.id);
    let shutting_out = async {
        let out = format!("/v1/channels/{den}/members/{}", h.bob.id);
        let done = c.delete(&h.alice.token, &out).await.status();
        // That closed his connection, and his app is back before the move goes on.
        (done, c.gateway_with(&h.bob.token, HOST_APP).await)
    };
    let (outcome, (shut_out, _app)) = c.overtaken(held, moving, shutting_out).await;
    assert_eq!(shut_out, StatusCode::NO_CONTENT);
    assert_eq!(outcome, MoveOutcome::Moved, "from the lounge");
    assert_eq!(h.where_is(&h.bob), None, "but not into the den");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_is_thrown_around(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, back) = (&h.c, (h.studio, h.lounge));
    h.seat(&h.bob, h.lounge).await;
    // A move that didn't happen doesn't count against anyone.
    for _ in 0..5 {
        let outcome = c.move_one(&h.mira.token, back, h.bob.id).await;
        assert_eq!(outcome, MoveOutcome::NotThere);
    }
    // Moderators and up may as often as they need; it doesn't count for others.
    for (host, rooms) in [(&h.mira, h.over()), (&h.alice, back)].repeat(2) {
        let outcome = c.move_one(&host.token, rooms, h.bob.id).await;
        assert_eq!(outcome, MoveOutcome::Moved);
    }
    // Where everyone may, three in a minute by all members together.
    c.everyone_moves(&h.alice.token, c.s.ws_a, true).await;
    let (_, lea) = c.joined("lea", c.s.ws_a, "member").await;
    for (host, rooms) in [
        (&h.kim.token, h.over()),
        (&lea, back),
        (&h.kim.token, h.over()),
    ] {
        let outcome = c.move_one(host, rooms, h.bob.id).await;
        assert_eq!(outcome, MoveOutcome::Moved);
    }
    let outcome = c.move_one(&lea, back, h.bob.id).await;
    assert_eq!(outcome, MoveOutcome::TooOften);
    assert_eq!(h.where_is(&h.bob), Some(h.studio));
    // And that keeps no moderator from putting it right.
    for rooms in [back, h.over()] {
        let outcome = c.move_one(&h.mira.token, rooms, h.bob.id).await;
        assert_eq!(outcome, MoveOutcome::Moved);
    }
    // It holds nobody else back, and he goes where he likes.
    h.seat(&h.kim, h.lounge).await;
    let outcome = c.move_one(&h.mira.token, h.over(), h.kim.id).await;
    assert_eq!(outcome, MoveOutcome::Moved);
    c.sit(&h.bob.token, h.lounge).await;
    assert_eq!(h.where_is(&h.bob), Some(h.lounge));
}

#[sqlx::test(migrations = "./migrations")]
async fn hosting_is_limited_all_together(pool: PgPool) {
    let h = Hall::with(pool, |c| {
        c.voice_hosting_per_user = (3, Duration::from_secs(60));
    })
    .await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    h.seat(&h.bob, h.lounge).await;
    c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    c.mute(&h.mira.token, ws, h.bob.id, 15).await;
    c.unmute(&h.mira.token, ws, h.bob.id).await;
    let back = (h.studio, h.lounge);
    let r = c.ask_to_move(&h.mira.token, back, &[h.bob.id]).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "voice_host");
    let gone = c.disconnect(&h.mira.token, h.studio, h.bob.id).await;
    assert_eq!(gone, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(h.where_is(&h.bob), Some(h.studio));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_disconnected_person_hears_who_and_may_come_back(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    h.seat(&h.bob, h.lounge).await;
    // Past the seat he was told of as he connected: none.
    let lounge = h.lounge;
    next_matching(&mut h.bob.ws, "his seat", |f| {
        matches!(f, ServerFrame::VoiceSeat { channel_id } if channel_id == Some(lounge))
            .then_some(())
    })
    .await;
    let gone = h.c.disconnect(&h.mira.token, h.lounge, h.bob.id).await;
    assert_eq!(gone, StatusCode::NO_CONTENT);
    let (by, room) = next_matching(&mut h.bob.ws, "who did it", |f| match f {
        ServerFrame::VoiceSeat { channel_id: None } => panic!("the reason comes first"),
        ServerFrame::VoiceDisconnected { by, channel_id } => Some((by, channel_id)),
        _ => None,
    })
    .await;
    assert_eq!((by, room), (h.mira.id, h.lounge));
    assert!(h.where_is(&h.bob).is_none());
    let out = eventually(|| h.media.may_send(h.bob.id, h.lounge).is_none()).await;
    assert!(out);
    h.seat(&h.bob, h.lounge).await;
    // Yourself: that's leaving.
    h.seat(&h.mira, h.lounge).await;
    let own = h.c.disconnect(&h.mira.token, h.lounge, h.mira.id).await;
    assert_eq!(own, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mute_stops_the_microphone_only_and_survives_rejoining(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    let ws = h.c.s.ws_a;
    h.seat(&h.bob, h.lounge).await;
    assert!(h.c.share(&h.bob.token).await.status().is_success());
    assert!(h.c.camera_on(&h.bob.token).await.status().is_success());

    assert_eq!(
        h.c.mute(&h.mira.token, ws, h.bob.id, 60).await,
        StatusCode::NO_CONTENT
    );
    let seat = h.c.seat(h.lounge, h.bob.id).unwrap();
    assert!(seat.self_mute && seat.muted_by_staff);
    assert!(seat.camera && seat.sharing.is_some(), "those go on");
    let narrowed = eventually(|| h.media.may_send(h.bob.id, h.lounge) == Some(SHOWN.to_vec()));
    assert!(narrowed.await, "{:?}", h.media.may_send(h.bob.id, h.lounge));
    // His app can say why, and until when.
    let (sources, reason, until) = next_matching(&mut h.bob.ws, "his rights", |f| match f {
        ServerFrame::VoiceRights {
            channel_id,
            sources,
            reason,
            until,
        } if channel_id == h.lounge => Some((sources, reason, until)),
        _ => None,
    })
    .await;
    assert_eq!((sources, reason), (SHOWN.to_vec(), Some(HeldBackBy::Mute)));
    let left = until.unwrap() - database_now(&h.c.pool).await;
    assert!(
        (59..=60).contains(&(left.whole_seconds() / 60 + 1)),
        "{left}"
    );
    let unmute = json!({ "self_mute": false });
    let refused = h.c.sound(&h.bob.token, unmute.clone()).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(error_code(refused).await, "voice_muted");

    // Leaving and coming back, there or in another room, doesn't lift it; nor does a move.
    h.c.srv.state().hub.leave_voice(h.bob.id);
    let joined = h.c.sit(&h.bob.token, h.lounge).await;
    assert_eq!(joined.media.unwrap().sources, SHOWN);
    assert!(
        joined
            .states
            .iter()
            .all(|s| s.self_mute && s.muted_by_staff)
    );
    h.c.move_one(&h.mira.token, h.over(), h.bob.id).await;
    let seat = h.c.seat(h.studio, h.bob.id).unwrap();
    assert!(seat.self_mute && seat.muted_by_staff);

    // Lifted: he may again, and nothing opened by itself.
    assert_eq!(
        h.c.unmute(&h.mira.token, ws, h.bob.id).await,
        StatusCode::NO_CONTENT
    );
    let seat = h.c.seat(h.studio, h.bob.id).unwrap();
    assert!(seat.self_mute && !seat.muted_by_staff);
    let done = h.c.sound(&h.bob.token, unmute).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    // Not for people outside, nor for any length of time, nor yourself.
    let carol = h.c.mute(&h.mira.token, ws, h.c.s.carol, 15).await;
    assert_eq!(carol, StatusCode::NOT_FOUND);
    let odd = h.c.mute(&h.mira.token, ws, h.bob.id, 20).await;
    assert_eq!(odd, StatusCode::BAD_REQUEST);
    let own = h.c.mute(&h.mira.token, ws, h.mira.id, 15).await;
    assert_eq!(own, StatusCode::BAD_REQUEST);
    let own = h.c.unmute(&h.mira.token, ws, h.mira.id).await;
    assert_eq!(own, StatusCode::BAD_REQUEST, "nor out of one of your own");
}

#[sqlx::test(migrations = "./migrations")]
async fn heard_again_without_losing_a_share_on_an_app_that_can(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    let ws = h.c.s.ws_a;
    // Kim's app is from before the feature.
    let old = h.c.login("kim").await;
    let _old_ws = h.c.gateway_with(&old, VOICE_APP).await;
    h.seat(&h.bob, h.lounge).await;
    assert!(h.media.enter(&h.c.sit(&old, h.lounge).await.media.unwrap()));
    for person in [h.bob.id, h.kim.id] {
        h.c.mute(&h.mira.token, ws, person, 15).await;
        let narrowed = eventually(|| h.media.may_send(person, h.lounge) == Some(SHOWN.to_vec()));
        assert!(narrowed.await);
        h.c.unmute(&h.mira.token, ws, person).await;
    }
    // Bob's publishes its microphone again when told it may; kim's does so only as it
    // connects, so it's let go to come back.
    let widened = eventually(|| h.media.may_send(h.bob.id, h.lounge) == Some(ALL.to_vec())).await;
    assert!(widened);
    let who = Occupant::of(h.bob.id, h.lounge);
    assert!(
        !h.media
            .asked_about(h.bob.id, h.lounge)
            .contains(&Asked::Evict(who))
    );
    assert!(eventually(|| h.media.may_send(h.kim.id, h.lounge).is_none()).await);
    next_matching(&mut h.bob.ws, "all of it back", |f| match f {
        ServerFrame::VoiceRights {
            sources,
            reason: None,
            until: None,
            ..
        } => (sources == ALL).then_some(()),
        _ => None,
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mute_holds_though_whoever_asked_for_it_hung_up(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    h.seat(&h.bob, h.lounge).await;
    let muted = || c.seat(h.lounge, h.bob.id).unwrap().muted_by_staff;
    c.hang_up_on(c.mute(&h.mira.token, ws, h.bob.id, 60)).await;
    assert!(eventually(muted).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_apps_bot_isnt_muted(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    sqlx::query("UPDATE users SET kind = 'bot' WHERE id = $1")
        .bind(h.kim.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let path = format!("/v1/workspaces/{ws}/voice-mutes/{}", h.kim.id);
    let body = json!({ "minutes": 15 });
    let r = c.ask(&h.mira.token, Method::PUT, &path, &body).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "uninstall_app");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mute_ends_on_its_own(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    h.seat(&h.bob, h.lounge).await;
    sqlx::query(
        "INSERT INTO voice_mutes (workspace_id, user_id, until) \
         VALUES ($1, $2, now() + interval '1 second')",
    )
    .bind(ws.as_uuid())
    .bind(h.bob.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    yapp_server::voice::recheck(c.srv.state(), &[h.bob.id]).await;
    assert!(c.seat(h.lounge, h.bob.id).unwrap().muted_by_staff);
    let over = || !c.seat(h.lounge, h.bob.id).unwrap().muted_by_staff;
    assert!(eventually(over).await);
    yapp_server::peace::sweep(&c.pool).await.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM voice_mutes")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "ended ones are forgotten");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_connecting_again_hears_what_it_may_send(pool: PgPool) {
    let mut h = Hall::open(pool).await;
    let ws = h.c.s.ws_a;
    h.seat(&h.bob, h.lounge).await;
    h.c.time_out(&h.alice.token, ws, h.bob.id, 60).await;
    h.bob.ws = h.c.gateway_with(&h.bob.token, HOST_APP).await;
    let told = next_matching(&mut h.bob.ws, "his rights", |f| match f {
        ServerFrame::VoiceRights {
            sources,
            reason,
            until,
            ..
        } => Some((sources, reason, until.is_some())),
        // Once it has these, it lets in what nothing was said of.
        ServerFrame::VoiceSnapshot { .. } | ServerFrame::VoiceSeat { .. } => {
            panic!("the seats come after what holds him back")
        }
        _ => None,
    })
    .await;
    assert_eq!(told, (Vec::new(), Some(HeldBackBy::TimeOut), true));
}

#[sqlx::test(migrations = "./migrations")]
async fn taking_the_call_to_another_device_tells_it_why_its_silent(pool: PgPool) {
    let h = Hall::open(pool).await;
    h.seat(&h.bob, h.lounge).await;
    h.c.mute(&h.mira.token, h.c.s.ws_a, h.bob.id, 60).await;
    let laptop = h.c.login("bob").await;
    let mut laptop_ws = h.c.gateway_with(&laptop, HOST_APP).await;
    h.c.sit(&laptop, h.lounge).await;
    let told = next_matching(&mut laptop_ws, "its rights", |f| match f {
        ServerFrame::VoiceRights {
            sources, reason, ..
        } => Some((sources, reason)),
        _ => None,
    })
    .await;
    assert_eq!(told, (SHOWN.to_vec(), Some(HeldBackBy::Mute)));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_move_into_a_private_room_is_logged_for_its_people_only(pool: PgPool) {
    let h = Hall::open(pool).await;
    let (c, ws) = (&h.c, h.c.s.ws_a);
    let (_, ada) = c.joined("ada", ws, "admin").await;
    let den = c.room(&h.alice.token, ws, "den", "private").await;
    let path = format!("/v1/channels/{den}/members/{}", h.bob.id);
    let added = c.put_json(&h.alice.token, &path, &json!({})).await;
    assert!(added.status().is_success(), "{}", added.status());
    let _app = c.gateway_with(&h.bob.token, HOST_APP).await;
    c.sit(&h.bob.token, h.lounge).await;
    let outcome = c.move_one(&h.alice.token, (h.lounge, den), h.bob.id).await;
    assert_eq!(outcome, MoveOutcome::Moved);
    c.disconnect(&h.alice.token, den, h.bob.id).await;
    c.mute(&h.alice.token, ws, h.bob.id, 15).await;
    c.unmute(&h.alice.token, ws, h.bob.id).await;
    c.unmute(&h.alice.token, ws, h.bob.id).await;

    let muting = [
        (AuditAction::VoiceMuted, "15 min".to_owned()),
        (AuditAction::VoiceUnmuted, String::new()),
    ];
    let mut whole = vec![
        (AuditAction::VoiceMoved, "from lounge to den".to_owned()),
        (AuditAction::VoiceDisconnected, "den".to_owned()),
    ];
    whole.extend(muting.clone());
    assert_eq!(c.voice_log(&h.alice.token, ws).await, whole);
    // Not even that he left the lounge: that alone says there's a room they can't see.
    let outside = muting;
    for (who, token) in [("a moderator", &h.mira.token), ("an admin", &ada)] {
        assert_eq!(
            c.voice_log(token, ws).await,
            outside,
            "{who} not in the den"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn friends_and_gaming_let_everyone_move_people(pool: PgPool) {
    let h = Hall::open(pool).await;
    let c = &h.c;
    let listed = async |token: &str, features: &str| {
        let r = c
            .http
            .get(c.url("/v1/workspaces"))
            .bearer_auth(token)
            .header("yapp-features", features)
            .send()
            .await
            .unwrap();
        let list: yapp_protocol::http::ListWorkspacesResponse = r.json().await.unwrap();
        list.workspaces
    };
    let moves = |list: &[WorkspaceDto], name: &str| {
        list.iter().find(|w| w.name == name).unwrap().everyone_moves
    };
    for template in ["friends", "gaming", "study", "blank"] {
        let body = json!({ "name": template, "template": template });
        let r = c
            .ask(&h.alice.token, Method::POST, "/v1/workspaces", &body)
            .await;
        assert!(r.status().is_success(), "{template}: {}", r.status());
    }
    let list = listed(&h.alice.token, "voice.host.v1").await;
    for (name, on) in [
        ("friends", true),
        ("gaming", true),
        ("study", false),
        ("blank", false),
    ] {
        assert_eq!(moves(&list, name), on, "{name}");
    }
    let before = listed(&h.alice.token, "welcome.v1").await;
    assert!(
        !moves(&before, "friends"),
        "an app that doesn't know it isn't told"
    );

    // One switch, for the owner and admins.
    let ws = c.s.ws_a;
    for token in [&h.mira.token, &h.bob.token] {
        assert_eq!(
            c.everyone_moves(token, ws, true).await,
            StatusCode::FORBIDDEN
        );
    }
    let (_, ada) = c.joined("ada", ws, "admin").await;
    for on in [true, true, false] {
        assert_eq!(c.everyone_moves(&ada, ws, on).await, StatusCode::NO_CONTENT);
    }
    let log = c.voice_log(&h.alice.token, ws).await;
    assert_eq!(
        log.len(),
        2,
        "a change that changed nothing isn't one: {log:?}"
    );
}
