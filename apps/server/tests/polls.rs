//! Native polls (#161): a poll is part of a message. Voting follows the message rules
//! (read and post access, the per-account limit); counts go live to everyone who can
//! read the channel and to nobody else; an ended poll takes no votes; options lock at
//! the first vote; deleting the message deletes the poll.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, database_now, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, MessageId, PollChoice, PollOptionId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{HistoryResponse, MessageDto, SearchResponse};
use yapp_protocol::polls::{PollChange, PollDto, PollResponse, PollVotersResponse};
use yapp_server::app::Config;

const QUIET: Duration = Duration::from_millis(300);

fn lunch(choice: &str) -> Value {
    json!({
        "question": "Lunch on Friday?",
        "options": ["Pizza", "Sushi", "Tacos"],
        "choice": choice,
    })
}

impl Ctx {
    async fn post_poll(&self, token: &str, ch: ChannelId, poll: Value) -> reqwest::Response {
        let body = json!({"client_message_id": uuid::Uuid::now_v7(), "body": "", "poll": poll});
        self.post(token, ch, body).await
    }

    async fn poll_message(&self, token: &str, ch: ChannelId, poll: Value) -> MessageDto {
        let r = self.post_poll(token, ch, poll).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn vote(
        &self,
        token: &str,
        ch: ChannelId,
        m: MessageId,
        option: PollOptionId,
        on: bool,
    ) -> reqwest::Response {
        let url = self.url(&format!(
            "/v1/channels/{ch}/messages/{m}/poll/votes/{option}"
        ));
        let req = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        req.bearer_auth(token).send().await.unwrap()
    }

    async fn voted(
        &self,
        token: &str,
        ch: ChannelId,
        m: MessageId,
        option: PollOptionId,
        on: bool,
    ) -> PollResponse {
        let r = self.vote(token, ch, m, option, on).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn close_poll(&self, token: &str, ch: ChannelId, m: MessageId) -> reqwest::Response {
        self.post_json(
            token,
            &format!("/v1/channels/{ch}/messages/{m}/poll/close"),
            &json!({}),
        )
        .await
    }

    async fn edit_poll(
        &self,
        token: &str,
        ch: ChannelId,
        m: MessageId,
        body: Value,
    ) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/channels/{ch}/messages/{m}/poll")))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn voters(&self, token: &str, ch: ChannelId, m: MessageId) -> reqwest::Response {
        self.get(
            token,
            &format!("/v1/channels/{ch}/messages/{m}/poll/voters"),
        )
        .await
    }

    /// The poll of `m` in `token`'s history of `ch`.
    async fn poll_seen_by(&self, token: &str, ch: ChannelId, m: MessageId) -> Option<PollDto> {
        let page: HistoryResponse = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await
            .json()
            .await
            .unwrap();
        let found = page.messages.into_iter().find(|x| x.id == m).unwrap();
        found.poll
    }
}

fn options(m: &MessageDto) -> Vec<PollOptionId> {
    m.poll
        .as_ref()
        .unwrap()
        .options
        .iter()
        .map(|o| o.id)
        .collect()
}

fn counts(poll: &PollDto) -> Vec<u32> {
    poll.options.iter().map(|o| o.votes).collect()
}

async fn next_poll_change(ws: &mut Ws) -> PollChange {
    next_matching(ws, "poll.changed", |f| match f {
        ServerFrame::PollChanged(change) => Some(change),
        _ => None,
    })
    .await
}

/// Nothing about polls arrives on `ws` for a moment.
async fn hears_no_poll(ws: &mut Ws) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(Message::Text(t)))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Ok(Some(frame)) = ServerFrame::decode(&t) {
            let leaked = match &frame {
                ServerFrame::PollChanged(_) => true,
                ServerFrame::MessageCreated { message }
                | ServerFrame::MessageUpdated { message } => message.poll.is_some(),
                _ => false,
            };
            assert!(
                !leaked,
                "a poll reached someone who can't read it: {frame:?}"
            );
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_poll_is_a_message_whose_counts_everyone_sees_and_whose_picks_are_yours(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    assert_eq!(m.body, "Lunch on Friday?", "the question is the text");
    let poll = m.poll.clone().unwrap();
    let texts: Vec<&str> = poll.options.iter().map(|o| o.text.as_str()).collect();
    assert_eq!(texts, ["Pizza", "Sushi", "Tacos"]);
    assert_eq!(
        (poll.choice, poll.voters, poll.closed),
        (PollChoice::One, 0, false)
    );
    assert_eq!(poll.ends_at, None);
    let [pizza, sushi, _] = options(&m)[..] else {
        panic!("three options")
    };

    let answer = c.voted(&bob, ch, m.id, pizza, true).await;
    assert_eq!(counts(&answer.poll), [1, 0, 0]);
    assert_eq!(answer.poll.mine, Some(vec![pizza]));
    assert!(answer.rev > m.rev);
    c.voted(&alice, ch, m.id, sushi, true).await;

    let seen = c.poll_seen_by(&alice, ch, m.id).await.unwrap();
    assert_eq!((counts(&seen), seen.voters), (vec![1, 1, 0], 2));
    assert_eq!(seen.mine, Some(vec![sushi]));
    let seen = c.poll_seen_by(&bob, ch, m.id).await.unwrap();
    assert_eq!(seen.mine, Some(vec![pizza]), "each sees their own picks");

    let voters: PollVotersResponse = c.voters(&bob, ch, m.id).await.json().await.unwrap();
    let names: Vec<Vec<&str>> = voters
        .options
        .iter()
        .map(|o| o.voters.iter().map(|u| u.username.as_str()).collect())
        .collect();
    assert_eq!(
        names,
        [vec!["bob"], vec!["alice"], vec![]],
        "members see who voted"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn one_choice_replaces_your_vote_and_taking_it_back_removes_it(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let [pizza, sushi, _] = options(&m)[..] else {
        panic!()
    };
    c.voted(&bob, ch, m.id, pizza, true).await;
    let moved = c.voted(&bob, ch, m.id, sushi, true).await;
    assert_eq!(
        counts(&moved.poll),
        [0, 1, 0],
        "the new vote replaces the old"
    );
    assert_eq!(moved.poll.mine, Some(vec![sushi]));
    let again = c.voted(&bob, ch, m.id, sushi, true).await;
    assert_eq!(
        again.rev, moved.rev,
        "voting for your choice again changes nothing"
    );
    let back = c.voted(&bob, ch, m.id, sushi, false).await;
    assert_eq!((counts(&back.poll), back.poll.voters), (vec![0, 0, 0], 0));
    assert_eq!(back.poll.mine, Some(vec![]));
}

#[sqlx::test(migrations = "./migrations")]
async fn many_choices_count_each_pick_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("many")).await;
    let [pizza, sushi, tacos] = options(&m)[..] else {
        panic!()
    };
    c.voted(&bob, ch, m.id, pizza, true).await;
    c.voted(&bob, ch, m.id, tacos, true).await;
    c.voted(&bob, ch, m.id, tacos, true).await;
    let after = c.voted(&alice, ch, m.id, tacos, true).await;
    assert_eq!(counts(&after.poll), [1, 0, 2]);
    assert_eq!(after.poll.voters, 2, "people, not votes");
    let bobs = c.poll_seen_by(&bob, ch, m.id).await.unwrap();
    assert_eq!(bobs.mine, Some(vec![pizza, tacos]));
    let _ = sushi;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_people_who_can_read_and_post_may_vote_or_see_who_voted(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    // Not a member: carol isn't in alice's workspace.
    let open = c.poll_message(&alice, c.s.a_general, lunch("one")).await;
    let first = options(&open)[0];
    let r = c.vote(&carol, c.s.a_general, open.id, first, true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.voters(&carol, c.s.a_general, open.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.close_poll(&carol, c.s.a_general, open.id).await.status(),
        StatusCode::NOT_FOUND
    );

    // Not readable: bob is in the workspace but not the private channel.
    let private = c.poll_message(&alice, c.s.a_private, lunch("one")).await;
    let first = options(&private)[0];
    let r = c.vote(&bob, c.s.a_private, private.id, first, true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.voters(&bob, c.s.a_private, private.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    // Nor through a channel bob can read: the message must be in the one named.
    let r = c.vote(&bob, c.s.a_general, private.id, first, true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = c.voters(&bob, c.s.a_general, private.id).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    let untouched = c
        .poll_seen_by(&alice, c.s.a_private, private.id)
        .await
        .unwrap();
    assert_eq!(untouched.voters, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_ended_poll_refuses_votes_and_its_author_may_close_it_early(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mut timed = lunch("one");
    timed["ends_in_secs"] = json!(3600);
    let m = c.poll_message(&alice, ch, timed).await;
    let ends_at = m.poll.as_ref().unwrap().ends_at.unwrap();
    let from_now = ends_at - database_now(&c.pool).await;
    assert!(from_now > time::Duration::minutes(59) && from_now <= time::Duration::hours(1));
    let [pizza, sushi, _] = options(&m)[..] else {
        panic!()
    };
    c.voted(&bob, ch, m.id, pizza, true).await;

    assert_eq!(
        c.close_poll(&bob, ch, m.id).await.status(),
        StatusCode::FORBIDDEN,
        "only its author"
    );
    let r = c.close_poll(&alice, ch, m.id).await;
    assert_eq!(r.status(), StatusCode::OK);
    let closed: PollResponse = r.json().await.unwrap();
    assert!(closed.poll.closed);
    assert_eq!(counts(&closed.poll), [1, 0, 0], "the final result");
    let r = c.vote(&bob, ch, m.id, sushi, true).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "poll_closed");
    let r = c.vote(&bob, ch, m.id, pizza, false).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "nor takes them back");
    let again = c.close_poll(&alice, ch, m.id).await;
    assert_eq!(again.status(), StatusCode::OK, "closing twice is fine");

    // One that reached its end on its own.
    let other = c.poll_message(&alice, ch, lunch("one")).await;
    sqlx::query("UPDATE polls SET ends_at = now() - interval '1 second' WHERE message_id = $1")
        .bind(other.id.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.vote(&bob, ch, other.id, options(&other)[0], true).await;
    assert_eq!(error_code(r).await, "poll_closed");
    assert!(c.poll_seen_by(&bob, ch, other.id).await.unwrap().closed);
}

#[sqlx::test(migrations = "./migrations")]
async fn bad_polls_and_bad_options_are_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let eleven: Vec<String> = (1..=11).map(|i| format!("Option {i}")).collect();
    let bad = [
        json!({"question": "Q?", "options": ["Only one"]}),
        json!({"question": "Q?", "options": eleven}),
        json!({"question": " ", "options": ["a", "b"]}),
        json!({"question": "Q?", "options": ["a", "A"]}),
        json!({"question": "Q?", "options": ["a", ""]}),
        json!({"question": "Q?", "options": ["a", "b"], "ends_in_secs": 5}),
        json!({"question": "Q?", "options": ["a", "b"], "choice": "all"}),
    ];
    for poll in bad {
        let r = c.post_poll(&alice, ch, poll.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{poll}");
    }
    let with_text = json!({
        "client_message_id": uuid::Uuid::now_v7(),
        "body": "and some text",
        "poll": lunch("one"),
    });
    assert_eq!(
        c.post(&alice, ch, with_text).await.status(),
        StatusCode::BAD_REQUEST
    );
    let ten: Vec<String> = eleven[..10].to_vec();
    let r = c
        .post_poll(&alice, ch, json!({"question": "Q?", "options": ten}))
        .await;
    assert_eq!(r.status(), StatusCode::CREATED, "ten is fine");

    // An option from another poll is no option of this one.
    let a = c.poll_message(&alice, ch, lunch("one")).await;
    let b = c.poll_message(&alice, ch, lunch("one")).await;
    let r = c.vote(&bob, ch, a.id, options(&b)[0], true).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = c.vote(&bob, ch, a.id, PollOptionId::new(), true).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // A message without a poll has nothing to vote in.
    let plain = c
        .post(
            &alice,
            ch,
            json!({"client_message_id": uuid::Uuid::now_v7(), "body": "hi"}),
        )
        .await
        .json::<MessageDto>()
        .await
        .unwrap();
    assert!(plain.poll.is_none());
    let r = c.vote(&bob, ch, plain.id, options(&a)[0], true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn votes_count_against_the_per_account_limit(pool: PgPool) {
    let config = Config {
        sends_per_user: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("many")).await;
    let ids = options(&m);
    for option in &ids {
        c.voted(&bob, ch, m.id, *option, true).await;
    }
    let r = c.vote(&bob, ch, m.id, ids[0], false).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "votes");
}

#[sqlx::test(migrations = "./migrations")]
async fn votes_go_live_to_readers_and_to_nobody_else(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let pizza = options(&m)[0];
    let mut bobs = c.gateway(&bob).await;
    let mut carols = c.gateway(&carol).await;

    let answer = c.voted(&alice, ch, m.id, pizza, true).await;
    let change = next_poll_change(&mut bobs).await;
    assert_eq!(
        (change.channel_id, change.message_id, change.rev),
        (ch, m.id, answer.rev)
    );
    assert_eq!(counts(&change.poll), [1, 0, 0]);
    assert_eq!(
        change.poll.mine, None,
        "a shared frame says nobody's picks as theirs"
    );
    let vote = change.vote.unwrap();
    assert_eq!((vote.user_id, vote.choices), (c.s.alice, vec![pizza]));

    c.close_poll(&alice, ch, m.id).await;
    let closed = next_poll_change(&mut bobs).await;
    assert!(closed.poll.closed && closed.vote.is_none());

    // A poll in the private channel: bob reads the workspace, not that channel.
    let private = c.poll_message(&alice, c.s.a_private, lunch("one")).await;
    c.voted(
        &alice,
        c.s.a_private,
        private.id,
        options(&private)[0],
        true,
    )
    .await;
    hears_no_poll(&mut bobs).await;
    hears_no_poll(&mut carols).await;
    let r = c.get(&carol, &format!("/v1/channels/{ch}/messages")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let found: SearchResponse = c
        .get(&bob, "/v1/search?q=Lunch")
        .await
        .json()
        .await
        .unwrap();
    assert!(
        found.messages.iter().all(|x| x.id != private.id),
        "search keeps the private poll private"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn options_can_change_until_the_first_vote_and_the_question_always(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let mut watcher = c.gateway(&bob).await;

    let change = json!({"question": "Lunch on Saturday?", "options": ["Pizza", "Ramen"]});
    assert_eq!(
        c.edit_poll(&bob, ch, m.id, change.clone()).await.status(),
        StatusCode::FORBIDDEN
    );
    let r = c.edit_poll(&alice, ch, m.id, change).await;
    assert_eq!(r.status(), StatusCode::OK);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(edited.body, "Lunch on Saturday?");
    let texts: Vec<String> = edited
        .poll
        .as_ref()
        .unwrap()
        .options
        .iter()
        .map(|o| o.text.clone())
        .collect();
    assert_eq!(texts, ["Pizza", "Ramen"]);
    assert!(edited.edited_at.is_some());
    let live = next_matching(&mut watcher, "message.updated", |f| match f {
        ServerFrame::MessageUpdated { message } if message.id == m.id => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(
        live.poll.unwrap().options.len(),
        2,
        "the edit goes live with its poll"
    );
    let r = c.vote(&bob, ch, m.id, options(&m)[0], true).await;
    assert_eq!(
        r.status(),
        StatusCode::BAD_REQUEST,
        "the old options are gone"
    );

    c.voted(&bob, ch, m.id, options(&edited)[1], true).await;
    let r = c
        .edit_poll(
            &alice,
            ch,
            m.id,
            json!({"question": "Q", "options": ["x", "y"]}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(r).await, "poll_locked");
    let r = c
        .edit_poll(
            &alice,
            ch,
            m.id,
            json!({"question": "Lunch, Saturday at 12?"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK, "the question still can");
    let now: MessageDto = r.json().await.unwrap();
    assert_eq!(now.body, "Lunch, Saturday at 12?");
    assert_eq!(counts(now.poll.as_ref().unwrap()), [0, 1], "votes stay");
    assert_eq!(
        now.poll.unwrap().mine,
        Some(vec![]),
        "the answer is alice's"
    );

    // Editing the message itself edits the question, which must stay a question.
    let path = format!("/v1/channels/{ch}/messages/{}", m.id);
    let plain_edit = |body: &str| {
        c.http
            .patch(c.url(&path))
            .bearer_auth(&alice)
            .json(&json!({"body": body}))
            .send()
    };
    assert_eq!(
        plain_edit("").await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        plain_edit("two\nlines").await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let r = plain_edit("Lunch at 1?").await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let poll = c.poll_seen_by(&bob, ch, m.id).await.unwrap();
    assert_eq!(counts(&poll), [0, 1]);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_the_message_deletes_its_poll(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let pizza = options(&m)[0];
    c.voted(&bob, ch, m.id, pizza, true).await;
    let r = c
        .http
        .delete(c.url(&format!("/v1/channels/{ch}/messages/{}", m.id)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let tombstone: MessageDto = r.json().await.unwrap();
    assert!(tombstone.deleted && tombstone.poll.is_none());
    assert_eq!(c.poll_seen_by(&bob, ch, m.id).await, None);
    let r = c.vote(&bob, ch, m.id, pizza, true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM poll_votes")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "votes go with it");
}

#[sqlx::test(migrations = "./migrations")]
async fn search_finds_the_question(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let m = c.poll_message(&alice, c.s.a_general, lunch("one")).await;
    let found: SearchResponse = c
        .get(&bob, "/v1/search?q=friday%20lunch")
        .await
        .json()
        .await
        .unwrap();
    let hit = found.messages.iter().find(|x| x.id == m.id).expect("found");
    assert_eq!(hit.poll.as_ref().unwrap().options.len(), 3, "with its poll");
}

#[sqlx::test(migrations = "./migrations")]
async fn polls_work_in_conversations_and_threads(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&alice, "/v1/dms", &json!({"user_ids": [c.s.bob]}))
        .await;
    let dm = r
        .json::<yapp_protocol::http::OpenDirectResponse>()
        .await
        .unwrap()
        .direct
        .id;
    let m = c.poll_message(&alice, dm, lunch("one")).await;
    let after = c.voted(&bob, dm, m.id, options(&m)[1], true).await;
    assert_eq!(counts(&after.poll), [0, 1, 0]);

    let ch = c.s.a_general;
    let root = c
        .post(
            &alice,
            ch,
            json!({"client_message_id": uuid::Uuid::now_v7(), "body": "plans"}),
        )
        .await
        .json::<MessageDto>()
        .await
        .unwrap();
    let r = c
        .post(
            &alice,
            ch,
            json!({
                "client_message_id": uuid::Uuid::now_v7(),
                "body": "",
                "thread_root": root.id,
                "poll": lunch("one"),
            }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let in_thread: MessageDto = r.json().await.unwrap();
    assert_eq!(in_thread.thread_root, Some(root.id));
    c.voted(&bob, ch, in_thread.id, options(&in_thread)[2], true)
        .await;
    let page: yapp_protocol::http::ThreadPageResponse = c
        .http
        .get(c.url(&format!("/v1/channels/{ch}/threads/{}/messages", root.id)))
        .bearer_auth(&bob)
        .header(
            yapp_protocol::version::FEATURES_HEADER,
            yapp_protocol::version::THREADS,
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let held = page.messages.iter().find(|x| x.id == in_thread.id).unwrap();
    let poll = held.poll.as_ref().unwrap();
    assert_eq!(
        (counts(poll), poll.mine.clone()),
        (vec![0, 0, 1], Some(vec![options(&in_thread)[2]]))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reconnecting_catches_up_on_missed_votes(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let [pizza, sushi, _] = options(&m)[..] else {
        panic!()
    };
    c.voted(&bob, ch, m.id, pizza, true).await;
    let held: HistoryResponse = c
        .get(&bob, &format!("/v1/channels/{ch}/messages"))
        .await
        .json()
        .await
        .unwrap();
    let held = held.messages.last().unwrap();
    // bob is offline while alice votes.
    c.voted(&alice, ch, m.id, sushi, true).await;
    let mut ws = c
        .gateway_resuming(
            &bob,
            &["resume.v1"],
            BTreeMap::from([(ch, held.seq.unwrap())]),
            BTreeMap::from([(ch, held.rev)]),
        )
        .await;
    let caught = next_matching(&mut ws, "message.updated", |f| match f {
        ServerFrame::MessageUpdated { message } if message.id == m.id => Some(message),
        _ => None,
    })
    .await;
    let poll = caught.poll.unwrap();
    assert_eq!(
        (counts(&poll), poll.mine),
        (vec![1, 1, 0], Some(vec![pizza]))
    );
}

/// Load: fifty people vote for one option at the same moment; every vote counts once.
#[sqlx::test(migrations = "./migrations")]
async fn fifty_votes_at_once_on_one_option_count_exactly(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let ch = c.s.a_general;
    let m = c.poll_message(&alice, ch, lunch("one")).await;
    let pizza = options(&m)[0];
    let mut tokens = Vec::new();
    for i in 0..50 {
        let user = yapp_server::testing::insert_user(&c.pool, &format!("voter{i}"), "!").await;
        yapp_server::testing::add_member(&c.pool, c.s.ws_a, user, "member").await;
        let (token, _) = yapp_server::auth::create_session(&c.pool, user, None)
            .await
            .unwrap();
        tokens.push(token);
    }
    let votes = tokens
        .iter()
        .map(|token| c.vote(token, ch, m.id, pizza, true));
    let answers = futures_util::future::join_all(votes).await;
    for r in answers {
        assert_eq!(r.status(), StatusCode::OK);
    }
    let poll = c.poll_seen_by(&alice, ch, m.id).await.unwrap();
    assert_eq!((counts(&poll), poll.voters), (vec![50, 0, 0], 50));
}
