//! Temporary voice rooms (docs/plans/2026-12-22-temporary-rooms.md): any member makes
//! one, one at a time; it's a voice channel in every way, until nobody has been in it for
//! a while; admins turn them off or limit them.

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, comes_true, error_code, next_matching};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, MessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, ChannelDto, CreateChannelResponse, ListWorkspacesResponse,
    MessageDto, UserDto, WorkspaceDto,
};
use yapp_protocol::rooms::{RoomSettingsDto, StartRoomResponse};
use yapp_server::app::Config;

/// Rooms that stay `empty_for` once empty, looked at often.
fn emptying(empty_for: Duration) -> Config {
    Config {
        room_empty_for: empty_for,
        rooms_every: Duration::from_millis(20),
        voice_grace: Duration::from_millis(50),
        ..Config::default()
    }
}

/// Long enough that no room ends by itself during a test.
const LONG: Duration = Duration::from_secs(600);
/// Short enough to wait for.
const SHORT: Duration = Duration::from_millis(400);
const VOICE: &[&str] = &["resume.v1", "directory.v1", "voice.v1"];

impl Ctx {
    /// A request from an app that speaks `rooms.v1`.
    async fn call(&self, token: &str, method: Method, path: &str, body: Option<Value>) -> Response {
        let mut request = self
            .http
            .request(method, self.url(path))
            .header("yapp-features", "rooms.v1")
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send().await.unwrap()
    }

    async fn start(&self, token: &str, ws: WorkspaceId, private: bool) -> Response {
        let path = format!("/v1/workspaces/{ws}/rooms");
        let body = json!({ "private": private });
        self.call(token, Method::POST, &path, Some(body)).await
    }

    async fn room(&self, token: &str, ws: WorkspaceId, private: bool) -> ChannelDto {
        let r = self.start(token, ws, private).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<StartRoomResponse>().await.unwrap().channel
    }

    async fn end(&self, token: &str, room: ChannelId) -> StatusCode {
        let path = format!("/v1/rooms/{room}");
        self.call(token, Method::DELETE, &path, None).await.status()
    }

    async fn name(&self, token: &str, room: ChannelId, name: &str) -> Response {
        let path = format!("/v1/rooms/{room}/name");
        let body = json!({ "name": name });
        self.call(token, Method::PUT, &path, Some(body)).await
    }

    async fn set_rooms(&self, token: &str, ws: WorkspaceId, who: &str, max: u32) -> Response {
        let path = format!("/v1/workspaces/{ws}/room-settings");
        let body = json!({ "who": who, "max_open": max });
        self.call(token, Method::PUT, &path, Some(body)).await
    }

    async fn workspace(&self, token: &str, ws: WorkspaceId) -> WorkspaceDto {
        let r = self.get(token, "/v1/workspaces").await;
        let all: ListWorkspacesResponse = r.json().await.unwrap();
        all.workspaces.into_iter().find(|w| w.id == ws).unwrap()
    }

    async fn sees(&self, token: &str, channel: ChannelId) -> bool {
        let channels = self.workspace(token, self.s.ws_a).await.channels;
        channels.iter().any(|c| c.id == channel)
    }

    async fn join(&self, token: &str, channel: ChannelId) -> StatusCode {
        let path = format!("/v1/channels/{channel}/voice");
        let body = json!({ "self_mute": true, "self_deaf": false });
        self.call(token, Method::PUT, &path, Some(body))
            .await
            .status()
    }

    async fn leave(&self, token: &str) {
        self.delete(token, "/v1/voice").await;
    }

    async fn add_to(&self, token: &str, channel: ChannelId, user: UserId) -> StatusCode {
        let path = format!("/v1/channels/{channel}/members/{user}");
        self.call(token, Method::PUT, &path, None).await.status()
    }

    async fn upload(
        &self,
        token: &str,
        channel: ChannelId,
        name: &str,
        bytes: &'static str,
    ) -> Response {
        self.http
            .post(self.url(&format!("/v1/channels/{channel}/attachments")))
            .query(&[("name", name)])
            .bearer_auth(token)
            .body(bytes)
            .send()
            .await
            .unwrap()
    }

    /// A file `token` uploaded to `channel`, by its key in the store.
    async fn stored(&self, token: &str, channel: ChannelId) -> String {
        let r = self.upload(token, channel, "cat.txt", "meow").await;
        assert!(r.status().is_success(), "{}", r.status());
        let file: Value = r.json().await.unwrap();
        file["id"].as_str().unwrap().to_owned()
    }

    /// Wait until the stored file `key` is deleted.
    async fn file_gone(&self, key: &str) {
        let objects = &self.srv.state().objects;
        let gone = comes_true(async || objects.open(key).await.unwrap().is_none()).await;
        assert!(gone, "the file is still there");
    }

    async fn audit_of(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String)> {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/audit")).await;
        let log: AuditLogResponse = r.json().await.unwrap();
        let said = |e: yapp_protocol::http::AuditEntryDto| (e.action, e.detail);
        log.entries.into_iter().map(said).collect()
    }

    /// `author` says in `channel` what's held, twice, and more; `moderator` releases the
    /// first, drops the second, and deletes a message and a reply.
    async fn moderated(&self, author: &str, moderator: &str, channel: ChannelId) {
        for (method, done) in [(Method::POST, "/release"), (Method::DELETE, "")] {
            self.say(author, channel, "darn").await;
            let held: uuid::Uuid = sqlx::query_scalar("SELECT id FROM held_messages")
                .fetch_one(&self.pool)
                .await
                .unwrap();
            let path = format!("/v1/held/{held}{done}");
            let r = self.call(moderator, method, &path, None).await;
            assert!(r.status().is_success(), "{path}: {}", r.status());
        }
        let root = self.said(author, channel, "rude").await;
        let reply = self.reply(author, channel, root).await;
        for message in [root, reply] {
            let path = format!("/v1/channels/{channel}/messages/{message}");
            let r = self.call(moderator, Method::DELETE, &path, None).await;
            assert!(r.status().is_success(), "{path}: {}", r.status());
        }
    }

    /// Wait until `token` no longer sees `channel`.
    async fn gone(&self, token: &str, channel: ChannelId) {
        let gone = comes_true(async || !self.sees(token, channel).await).await;
        assert!(gone, "the room is still there");
    }
}

fn in_an_hour() -> String {
    let at = time::OffsetDateTime::now_utc() + time::Duration::hours(1);
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

async fn told_to_refetch(ws: &mut Ws) {
    next_matching(ws, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn any_member_makes_a_room_everyone_sees_and_joins(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let mut alices = c.gateway_with(&alice, VOICE).await;
    let _bobs = c.gateway_with(&bob, VOICE).await;
    let theirs = c.workspace(&bob, ws).await;
    assert!(theirs.may_start_rooms && theirs.everyone_starts_rooms);

    let room = c.room(&bob, ws, false).await;
    assert_eq!(room.name, "bobs-room");
    assert_eq!(
        (room.kind, room.medium),
        (ChannelKind::Public, ChannelMedium::Voice)
    );
    assert_eq!(room.room.unwrap().made_by, Some(c.s.bob));
    assert!(
        room.topic.contains("deleted"),
        "every app shows what becomes of its messages: {:?}",
        room.topic
    );

    told_to_refetch(&mut alices).await;
    let seen = c.workspace(&alice, ws).await.channels;
    assert_eq!(seen.last(), Some(&room), "last, and marked as a room");
    assert_eq!(c.join(&bob, room.id).await, StatusCode::OK);
    assert_eq!(c.join(&alice, room.id).await, StatusCode::OK);
    // The connection that was open when it was made hears what happens in it.
    next_matching(&mut alices, "voice.joined", |f| {
        matches!(f, ServerFrame::VoiceJoined(s) if s.user_id == c.s.bob).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn one_at_a_time_each(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let ws = c.s.ws_a;
    let first = c.room(&bob, ws, false).await;
    assert_eq!(c.room(&bob, ws, false).await.id, first.id, "the same one");
    let private = c.start(&bob, ws, true).await;
    assert_eq!(private.status(), StatusCode::CONFLICT, "yours is open");
}

/// A name that's refused or numbered would tell any member what private channels and
/// rooms there are.
#[sqlx::test(migrations = "./migrations")]
async fn a_rooms_name_says_nothing_of_what_you_cant_see(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, dan) = c.joined("dan", ws, "member").await;
    let channel = async |name: &str| {
        let path = format!("/v1/workspaces/{ws}/channels");
        let body = json!({ "name": name, "kind": "private" });
        c.post_json(&alice, &path, &body).await
    };
    for name in ["layoffs", "dans-room"] {
        let r = channel(name).await;
        assert!(r.status().is_success(), "{}", r.status());
    }
    let secret = c.room(&bob, ws, true).await.id;
    let r = c.name(&bob, secret, "surprise-party").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    let room = c.room(&dan, ws, false).await;
    assert_eq!(room.name, "dans-room", "not numbered either");
    for name in ["layoffs", "surprise-party", "general", "nothing-has-this"] {
        let r = c.name(&dan, room.id, name).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "{name}");
    }
    // Nor do rooms keep a channel from a name; channels still have theirs to themselves.
    let r = channel("nothing-has-this").await;
    assert!(r.status().is_success(), "{}", r.status());
    assert_eq!(error_code(channel("layoffs").await).await, "name_taken");
}

#[sqlx::test(migrations = "./migrations")]
async fn outsiders_and_older_apps_cant_make_one(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (bob, carol) = (c.login("bob").await, c.login("carol").await);
    let ws = c.s.ws_a;
    let outside = c.start(&carol, ws, false).await;
    assert_eq!(outside.status(), StatusCode::NOT_FOUND);
    let path = format!("/v1/workspaces/{ws}/rooms");
    let older = c.post_json(&bob, &path, &json!({})).await;
    assert_eq!(error_code(older).await, "unknown_endpoint");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_room_is_for_those_added(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (dan_id, dan) = c.joined("dan", ws, "member").await;
    let (eve_id, _) = c.joined("eve", ws, "member").await;
    let _alices = c.gateway_with(&alice, VOICE).await;

    let room = c.room(&bob, ws, true).await;
    assert_eq!(room.kind, ChannelKind::Private);
    assert!(!c.sees(&alice, room.id).await, "not even the owner");
    assert_eq!(c.join(&alice, room.id).await, StatusCode::NOT_FOUND);
    assert_eq!(c.end(&alice, room.id).await, StatusCode::NOT_FOUND);

    assert_eq!(
        c.add_to(&bob, room.id, dan_id).await,
        StatusCode::NO_CONTENT
    );
    assert!(c.sees(&dan, room.id).await);
    assert_eq!(
        c.add_to(&dan, room.id, eve_id).await,
        StatusCode::NO_CONTENT,
        "anyone in it adds people"
    );
    // Its maker takes people out; others in it can't.
    let member = |who: UserId| format!("/v1/channels/{}/members/{who}", room.id);
    let r = c.delete(&dan, &member(eve_id)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.delete(&bob, &member(dan_id)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(!c.sees(&dan, room.id).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_is_added_to_a_room_across_a_block(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let ws = c.s.ws_a;
    let (dan_id, dan) = c.joined("dan", ws, "member").await;
    let room = c.room(&bob, ws, true).await;
    let path = format!("/v1/account/blocks/{}", c.s.bob);
    let r = c.call(&dan, Method::PUT, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.add_to(&bob, room.id, dan_id).await, StatusCode::NOT_FOUND);
    // Nor by someone they never blocked, into the room of someone they did, whichever of
    // the two did it. The answer is the one for a person who isn't in the workspace.
    let (eve_id, eve) = c.joined("eve", ws, "member").await;
    assert_eq!(
        c.add_to(&bob, room.id, eve_id).await,
        StatusCode::NO_CONTENT
    );
    let add = async |who: UserId| {
        let path = format!("/v1/channels/{}/members/{who}", room.id);
        c.call(&eve, Method::PUT, &path, None).await
    };
    let (refused, stranger) = (add(dan_id).await, add(c.s.carol).await);
    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    assert_eq!(refused.status(), stranger.status());
    assert_eq!(
        refused.text().await.unwrap(),
        stranger.text().await.unwrap()
    );
    let (fay_id, _) = c.joined("fay", ws, "member").await;
    let path = format!("/v1/account/blocks/{fay_id}");
    let r = c.call(&bob, Method::PUT, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(add(fay_id).await.status(), StatusCode::NOT_FOUND);
    assert!(!c.sees(&dan, room.id).await);
}

/// Being told to slow down would say that a private room is still open.
#[sqlx::test(migrations = "./migrations")]
async fn someone_taken_out_cant_tell_whether_its_still_open(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let ws = c.s.ws_a;
    let (dan_id, dan) = c.joined("dan", ws, "member").await;
    let (eve_id, _) = c.joined("eve", ws, "member").await;
    let room = c.room(&bob, ws, true).await.id;
    let added = c.add_to(&bob, room, dan_id).await;
    assert_eq!(added, StatusCode::NO_CONTENT);
    let member = |who: UserId| format!("/v1/channels/{room}/members/{who}");
    let r = c.delete(&bob, &member(dan_id)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    for _ in 0..6 {
        assert_eq!(c.add_to(&dan, room, eve_id).await, StatusCode::NOT_FOUND);
    }
}

/// Being taken out of a channel makes every app of yours connect again, so nobody may do
/// it to someone over and over.
#[sqlx::test(migrations = "./migrations")]
async fn moving_someone_in_and_out_is_slowed_down(pool: PgPool) {
    let config = Config {
        // Making a private channel is one.
        changes: (15, LONG),
        ..emptying(LONG)
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (dan_id, _) = c.joined("dan", ws, "member").await;
    let (eve_id, _) = c.joined("eve", ws, "member").await;
    let people = |channel: ChannelId| format!("/v1/channels/{channel}/members");
    // How many of twenty changes to `who`'s place in `channel` are allowed.
    let allowed = async |token: &str, channel: ChannelId, who: UserId| {
        for n in 0..20 {
            let method = match n % 2 {
                0 => Method::PUT,
                _ => Method::DELETE,
            };
            let path = format!("{}/{who}", people(channel));
            let r = c.call(token, method, &path, None).await;
            if r.status() == StatusCode::TOO_MANY_REQUESTS {
                return n;
            }
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
        }
        20
    };
    let room = c.room(&bob, ws, true).await.id;
    assert_eq!(allowed(&bob, room, dan_id).await, 4, "soon, in a room");
    let r = c.add_to(&bob, room, eve_id).await;
    assert_eq!(r, StatusCode::NO_CONTENT, "someone else still comes in");

    let path = format!("/v1/workspaces/{ws}/channels");
    let body = json!({ "name": "plans", "kind": "private" });
    let r = c.post_json(&alice, &path, &body).await;
    assert!(r.status().is_success(), "{}", r.status());
    let plans = r.json::<CreateChannelResponse>().await.unwrap().channel;
    assert_eq!(allowed(&alice, plans.id, dan_id).await, 14, "and anywhere");
}

#[sqlx::test(migrations = "./migrations")]
async fn it_ends_after_the_last_person_leaves_with_everything_in_it(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(SHORT)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let mut alices = c.gateway_with(&alice, VOICE).await;
    let _bobs = c.gateway_with(&bob, VOICE).await;
    let room = c.room(&bob, ws, false).await;
    assert_eq!(c.join(&bob, room.id).await, StatusCode::OK);
    let sent = c.said(&bob, room.id, "only here").await;
    let file = c.stored(&bob, room.id).await;

    tokio::time::sleep(SHORT * 2).await;
    assert!(c.sees(&alice, room.id).await, "someone is in it");
    told_to_refetch(&mut alices).await;

    c.leave(&bob).await;
    c.gone(&alice, room.id).await;
    told_to_refetch(&mut alices).await;
    assert!(!c.sees(&bob, room.id).await);
    assert_eq!(c.join(&bob, room.id).await, StatusCode::NOT_FOUND);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE id = $1")
        .bind(sent.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    c.file_gone(&file).await;
    // Free to make another.
    assert_ne!(c.room(&bob, ws, false).await.id, room.id);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_nobody_joined_ends_too_and_a_channel_never_does(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(SHORT)).await;
    let bob = c.login("bob").await;
    let room = c.room(&bob, c.s.ws_a, false).await;
    c.gone(&bob, room.id).await;
    assert!(c.sees(&bob, c.s.a_general).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_restart_leaves_no_dead_room(pool: PgPool) {
    let mut c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let _bobs = c.gateway_with(&bob, VOICE).await;
    let room = c.room(&bob, c.s.ws_a, false).await;
    assert_eq!(c.join(&bob, room.id).await, StatusCode::OK);
    c.srv = yapp_server::app::spawn(
        yapp_server::app::AppState::with_config(c.pool.clone(), emptying(SHORT)),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    assert!(c.sees(&bob, room.id).await, "a fresh wait");
    c.gone(&bob, room.id).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn ending_one_takes_everyone_out_and_is_audited_when_it_isnt_yours(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, dan) = c.joined("dan", ws, "member").await;
    let (_, mod_) = c.joined("mona", ws, "moderator").await;
    let mut dans = c.gateway_with(&dan, VOICE).await;

    let room = c.room(&bob, ws, false).await;
    assert_eq!(c.join(&dan, room.id).await, StatusCode::OK);
    assert_eq!(c.end(&dan, room.id).await, StatusCode::FORBIDDEN);
    assert_eq!(c.end(&mod_, c.s.a_general).await, StatusCode::NOT_FOUND);
    assert_eq!(c.end(&mod_, room.id).await, StatusCode::NO_CONTENT);
    next_matching(&mut dans, "voice.seat nowhere", |f| {
        matches!(f, ServerFrame::VoiceSeat { channel_id: None }).then_some(())
    })
    .await;
    assert!(!c.sees(&dan, room.id).await);
    let log = c.audit_of(&mod_, ws).await;
    assert_eq!(log, [(AuditAction::RoomEnded, "bobs-room".to_owned())]);

    // Your own isn't moderation.
    let again = c.room(&bob, ws, false).await;
    assert_eq!(c.end(&bob, again.id).await, StatusCode::NO_CONTENT);
    assert_eq!(c.audit_of(&alice, ws).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_audit_log_doesnt_name_a_private_one(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let ws = c.s.ws_a;
    let (mona_id, mona) = c.joined("mona", ws, "moderator").await;
    let (_, adam) = c.joined("adam", ws, "admin").await;
    let room = c.room(&bob, ws, true).await.id;
    let r = c.name(&bob, room, "surprise-for-adam").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let added = c.add_to(&bob, room, mona_id).await;
    assert_eq!(added, StatusCode::NO_CONTENT);
    assert_eq!(c.end(&mona, room).await, StatusCode::NO_CONTENT);

    let r = c.get(&adam, &format!("/v1/workspaces/{ws}/audit")).await;
    let log: AuditLogResponse = r.json().await.unwrap();
    let [entry] = &log.entries[..] else {
        panic!("one entry: {:?}", log.entries)
    };
    assert_eq!(entry.action, AuditAction::RoomEnded);
    assert_eq!(entry.detail, "a private room");
    let who = |u: &Option<UserDto>| u.as_ref().map(|u| u.id);
    assert_eq!(who(&entry.actor), Some(mona_id));
    assert_eq!(who(&entry.target), Some(c.s.bob));
}

/// Nor for what the word filter held there, or a message a moderator deleted.
#[sqlx::test(migrations = "./migrations")]
async fn moderating_a_private_one_doesnt_name_it_either(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (mona_id, mona) = c.joined("mona", ws, "moderator").await;
    let path = format!("/v1/workspaces/{ws}/word-filter");
    let body = json!({ "pattern": "darn", "action": "hold" });
    let r = c.post_json(&alice, &path, &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);

    let private = c.room(&bob, ws, true).await.id;
    let r = c.name(&bob, private, "surprise-for-adam").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let added = c.add_to(&bob, private, mona_id).await;
    assert_eq!(added, StatusCode::NO_CONTENT);
    c.moderated(&bob, &mona, private).await;
    assert_eq!(c.end(&bob, private).await, StatusCode::NO_CONTENT);
    let open = c.room(&bob, ws, false).await.id;
    c.moderated(&bob, &mona, open).await;

    let log = c.audit_of(&alice, ws).await;
    let said: Vec<&str> = (log.iter().map(|(_, detail)| detail.as_str()))
        .filter(|detail| detail.contains("room"))
        .collect();
    let of = |name: &str| {
        [
            format!("{name}, in a thread"),
            name.to_owned(),
            format!("{name} (held for review)"),
            format!("{name}: “darn”"),
            name.to_owned(),
            format!("{name}: “darn”"),
        ]
    };
    assert_eq!(said, [of("#bobs-room"), of("a private room")].concat());
}

#[sqlx::test(migrations = "./migrations")]
async fn its_maker_and_admins_rename_it(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, dan) = c.joined("dan", ws, "member").await;
    let room = c.room(&bob, ws, false).await.id;
    let named = async |token: &str| {
        let channels = c.workspace(token, ws).await.channels;
        let found = channels.into_iter().find(|ch| ch.id == room);
        found.unwrap().name
    };
    let r = c.name(&bob, room, "Movie night").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(named(&dan).await, "movie-night");
    let r = c.name(&dan, room, "mine").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.name(&alice, room, "late-show").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.name(&alice, c.s.a_general, "lobby").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not a room");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_word_filter_reads_names(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    for word in ["darn", "bobs"] {
        let path = format!("/v1/workspaces/{ws}/word-filter");
        let body = json!({ "pattern": word, "action": "block" });
        let r = c.post_json(&alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
    }
    let room = c.room(&bob, ws, false).await;
    assert_eq!(room.name, "room", "a display name it blocks is left out");
    let r = c.name(&bob, room.id, "darn it").await;
    assert_eq!(error_code(r).await, "filtered");
}

#[sqlx::test(migrations = "./migrations")]
async fn time_outs_lockdowns_and_rules_hold_here_too(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let room = c.room(&bob, ws, false).await.id;
    c.time_out(&alice, ws, c.s.bob, 5).await;
    for r in [
        c.start(&bob, ws, false).await,
        c.name(&bob, room, "quiet").await,
    ] {
        assert_eq!(error_code(r).await, "timed_out");
    }
    assert_eq!(c.end(&bob, room).await, StatusCode::FORBIDDEN);
    assert!(c.sees(&alice, room).await, "it goes on for the others");

    let (_, dan) = c.joined("dan", ws, "member").await;
    c.lock_down(&alice, ws).await;
    let r = c.start(&dan, ws, false).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "joined just before it");
    c.lift_lockdown(&alice, ws).await;
    let dans = c.room(&dan, ws, false).await.id;
    c.lock_down(&alice, ws).await;
    let r = c.name(&dan, dans, "raided").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "nor renames one");
    let r = c.name(&alice, dans, "calm").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT, "moderators do");
    assert_eq!(c.end(&dan, dans).await, StatusCode::NO_CONTENT);
    c.lift_lockdown(&alice, ws).await;
    sqlx::query("UPDATE workspaces SET rules = 'be kind', rules_version = 1 WHERE id = $1")
        .bind(ws.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.start(&dan, ws, false).await;
    assert_eq!(error_code(r).await, "rules_not_accepted");
}

#[sqlx::test(migrations = "./migrations")]
async fn admins_choose_who_makes_them_and_how_many(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, mod_) = c.joined("mona", ws, "moderator").await;
    let mut bobs = c.gateway_with(&bob, VOICE).await;
    let path = format!("/v1/workspaces/{ws}/room-settings");
    let r = c.call(&alice, Method::GET, &path, None).await;
    let settings: RoomSettingsDto = r.json().await.unwrap();
    assert_eq!(
        (settings.who.as_str(), settings.max_open),
        ("everyone", 10),
        "how it starts"
    );
    for (token, method, body) in [
        (&bob, Method::GET, None),
        (
            &mod_,
            Method::PUT,
            Some(json!({ "who": "nobody", "max_open": 1 })),
        ),
    ] {
        let r = c.call(token, method, &path, body).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    for max in [0, 51] {
        let r = c.set_rooms(&alice, ws, "everyone", max).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{max}");
    }

    // One open at most.
    assert_eq!(
        c.set_rooms(&alice, ws, "everyone", 1).await.status(),
        StatusCode::OK
    );
    told_to_refetch(&mut bobs).await;
    // A private one counts, so nobody is told to join what they may not see.
    let room = c.room(&mod_, ws, true).await;
    let full = c.start(&bob, ws, false).await;
    assert_eq!(full.status(), StatusCode::CONFLICT);
    let said = full.text().await.unwrap();
    assert!(!said.contains("join"), "{said}");
    c.end(&mod_, room.id).await;

    c.set_rooms(&alice, ws, "moderators", 5).await;
    let theirs = c.workspace(&bob, ws).await;
    assert!(!theirs.may_start_rooms && !theirs.everyone_starts_rooms);
    assert_eq!(
        c.start(&bob, ws, false).await.status(),
        StatusCode::FORBIDDEN
    );
    let room = c.room(&mod_, ws, false).await;

    // Off: no new ones, and those open go on.
    c.set_rooms(&alice, ws, "nobody", 5).await;
    assert_eq!(
        c.start(&alice, ws, false).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(c.sees(&bob, room.id).await);
    // Saying the same again isn't a change.
    c.set_rooms(&alice, ws, "nobody", 5).await;
    let log: Vec<String> = c
        .audit_of(&alice, ws)
        .await
        .into_iter()
        .filter(|(a, _)| *a == AuditAction::RoomSettingsChanged)
        .map(|(_, detail)| detail)
        .collect();
    assert_eq!(
        log,
        [
            "nobody, at most 5 open",
            "moderators, at most 5 open",
            "everyone, at most 1 open"
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn it_outlives_its_makers_leaving(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let _bobs = c.gateway_with(&bob, VOICE).await;
    let _alices = c.gateway_with(&alice, VOICE).await;
    let room = c.room(&bob, ws, false).await.id;
    c.join(&bob, room).await;
    c.join(&alice, room).await;
    let ban = format!("/v1/workspaces/{ws}/bans/{}", c.s.bob);
    c.put_json(&alice, &ban, &json!({})).await;
    assert_eq!(c.srv.state().hub.voice_channel_of(c.s.bob), None);
    assert!(c.sees(&alice, room).await);
    assert_eq!(c.srv.state().hub.voice_channel_of(c.s.alice), Some(room));
    assert_eq!(c.end(&bob, room).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_live_lists_is_closed_to_resync(pool: PgPool) {
    use futures_util::StreamExt as _;
    use tokio_tungstenite::tungstenite::Message;
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.room(&bob, c.s.ws_a, false).await.id;
    let mut old = c.gateway(&alice).await;
    assert_eq!(c.end(&bob, room).await, StatusCode::NO_CONTENT);
    let closed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match old.next().await {
                Some(Ok(Message::Close(_))) | None => return,
                Some(_) => {}
            }
        }
    });
    closed.await.expect("it fetches its list again");
}

#[sqlx::test(migrations = "./migrations")]
async fn sending_later_into_a_room_is_refused(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let room = c.room(&bob, c.s.ws_a, false).await.id;
    let at = in_an_hour();
    let body = json!({
        "client_message_id": yapp_domain::ClientMessageId::new(),
        "body": "later",
        "send_at": at,
    });
    let later = async |channel: ChannelId| {
        let path = format!("/v1/channels/{channel}/scheduled");
        c.post_json(&bob, &path, &body).await.status()
    };
    assert_eq!(later(room).await, StatusCode::BAD_REQUEST);
    assert_eq!(later(c.s.a_general).await, StatusCode::CREATED);
}

impl Ctx {
    /// What `request` answers when `room` ends after it was let in but before it's done:
    /// the room's row is held, as ending does, until `request` waits for it.
    async fn as_it_ends(
        &self,
        room: ChannelId,
        request: impl Future<Output = Response>,
    ) -> Response {
        let held = tokio::sync::Notify::new();
        let ended = std::cell::Cell::new(false);
        let ending = async {
            let mut tx = self.pool.begin().await.unwrap();
            sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
                .bind(room.as_uuid())
                .execute(&mut *tx)
                .await
                .unwrap();
            // Only now may the request go on.
            held.notify_one();
            self.someone_waits().await;
            sqlx::query("DELETE FROM channels WHERE id = $1")
                .bind(room.as_uuid())
                .execute(&mut *tx)
                .await
                .expect("ending waits for nobody who waits for it");
            ended.set(true);
            tx.commit().await.unwrap();
        };
        let request = async {
            held.notified().await;
            let answer = request.await;
            assert!(ended.get(), "it waits, but: {}", answer.status());
            answer
        };
        tokio::join!(ending, request).1
    }

    /// What `request` answers when it finds `room` as it was before the end, whose rows are
    /// deleted already, and then has to wait for it.
    async fn once_deleted(
        &self,
        room: ChannelId,
        request: impl Future<Output = Response>,
    ) -> Response {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query("DELETE FROM channels WHERE id = $1")
            .bind(room.as_uuid())
            .execute(&mut *tx)
            .await
            .unwrap();
        let ending = async {
            self.someone_waits().await;
            tx.commit().await.unwrap();
        };
        tokio::join!(ending, request).1
    }

    async fn reply(&self, token: &str, room: ChannelId, root: MessageId) -> MessageId {
        let body = json!({
            "client_message_id": yapp_domain::ClientMessageId::new(),
            "body": "me too",
            "thread_root": root,
        });
        let path = format!("/v1/channels/{room}/messages");
        let r = self.post_json(token, &path, &body).await;
        assert!(r.status().is_success(), "{}", r.status());
        r.json::<MessageDto>().await.unwrap().id
    }

    /// `request` waits for its workspace, held as a change to its settings does, without
    /// holding `channel` meanwhile: whoever has the workspace may want that next.
    async fn waits_with_empty_hands(
        &self,
        channel: ChannelId,
        request: impl Future<Output = Response>,
    ) -> Response {
        let mut tx = self.pool.begin().await.unwrap();
        for sql in [
            "SELECT 1 FROM workspaces FOR UPDATE",
            "SET LOCAL lock_timeout = '300ms'",
        ] {
            sqlx::query(sql).execute(&mut *tx).await.unwrap();
        }
        let holding = async {
            self.someone_waits().await;
            sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
                .bind(channel.as_uuid())
                .execute(&mut *tx)
                .await
                .expect("the workspace comes before the channel");
            tx.commit().await.unwrap();
        };
        tokio::join!(holding, request).1
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn what_reaches_a_room_as_it_ends_finds_it_gone(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (dan_id, _) = c.joined("dan", ws, "member").await;

    let room = c.room(&bob, ws, false).await.id;
    let r = c
        .as_it_ends(room, c.say(&bob, room, "one more thing"))
        .await;
    assert_eq!(error_code(r).await, "not_found", "a message");

    let room = c.room(&bob, ws, false).await.id;
    let message = c.said(&bob, room, "typo").await;
    let r = c
        .as_it_ends(room, c.edit(&bob, room, message, "fixed"))
        .await;
    assert_eq!(error_code(r).await, "not_found", "an edit");

    let room = c.room(&bob, ws, false).await.id;
    let message = c.said(&bob, room, "keep this").await;
    let path = format!("/v1/channels/{room}/messages/{message}/pin");
    let pin = c.call(&alice, Method::PUT, &path, None);
    let r = c.as_it_ends(room, pin).await;
    assert_eq!(error_code(r).await, "not_found", "a pin");

    let room = c.room(&bob, ws, false).await.id;
    let r = c
        .as_it_ends(room, c.upload(&bob, room, "cat.txt", "meow"))
        .await;
    assert_eq!(error_code(r).await, "not_found", "a file");

    let room = c.room(&bob, ws, true).await.id;
    let path = format!("/v1/channels/{room}/members/{dan_id}");
    let r = c
        .as_it_ends(room, c.call(&bob, Method::PUT, &path, None))
        .await;
    assert_eq!(error_code(r).await, "not_found", "a person");

    let room = c.room(&bob, ws, false).await.id;
    let r = c.as_it_ends(room, c.name(&bob, room, "late")).await;
    assert_eq!(error_code(r).await, "not_found", "a name");
}

/// What only names the room or a message in it, and so finds it gone when it's stored.
#[sqlx::test(migrations = "./migrations")]
async fn what_you_keep_of_a_room_as_it_ends_finds_it_gone(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let bob = c.login("bob").await;
    let (_, dan) = c.joined("dan", c.s.ws_a, "member").await;
    let later = in_an_hour();
    for (what, path, body) in [
        ("a read mark", "read", json!({ "seq": 1 })),
        ("a mute", "mute", json!({})),
        ("a save", "messages/{m}/saved", json!({})),
        (
            "a reminder",
            "messages/{m}/reminder",
            json!({ "remind_at": later }),
        ),
        ("a thread followed", "threads/{m}/follow", json!({})),
        ("a reaction", "messages/{m}/reactions/👍", json!({})),
    ] {
        let room = c.room(&bob, c.s.ws_a, false).await.id;
        let message = c.said(&bob, room, "hello").await;
        c.reply(&bob, room, message).await;
        let path = path.replace("{m}", &message.to_string());
        let path = format!("/v1/channels/{room}/{path}");
        let request = c.call(&dan, Method::PUT, &path, Some(body));
        let r = c.once_deleted(room, request).await;
        assert_eq!(error_code(r).await, "not_found", "{what}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn releasing_a_held_message_doesnt_hold_up_the_end(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let path = format!("/v1/workspaces/{ws}/word-filter");
    let body = json!({ "pattern": "darn", "action": "hold" });
    let r = c.post_json(&alice, &path, &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    for (method, done) in [(Method::POST, "/release"), (Method::DELETE, "")] {
        let room = c.room(&bob, ws, false).await.id;
        c.say(&bob, room, "darn").await;
        let held: uuid::Uuid = sqlx::query_scalar("SELECT id FROM held_messages")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        let path = format!("/v1/held/{held}{done}");
        let r = c
            .as_it_ends(room, c.call(&alice, method, &path, None))
            .await;
        assert_eq!(error_code(r).await, "not_found");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn resolving_a_report_doesnt_hold_up_the_end(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, dan) = c.joined("dan", ws, "member").await;
    // The message went with the room, so it can't be deleted; the report can be closed.
    for (action, answer) in [
        ("delete_message", StatusCode::BAD_REQUEST),
        ("dismiss", StatusCode::NO_CONTENT),
    ] {
        let room = c.room(&bob, ws, false).await.id;
        let message = c.said(&bob, room, "rude").await;
        let body = json!({
            "message": { "channel_id": room, "message_id": message },
            "reason": "harassment",
        });
        let r = c.post_json(&dan, "/v1/reports", &body).await;
        assert!(r.status().is_success(), "{}", r.status());
        let report: uuid::Uuid =
            sqlx::query_scalar("SELECT id FROM reports ORDER BY created_at DESC LIMIT 1")
                .fetch_one(&c.pool)
                .await
                .unwrap();
        let path = format!("/v1/reports/{report}/resolve");
        let body = Some(json!({ "action": action }));
        let r = c.as_it_ends(room, c.call(&alice, Method::POST, &path, body));
        assert_eq!(r.await.status(), answer, "{action}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_workspace_is_taken_before_the_room(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let (_, dan) = c.joined("dan", ws, "member").await;
    let room = c.room(&bob, ws, false).await.id;
    let message = c.said(&bob, room, "rude").await;
    let body = json!({
        "message": { "channel_id": room, "message_id": message },
        "reason": "harassment",
    });
    let r = c.post_json(&dan, "/v1/reports", &body).await;
    assert!(r.status().is_success(), "{}", r.status());
    let report: uuid::Uuid = sqlx::query_scalar("SELECT id FROM reports")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let path = format!("/v1/reports/{report}/resolve");
    let body = Some(json!({ "action": "delete_message" }));
    let resolve = c.call(&alice, Method::POST, &path, body);
    let r = c.waits_with_empty_hands(room, resolve).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let path = format!("/v1/rooms/{room}");
    let end = c.call(&alice, Method::DELETE, &path, None);
    let r = c.waits_with_empty_hands(room, end).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// Messages in it may be what needs someone in Activity: the list is read again.
#[sqlx::test(migrations = "./migrations")]
async fn what_needed_someone_there_leaves_their_activity(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.room(&bob, c.s.ws_a, false).await.id;
    let speaks = ["resume.v1", "directory.v1", "inbox.v1"];
    let mut alices = c.gateway_with(&alice, &speaks).await;
    let mut changed = async |when: &str| {
        let what = |f| matches!(f, ServerFrame::InboxChanged).then_some(());
        next_matching(&mut alices, when, what).await;
    };
    c.said(&bob, room, "@alice, are you coming?").await;
    changed("inbox.changed as she's needed").await;
    assert_eq!(c.end(&bob, room).await, StatusCode::NO_CONTENT);
    changed("inbox.changed as the room ends").await;
}

/// Someone whose app hangs up as they end a room still ends all of it.
#[sqlx::test(migrations = "./migrations")]
async fn an_end_begun_is_finished_without_whoever_asked(pool: PgPool) {
    let c = Ctx::with_config(pool, emptying(LONG)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.room(&bob, c.s.ws_a, false).await.id;
    let file = c.stored(&bob, room).await;
    let mut alices = c.gateway_with(&alice, VOICE).await;
    // Committing takes as long as the test holds this lock.
    for sql in [
        "CREATE FUNCTION linger() RETURNS trigger LANGUAGE plpgsql \
         AS 'BEGIN PERFORM pg_advisory_xact_lock(1); RETURN NULL; END'",
        "CREATE CONSTRAINT TRIGGER linger AFTER DELETE ON channels \
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION linger()",
    ] {
        sqlx::query(sql).execute(&c.pool).await.unwrap();
    }
    let mut held = c.pool.begin().await.unwrap();
    let lock = sqlx::query("SELECT pg_advisory_xact_lock(1)");
    lock.execute(&mut *held).await.unwrap();
    let committing = async || {
        let waiting = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                       WHERE datname = current_database() AND wait_event = 'advisory')";
        let waiting = sqlx::query_scalar::<_, bool>(waiting);
        waiting.fetch_one(&c.pool).await.unwrap()
    };
    // Bob's app hangs up in the middle of it, whenever that is.
    tokio::select! {
        ended = c.end(&bob, room) => panic!("ended before it could be: {ended}"),
        begun = comes_true(committing) => assert!(begun, "it never began"),
    }
    // Time for the server to notice. Were it too short, the test would only see less.
    tokio::time::sleep(Duration::from_millis(500)).await;
    held.commit().await.unwrap();
    told_to_refetch(&mut alices).await;
    assert!(!c.sees(&alice, room).await);
    c.file_gone(&file).await;
}

/// A file that couldn't be deleted as its room ended, or that a restart came before.
#[cfg(unix)]
#[sqlx::test(migrations = "./migrations")]
async fn files_left_behind_are_deleted_later(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt as _;
    let objects = tempfile::tempdir().unwrap();
    let config = || Config {
        objects_dir: objects.path().to_owned(),
        ..emptying(LONG)
    };
    let mut c = Ctx::with_config(pool, config()).await;
    let bob = c.login("bob").await;
    let room = c.room(&bob, c.s.ws_a, false).await.id;
    let file = c.stored(&bob, room).await;
    let shard = objects.path().join("objects").join(&file[..2]);
    let writable = |yes: bool| {
        let mode = if yes { 0o700 } else { 0o500 };
        std::fs::set_permissions(&shard, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    writable(false);
    assert_eq!(c.end(&bob, room).await, StatusCode::NO_CONTENT);
    let open = c.srv.state().objects.open(&file).await.unwrap();
    assert!(open.is_some(), "still there");
    writable(true);
    c.srv = yapp_server::app::spawn(
        yapp_server::app::AppState::with_config(c.pool.clone(), config()),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    c.file_gone(&file).await;
}

/// Ending a room deletes its messages, and with each what names it: without an index,
/// every message would read a whole table. Files are found by channel.
#[sqlx::test(migrations = "./migrations")]
async fn what_goes_with_a_room_is_found_by_index(pool: PgPool) {
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT f.conrelid::regclass || '.' || a.attname FROM pg_constraint f \
         JOIN pg_attribute a ON a.attrelid = f.conrelid AND a.attnum = f.conkey[1] \
         WHERE f.contype = 'f' AND (f.confrelid = 'messages'::regclass \
          OR f.confrelid = 'channels'::regclass AND f.conrelid = 'attachments'::regclass) \
         AND NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = f.conrelid \
                         AND i.indkey[0] = f.conkey[1]) \
         ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn a_visit_between_two_looks_starts_the_wait_again() {
    use std::time::Instant;
    use yapp_server::hub::{Arrival, Hub, KillSwitch, Registration};
    const WAIT: Duration = Duration::from_secs(180);
    let hub = Hub::new(16);
    let (user, session) = (UserId::new(), yapp_domain::SessionId::new());
    let room = ChannelId::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    hub.register(Registration {
        conn: hub.next_conn_id(),
        user,
        session,
        channels: vec![room],
        channels_as_of: Instant::now(),
        tx,
        kill: KillSwitch::new(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: true,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_typing: false,
        wants_directory: false,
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
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
        wants_youtube_cards: false,
    });
    let made = Instant::now();
    assert!(hub.empty_rooms(&[room], made, WAIT).is_empty());
    assert_eq!(hub.empty_rooms(&[room], made + WAIT, WAIT), [room]);

    // No look falls between the two.
    let arrival = Arrival::new(hub.seat_turn(), false, false);
    hub.join_voice(user, session, room, arrival).unwrap();
    hub.leave_voice_in(user, room);
    assert!(hub.empty_rooms(&[room], made + WAIT, WAIT).is_empty());
    let later = made + WAIT + Duration::from_secs(5);
    assert_eq!(hub.empty_rooms(&[room], later, WAIT), [room]);

    // Someone in it keeps it, however long they stay.
    let arrival = Arrival::new(hub.seat_turn(), false, false);
    hub.join_voice(user, session, room, arrival).unwrap();
    let much_later = made + 10 * WAIT;
    assert!(hub.empty_rooms(&[room], much_later, WAIT).is_empty());
}
