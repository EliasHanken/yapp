//! Events in channels (`events.v1`, docs/plans/2026-12-22-events.md): made as a message,
//! changed and cancelled by whoever made them or manages events, answered by whoever reads
//! the channel, and told of once before they start. That the time on the clock is the
//! right moment is tested where it's worked out (`channel_events::times`).

#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod roles;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, comes_true, day_ahead, error_code, next_matching};
use time::OffsetDateTime;
use time::macros::{format_description, time};
use yapp_domain::{ChannelId, ClientMessageId, RemindBefore, Switch, UserId, WorkspaceId};
use yapp_protocol::channel_events::{
    EventChange, EventDto, EventPeopleResponse, EventReminderDto, EventResponse, EventsResponse,
    MyEventDto,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, HistoryResponse, ListWorkspacesResponse, MessageDto,
    OpenDirectResponse,
};
use yapp_protocol::inbox::{InboxItemDto, InboxKind, InboxResponse};
use yapp_server::app::{AppState, Config};
use yapp_server::testing::{add_channel_member, insert_channel};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const LIVE: &[&str] = &["resume.v1", "events.v1", "inbox.v1"];

/// No limit in the way, and reminders looked at often.
fn quick() -> Config {
    Config {
        sends_per_user: (10_000, Duration::from_secs(1)),
        changes: (10_000, Duration::from_secs(1)),
        scheduled_every: Duration::from_millis(30),
        ..Config::default()
    }
}

/// An evening of board games `seconds` from now, to the minute, an hour long.
fn games_in(seconds: i64) -> Value {
    let at = OffsetDateTime::now_utc() + time::Duration::seconds(seconds);
    json!({
        "name": "Board games",
        "text": "Bring snacks",
        "starts": {
            "day": at.format(format_description!("[year]-[month]-[day]")).unwrap(),
            "clock": at.format(format_description!("[hour]:[minute]")).unwrap(),
            "zone": "Etc/UTC",
        },
        "minutes": 60,
    })
}

/// What `e` is made of, for a change that keeps its time. Taken from the clock again, that
/// could be a minute later: a new time, which asks everyone again.
fn as_it_is(e: &EventDto) -> Value {
    json!({ "name": e.name, "text": e.text, "starts": e.starts, "minutes": e.minutes })
}

/// `event` with `key` set to `value`.
fn with(mut event: Value, key: &str, value: impl Into<Value>) -> Value {
    event[key] = value.into();
    event
}

impl Ctx {
    async fn quick(pool: PgPool) -> Ctx {
        Ctx::with_config(pool, quick()).await
    }

    /// A request from an app that shows events.
    async fn call(&self, token: &str, method: Method, path: &str, body: Value) -> Response {
        self.http
            .request(method, self.url(path))
            .header("yapp-features", "events.v1, inbox.v1, threads.v1, roles.v1")
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn try_make(&self, token: &str, channel: ChannelId, event: Value) -> Response {
        let body = json!({ "client_message_id": ClientMessageId::new(), "event": event });
        let path = format!("/v1/channels/{channel}/events");
        self.call(token, Method::POST, &path, body).await
    }

    async fn make(&self, token: &str, channel: ChannelId, event: Value) -> EventDto {
        let r = self.try_make(token, channel, event).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        *r.json::<MessageDto>().await.unwrap().event.unwrap()
    }

    /// Ask `method` of `event` at `what`, after its own path.
    async fn at(
        &self,
        token: &str,
        method: Method,
        e: &EventDto,
        what: &str,
        b: Value,
    ) -> Response {
        let path = format!("/v1/channels/{}/events/{}{what}", e.channel_id, e.id);
        self.call(token, method, &path, b).await
    }

    async fn change(&self, token: &str, e: &EventDto, new: Value) -> Response {
        let body = json!({ "version": e.version, "event": new });
        self.at(token, Method::PUT, e, "", body).await
    }

    async fn cancel(&self, token: &str, e: &EventDto) -> Response {
        self.at(token, Method::POST, e, "/cancel", json!({})).await
    }

    async fn interest(&self, token: &str, e: &EventDto, yes: bool, remind: &str) -> Response {
        let body = json!({ "interested": yes, "remind": remind });
        self.at(token, Method::PUT, e, "/interest", body).await
    }

    async fn go(&self, token: &str, e: &EventDto, yes: bool) -> Response {
        let day = json!(e.starts)["day"].as_str().unwrap().to_owned();
        let path = format!("/going/{day}");
        let starts_at = &json!(e.dates[0])["starts_at"];
        let body = json!({ "going": yes, "starts_at": starts_at });
        self.at(token, Method::PUT, e, &path, body).await
    }

    async fn going(&self, token: &str, e: &EventDto) -> Vec<String> {
        let day = json!(e.starts)["day"].as_str().unwrap().to_owned();
        let r = self
            .at(token, Method::GET, e, &format!("/going/{day}"), json!({}))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        let people = r.json::<EventPeopleResponse>().await.unwrap().people;
        people.into_iter().map(|p| p.username).collect()
    }

    async fn events(&self, token: &str) -> Vec<EventDto> {
        let r = self.call(token, Method::GET, "/v1/events", json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<EventsResponse>().await.unwrap().events
    }

    /// The only event `token` can see.
    async fn event(&self, token: &str) -> EventDto {
        let mut events = self.events(token).await;
        assert_eq!(events.len(), 1);
        events.remove(0)
    }

    async fn mine(&self, token: &str) -> MyEventDto {
        self.event(token).await.mine.unwrap()
    }

    async fn message(&self, token: &str, e: &EventDto) -> MessageDto {
        let path = format!("/v1/channels/{}/messages", e.channel_id);
        let r = self.call(token, Method::GET, &path, json!({})).await;
        let history: HistoryResponse = r.json().await.unwrap();
        let found = history.messages.into_iter().find(|m| m.id == e.message_id);
        found.unwrap()
    }

    async fn activity(&self, token: &str) -> Vec<InboxItemDto> {
        let r = self.call(token, Method::GET, "/v1/inbox", json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<InboxResponse>().await.unwrap().items
    }

    /// `token` is done with everything in their Activity.
    async fn finish_all(&self, token: &str) {
        let items = self.activity(token).await;
        let ids: Vec<_> = items.iter().map(|i| i.message.id).collect();
        let body = json!({ "message_ids": ids, "done": true });
        let r = self.call(token, Method::PUT, "/v1/inbox/done", body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert!(self.activity(token).await.is_empty());
    }

    async fn delete_message_of(&self, token: &str, e: &EventDto) {
        let path = format!("/v1/channels/{}/messages/{}", e.channel_id, e.message_id);
        let r = self.call(token, Method::DELETE, &path, json!({})).await;
        assert!(r.status().is_success());
    }

    /// `many` events in A's general, made by bob and then alice's, so nobody's own ten
    /// fill up; the last of them.
    async fn a_calendar_of(&self, many: usize, bob: &str) -> EventDto {
        let mut last = None;
        for _ in 0..many {
            last = Some(self.make(bob, self.s.a_general, games_in(HOUR)).await);
            sqlx::query("UPDATE messages SET author_id = $1 WHERE author_id = $2")
                .bind(self.s.alice.as_uuid())
                .bind(self.s.bob.as_uuid())
                .execute(&self.pool)
                .await
                .unwrap();
        }
        last.unwrap()
    }

    async fn event_log(&self, token: &str) -> Vec<(AuditAction, String)> {
        let path = format!("/v1/workspaces/{}/audit", self.s.ws_a);
        let r = self.call(token, Method::GET, &path, json!({})).await;
        let log: AuditLogResponse = r.json().await.unwrap();
        let ours = [
            AuditAction::EventSettingsChanged,
            AuditAction::EventChanged,
            AuditAction::EventCancelled,
        ];
        let entries = log.entries.into_iter().rev();
        entries
            .filter(|e| ours.contains(&e.action))
            .map(|e| (e.action, e.detail))
            .collect()
    }

    async fn set_makers(&self, token: &str, ws: WorkspaceId, who: &str) -> StatusCode {
        let path = format!("/v1/workspaces/{ws}/event-settings");
        let body = json!({ "who": who });
        self.call(token, Method::PUT, &path, body).await.status()
    }

    async fn may_make(&self, token: &str) -> bool {
        let r = self
            .call(token, Method::GET, "/v1/workspaces", json!({}))
            .await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        let ws = self.s.ws_a;
        let mut all = list.workspaces.into_iter();
        all.find(|w| w.id == ws).unwrap().may_make_events
    }

    /// `seconds` go by, for `e` and what's told of it.
    async fn time_passes(&self, e: &EventDto, seconds: i64) {
        self.moments_shift(e, seconds).await;
        for sql in [
            "UPDATE channel_event_dates d \
             SET day = (e.day + e.clock - make_interval(secs => $2))::date \
             FROM channel_events e WHERE e.id = d.event_id AND e.id = $1",
            "UPDATE channel_events SET day = (day + clock - make_interval(secs => $2))::date, \
             clock = (day + clock - make_interval(secs => $2))::time WHERE id = $1",
        ] {
            let done = sqlx::query(sql).bind(e.id.as_uuid()).bind(seconds as f64);
            done.execute(&self.pool).await.unwrap();
        }
    }

    /// The moments of `e` are `seconds` sooner, and the time it was written for the same.
    async fn moments_shift(&self, e: &EventDto, seconds: i64) {
        let mut tx = self.pool.begin().await.unwrap();
        for sql in [
            "UPDATE channel_event_reminders SET starts_at = starts_at - make_interval(secs => $2), \
             remind_at = remind_at - make_interval(secs => $2) WHERE event_id = $1",
            "UPDATE channel_event_dates SET starts_at = starts_at - make_interval(secs => $2), \
             ends_at = ends_at - make_interval(secs => $2) WHERE event_id = $1",
        ] {
            let done = sqlx::query(sql).bind(e.id.as_uuid()).bind(seconds as f64);
            done.execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
    }

    /// The reminder that came to `token` for the only event they see.
    async fn told(&self, token: &str) -> EventReminderDto {
        let mut told = None;
        let came = comes_true(async || {
            told = self.mine(token).await.reminder;
            told.is_some()
        });
        assert!(came.await, "no reminder came");
        told.unwrap()
    }

    /// Reminders that wait, or were told.
    async fn reminders(&self, told: bool) -> i64 {
        let sql = "SELECT count(*) FROM channel_event_reminders WHERE (told_at IS NOT NULL) = $1";
        let count = sqlx::query_scalar(sql).bind(told);
        count.fetch_one(&self.pool).await.unwrap()
    }

    /// Minutes before the start that `who` is reminded.
    async fn minutes_before(&self, who: UserId) -> Option<i32> {
        sqlx::query_scalar(
            "SELECT (extract(epoch FROM starts_at - remind_at) / 60)::int \
             FROM channel_event_reminders WHERE user_id = $1 AND told_at IS NULL",
        )
        .bind(who.as_uuid())
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    /// Long enough for the loop to have looked several times.
    async fn looked(&self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    /// Stop this server and start another on the same database.
    async fn restarted(self) -> Ctx {
        self.srv.shutdown().await.unwrap();
        let state = AppState::with_config(self.pool.clone(), quick());
        let srv = yapp_server::app::spawn(state, "127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        Ctx { srv, ..self }
    }

    async fn voice(&self, ws: WorkspaceId, name: &str, kind: &str) -> ChannelId {
        let channel = insert_channel(&self.pool, ws, name, kind).await;
        sqlx::query("UPDATE channels SET medium = 'voice' WHERE id = $1")
            .bind(channel.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
        channel
    }

    async fn keep_out(&self, who: UserId, channel: ChannelId) {
        sqlx::query("INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)")
            .bind(channel.as_uuid())
            .bind(who.as_uuid())
            .execute(&self.pool)
            .await
            .unwrap();
    }
}

async fn answer(r: Response) -> EventResponse {
    assert_eq!(r.status(), StatusCode::OK);
    r.json().await.unwrap()
}

/// How many times `events.changed` comes within a moment.
async fn told_to_read_again(ws: &mut Ws) -> usize {
    let end = tokio::time::Instant::now() + Duration::from_millis(400);
    let mut times = 0;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(end, ws.next()).await {
        let text = frame.into_text().unwrap_or_default();
        if let Ok(Some(ServerFrame::EventsChanged)) = ServerFrame::decode(&text) {
            times += 1;
        }
    }
    times
}

async fn changed(ws: &mut Ws) -> EventChange {
    next_matching(ws, "event.changed", |f| match f {
        ServerFrame::EventChanged(change) => Some(*change),
        _ => None,
    })
    .await
}

// Making one.

#[sqlx::test(migrations = "./migrations")]
async fn an_event_is_a_message_that_says_it_in_one_line_too(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut bobs = c.gateway_with(&bob, LIVE).await;
    let lounge = c.voice(c.s.ws_a, "lounge", "public").await;
    // Tokyo's clocks never change, so this is one moment all year.
    let day = day_ahead();
    let event = json!({
        "name": "Board games",
        "text": "Bring snacks",
        "starts": { "day": day.to_string(), "clock": "20:00", "zone": "Asia/Tokyo" },
        "minutes": 90,
        "voice_channel": lounge,
    });
    let body = json!({ "client_message_id": ClientMessageId::new(), "event": event });
    let path = format!("/v1/channels/{}/events", c.s.a_general);
    let r = c.call(&alice, Method::POST, &path, body.clone()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let made: MessageDto = r.json().await.unwrap();
    let written =
        format_description!("[weekday repr:short] [day padding:none] [month repr:long] [year]");
    let written = day.format(written).unwrap();
    assert_eq!(
        made.body,
        format!("Board games, {written} at 20:00 (Tokyo)")
    );
    let card = made.event.as_deref().unwrap();
    assert_eq!((card.made_by.id, card.message_id), (c.s.alice, made.id));
    assert_eq!(
        (card.name.as_str(), card.text.as_str()),
        ("Board games", "Bring snacks")
    );
    assert_eq!((card.minutes, card.version, card.cancelled), (90, 1, false));
    assert_eq!(card.dates.len(), 1);
    assert_eq!(
        card.dates[0].starts_at,
        day.with_time(time!(11:00)).assume_utc()
    );
    let mine = card.mine.as_ref().unwrap();
    assert!(mine.interested, "whoever makes one is reminded of it");
    assert_eq!(mine.voice_channel, Some(lounge));
    // Everyone there gets it with its message, without what's the maker's alone.
    let shared = next_matching(&mut bobs, "message.created", |f| match f {
        ServerFrame::MessageCreated { message } => message.event,
        _ => None,
    })
    .await;
    assert_eq!(*shared, card.shared());
    let bobs_own = c.message(&bob, card).await.event.unwrap().mine.unwrap();
    assert!(!bobs_own.interested);
    assert_eq!(c.event(&bob).await.id, card.id);
    // Sent again, as after an answer that got lost, it's the same one.
    let again = c.call(&alice, Method::POST, &path, body).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(again.json::<MessageDto>().await.unwrap().id, made.id);
    assert_eq!(c.events(&alice).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_shows_no_events_has_the_text_and_no_doors(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let alice = c.login("alice").await;
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    let r = c.get(&alice, "/v1/events").await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let path = format!("/v1/channels/{}/events/{}/cancel", c.s.a_general, made.id);
    let r = c.post_json(&alice, &path, &json!({})).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    assert!(!c.event(&alice).await.cancelled);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_may_leave_events_to_its_moderators(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, mod_) = c.joined("mona", c.s.ws_a, "moderator").await;
    assert!(c.may_make(&bob).await, "everyone may, to begin with");
    let made = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    assert_eq!(
        c.set_makers(&bob, c.s.ws_a, "moderators").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.set_makers(&alice, c.s.ws_a, "moderators").await,
        StatusCode::OK
    );
    assert!(!c.may_make(&bob).await && c.may_make(&mod_).await);
    let r = c.try_make(&bob, c.s.a_general, games_in(HOUR)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    c.make(&mod_, c.s.a_general, games_in(HOUR)).await;
    // What's made stays its maker's.
    let renamed = with(as_it_is(&made), "name", "Chess");
    assert_eq!(
        c.change(&bob, &made, renamed).await.status(),
        StatusCode::OK
    );
    let logged = (AuditAction::EventSettingsChanged, "moderators".to_owned());
    assert_eq!(c.event_log(&alice).await, [logged]);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_is_for_a_time_ahead_and_a_place_you_can_use(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let general = c.s.a_general;
    let private_voice = c.voice(c.s.ws_a, "den", "private").await;
    add_channel_member(&c.pool, private_voice, c.s.alice).await;
    let elsewhere = c.voice(c.s.ws_b, "theirs", "public").await;
    let nowhere =
        json!({ "day": day_ahead().to_string(), "clock": "20:00", "zone": "Europe/Atlantis" });
    let games = || games_in(HOUR);
    for (why, event) in [
        ("over already", games_in(-HOUR)),
        ("in two years", games_in(2 * 366 * 24 * HOUR)),
        ("in no zone", with(games(), "starts", nowhere)),
        ("without a name", with(games(), "name", "  ")),
        ("no time at all", with(games(), "minutes", 0)),
        (
            "in a text channel",
            with(games(), "voice_channel", json!(general)),
        ),
        (
            "where bob isn't let in",
            with(games(), "voice_channel", json!(private_voice)),
        ),
        (
            "in another workspace",
            with(games(), "voice_channel", json!(elsewhere)),
        ),
    ] {
        let r = c.try_make(&bob, general, event).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{why}");
    }
    assert!(c.events(&bob).await.is_empty());
    // Someone who can see that voice channel may name it; others learn only that there's one.
    let there = with(games(), "voice_channel", json!(private_voice));
    add_channel_member(&c.pool, private_voice, c.s.bob).await;
    let (_, mona) = c.joined("mona", c.s.ws_a, "moderator").await;
    c.make(&bob, general, there).await;
    let seen = c.event(&mona).await;
    assert!(seen.in_voice);
    assert_eq!(seen.mine.as_ref().unwrap().voice_channel, None);
    // Someone who changes it without having been told where it is doesn't take it off.
    assert_eq!(
        c.change(&mona, &seen, as_it_is(&seen)).await.status(),
        StatusCode::OK
    );
    assert_eq!(c.mine(&bob).await.voice_channel, Some(private_voice));
    let now = c.event(&bob).await;
    let same = as_it_is(&now);
    assert_eq!(c.change(&bob, &now, same).await.status(), StatusCode::OK);
    assert!(!c.event(&bob).await.in_voice);
}

#[sqlx::test(migrations = "./migrations")]
async fn conversations_and_forums_have_no_events(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let alice = c.login("alice").await;
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let direct = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let forum = insert_channel(&c.pool, c.s.ws_a, "ideas", "public").await;
    let room = c.voice(c.s.ws_a, "room", "public").await;
    for (sql, channel) in [
        ("UPDATE channels SET medium = 'forum' WHERE id = $1", forum),
        ("UPDATE channels SET is_room = true WHERE id = $1", room),
    ] {
        let done = sqlx::query(sql).bind(channel.as_uuid());
        done.execute(&c.pool).await.unwrap();
    }
    for channel in [direct, forum, room] {
        let r = c.try_make(&alice, channel, games_in(HOUR)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn one_person_has_ten_coming_up_at_most(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut last = None;
    for _ in 0..10 {
        last = Some(c.make(&bob, c.s.a_general, games_in(HOUR)).await);
    }
    let r = c.try_make(&bob, c.s.a_general, games_in(HOUR)).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    // One that's off makes room, as one that's over does.
    let last = last.unwrap();
    assert_eq!(c.cancel(&bob, &last).await.status(), StatusCode::OK);
    let next = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    c.time_passes(&next, 3 * HOUR).await;
    c.make(&bob, c.s.a_general, games_in(HOUR)).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_has_a_hundred_coming_up_at_most(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let last = c.a_calendar_of(100, &bob).await;
    let full = c.try_make(&bob, c.s.a_general, games_in(HOUR)).await;
    assert_eq!(full.status(), StatusCode::CONFLICT);
    // One that's over makes room.
    c.time_passes(&last, 3 * HOUR).await;
    c.make(&bob, c.s.a_general, games_in(HOUR)).await;
}

/// Both ask while the workspace is held, so neither has counted yet.
#[sqlx::test(migrations = "./migrations")]
async fn the_last_place_goes_to_one_of_two(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    c.a_calendar_of(99, &bob).await;
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(c.s.ws_a.as_uuid())
        .execute(&mut *held)
        .await
        .unwrap();
    let go = async {
        c.so_many_wait(2).await;
        held.commit().await.unwrap();
    };
    let (one, other, ()) = tokio::join!(
        c.try_make(&bob, c.s.a_general, games_in(HOUR)),
        c.try_make(&dora, c.s.a_general, games_in(HOUR)),
        go
    );
    let mut answers = [one.status(), other.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::CREATED, StatusCode::CONFLICT]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_filtered_word_stops_it_in_its_name_and_in_its_text(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let path = format!("/v1/workspaces/{}/word-filter", c.s.ws_a);
    let r = c
        .post_json(
            &alice,
            &path,
            &json!({ "pattern": "zebra", "action": "block" }),
        )
        .await;
    assert!(r.status().is_success());
    for key in ["name", "text"] {
        let event = with(games_in(HOUR), key, "a zebra");
        let r = c.try_make(&bob, c.s.a_general, event.clone()).await;
        assert!(r.status().is_client_error(), "{key}");
        let r = c.change(&bob, &made, event).await;
        assert!(r.status().is_client_error(), "{key}, changed");
    }
    assert_eq!(c.event(&bob).await.version, 1);
}

// Changing and cancelling one.

#[sqlx::test(migrations = "./migrations")]
async fn a_new_name_keeps_whos_going_and_a_new_time_asks_again(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    answer(c.go(&bob, &made, true).await).await;
    answer(c.interest(&dora, &made, true, "ten_minutes").await).await;
    let r = c
        .change(&alice, &made, with(as_it_is(&made), "name", "Chess"))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let message: MessageDto = r.json().await.unwrap();
    assert!(message.body.starts_with("Chess, ") && message.edited_at.is_some());
    let renamed = *message.event.unwrap();
    assert_eq!((renamed.name.as_str(), renamed.version), ("Chess", 2));
    assert_eq!(c.going(&alice, &made).await, ["bob"]);
    assert!(
        c.activity(&bob).await.is_empty(),
        "nothing they'd miss it by"
    );
    // What someone else changed meanwhile isn't written over.
    let r = c.change(&alice, &made, games_in(3 * HOUR)).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let r = c.change(&alice, &renamed, games_in(3 * HOUR)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let moved = c.event(&bob).await;
    assert_eq!(moved.dates[0].going_count, 0);
    assert!(c.going(&bob, &moved).await.is_empty());
    let bobs = moved.mine.unwrap();
    assert!(bobs.going.is_empty());
    assert_eq!(bobs.asked_again.len(), 1, "they're asked, not forgotten");
    assert!(
        c.mine(&dora).await.interested,
        "that's about the event, not the date"
    );
    for token in [&bob, &dora] {
        let news = c.activity(token).await;
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].kind, InboxKind::EventMoved);
        assert_eq!(news[0].event_at, Some(moved.dates[0].starts_at));
        // Their plan, which it stays though they block whoever made it.
        let told = news[0].message.event.as_ref().unwrap();
        assert_eq!(told.mine, c.event(token).await.mine);
    }
    assert!(c.activity(&alice).await.is_empty(), "they did it");
}

/// Bob finishes each line without answering; dora leaves hers where it is; kim takes back
/// that they're going.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_was_coming_hears_every_move_until_they_say_no(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let (_, kim) = c.joined("kim", c.s.ws_a, "member").await;
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    for token in [&bob, &dora, &kim] {
        answer(c.go(token, &made, true).await).await;
    }
    for hours in [3, 4] {
        let now = c.event(&alice).await;
        let r = c.change(&alice, &now, games_in(hours * HOUR)).await;
        assert_eq!(r.status(), StatusCode::OK);
        let at = c.event(&alice).await.dates[0].starts_at;
        for token in [&bob, &dora] {
            let news = c.activity(token).await;
            assert_eq!(news.len(), 1, "{hours}");
            assert_eq!(
                (news[0].kind, news[0].event_at),
                (InboxKind::EventMoved, Some(at))
            );
        }
        c.finish_all(&bob).await;
        let now = c.event(&kim).await;
        let said = answer(c.go(&kim, &now, false).await).await;
        assert!(said.event.mine.unwrap().asked_again.is_empty());
        c.finish_all(&kim).await;
    }
    assert_eq!(
        c.reminders(false).await,
        1,
        "the maker's: the others said yes to another time"
    );
    let now = c.event(&alice).await;
    assert_eq!(c.cancel(&alice, &now).await.status(), StatusCode::OK);
    for token in [&bob, &dora] {
        let news = c.activity(token).await;
        assert_eq!((news.len(), news[0].kind), (1, InboxKind::EventCancelled));
    }
    assert!(c.activity(&kim).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn saying_yes_again_counts_and_reminds_again(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    answer(c.go(&bob, &made, true).await).await;
    c.change(&alice, &made, games_in(3 * HOUR)).await;
    assert_eq!(c.reminders(false).await, 1);
    let moved = c.event(&bob).await;
    let said = answer(c.go(&bob, &moved, true).await).await.event;
    assert_eq!(said.dates[0].going_count, 1);
    let mine = said.mine.unwrap();
    assert_eq!((mine.going.len(), mine.asked_again.len()), (1, 0));
    assert_eq!(c.reminders(false).await, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_same_moment_on_another_clock_moves_nothing(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    // London and Oslo change their clocks in the same moment, so they're always an hour apart.
    let (day, next_day) = (day_ahead(), day_ahead().next_day().unwrap());
    let at = |day: time::Date, clock: &str, zone: &str| {
        let starts = json!({ "day": day.to_string(), "clock": clock, "zone": zone });
        with(games_in(HOUR), "starts", starts)
    };
    let made = c
        .make(&alice, c.s.a_general, at(day, "23:30", "Europe/London"))
        .await;
    answer(c.go(&bob, &made, true).await).await;
    let r = c
        .change(&alice, &made, at(next_day, "00:30", "Europe/Oslo"))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let now = c.event(&bob).await;
    assert_eq!(now.dates[0].starts_at, made.dates[0].starts_at);
    assert_eq!(json!(now.dates[0])["day"], next_day.to_string());
    assert_eq!(c.going(&bob, &now).await, ["bob"]);
    assert!(c.activity(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_its_maker_and_those_who_manage_events_change_it(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let (_, mona) = c.joined("mona", c.s.ws_a, "moderator").await;
    let carol = c.login("carol").await;
    let made = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let new = || with(as_it_is(&made), "name", "Chess");
    assert_eq!(
        c.change(&dora, &made, new()).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(c.cancel(&dora, &made).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        c.change(&carol, &made, new()).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        c.cancel(&carol, &made).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(c.change(&bob, &made, new()).await.status(), StatusCode::OK);
    assert!(c.event_log(&alice).await.is_empty(), "their own");
    let now = c.event(&bob).await;
    let back = with(as_it_is(&now), "name", "Board games");
    assert_eq!(c.change(&mona, &now, back).await.status(), StatusCode::OK);
    assert_eq!(c.cancel(&mona, &now).await.status(), StatusCode::OK);
    let log = c.event_log(&alice).await;
    let actions: Vec<_> = log.iter().map(|(action, _)| *action).collect();
    assert_eq!(
        actions,
        [AuditAction::EventChanged, AuditAction::EventCancelled]
    );
    for (_, detail) in log {
        assert!(
            detail.contains("general") && !detail.contains("Chess"),
            "{detail}"
        );
        assert!(!detail.contains("Board"), "{detail}");
    }
    assert_eq!(c.activity(&bob).await[0].kind, InboxKind::EventCancelled);
}

/// Those who manage events change anyone's but of someone above them.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_changes_the_event_of_someone_above_them(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let alice = c.login("alice").await;
    let (_, mona) = c.joined("mona", c.s.ws_a, "moderator").await;
    let (_, milo) = c.joined("milo", c.s.ws_a, "moderator").await;
    for (maker, whose, answer) in [
        (&alice, "the owner's", StatusCode::FORBIDDEN),
        (&milo, "another moderator's", StatusCode::OK),
        (&mona, "their own", StatusCode::OK),
    ] {
        let made = c.make(maker, c.s.a_general, games_in(HOUR)).await;
        let new = with(as_it_is(&made), "name", "Chess");
        let changed = c.change(&mona, &made, new).await.status();
        let cancelled = c.cancel(&mona, &made).await.status();
        assert_eq!((changed, cancelled), (answer, answer), "{whose}");
    }
}

/// The switch makes nobody staff: it opens members' and other hosts' events, and shields its
/// holder from nothing.
#[sqlx::test(migrations = "./migrations")]
async fn an_event_host_is_no_moderator(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, mona) = c.joined("mona", c.s.ws_a, "moderator").await;
    let host = c.role(&alice, "Event host", &[Switch::ManageEvents]).await;
    let (hana_id, hana) = c.joined("hana", c.s.ws_a, "member").await;
    let (hugo_id, hugo) = c.joined("hugo", c.s.ws_a, "member").await;
    for id in [hana_id, hugo_id] {
        assert_eq!(c.give(&alice, id, host).await, StatusCode::NO_CONTENT);
    }
    for (maker, whose, answer) in [
        (&bob, "a member's", StatusCode::OK),
        (&hugo, "another host's", StatusCode::OK),
        (&mona, "a moderator's", StatusCode::FORBIDDEN),
        (&alice, "the owner's", StatusCode::FORBIDDEN),
    ] {
        let made = c.make(maker, c.s.a_general, games_in(HOUR)).await;
        let new = with(as_it_is(&made), "name", "Chess");
        let changed = c.change(&hana, &made, new).await.status();
        let cancelled = c.cancel(&hana, &made).await.status();
        assert_eq!((changed, cancelled), (answer, answer), "{whose}");
    }
    let theirs = c.make(&hana, c.s.a_general, games_in(HOUR)).await;
    c.delete_message_of(&mona, &theirs).await;
    let timed_out = c.time_out(&mona, c.s.ws_a, hana_id, 10).await;
    assert!(timed_out.is_success(), "{timed_out}");
}

/// They saw one time and it has another: also when that's the same day, or a day later.
#[sqlx::test(migrations = "./migrations")]
async fn a_yes_to_the_old_time_isnt_one_to_the_new(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let mut seen = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    for hours in [3, 4 + 24] {
        let now = c.event(&alice).await;
        let moved = c.change(&alice, &now, games_in(hours * HOUR)).await;
        assert_eq!(moved.status(), StatusCode::OK);
        // As Bob's app has it until it hears of the move.
        let r = c.go(&bob, &seen, true).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{hours}");
        let now = c.event(&bob).await;
        assert_eq!(now.dates[0].going_count, 0);
        assert!(now.mine.as_ref().unwrap().going.is_empty());
        let said = answer(c.go(&bob, &now, true).await).await.event;
        assert_eq!(said.dates[0].going_count, 1);
        seen = now;
    }
    // A new name alone is no reason to ask twice.
    let now = c.event(&alice).await;
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let mut new = json!({ "name": "Chess", "starts": now.starts, "minutes": 120 });
    new["text"] = json!("");
    assert_eq!(c.change(&alice, &now, new).await.status(), StatusCode::OK);
    answer(c.go(&dora, &now, true).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_moves_it_isnt_asked_about_their_own_move(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    for token in [&alice, &bob] {
        answer(c.go(token, &made, true).await).await;
    }
    let r = c.change(&alice, &made, games_in(3 * HOUR)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let now = c.event(&alice).await;
    assert_eq!(c.going(&alice, &now).await, ["alice"]);
    let mine = now.mine.unwrap();
    assert_eq!((mine.going.len(), mine.asked_again.len()), (1, 0));
    assert_eq!(c.mine(&bob).await.asked_again.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_cancelled_event_stays_to_be_seen_and_is_answered_no_more(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    answer(c.go(&bob, &made, true).await).await;
    let r = c.cancel(&alice, &made).await;
    assert_eq!(r.status(), StatusCode::OK);
    let message: MessageDto = r.json().await.unwrap();
    assert!(message.body.starts_with("Cancelled: Board games, "));
    let off = c.event(&bob).await;
    assert!(off.cancelled);
    assert_eq!(c.going(&bob, &off).await, ["bob"]);
    let news = c.activity(&bob).await;
    assert_eq!((news.len(), news[0].kind), (1, InboxKind::EventCancelled));
    assert_eq!(c.reminders(false).await, 0);
    // Again, as after an answer that got lost, says the same and tells nobody twice.
    let again: MessageDto = c.cancel(&alice, &made).await.json().await.unwrap();
    assert_eq!((again.body, again.rev), (message.body, message.rev));
    for r in [
        c.change(&alice, &off, games_in(HOUR)).await,
        c.interest(&bob, &off, true, "hour").await,
        c.go(&alice, &off, true).await,
    ] {
        assert_eq!(r.status(), StatusCode::CONFLICT);
    }
    answer(c.go(&bob, &off, false).await).await;
    assert!(c.going(&bob, &off).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_its_message_tells_whoever_was_coming_and_repeats_nothing(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let made = c.make(&bob, c.s.a_general, games_in(2 * HOUR)).await;
    answer(c.go(&dora, &made, true).await).await;
    let path = format!(
        "/v1/channels/{}/messages/{}",
        c.s.a_general, made.message_id
    );
    // As text it isn't edited: the line would say one thing and the card another.
    let r = c
        .call(&bob, Method::PATCH, &path, json!({ "body": "tomorrow" }))
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let mut doras = c.gateway_with(&dora, LIVE).await;
    let r = c.call(&alice, Method::DELETE, &path, json!({})).await;
    assert!(r.status().is_success());
    next_matching(&mut doras, "inbox.changed", |f| {
        matches!(f, ServerFrame::InboxChanged).then_some(())
    })
    .await;
    assert!(c.events(&dora).await.is_empty());
    // The maker too: they were coming, and someone else took it down.
    for token in [&bob, &dora] {
        let news = c.activity(token).await;
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].kind, InboxKind::EventRemoved);
        assert_eq!(news[0].event_at, Some(made.dates[0].starts_at));
        let all = serde_json::to_string(&news).unwrap();
        assert!(
            !all.contains("Board games") && !all.contains("snacks"),
            "{all}"
        );
    }
    assert!(c.activity(&alice).await.is_empty());
    assert_eq!(c.reminders(false).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_a_cancelled_one_tells_whoever_didnt_know_yet(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, dora) = c.joined("dora", c.s.ws_a, "member").await;
    let (kim_id, kim) = c.joined("kim", c.s.ws_a, "member").await;
    let off = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    for token in [&bob, &dora] {
        answer(c.go(token, &off, true).await).await;
    }
    assert_eq!(c.cancel(&alice, &off).await.status(), StatusCode::OK);
    c.finish_all(&dora).await;
    // Kim's line about it is of an earlier move, as they said no since.
    sqlx::query(
        "INSERT INTO inbox_items (user_id, message_id, kind, event_at) \
         VALUES ($1, $2, 'event_moved', now())",
    )
    .bind(kim_id.as_uuid())
    .bind(off.message_id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    c.delete_message_of(&alice, &off).await;
    assert!(c.activity(&kim).await.is_empty(), "they weren't coming");
    let news = c.activity(&bob).await;
    assert_eq!((news.len(), news[0].kind), (1, InboxKind::EventRemoved));
    assert_eq!(news[0].event_at, Some(off.dates[0].starts_at));
    assert!(c.activity(&dora).await.is_empty(), "they knew");
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_one_thats_over_is_no_news(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let off = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    let over = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    for event in [&off, &over] {
        answer(c.go(&bob, event, true).await).await;
    }
    assert_eq!(c.cancel(&alice, &off).await.status(), StatusCode::OK);
    for event in [&off, &over] {
        c.time_passes(event, 5 * HOUR).await;
        c.delete_message_of(&alice, event).await;
    }
    assert!(c.activity(&bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_write_there_may_only_take_back(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let bobs = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let alices = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    answer(c.go(&bob, &alices, true).await).await;
    assert!(c.time_out(&alice, c.s.ws_a, c.s.bob, 60).await.is_success());
    for r in [
        c.try_make(&bob, c.s.a_general, games_in(HOUR)).await,
        c.change(&bob, &bobs, games_in(HOUR)).await,
        c.cancel(&bob, &bobs).await,
        c.go(&bob, &bobs, true).await,
    ] {
        assert!(r.status().is_client_error(), "{}", r.status());
    }
    answer(c.go(&bob, &alices, false).await).await;
    assert!(c.going(&alice, &alices).await.is_empty());
}

// Who sees one.

#[sqlx::test(migrations = "./migrations")]
async fn an_event_is_seen_by_those_who_read_its_channel_and_by_nobody_else(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_private, games_in(HOUR)).await;
    let none_of_it = async |token: &str| {
        assert!(c.events(token).await.is_empty());
        let day = json!(made.starts)["day"].as_str().unwrap().to_owned();
        let path = format!("/going/{day}");
        for r in [
            c.change(token, &made, games_in(HOUR)).await,
            c.cancel(token, &made).await,
            c.interest(token, &made, true, "hour").await,
            c.go(token, &made, true).await,
            c.go(token, &made, false).await,
            c.at(token, Method::GET, &made, &path, json!({})).await,
        ] {
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    };
    none_of_it(&bob).await;
    // Named by a channel they can read, it isn't there either.
    let elsewhere = EventDto {
        channel_id: c.s.a_general,
        ..made.clone()
    };
    assert_eq!(
        c.go(&bob, &elsewhere, true).await.status(),
        StatusCode::NOT_FOUND
    );
    add_channel_member(&c.pool, c.s.a_private, c.s.bob).await;
    assert_eq!(c.event(&bob).await.id, made.id);
    c.keep_out(c.s.bob, c.s.a_private).await;
    none_of_it(&bob).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_report_of_one_keeps_all_it_said(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let message = json!({ "channel_id": made.channel_id, "message_id": made.message_id });
    let report = json!({ "message": message, "reason": "spam" });
    let r = c.post_json(&alice, "/v1/reports", &report).await;
    assert!(r.status().is_success());
    let kept: String = sqlx::query_scalar("SELECT body FROM report_snapshots")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert!(
        kept.starts_with("Board games, ") && kept.ends_with("\n\nBring snacks"),
        "{kept}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_export_has_your_answers_where_you_can_read(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    add_channel_member(&c.pool, c.s.a_private, c.s.bob).await;
    for channel in [c.s.a_general, c.s.a_private] {
        let made = c.make(&alice, channel, games_in(HOUR)).await;
        answer(c.go(&bob, &made, true).await).await;
    }
    c.keep_out(c.s.bob, c.s.a_private).await;
    let answers = yapp_server::channel_events::for_export(&c.pool, c.s.bob).await;
    let answers = json!(answers.unwrap());
    assert_eq!(answers.as_array().unwrap().len(), 1);
    assert_eq!(answers[0]["channel_id"], json!(c.s.a_general));
    assert_eq!(answers[0]["going"].as_array().unwrap().len(), 1);
    assert!(!answers.to_string().contains("Board games"));
}

// Answering one.

#[sqlx::test(migrations = "./migrations")]
async fn going_is_said_to_everyone_and_interested_to_nobody(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    let mut alices = c.gateway_with(&alice, LIVE).await;
    let mut bobs = c.gateway_with(&bob, LIVE).await;

    let said = answer(c.interest(&bob, &made, true, "hour").await).await;
    let mine = said.event.mine.unwrap();
    assert!(mine.interested && mine.going.is_empty());
    assert_eq!(mine.remind, RemindBefore::Hour);
    assert_eq!(
        told_to_read_again(&mut bobs).await,
        1,
        "their other devices"
    );
    assert_eq!(told_to_read_again(&mut alices).await, 0);

    let said = answer(c.go(&bob, &made, true).await).await;
    assert_eq!(said.event.dates[0].going_count, 1);
    let change = changed(&mut alices).await;
    assert_eq!((change.message_id, change.rev), (made.message_id, said.rev));
    assert_eq!(change.event, said.event.shared());
    assert_eq!(change.event.dates[0].going[0].username, "bob");
    assert_eq!(c.message(&alice, &made).await.rev, said.rev);
    // Said twice it changes nothing.
    let again = answer(c.go(&bob, &made, true).await).await;
    assert_eq!(again.rev, said.rev);

    answer(c.go(&bob, &made, false).await).await;
    assert_eq!(changed(&mut alices).await.event.dates[0].going_count, 0);
    assert!(c.mine(&bob).await.interested, "that stays");
    let r = c
        .at(
            &bob,
            Method::PUT,
            &made,
            "/going/2031-01-01",
            json!({ "going": true, "starts_at": "2031-01-01T20:00:00Z" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "a day it isn't on");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_card_names_the_first_and_counts_the_rest(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let alice = c.login("alice").await;
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    let names = ["p1", "p2", "p3", "p4", "p5", "p6", "p7"];
    for name in names {
        let (_, token) = c.joined(name, c.s.ws_a, "member").await;
        answer(c.go(&token, &made, true).await).await;
    }
    let date = c.event(&alice).await.dates.remove(0);
    assert_eq!(date.going_count, 7);
    let named: Vec<_> = date.going.iter().map(|p| p.username.as_str()).collect();
    assert_eq!(named, names[..5]);
    assert_eq!(c.going(&alice, &made).await, names);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_leaves_isnt_going_and_whoever_is_kept_out_still_is(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (dora, doras) = c.joined("dora", c.s.ws_a, "member").await;
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    for token in [&bob, &doras] {
        answer(c.go(token, &made, true).await).await;
    }
    c.keep_out(dora, c.s.a_general).await;
    assert_eq!(c.going(&alice, &made).await, ["bob", "dora"]);
    let path = format!("/v1/workspaces/{}/members/{}", c.s.ws_a, c.s.bob);
    assert!(c.delete(&alice, &path).await.status().is_success());
    assert_eq!(c.going(&alice, &made).await, ["dora"]);
    assert_eq!(c.event(&alice).await.dates[0].going_count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_leaves_while_they_answer_leaves_no_answer(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    let mut leaving = c.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(c.s.ws_a.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&mut *leaving)
        .await
        .unwrap();
    let gone = async {
        c.someone_waits().await;
        leaving.commit().await.unwrap();
    };
    let ((), answer) = tokio::join!(gone, c.go(&bob, &made, true));
    assert_eq!(answer.status(), StatusCode::NOT_FOUND);
    assert_eq!(c.going(&alice, &made).await, Vec::<String>::new());
    let kept: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM channel_event_people WHERE user_id = $1) \
         + (SELECT count(*) FROM channel_event_reminders WHERE user_id = $1)",
    )
    .bind(c.s.bob.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(kept, 0);
}

// Being told before it starts.

#[sqlx::test(migrations = "./migrations")]
async fn a_reminder_comes_when_asked_for_or_at_the_next_time_ahead(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(3 * HOUR)).await;
    assert_eq!(c.minutes_before(c.s.alice).await, Some(10));
    for (remind, before) in [
        ("ten_minutes", Some(10)),
        ("hour", Some(60)),
        // A day before has passed: the next that hasn't.
        ("day", Some(60)),
        ("never", None),
    ] {
        answer(c.interest(&bob, &made, true, remind).await).await;
        assert_eq!(c.minutes_before(c.s.bob).await, before, "{remind}");
    }
    // Neither interested nor going, there's nothing to be told of.
    answer(c.interest(&bob, &made, false, "hour").await).await;
    assert_eq!(c.minutes_before(c.s.bob).await, None);
    answer(c.go(&bob, &made, true).await).await;
    assert_eq!(
        c.minutes_before(c.s.bob).await,
        Some(60),
        "as they chose before"
    );
    answer(c.go(&bob, &made, false).await).await;
    assert_eq!(c.minutes_before(c.s.bob).await, None);
    // A new time is reminded of anew.
    answer(c.interest(&bob, &made, true, "day").await).await;
    let r = c.change(&alice, &made, games_in(50 * HOUR)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.minutes_before(c.s.bob).await, Some(24 * 60));
}

/// The app counts on it: what it's told is due is something its person answered.
#[sqlx::test(migrations = "./migrations")]
async fn a_reminder_that_came_goes_with_the_answer(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(HOUR)).await;
    answer(c.interest(&bob, &made, true, "ten_minutes").await).await;
    c.moments_shift(&made, 55 * MINUTE).await;
    c.told(&bob).await;
    answer(c.interest(&bob, &made, false, "ten_minutes").await).await;
    assert_eq!(c.mine(&bob).await.reminder, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_coming_is_told_once_also_across_a_restart(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(3 * HOUR)).await;
    // Interested and going both, it's one reminder.
    answer(c.interest(&bob, &made, true, "hour").await).await;
    answer(c.go(&bob, &made, true).await).await;
    let mut bobs = c.gateway_with(&bob, LIVE).await;
    c.looked().await;
    assert_eq!(c.reminders(true).await, 0, "too early");
    c.time_passes(&made, 2 * HOUR + 5 * MINUTE).await;
    let told = c.told(&bob).await;
    assert_eq!(told_to_read_again(&mut bobs).await, 1);
    assert_eq!(
        c.mine(&alice).await.reminder,
        None,
        "they asked for ten minutes"
    );

    let c = c.restarted().await;
    let mut bobs = c.gateway_with(&bob, LIVE).await;
    // Nor again for saying the same once more, or for its start.
    answer(c.interest(&bob, &made, true, "hour").await).await;
    assert_eq!(told_to_read_again(&mut bobs).await, 1, "the answer itself");
    c.time_passes(&made, 56 * MINUTE).await;
    assert_eq!(told_to_read_again(&mut bobs).await, 0);
    assert_eq!(c.told(&bob).await.since, told.since);
    // Put away, it's gone from every device, and stays gone.
    let r = c
        .at(&bob, Method::DELETE, &made, "/reminder", json!({}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(told_to_read_again(&mut bobs).await, 1);
    assert_eq!(c.mine(&bob).await.reminder, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn two_servers_looking_at_once_tell_it_once(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let state = AppState::with_config(c.pool.clone(), quick());
    let second = yapp_server::app::spawn(state, "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let made = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let mut here = c.gateway_with(&bob, LIVE).await;
    c.time_passes(&made, 55 * MINUTE).await;
    let told = c.told(&bob).await;
    assert!(told_to_read_again(&mut here).await <= 1);
    assert_eq!(c.told(&bob).await, told);
    assert_eq!(c.reminders(true).await, 1);
    second.shutdown().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn a_late_reminder_comes_while_it_runs_and_not_after(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let running = c.make(&bob, c.s.a_general, games_in(2 * HOUR)).await;
    let over = c.make(&bob, c.s.a_general, games_in(3 * HOUR)).await;
    // Both start while no server is up.
    c.time_passes(&running, 2 * HOUR + 30 * MINUTE).await;
    c.time_passes(&over, 5 * HOUR).await;
    c.looked().await;
    let coming = c.event(&bob).await;
    assert_eq!(coming.id, running.id);
    assert!(coming.mine.unwrap().reminder.is_some());
    assert_eq!((c.reminders(true).await, c.reminders(false).await), (1, 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_cant_read_there_any_more_is_told_nothing(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let made = c.make(&alice, c.s.a_general, games_in(2 * HOUR)).await;
    let off = c.make(&alice, c.s.a_general, games_in(3 * HOUR)).await;
    let gone = c.make(&alice, c.s.a_general, games_in(3 * HOUR)).await;
    for event in [&made, &off, &gone] {
        answer(c.go(&bob, event, true).await).await;
    }
    c.keep_out(c.s.bob, c.s.a_general).await;
    c.time_passes(&made, 2 * HOUR - 5 * MINUTE).await;
    c.looked().await;
    assert_eq!(c.cancel(&alice, &off).await.status(), StatusCode::OK);
    let path = format!(
        "/v1/channels/{}/messages/{}",
        c.s.a_general, gone.message_id
    );
    assert!(
        c.call(&alice, Method::DELETE, &path, json!({}))
            .await
            .status()
            .is_success()
    );
    // Let in again, nothing of it waits for them.
    let items: i64 = sqlx::query_scalar("SELECT count(*) FROM inbox_items WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(items, 0);
    assert_eq!(c.minutes_before(c.s.bob).await, None);
    let told: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT user_id FROM channel_event_reminders WHERE told_at IS NOT NULL")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert_eq!(told, [c.s.alice.as_uuid()]);
}

// Looked after.

#[sqlx::test(migrations = "./migrations")]
async fn when_a_country_changes_its_clocks_the_event_keeps_its_time_on_them(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let made = c.make(&bob, c.s.a_general, games_in(5 * HOUR)).await;
    answer(c.go(&bob, &made, true).await).await;
    // As if this server's rules had been others when it was made.
    c.moments_shift(&made, HOUR).await;
    assert_ne!(
        c.event(&bob).await.dates[0].starts_at,
        made.dates[0].starts_at
    );
    let c = c.restarted().await;
    c.looked().await;
    let now = c.event(&bob).await;
    assert_eq!(now.dates[0].starts_at, made.dates[0].starts_at);
    assert_eq!(c.going(&bob, &now).await, ["bob"]);
    assert_eq!(c.minutes_before(c.s.bob).await, Some(10));
    assert_eq!(c.reminders(false).await, 1);
    assert!(
        c.message(&bob, &made).await.rev > 0,
        "apps that were away find it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_event_long_over_goes_and_its_message_stays(pool: PgPool) {
    let c = Ctx::quick(pool).await;
    let bob = c.login("bob").await;
    let old = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    let recent = c.make(&bob, c.s.a_general, games_in(HOUR)).await;
    c.time_passes(&old, 32 * 24 * HOUR).await;
    c.time_passes(&recent, 28 * 24 * HOUR).await;
    assert_eq!(yapp_server::channel_events::tidy(&c.pool).await.unwrap(), 1);
    assert!(c.message(&bob, &recent).await.event.is_some());
    let message = c.message(&bob, &old).await;
    assert!(message.event.is_none() && message.body.starts_with("Board games, "));
}
