//! What each of the four built-in roles may do, asked at the server's own doors
//! (docs/plans/2026-12-22-roles-and-permissions.md): every power has at least one door
//! here, and every role, timed out or not, and a stranger knock at each. Written before
//! custom roles existed and passing then, so it says what mustn't change for a workspace
//! that never makes one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW};
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, Power, Role, UserId};
use yapp_protocol::http::MessageDto;
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::testing::{add_member, insert_channel, insert_user};

/// The powers of the built-in roles: owner, admin, moderator, member.
const POWERS: [(Power, [bool; 4]); 24] = [
    (Power::ManageChannels, [true, true, false, false]),
    (Power::ManageSettings, [true, true, false, false]),
    (Power::ManageRoles, [true, false, false, false]),
    (Power::ManageInvites, [true, true, false, false]),
    (Power::ManageApps, [true, true, false, false]),
    (Power::ManageEmoji, [true, true, false, false]),
    (Power::ChangeLook, [true, true, false, false]),
    (Power::DeleteOthersMessages, [true, true, true, false]),
    (Power::RemoveMember, [true, true, true, false]),
    (Power::BanMember, [true, true, true, false]),
    (Power::LiftBan, [true, true, false, false]),
    (Power::WorkReports, [true, true, true, false]),
    (Power::ReadAudit, [true, true, true, false]),
    (Power::TimeOut, [true, true, true, false]),
    (Power::SetSlowMode, [true, true, true, false]),
    (Power::Lockdown, [true, true, true, false]),
    (Power::ManageWordFilter, [true, true, false, false]),
    (Power::ManageWebhooks, [true, true, false, false]),
    (Power::MovePeople, [true, true, true, false]),
    (Power::DisconnectFromVoice, [true, true, true, false]),
    (Power::MuteInVoice, [true, true, true, false]),
    (Power::EndRooms, [true, true, true, false]),
    (Power::ManageEvents, [true, true, true, false]),
    (Power::BanFromChannel, [true, true, true, false]),
];

const ROLES: [Role; 4] = [Role::Owner, Role::Admin, Role::Moderator, Role::Member];

/// A door: a request that asks for one power.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    MakeChannel,
    RenameChannel,
    SetTopic,
    Pin,
    TakeOutOfChannel,
    PlaceChannel,
    MakeSection,
    RenameSection,
    PlaceSection,
    DeleteSection,
    SetWelcome,
    SeeRoomSettings,
    SetRoomSettings,
    SeeEventSettings,
    SetEventSettings,
    CancelEvent,
    SetVoiceSettings,
    SetLinkCards,
    ChooseRepository,
    SetTone,
    SetSoundboard,
    SetGames,
    Rename,
    PutLookBack,
    SeeAiTools,
    SetAiTools,
    SetRole,
    MakeInvite,
    SeeInvites,
    RevokeInvite,
    SeeApps,
    InstallApp,
    RemoveEmoji,
    RemoveSticker,
    RenameSound,
    RemoveSound,
    DeleteMessage,
    Remove,
    Ban,
    SeeBans,
    Unban,
    SeeReports,
    SeeHeld,
    ReadAudit,
    TimeOut,
    LiftTimeOut,
    SeeTimeOuts,
    KeepOut,
    LetBackIn,
    SeeKeptOut,
    SetSlowMode,
    LockDown,
    LiftLockdown,
    SeeWordFilter,
    AddWord,
    SetNote,
    SeeWebhooks,
    MakeWebhook,
    MovePeople,
    Disconnect,
    Mute,
    Unmute,
    StartRoomForHosts,
    EndRoom,
}

/// Every door, the power it asks for, and what it answers someone who has it.
const DOORS: [(Door, Power, StatusCode); 64] = {
    use Door as D;
    use Power as P;
    const OK: StatusCode = StatusCode::OK;
    const DONE: StatusCode = StatusCode::NO_CONTENT;
    // Past the check, there was nothing to change.
    const NONE: StatusCode = StatusCode::NOT_FOUND;
    [
        (D::MakeChannel, P::ManageChannels, OK),
        (D::RenameChannel, P::ManageChannels, DONE),
        (D::SetTopic, P::ManageChannels, DONE),
        (D::Pin, P::ManageChannels, DONE),
        (D::TakeOutOfChannel, P::ManageChannels, DONE),
        (D::PlaceChannel, P::ManageChannels, DONE),
        (D::MakeSection, P::ManageChannels, OK),
        (D::RenameSection, P::ManageChannels, DONE),
        (D::PlaceSection, P::ManageChannels, DONE),
        (D::DeleteSection, P::ManageChannels, DONE),
        (D::SetWelcome, P::ManageSettings, DONE),
        (D::SeeRoomSettings, P::ManageSettings, OK),
        (D::SetRoomSettings, P::ManageSettings, OK),
        (D::SeeEventSettings, P::ManageSettings, OK),
        (D::SetEventSettings, P::ManageSettings, OK),
        (D::CancelEvent, P::ManageEvents, OK),
        (D::SetVoiceSettings, P::ManageSettings, DONE),
        (D::SetLinkCards, P::ManageSettings, OK),
        (D::SetTone, P::ManageSettings, DONE),
        (D::SetSoundboard, P::ManageSettings, DONE),
        (D::SetGames, P::ManageSettings, OK),
        (D::Rename, P::ManageSettings, DONE),
        (D::PutLookBack, P::ChangeLook, NONE),
        (D::SeeAiTools, P::ManageSettings, OK),
        (D::SetAiTools, P::ManageSettings, OK),
        (D::SetRole, P::ManageRoles, DONE),
        (D::MakeInvite, P::ManageInvites, OK),
        (D::SeeInvites, P::ManageInvites, OK),
        (D::RevokeInvite, P::ManageInvites, NONE),
        (D::SeeApps, P::ManageApps, OK),
        (D::InstallApp, P::ManageApps, NONE),
        (D::RemoveEmoji, P::ManageEmoji, NONE),
        (D::RemoveSticker, P::ManageEmoji, NONE),
        (D::RenameSound, P::ManageEmoji, NONE),
        (D::RemoveSound, P::ManageEmoji, NONE),
        (D::DeleteMessage, P::DeleteOthersMessages, OK),
        (D::Remove, P::RemoveMember, DONE),
        (D::Ban, P::BanMember, DONE),
        (D::SeeBans, P::BanMember, OK),
        (D::Unban, P::LiftBan, NONE),
        (D::SeeReports, P::WorkReports, OK),
        (D::SeeHeld, P::WorkReports, OK),
        (D::ReadAudit, P::ReadAudit, OK),
        (D::TimeOut, P::TimeOut, DONE),
        (D::LiftTimeOut, P::TimeOut, DONE),
        (D::SeeTimeOuts, P::TimeOut, OK),
        (D::KeepOut, P::BanFromChannel, DONE),
        (D::LetBackIn, P::BanFromChannel, DONE),
        (D::SeeKeptOut, P::BanFromChannel, OK),
        (D::SetSlowMode, P::SetSlowMode, DONE),
        (D::LockDown, P::Lockdown, DONE),
        (D::LiftLockdown, P::Lockdown, DONE),
        (D::SeeWordFilter, P::ManageWordFilter, OK),
        (D::AddWord, P::ManageWordFilter, StatusCode::CREATED),
        (D::SetNote, P::ManageWordFilter, DONE),
        (D::SeeWebhooks, P::ManageWebhooks, OK),
        (D::MakeWebhook, P::ManageWebhooks, StatusCode::CREATED),
        (D::ChooseRepository, P::ManageWebhooks, DONE),
        (D::MovePeople, P::MovePeople, OK),
        (D::Disconnect, P::DisconnectFromVoice, NONE),
        (D::Mute, P::MuteInVoice, DONE),
        (D::Unmute, P::MuteInVoice, DONE),
        (D::StartRoomForHosts, P::EndRooms, OK),
        (D::EndRoom, P::EndRooms, DONE),
    ]
};

impl Door {
    /// Looking only, which a time-out leaves them.
    fn looks(self) -> bool {
        use Door::*;
        matches!(
            self,
            SeeRoomSettings
                | SeeEventSettings
                | SeeAiTools
                | SeeInvites
                | SeeApps
                | SeeBans
                | SeeReports
                | SeeHeld
                | ReadAudit
                | SeeTimeOuts
                | SeeKeptOut
                | SeeWordFilter
                | SeeWebhooks
        )
    }
}

/// `ws_a`, with what the doors need.
struct Place {
    /// A member every door may act on, put back before each knock.
    tim: UserId,
    tims_token: String,
    /// A private channel everyone knocking is in, and tim.
    den: ChannelId,
    /// Two voice rooms.
    lounge: ChannelId,
    studio: ChannelId,
    message: yapp_domain::MessageId,
}

impl Ctx {
    async fn person(&self, name: &str, role: &str) -> (UserId, String) {
        let id = insert_user(&self.pool, name, &hash_password(PW).unwrap()).await;
        add_member(&self.pool, self.s.ws_a, id, role).await;
        (id, self.login(name).await)
    }

    async fn say(&self, token: &str, channel: ChannelId, text: &str) -> yapp_domain::MessageId {
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": text });
        let r = self.post(token, channel, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<MessageDto>().await.unwrap().id
    }

    async fn place(&self) -> Place {
        let (tim, tims_token) = self.person("tim", "member").await;
        let ws = self.s.ws_a;
        let den = insert_channel(&self.pool, ws, "den", "private").await;
        let lounge = insert_channel(&self.pool, ws, "lounge", "public").await;
        let studio = insert_channel(&self.pool, ws, "studio", "public").await;
        sqlx::query("UPDATE channels SET medium = 'voice' WHERE id = ANY($1)")
            .bind(vec![lounge.as_uuid(), studio.as_uuid()])
            .execute(&self.pool)
            .await
            .unwrap();
        let message = self.say(&tims_token, self.s.a_general, "hello").await;
        Place {
            tim,
            tims_token,
            den,
            lounge,
            studio,
            message,
        }
    }

    /// Put back what a knock may have changed.
    async fn put_back(&self, p: &Place) {
        let ws = self.s.ws_a.as_uuid();
        for sql in [
            "DELETE FROM workspace_bans WHERE workspace_id = $1",
            "DELETE FROM voice_mutes WHERE workspace_id = $1",
            "DELETE FROM workspace_lockdowns WHERE workspace_id = $1",
            "DELETE FROM channels WHERE workspace_id = $1 AND is_room",
            "DELETE FROM channel_sections WHERE workspace_id = $1",
            "UPDATE workspaces SET room_makers = 'moderators', rules = '' WHERE id = $1",
            "DELETE FROM channel_events WHERE workspace_id = $1",
            "INSERT INTO channel_members (channel_id, user_id) \
             SELECT c.id, m.user_id FROM channels c JOIN memberships m USING (workspace_id) \
             WHERE c.workspace_id = $1 AND c.name = 'den' ON CONFLICT DO NOTHING",
        ] {
            sqlx::query(sql).bind(ws).execute(&self.pool).await.unwrap();
        }
        for sql in [
            "DELETE FROM member_timeouts WHERE user_id = $1",
            "DELETE FROM channel_bans WHERE user_id = $1",
        ] {
            let q = sqlx::query(sql).bind(p.tim.as_uuid());
            q.execute(&self.pool).await.unwrap();
        }
        for sql in [
            "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') \
             ON CONFLICT DO NOTHING",
            "INSERT INTO channel_members (channel_id, user_id) SELECT id, $2 FROM channels \
             WHERE workspace_id = $1 AND name = 'den' ON CONFLICT DO NOTHING",
        ] {
            let q = sqlx::query(sql).bind(ws).bind(p.tim.as_uuid());
            q.execute(&self.pool).await.unwrap();
        }
    }

    /// Knock at `door` as `token`, and what it answers.
    async fn knock(&self, p: &Place, door: Door, token: &str) -> reqwest::Response {
        self.put_back(p).await;
        let (method, path, body) = self.ask(p, door).await;
        self.http
            .request(method, self.url(&path))
            .bearer_auth(token)
            .header(
                "Yapp-Features",
                "rooms.v1, voice.host.v1, moderation.v1, channel.bans.v1, events.v1, sections.v1, soundboard.v1, games.together.v1",
            )
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// A section everyone is shown, for the channel in it.
    async fn shown_section(&self) -> Uuid {
        let id = Uuid::now_v7();
        for sql in [
            "INSERT INTO channel_sections (id, workspace_id, name, position) \
             SELECT $1, workspace_id, 'Shown', 1 FROM channels WHERE id = $2",
            "INSERT INTO channel_places (channel_id, section_id, position) VALUES ($2, $1, 1) \
             ON CONFLICT (channel_id) DO UPDATE SET section_id = $1",
        ] {
            let q = sqlx::query(sql).bind(id).bind(self.s.a_general.as_uuid());
            q.execute(&self.pool).await.unwrap();
        }
        id
    }

    /// The request `door` is, after making what it acts on.
    async fn ask(&self, p: &Place, door: Door) -> (Method, String, Value) {
        let ws = format!("/v1/workspaces/{}", self.s.ws_a);
        let general = self.s.a_general;
        let (tim, den, new) = (p.tim, p.den, Uuid::now_v7());
        let name = format!("n{}", new.simple());
        let none = json!({});
        let (get, put, post, delete) = (Method::GET, Method::PUT, Method::POST, Method::DELETE);
        use Door::*;
        match door {
            MakeChannel => {
                let body = json!({ "name": name, "kind": "public" });
                (post, format!("{ws}/channels"), body)
            }
            RenameChannel => {
                let body = json!({ "name": "general" });
                (put, format!("/v1/channels/{general}/name"), body)
            }
            SetTopic => {
                let body = json!({ "topic": name });
                (put, format!("/v1/channels/{general}/topic"), body)
            }
            Pin => {
                let path = format!("/v1/channels/{general}/messages/{}/pin", p.message);
                (put, path, none)
            }
            TakeOutOfChannel => (delete, format!("/v1/channels/{den}/members/{tim}"), none),
            PlaceChannel => (put, format!("/v1/channels/{general}/place"), none),
            MakeSection => (post, format!("{ws}/sections"), json!({ "name": name })),
            RenameSection => {
                let section = self.shown_section().await;
                let body = json!({ "name": name });
                (put, format!("/v1/sections/{section}/name"), body)
            }
            PlaceSection => {
                let section = self.shown_section().await;
                (put, format!("/v1/sections/{section}/place"), none)
            }
            DeleteSection => {
                let section = self.shown_section().await;
                (delete, format!("/v1/sections/{section}"), none)
            }
            SetWelcome => (
                put,
                format!("{ws}/welcome"),
                json!({ "description": "hi", "rules": "", "suggested": [] }),
            ),
            SeeRoomSettings => (get, format!("{ws}/room-settings"), none),
            SetRoomSettings => (
                put,
                format!("{ws}/room-settings"),
                json!({ "who": "moderators", "max_open": 9 }),
            ),
            SeeEventSettings => (get, format!("{ws}/event-settings"), none),
            SetEventSettings => (
                put,
                format!("{ws}/event-settings"),
                json!({ "who": "everyone" }),
            ),
            CancelEvent => {
                let path = format!("/v1/channels/{general}/events");
                let soon = time::OffsetDateTime::now_utc() + time::Duration::days(2);
                let starts =
                    json!({ "day": soon.date().to_string(), "clock": "20:00", "zone": "Etc/UTC" });
                let event = json!({ "name": "Games", "starts": starts, "minutes": 60 });
                let r = (self.http.post(self.url(&path)))
                    .bearer_auth(&p.tims_token)
                    .header("Yapp-Features", "events.v1")
                    .json(&json!({ "client_message_id": new, "event": event }))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(r.status(), StatusCode::CREATED);
                let event = r.json::<MessageDto>().await.unwrap().event.unwrap();
                (post, format!("{path}/{}/cancel", event.id), none)
            }
            SetVoiceSettings => (
                put,
                format!("{ws}/voice-settings"),
                json!({ "everyone_moves": false }),
            ),
            SetLinkCards => (put, format!("{ws}/link-cards"), json!({ "enabled": true })),
            ChooseRepository => (
                put,
                format!("/v1/channels/{general}/repository"),
                json!({ "repository": "acme/app" }),
            ),
            SetTone => (put, format!("{ws}/tone"), json!({ "tone": "focus" })),
            SetSoundboard => (put, format!("{ws}/soundboard"), json!({ "enabled": false })),
            SetGames => (put, format!("{ws}/games"), json!({ "enabled": false })),
            Rename => (put, format!("{ws}/name"), json!({ "name": "Night Owls" })),
            PutLookBack => (post, format!("{ws}/look/put-back"), json!({ "version": 0 })),
            SeeAiTools => (get, format!("{ws}/ai-tools"), none),
            SetAiTools => (put, format!("{ws}/ai-tools"), json!({ "enabled": false })),
            SetRole => (
                put,
                format!("{ws}/members/{tim}/role"),
                json!({ "role": "member" }),
            ),
            MakeInvite => (post, format!("{ws}/invites"), none),
            SeeInvites => (get, format!("{ws}/invites"), none),
            RevokeInvite => (delete, format!("{ws}/invites/{new}"), none),
            SeeApps => (get, format!("{ws}/apps"), none),
            InstallApp => (
                post,
                format!("{ws}/apps"),
                json!({ "app_id": new, "version": "1.0.0", "scopes": [] }),
            ),
            RemoveEmoji => (delete, format!("{ws}/emoji/{new}"), none),
            RemoveSticker => (delete, format!("{ws}/stickers/{new}"), none),
            RenameSound => (
                Method::PATCH,
                format!("{ws}/sounds/{new}"),
                json!({ "name": "Horn" }),
            ),
            RemoveSound => (delete, format!("{ws}/sounds/{new}"), none),
            DeleteMessage => {
                let m = self.say(&p.tims_token, general, "rude").await;
                (delete, format!("/v1/channels/{general}/messages/{m}"), none)
            }
            Remove => (delete, format!("{ws}/members/{tim}"), none),
            Ban => (put, format!("{ws}/bans/{tim}"), json!({ "reason": "spam" })),
            SeeBans => (get, format!("{ws}/bans"), none),
            Unban => (delete, format!("{ws}/bans/{tim}"), none),
            SeeReports => (get, format!("{ws}/reports"), none),
            SeeHeld => (get, format!("{ws}/held"), none),
            ReadAudit => (get, format!("{ws}/audit"), none),
            TimeOut => (put, format!("{ws}/timeouts/{tim}"), json!({ "minutes": 5 })),
            LiftTimeOut => (delete, format!("{ws}/timeouts/{tim}"), none),
            SeeTimeOuts => (get, format!("{ws}/timeouts"), none),
            KeepOut => (
                put,
                format!("/v1/channels/{general}/bans/{tim}"),
                json!({ "minutes": 5 }),
            ),
            LetBackIn => (delete, format!("/v1/channels/{general}/bans/{tim}"), none),
            SeeKeptOut => (get, format!("/v1/channels/{general}/bans"), none),
            SetSlowMode => (
                put,
                format!("/v1/channels/{general}/slow-mode"),
                json!({ "seconds": 0 }),
            ),
            LockDown => (put, format!("{ws}/lockdown"), json!({ "reason": "" })),
            LiftLockdown => {
                sqlx::query(
                    "INSERT INTO workspace_lockdowns (workspace_id, started_at, started_by) \
                     VALUES ($1, now() - interval '1 day', $2)",
                )
                .bind(self.s.ws_a.as_uuid())
                .bind(self.s.alice.as_uuid())
                .execute(&self.pool)
                .await
                .unwrap();
                (delete, format!("{ws}/lockdown"), none)
            }
            SeeWordFilter => (get, format!("{ws}/word-filter"), none),
            AddWord => (
                post,
                format!("{ws}/word-filter"),
                json!({ "pattern": name, "action": "hold" }),
            ),
            SetNote => (
                put,
                format!("{ws}/word-filter/note"),
                json!({ "note": name }),
            ),
            SeeWebhooks => (get, format!("{ws}/webhooks"), none),
            MakeWebhook => (
                post,
                format!("{ws}/webhooks"),
                json!({ "name": "Deploys", "channel_id": general, "proof": { "password": support::PW } }),
            ),
            MovePeople => (
                post,
                format!("/v1/channels/{}/voice/move", p.lounge),
                json!({ "to": p.studio, "user_ids": [tim] }),
            ),
            Disconnect => {
                let path = format!("/v1/channels/{}/voice/{tim}", p.lounge);
                (delete, path, none)
            }
            Mute => (
                put,
                format!("{ws}/voice-mutes/{tim}"),
                json!({ "minutes": 15 }),
            ),
            Unmute => (delete, format!("{ws}/voice-mutes/{tim}"), none),
            StartRoomForHosts => (post, format!("{ws}/rooms"), none),
            EndRoom => {
                let room = insert_channel(&self.pool, self.s.ws_a, &name, "public").await;
                sqlx::query("UPDATE channels SET medium = 'voice', is_room = true WHERE id = $1")
                    .bind(room.as_uuid())
                    .execute(&self.pool)
                    .await
                    .unwrap();
                sqlx::query(
                    "INSERT INTO temporary_rooms (channel_id, workspace_id, made_by) \
                     VALUES ($1, $2, $3)",
                )
                .bind(room.as_uuid())
                .bind(self.s.ws_a.as_uuid())
                .bind(tim.as_uuid())
                .execute(&self.pool)
                .await
                .unwrap();
                (delete, format!("/v1/rooms/{room}"), none)
            }
        }
    }
}

/// Limits a table of knocks doesn't meet.
fn unhurried() -> Config {
    let plenty = (100_000, Duration::from_secs(60));
    Config {
        changes: plenty,
        sends_per_user: plenty,
        rooms_per_user: plenty,
        voice_hosting_per_user: plenty,
        ..Config::default()
    }
}

/// `answer`'s status, and its error's code if it is one.
async fn said(answer: reqwest::Response) -> (StatusCode, String) {
    let status = answer.status();
    let body = answer.text().await.unwrap();
    let code = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["error"]["code"].as_str().map(str::to_owned))
        .unwrap_or_default();
    (status, code)
}

#[test]
fn the_table_says_what_the_roles_may() {
    for (power, holds) in POWERS {
        assert_eq!(ROLES.map(|r| r.may(power)), holds, "{power:?}");
        assert!(!Role::Unknown.may(power), "{power:?}");
        assert!(
            DOORS.iter().any(|(_, p, _)| *p == power),
            "{power:?} has no door"
        );
    }
    for (i, (door, ..)) in DOORS.iter().enumerate() {
        assert!(
            !DOORS[..i].iter().any(|(d, ..)| d == door),
            "{door:?} twice"
        );
    }
}

/// Every door, as each role, as each role while timed out, and as a stranger.
#[sqlx::test(migrations = "./migrations")]
async fn each_role_opens_the_doors_it_did(pool: PgPool) {
    let c = Ctx::with_config(pool, unhurried()).await;
    let p = c.place().await;
    let mut wrong = Vec::new();
    let mut people = vec![(Role::Owner, false, c.login("alice").await)];
    for (role, name) in [
        (Role::Admin, "erin"),
        (Role::Moderator, "dave"),
        (Role::Member, "mia"),
    ] {
        people.push((role, false, c.person(name, role.as_str()).await.1));
        let held = c.person(&format!("held_{name}"), role.as_str()).await;
        sqlx::query(
            "INSERT INTO member_timeouts (workspace_id, user_id, until, by_user) \
             VALUES ($1, $2, now() + interval '1 day', $3)",
        )
        .bind(c.s.ws_a.as_uuid())
        .bind(held.0.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
        people.push((role, true, held.1));
    }
    let stranger = c.login("carol").await;
    for (door, power, open) in DOORS {
        let holds = POWERS.iter().find(|(p, _)| *p == power).unwrap().1;
        for (role, timed_out, token) in &people {
            // Custom roles came with one change to the four: an admin sets the built-in
            // roles below their own (`tests/custom_roles.rs`).
            let has = holds[ROLES.iter().position(|r| r == role).unwrap()]
                || (door, *role) == (Door::SetRole, Role::Admin);
            let (status, code) = said(c.knock(&p, door, token).await).await;
            let right = match (has, *timed_out && !door.looks()) {
                (true, false) => status == open,
                (true, true) => code == "timed_out",
                // Where a member may never go, whether they're timed out isn't said, but
                // where they'd act as anyone may, it is.
                (false, true) => code == "forbidden" || code == "timed_out",
                (false, false) => code == "forbidden",
            };
            if !right {
                let held = if *timed_out { ", timed out" } else { "" };
                wrong.push(format!("{door:?} as {role:?}{held}: {status} {code}"));
            }
        }
        let (status, code) = said(c.knock(&p, door, &stranger).await).await;
        if status != StatusCode::NOT_FOUND {
            wrong.push(format!("{door:?} as a stranger: {status} {code}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Who may act on whom: strictly below for what lasts, level is fine in voice.
#[sqlx::test(migrations = "./migrations")]
async fn each_role_reaches_whom_it_did(pool: PgPool) {
    let c = Ctx::with_config(pool, unhurried()).await;
    let p = c.place().await;
    let rank = |r: Role| ROLES.iter().rev().position(|x| *x == r).unwrap();
    let mut wrong = Vec::new();
    let mut actors = vec![(Role::Owner, c.login("alice").await)];
    for (role, name) in [
        (Role::Admin, "erin"),
        (Role::Moderator, "dave"),
        (Role::Member, "mia"),
    ] {
        actors.push((role, c.person(name, role.as_str()).await.1));
    }
    // There's one owner, so tim takes the others' places and alice is the owner acted on.
    let alice = Place {
        tim: c.s.alice,
        tims_token: actors[0].1.clone(),
        ..c.place_of(&p)
    };
    for target in ROLES {
        for (role, token) in &actors {
            if *role == Role::Owner && target == Role::Owner {
                continue;
            }
            let on = if target == Role::Owner { &alice } else { &p };
            for (door, level_is_fine) in [
                (Door::DeleteMessage, false),
                (Door::TimeOut, false),
                (Door::KeepOut, false),
                (Door::Ban, false),
                (Door::Remove, false),
                (Door::Mute, true),
            ] {
                c.put_back(on).await;
                if target != Role::Owner {
                    sqlx::query("UPDATE memberships SET role = $1 WHERE user_id = $2")
                        .bind(target.as_str())
                        .bind(p.tim.as_uuid())
                        .execute(&c.pool)
                        .await
                        .unwrap();
                }
                let reaches = rank(*role) > 0
                    && (rank(*role) > rank(target) || level_is_fine && rank(*role) == rank(target));
                let (status, code) = said(c.knock(on, door, token).await).await;
                let right = match reaches {
                    true => status.is_success(),
                    false => code == "forbidden",
                };
                if !right {
                    wrong.push(format!(
                        "{door:?} as {role:?} on {target:?}: {status} {code}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

impl Ctx {
    /// `p` again, for someone else in it.
    fn place_of(&self, p: &Place) -> Place {
        Place {
            tim: p.tim,
            tims_token: p.tims_token.clone(),
            ..*p
        }
    }
}
