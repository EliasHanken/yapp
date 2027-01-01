//! Answering what a bot asks (`asks.v1`, ADR-0016's amendment of 2026-12-28; threats T181 to T188):
//! who may, that a yes counts once, for what was seen and in time, and what the bot gets.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/asks.rs"]
mod asking;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod roles;
#[path = "support/mod.rs"]
mod support;

use asking::{Asked, MORE, SCOPES, Shop, asked};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Ctx;
use uuid::Uuid;
use yapp_domain::Switch;
use yapp_protocol::asks::{ASK_BODY, AskDto, AskState, TakenAsk, YesOrNo};
use yapp_protocol::http::AuditAction;

impl Ctx {
    /// `method` on `path`, as an app that speaks everything there is.
    async fn ask(&self, token: &str, method: Method, path: &str, body: &Value) -> Response {
        let r = self.http.request(method, self.url(path)).bearer_auth(token);
        let r = r.header("yapp-features", yapp_protocol::version::FEATURES.join(","));
        r.json(body).send().await.unwrap()
    }
}

impl Shop {
    async fn answers(&self, token: &str, ask: &Asked, answer: &str) -> Response {
        let body = json!({ "answer": answer, "seen": ask.seen });
        let path = format!("/v1/asks/{}/answer", ask.id);
        self.c.post_json(token, &path, &body).await
    }

    /// An ask that ada said yes to.
    async fn yes(&self) -> Asked {
        let ask = self.asks().await;
        let r = self.answers(&self.ada, &ask, "yes").await;
        assert_eq!(r.status(), StatusCode::OK);
        ask
    }

    async fn takes(&self, ask: &Asked, run: Uuid) -> Response {
        let path = format!("/v1/bot/asks/{}/take", ask.id);
        self.c
            .post_json(&self.app.token, &path, &json!({ "run": run }))
            .await
    }

    async fn says(&self, ask: &Asked, went: &str) -> StatusCode {
        let path = format!("/v1/bot/asks/{}/result", ask.id);
        let body = json!({ "went": went, "says": "sent" });
        self.c
            .post_json(&self.app.token, &path, &body)
            .await
            .status()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_asks_a_person_says_yes_and_the_bot_does_it_once(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let open = s.now(&ask).await;
    assert_eq!((open.state, &open.card), (AskState::Open, &ask.made.card));

    let r = s.answers(&s.ada, &ask, "yes").await;
    assert_eq!(r.status(), StatusCode::OK);
    let answered: AskDto = r.json().await.unwrap();
    let answer = answered.answer.clone().unwrap();
    assert_eq!((answer.answer, answer.by.id), (YesOrNo::Yes, s.ada_id));
    assert_eq!(s.now(&ask).await, answered);

    let r = s.takes(&ask, Uuid::new_v4()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let taken: TakenAsk = r.json().await.unwrap();
    assert_eq!(taken.card, ask.made.card);
    assert_eq!(taken.fingerprint.to_string(), ask.seen);
    assert_eq!(s.state(&ask).await, AskState::Begun);

    assert_eq!(s.says(&ask, "done").await, StatusCode::NO_CONTENT);
    assert_eq!(
        s.says(&ask, "done").await,
        StatusCode::NO_CONTENT,
        "sent again"
    );
    assert_eq!(s.says(&ask, "failed").await, StatusCode::CONFLICT);
    let done = s.now(&ask).await;
    assert_eq!(
        (done.state, done.bot_says.as_deref()),
        (AskState::Done, Some("sent"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_to_another_text_does_nothing(pool: PgPool) {
    let s = Shop::new(pool).await;
    let (ask, other) = (s.asks().await, s.asks().await);
    let mixed = Asked {
        seen: other.seen,
        ..ask
    };
    let r = s.answers(&s.ada, &mixed, "yes").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(s.state(&mixed).await, AskState::Open);
}

#[sqlx::test(migrations = "./migrations")]
async fn of_two_answers_at_once_one_counts(pool: PgPool) {
    let s = Shop::new(pool).await;
    for _ in 0..20 {
        let ask = s.asks().await;
        let hold = "SELECT 1 FROM app_asks WHERE id = ANY($1) FOR UPDATE";
        let held = s.c.hold(hold, &[ask.id.parse().unwrap()]).await;
        let yes = s.answers(&s.ada, &ask, "yes");
        let no = s.answers(&s.alice, &ask, "no");
        let (yes, no) = s.c.one_behind_the_other(held, yes, no).await;
        assert_eq!(
            (yes.status(), no.status()),
            (StatusCode::OK, StatusCode::CONFLICT)
        );
        let now = s.now(&ask).await;
        assert_eq!(
            (now.state, now.answer.unwrap().by.id),
            (AskState::Yes, s.ada_id)
        );
        s.sql(
            "UPDATE app_asks SET created_at = now() - interval '2 days' WHERE id = $1",
            ask.id.parse().unwrap(),
        )
        .await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_same_answer_again_is_no_error(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.yes().await;
    // A reply can be lost.
    assert_eq!(
        s.answers(&s.ada, &ask, "yes").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        s.answers(&s.ada, &ask, "no").await.status(),
        StatusCode::CONFLICT
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_yes_that_waited_past_the_end_doesnt_count(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let id: Uuid = ask.id.parse().unwrap();
    // The answer waits for the installation, and meanwhile the time runs out.
    let hold = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = s.c.hold(hold, &[s.app.installation.id.as_uuid()]).await;
    let ends = s.sql(
        "UPDATE app_asks SET until = clock_timestamp() WHERE id = $1",
        id,
    );
    let (late, ()) =
        s.c.overtaken(held, s.answers(&s.ada, &ask, "yes"), ends)
            .await;
    assert_eq!(late.status(), StatusCode::CONFLICT);
    assert_eq!(s.state(&ask).await, AskState::RanOut);
    assert_eq!(
        s.takes(&ask, Uuid::new_v4()).await.status(),
        StatusCode::CONFLICT
    );
}

/// Somebody presses Yes on the person's computer, and the person signs out everywhere before the
/// answer gets through. Or the session runs out just then.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_whose_session_ended_while_it_waited_doesnt_count(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let hold = "SELECT 1 FROM channels WHERE id = ANY($1) FOR UPDATE";
    for end in [
        "UPDATE sessions SET revoked_at = now() WHERE revoked_at IS NULL AND user_id = $1",
        // Later than the answer's transaction began.
        "UPDATE sessions SET expires_at = clock_timestamp() WHERE user_id = $1",
    ] {
        for answer in ["yes", "no"] {
            let ada = s.c.login("ada").await;
            let held = s.c.hold(hold, &[s.channel.as_uuid()]).await;
            let ends = s.sql(end, s.ada_id.as_uuid());
            let (late, ()) =
                s.c.overtaken(held, s.answers(&ada, &ask, answer), ends)
                    .await;
            assert_eq!(late.status(), StatusCode::UNAUTHORIZED, "{answer}: {end}");
            assert_eq!(s.state(&ask).await, AskState::Open);
        }
    }
    let taken = s.takes(&ask, Uuid::new_v4()).await;
    assert_eq!(taken.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_yes_is_taken_once_and_again_only_by_the_same_try(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.yes().await;
    let runs = [Uuid::new_v4(), Uuid::new_v4()];
    let id: Uuid = ask.id.parse().unwrap();
    let held =
        s.c.hold(
            "SELECT 1 FROM app_asks WHERE id = ANY($1) FOR UPDATE",
            &[id],
        )
        .await;
    let (a, b) =
        s.c.one_behind_the_other(held, s.takes(&ask, runs[0]), s.takes(&ask, runs[1]))
            .await;
    assert_eq!(
        (a.status(), b.status()),
        (StatusCode::OK, StatusCode::CONFLICT)
    );

    let r = s.takes(&ask, runs[0]).await;
    assert_eq!(r.status(), StatusCode::OK, "the reply was lost");
    s.sql(
        "UPDATE app_asks SET taken_at = taken_at - interval '1 minute' WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(
        s.takes(&ask, runs[0]).await.status(),
        StatusCode::CONFLICT,
        "a minute later"
    );

    let ask = s.yes().await;
    assert_eq!(s.takes(&ask, runs[0]).await.status(), StatusCode::OK);
    assert_eq!(s.says(&ask, "failed").await, StatusCode::NO_CONTENT);
    assert_eq!(
        s.takes(&ask, runs[0]).await.status(),
        StatusCode::CONFLICT,
        "after a result"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_yes_nobody_took_is_void_after_an_hour(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.yes().await;
    let id: Uuid = ask.id.parse().unwrap();
    // The card's own time doesn't matter to a yes.
    s.sql("UPDATE app_asks SET until = now() - interval '1 minute', answered_at = answered_at - interval '59 minutes' WHERE id = $1", id).await;
    assert_eq!(s.state(&ask).await, AskState::Yes);
    s.sql(
        "UPDATE app_asks SET answered_at = answered_at - interval '1 minute' WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(s.state(&ask).await, AskState::Void);
    assert_eq!(
        s.takes(&ask, Uuid::new_v4()).await.status(),
        StatusCode::CONFLICT
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn each_rule_for_answering_is_asked_again(pool: PgPool) {
    let s = Shop::new(pool).await;
    let (ada, ws, bot) = (
        s.ada_id.as_uuid(),
        s.c.s.ws_a.as_uuid(),
        s.app.installation.bot.id,
    );
    let ch = s.channel.as_uuid();
    type Rule = (&'static str, Uuid, &'static str, Uuid, StatusCode);
    let rules: [Rule; 9] = [
        (
            "INSERT INTO member_timeouts (workspace_id, user_id, until, reason) SELECT workspace_id, user_id, now() + interval '1 hour', '' FROM memberships WHERE user_id = $1",
            ada,
            "DELETE FROM member_timeouts WHERE user_id = $1",
            ada,
            StatusCode::FORBIDDEN,
        ),
        (
            "INSERT INTO workspace_lockdowns (workspace_id, reason) VALUES ($1, '')",
            ws,
            "DELETE FROM workspace_lockdowns WHERE workspace_id = $1",
            ws,
            StatusCode::CONFLICT,
        ),
        (
            "UPDATE memberships SET role = 'member' WHERE user_id = $1",
            ada,
            "UPDATE memberships SET role = 'admin' WHERE user_id = $1",
            ada,
            StatusCode::FORBIDDEN,
        ),
        (
            "UPDATE memberships SET role_since = now() - interval '23 hours' WHERE user_id = $1",
            ada,
            "UPDATE memberships SET role_since = now() - interval '25 hours' WHERE user_id = $1",
            ada,
            StatusCode::CONFLICT,
        ),
        (
            "UPDATE app_versions SET scopes = '{asks}' WHERE id = (SELECT version_id FROM app_installations WHERE bot_id = $1)",
            bot.as_uuid(),
            "UPDATE app_versions SET scopes = '{asks,messages:write}' WHERE id = (SELECT version_id FROM app_installations WHERE bot_id = $1)",
            bot.as_uuid(),
            StatusCode::CONFLICT,
        ),
        (
            "INSERT INTO channel_bans (channel_id, user_id) SELECT $1, id FROM users WHERE username = 'ada'",
            ch,
            "DELETE FROM channel_bans WHERE channel_id = $1",
            ch,
            StatusCode::NOT_FOUND,
        ),
        // Whoever could answer is gone.
        (
            "DELETE FROM memberships WHERE user_id = $1",
            ada,
            "INSERT INTO memberships (workspace_id, user_id, role) SELECT workspace_id, $1, 'admin' FROM app_asks LIMIT 1",
            ada,
            StatusCode::NOT_FOUND,
        ),
        // The bot is put out of the channel.
        (
            "INSERT INTO channel_bans (channel_id, user_id) SELECT id, $1 FROM channels",
            bot.as_uuid(),
            "DELETE FROM channel_bans WHERE user_id = $1",
            bot.as_uuid(),
            StatusCode::CONFLICT,
        ),
        // The channel turns private, with ada in it and the bot outside.
        (
            "WITH ada AS (INSERT INTO channel_members (channel_id, user_id) SELECT $1, id FROM users WHERE username = 'ada') UPDATE channels SET kind = 'private' WHERE id = $1",
            ch,
            "UPDATE channels SET kind = 'public' WHERE id = $1",
            ch,
            StatusCode::CONFLICT,
        ),
    ];
    for (breaks, of, mends, for_whom, why) in rules {
        let (open, given) = (s.asks().await, s.yes().await);
        s.sql(breaks, of).await;
        assert_eq!(
            s.answers(&s.ada, &open, "yes").await.status(),
            why,
            "{breaks}"
        );
        assert_eq!(
            s.takes(&given, Uuid::new_v4()).await.status(),
            StatusCode::CONFLICT,
            "{breaks}"
        );
        s.sql(mends, for_whom).await;
        s.since(s.ada_id, "2 days").await;
        assert_eq!(s.state(&open).await, AskState::Open, "{breaks}");
        assert_eq!(s.state(&given).await, AskState::Void, "{breaks}");
        assert_eq!(
            s.takes(&given, Uuid::new_v4()).await.status(),
            StatusCode::CONFLICT,
            "for good"
        );
        assert_eq!(s.takes_back(&open).await, StatusCode::NO_CONTENT);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_yes_and_a_lost_role_at_once_leave_no_yes_to_take(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let hold = "SELECT 1 FROM workspaces WHERE id = ANY($1) FOR UPDATE";
    let held = s.c.hold(hold, &[s.c.s.ws_a.as_uuid()]).await;
    let path = format!("/v1/workspaces/{}/members/{}/role", s.c.s.ws_a, s.ada_id);
    let lower = s.c.http.put(s.c.url(&path)).bearer_auth(&s.alice);
    let lower = async {
        lower
            .json(&json!({ "role": "member" }))
            .send()
            .await
            .unwrap()
    };
    let yes = s.answers(&s.ada, &ask, "yes");
    let (lowered, yes) = s.c.one_behind_the_other(held, lower, yes).await;
    assert!(lowered.status().is_success(), "{}", lowered.status());
    assert_eq!(yes.status(), StatusCode::FORBIDDEN);
    assert_eq!(s.state(&ask).await, AskState::Open);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_got_their_role_today_waits_a_day_and_the_first_owner_never(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let (ada, alice) = (s.ada_id.as_uuid(), s.c.s.alice.as_uuid());
    let answers = async |who: &str, ask| s.answers(who, ask, "yes").await.status();
    // Set to what it is already, a role is as old as it was.
    let member = "UPDATE memberships SET role = 'member' WHERE user_id = $1";
    let admin = "UPDATE memberships SET role = 'admin' WHERE user_id = $1";
    s.sql(admin, ada).await;
    let before = s.asks().await;
    assert_eq!(answers(&s.ada, &before).await, StatusCode::OK);
    s.sql(member, ada).await;
    s.sql(admin, ada).await;
    assert_eq!(answers(&s.ada, &ask).await, StatusCode::CONFLICT);
    // Whoever made the community did so a minute ago.
    assert_eq!(answers(&s.alice, &ask).await, StatusCode::OK);
    // Handed over, both wait.
    let ask = s.asks().await;
    s.sql(admin, alice).await;
    let owner = "UPDATE memberships SET role = 'owner' WHERE user_id = $1";
    s.sql(owner, ada).await;
    for who in [&s.ada, &s.alice] {
        assert_eq!(answers(who, &ask).await, StatusCode::CONFLICT);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_else_answers(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    assert_eq!(
        s.answers(&s.bob, &ask, "yes").await.status(),
        StatusCode::FORBIDDEN
    );
    let carol = s.c.login("carol").await;
    assert_eq!(
        s.answers(&carol, &ask, "yes").await.status(),
        StatusCode::NOT_FOUND,
        "not there"
    );
    assert_eq!(
        s.answers(&s.app.token, &ask, "yes").await.status(),
        StatusCode::UNAUTHORIZED
    );
    // A custom role with everything on it.
    let role = s.c.role(&s.alice, "All", &Switch::ALL).await;
    let given = s.c.give(&s.alice, s.c.s.bob, role).await;
    assert!(given.is_success());
    assert_eq!(
        s.answers(&s.bob, &ask, "yes").await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(s.state(&ask).await, AskState::Open);
    // Another bot finds none of it.
    let other =
        s.c.bot_app(&s.alice, "com.example.other", &SCOPES, MORE)
            .await;
    let path = format!("/v1/bot/asks/{}/take", ask.id);
    let r =
        s.c.post_json(&other.token, &path, &json!({ "run": Uuid::new_v4() }))
            .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answered_ask_stays_unless_a_moderator_deletes_it_and_then_its_words_go(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.yes().await;
    let message = ask.made.message_id;
    let r =
        s.c.delete(
            &s.app.token,
            &format!("/v1/bot/channels/{}/messages/{message}", s.channel),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "the bot that asked");
    let r =
        s.c.delete(
            &s.alice,
            &format!("/v1/channels/{}/messages/{message}", s.channel),
        )
        .await;
    assert!(r.status().is_success());
    let id: Uuid = ask.id.parse().unwrap();
    let kept: (String, bool) = sqlx::query_as("SELECT state, coalesce(card::text, asked::text, fingerprint::text, answer_says, bot_says) IS NULL FROM app_asks WHERE id = $1").bind(id).fetch_one(&s.c.pool).await.unwrap();
    assert_eq!(kept, ("void".into(), true));
    let waiting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app_events WHERE type LIKE 'ask.%'")
            .fetch_one(&s.c.pool)
            .await
            .unwrap();
    assert_eq!(waiting, 0);
    assert_eq!(
        s.takes(&ask, Uuid::new_v4()).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_words_are_only_for_whoever_reads_the_channel(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.yes().await;
    let message = s.message(ask.made.message_id).await;
    assert_eq!(message.body, ASK_BODY);
    // What the bot hears: the answer, and not from whom.
    let events: Vec<Value> =
        sqlx::query_scalar("SELECT data FROM app_events WHERE type = 'ask.answered'")
            .fetch_all(&s.c.pool)
            .await
            .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["answer"], "yes");
    assert!(!events[0].to_string().contains(&s.ada_id.to_string()));
    // The audit log: who, what kind of thing and the fingerprint, and neither the text nor the id.
    let (action, detail) = s.c.audit(&s.alice, s.c.s.ws_a).await.remove(0);
    assert_eq!(action, AuditAction::AskAnswered);
    assert_eq!(detail, format!("yes: Send an order ({})", ask.seen));
    // A copy would be without its story.
    let body = json!({ "client_message_id": Uuid::now_v7(), "channel_id": s.channel, "message_id": message.id });
    let r =
        s.c.post_json(
            &s.bob,
            &format!("/v1/channels/{}/forwards", s.channel),
            &body,
        )
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn stopping_an_app_ends_its_asks_for_good(pool: PgPool) {
    let s = Shop::new(pool).await;
    let (id, app) = (s.app.installation.id, s.app.installation.app_id);
    for how in ["disable", "pause", "kill"] {
        let (open, given) = (s.asks().await, s.yes().await);
        let switch = async |off: bool| {
            let r = match how {
                "disable" => {
                    s.c.act(&s.alice, id, if off { "disable" } else { "enable" })
                        .await
                }
                "pause" => s.c.patch_app(&s.alice, app, json!({ "paused": off })).await,
                _ => s.c.set_killed(&s.alice, app, off).await,
            };
            assert!(
                r.status().is_success(),
                "{how}: {}",
                r.text().await.unwrap()
            );
        };
        switch(true).await;
        assert_eq!(
            s.answers(&s.ada, &open, "yes").await.status(),
            StatusCode::CONFLICT,
            "{how}"
        );
        switch(false).await;
        assert_eq!(s.state(&open).await, AskState::Stopped, "{how}");
        assert_eq!(s.state(&given).await, AskState::Void, "{how}");
        assert_eq!(
            s.takes(&given, Uuid::new_v4()).await.status(),
            StatusCode::CONFLICT,
            "{how}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_and_a_stop_at_once_leave_no_yes(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let held =
        s.c.hold(
            "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE",
            &[s.app.installation.id.as_uuid()],
        )
        .await;
    let stop = s.c.act(&s.alice, s.app.installation.id, "disable");
    let (stopped, answer) =
        s.c.one_behind_the_other(held, stop, s.answers(&s.ada, &ask, "yes"))
            .await;
    assert!(stopped.status().is_success());
    assert_eq!(answer.status(), StatusCode::CONFLICT);
    assert_eq!(s.state(&ask).await, AskState::Stopped);
}

#[sqlx::test(migrations = "./migrations")]
async fn installed_again_it_cant_take_the_old_yes(pool: PgPool) {
    let mut s = Shop::new(pool).await;
    let ask = s.yes().await;
    s.uninstalls().await;
    assert_eq!(s.state(&ask).await, AskState::Void, "its card stays");
    s.installs_again().await;
    assert_eq!(
        s.takes(&ask, Uuid::new_v4()).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn taken_back_only_while_nobody_answered(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    assert_eq!(s.takes_back(&ask).await, StatusCode::NO_CONTENT);
    assert_eq!(
        s.answers(&s.ada, &ask, "yes").await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(s.takes_back(&s.yes().await).await, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_token_ends_the_asks_of_the_old(pool: PgPool) {
    let mut s = Shop::new(pool).await;
    let (open, given) = (s.asks().await, s.yes().await);
    s.new_token().await;
    assert_eq!(s.state(&open).await, AskState::Stopped);
    assert_eq!(
        s.takes(&given, Uuid::new_v4()).await.status(),
        StatusCode::CONFLICT
    );
}

/// Nothing gets stuck: only a new ask hangs on the switch.
#[sqlx::test(migrations = "./migrations")]
async fn whats_asked_already_goes_on_when_asking_is_turned_off(pool: PgPool) {
    let mut s = Shop::on(pool, true).await;
    let words = Shop::words();
    let open = asked(s.ask_in(s.channel, &words).await).await;
    let (said_yes, unwanted) = (s.yes().await, s.asks().await);
    s.c = s.c.restarted_as(Shop::config(false)).await;
    let r = s.ask_in(s.channel, &Shop::words()).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE, "a new one");
    // The bot that didn't hear that it has asked hears it now.
    let again = s.ask_in(s.channel, &words).await;
    assert_eq!(again.status(), StatusCode::OK, "the same ask");
    assert_eq!(asked(again).await.made, open.made);
    let r = s.answers(&s.ada, &open, "yes").await;
    assert_eq!(r.status(), StatusCode::OK);
    for ask in [&open, &said_yes] {
        assert_eq!(s.takes(ask, Uuid::now_v7()).await.status(), StatusCode::OK);
        assert!(s.says(ask, "done").await.is_success());
    }
    assert_eq!(s.takes_back(&unwanted).await, StatusCode::NO_CONTENT);
    assert_eq!(s.state(&unwanted).await, AskState::TakenBack);
}
