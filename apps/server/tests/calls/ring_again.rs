//! Ringing one person of a call again (`calls.again.v1`): it rings only them, the server
//! leaves them in peace in between, and whoever may not ring them can't tell.

use super::*;

impl Ctx {
    /// `token`'s user rings `user` again in the call in `ch`.
    async fn ring(&self, token: &str, ch: ChannelId, user: UserId) -> Answer {
        let path = format!("/v1/channels/{ch}/call/ring/{user}");
        let r = self.post_json(token, &path, &json!({})).await;
        let status = r.status();
        if status != StatusCode::TOO_MANY_REQUESTS {
            return Answer::Is(status);
        }
        let wait = r.headers()["retry-after"].to_str().unwrap();
        let wait = wait.parse().unwrap();
        let body: serde_json::Value = r.json().await.unwrap();
        match body["error"]["limit"].as_str().unwrap() {
            "rings" => Answer::Rests(wait),
            "calls" => Answer::TooMany,
            other => panic!("limited by {other}"),
        }
    }

    async fn everyone(&self) -> Four {
        let dave_id = self.group_of_four().await;
        Four {
            alice: self.login("alice").await,
            bob: self.login("bob").await,
            carol: self.login("carol").await,
            dave: self.login("dave").await,
            dave_id,
            group: self
                .conversation(
                    &self.login("alice").await,
                    &[self.s.bob, self.s.carol, dave_id],
                )
                .await,
        }
    }
}

/// What ringing someone again was answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Is(StatusCode),
    /// They're left in peace for so many more seconds.
    Rests(u64),
    /// The ringer started, and rang, too many.
    TooMany,
}

const DONE: Answer = Answer::Is(StatusCode::NO_CONTENT);
const NOT_FOUND: Answer = Answer::Is(StatusCode::NOT_FOUND);

/// alice, bob, carol and dave, in one group.
struct Four {
    alice: String,
    bob: String,
    carol: String,
    dave: String,
    dave_id: UserId,
    group: ChannelId,
}

/// Nobody is left in peace, for what isn't about that.
fn no_rests() -> Config {
    Config {
        ring_rests: RingRests {
            unanswered: [Duration::ZERO; 3],
            declined: Duration::ZERO,
        },
        ..Config::default()
    }
}

/// The next `call.rung` within `wait`, as (conversation, who), skipping other frames.
async fn next_rung(ws: &mut Ws, wait: Duration) -> Option<(ChannelId, UserId)> {
    loop {
        let frame = match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        };
        if let Some(ServerFrame::CallRung {
            channel_id,
            user_id,
            ..
        }) = frame
        {
            return Some((channel_id, user_id));
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn ringing_someone_again_rings_only_them_on_every_device(pool: PgPool) {
    let c = Ctx::with_config(pool, no_rests()).await;
    let g = c.everyone().await;
    let bob_phone = c.login("bob").await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (mut bob_phone_ws, _) = c.device(&bob_phone).await;
    let (mut carol_ws, _) = c.device(&g.carol).await;
    let (mut dave_ws, _) = c.device(&g.dave).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    let first = expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    expect_ring(&mut bob_phone_ws, g.group, c.s.alice).await;
    expect_ring(&mut dave_ws, g.group, c.s.alice).await;
    expect_ring(&mut carol_ws, g.group, c.s.alice).await;
    assert_eq!(c.join(&g.carol, g.group).await.status(), StatusCode::OK);
    expect_ring_end(&mut carol_ws, g.group, RingEnd::AnsweredHere).await;
    for (token, ws) in [(&g.bob, &mut bob_ws), (&g.dave, &mut dave_ws)] {
        assert_eq!(c.decline(token, g.group).await, StatusCode::NO_CONTENT);
        expect_ring_end(ws, g.group, RingEnd::Declined).await;
    }
    expect_ring_end(&mut bob_phone_ws, g.group, RingEnd::Declined).await;

    // Anyone in the call may, not only whoever started it, and it rings from them.
    assert_eq!(c.ring(&g.carol, g.group, c.s.bob).await, DONE);
    let again = expect_ring(&mut bob_ws, g.group, c.s.carol).await;
    assert_eq!(
        expect_ring(&mut bob_phone_ws, g.group, c.s.carol).await,
        again,
        "one ring, on both devices"
    );
    assert!(again.since > first.since, "a ring of its own, also to apps");
    let (_late, rings) = c.device(&g.bob).await;
    assert_eq!(rings, vec![again], "and on one that connects meanwhile");

    // Those in the call hear only that; dave, who isn't, hears nothing.
    for ws in [&mut alice_ws, &mut carol_ws] {
        assert_eq!(next_rung(ws, WAIT).await, Some((g.group, c.s.bob)));
        expect_no_ring(ws, "they are in the call").await;
    }
    expect_no_ring(&mut dave_ws, "only bob is rung again").await;

    // Declining it is declining the call.
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Declined).await;
    let (mut heard, declined) = (next_declined(&mut carol_ws, WAIT).await, c.s.bob);
    if heard == Some((g.group, g.dave_id)) {
        heard = next_declined(&mut carol_ws, WAIT).await;
    }
    assert_eq!(heard, Some((g.group, declined)));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ring_again_gives_up_by_itself_and_leaves_the_others_alone(pool: PgPool) {
    let config = Config {
        ring_timeout: Duration::from_millis(1500),
        ..no_rests()
    };
    let c = Ctx::with_config(pool, config).await;
    let g = c.everyone().await;
    let (_alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (mut dave_ws, _) = c.device(&g.dave).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    expect_ring(&mut dave_ws, g.group, c.s.alice).await;
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Declined).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(c.ring(&g.alice, g.group, c.s.bob).await, DONE);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;

    // The call's first ring gives up for dave in its own time, and not for bob.
    expect_ring_end(&mut dave_ws, g.group, RingEnd::TimedOut).await;
    assert_eq!(c.srv.state().hub.rings_of(c.s.bob).len(), 1);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::TimedOut).await;
    expect_no_ring(&mut dave_ws, "nothing more for him").await;
}

/// The next `call.rung` within a moment: how long whoever is rung is left in peace after it.
async fn next_rest(ws: &mut Ws) -> u64 {
    loop {
        let next = tokio::time::timeout(WAIT, ws.next()).await;
        let Ok(Some(Ok(Message::Text(t)))) = next else {
            panic!("nobody was rung: {next:?}");
        };
        if let Some(ServerFrame::CallRung { rest_s, .. }) = ServerFrame::decode(&t).unwrap() {
            return rest_s;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn each_ring_that_nobody_answers_leaves_them_in_peace_longer(pool: PgPool) {
    let config = Config {
        ring_timeout: Duration::from_millis(200),
        ring_rests: RingRests {
            unanswered: [
                Duration::ZERO,
                Duration::from_secs(1),
                Duration::from_secs(300),
            ],
            declined: Duration::from_secs(300),
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let g = c.everyone().await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (_bob_ws, _) = c.device(&g.bob).await;
    let (_carol_ws, _) = c.device(&g.carol).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    assert_eq!(c.join(&g.carol, g.group).await.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(400)).await;

    assert_eq!(c.ring(&g.alice, g.group, c.s.bob).await, DONE);
    assert_eq!(next_rest(&mut alice_ws).await, 1, "the second in a row");
    let too_soon = c.ring(&g.carol, g.group, c.s.bob).await;
    assert!(matches!(too_soon, Answer::Rests(1..=2)), "{too_soon:?}");
    tokio::time::sleep(Duration::from_millis(1400)).await;
    // It's the call's: someone else asking makes it no shorter.
    assert_eq!(c.ring(&g.carol, g.group, c.s.bob).await, DONE);
    assert_eq!(next_rest(&mut alice_ws).await, 300, "and the third");
    let after = c.ring(&g.alice, g.group, c.s.bob).await;
    assert!(matches!(after, Answer::Rests(290..=301)), "{after:?}");
    // dave was rung once, by the call.
    assert_eq!(c.ring(&g.alice, g.group, g.dave_id).await, DONE);
    assert_eq!(next_rest(&mut alice_ws).await, 1);

    // Once bob was there, it starts anew.
    assert_eq!(c.join(&g.bob, g.group).await.status(), StatusCode::OK);
    c.leave(&g.bob).await;
    assert_eq!(c.ring(&g.alice, g.group, c.s.bob).await, DONE);
    assert_eq!(next_rest(&mut alice_ws).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_rung_a_moment_ago_or_who_declined_is_left_in_peace(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let g = c.everyone().await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (_carol_ws, _) = c.device(&g.carol).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    let rests = |answer| match answer {
        Answer::Rests(s) => s,
        other => panic!("not left in peace: {other:?}"),
    };

    // While it rings them, and a moment after.
    let ringing = rests(c.ring(&g.alice, g.group, c.s.bob).await);
    assert!((31..=40).contains(&ringing), "{ringing}");
    // Longer once they declined, and for everyone in the call.
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Declined).await;
    assert_eq!(c.join(&g.carol, g.group).await.status(), StatusCode::OK);
    for token in [&g.alice, &g.carol] {
        let declined = rests(c.ring(token, g.group, c.s.bob).await);
        assert!((270..=300).contains(&declined), "{declined}");
    }
    // Declining again, with nothing ringing, doesn't make it longer or shorter.
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    assert!(rests(c.ring(&g.alice, g.group, c.s.bob).await) <= 300);

    // They can join all the same. In the call there's nothing to ring.
    assert_eq!(c.join(&g.bob, g.group).await.status(), StatusCode::OK);
    assert_eq!(c.ring(&g.alice, g.group, c.s.bob).await, DONE);
    assert_eq!(next_rung(&mut alice_ws, QUIET).await, None);
    // Whoever joined and left again has a moment too, but no longer the long rest.
    c.leave(&g.bob).await;
    let left = rests(c.ring(&g.alice, g.group, c.s.bob).await);
    assert!((1..=10).contains(&left), "{left}");

    expect_no_ring(&mut bob_ws, "none of this rang him").await;
    assert_eq!(next_rung(&mut alice_ws, QUIET).await, None);
    let counted = c.srv.state().counted(RateLimitKind::Calls, c.s.alice);
    assert_eq!(counted, 1, "being turned away costs nothing");
}

#[sqlx::test(migrations = "./migrations")]
async fn ringing_again_counts_as_starting_a_call(pool: PgPool) {
    let config = Config {
        calls_per_user: (3, Duration::from_secs(60)),
        ..no_rests()
    };
    let c = Ctx::with_config(pool, config).await;
    let g = c.everyone().await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (_carol_ws, _) = c.device(&g.carol).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    for _ in 0..2 {
        assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
        assert_eq!(c.ring(&g.alice, g.group, c.s.bob).await, DONE);
    }
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    let over = c.ring(&g.alice, g.group, c.s.bob).await;
    assert_eq!(over, Answer::TooMany, "one start and two rings");
    assert_eq!(c.decline(&g.dave, g.group).await, StatusCode::NO_CONTENT);
    let over = c.ring(&g.alice, g.group, g.dave_id).await;
    assert_eq!(over, Answer::TooMany, "whomever it's for");

    // It's each one's own limit: carol, who only joined, may still ring him. (She declines
    // first, so as not to be the one who picks up alice's call.)
    assert_eq!(c.decline(&g.carol, g.group).await, StatusCode::NO_CONTENT);
    assert_eq!(c.join(&g.carol, g.group).await.status(), StatusCode::OK);
    assert_eq!(c.ring(&g.carol, g.group, c.s.bob).await, DONE);

    // carol's ring picked up says nothing about alice's start.
    assert_eq!(c.join(&g.bob, g.group).await.status(), StatusCode::OK);
    for token in [&g.alice, &g.bob, &g.carol] {
        c.leave(token).await;
    }
    assert!(next_message(&mut alice_ws, WAIT).await.is_some());
    let counted = |who| c.srv.state().counted(RateLimitKind::Calls, who);
    assert_eq!((counted(c.s.alice), counted(c.s.carol)), (3, 1));
    let _ = next_call_frame(&mut bob_ws, QUIET).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_ring_someone_cant_tell(pool: PgPool) {
    let config = Config {
        ring_timeout: Duration::from_millis(500),
        ring_rests: RingRests {
            unanswered: [Duration::from_millis(1500); 3],
            declined: Duration::from_secs(300),
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let g = c.everyone().await;
    let erin_id = insert_user(&c.pool, "erin", &hash_password(PW).unwrap()).await;
    add_member(&c.pool, c.s.ws_a, erin_id, "member").await;
    let everyone = [c.s.bob, c.s.carol, g.dave_id, erin_id];
    let group = c.conversation(&g.alice, &everyone).await;
    let erin = c.login("erin").await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (mut carol_ws, _) = c.device(&g.carol).await;
    let (mut dave_ws, _) = c.device(&g.dave).await;
    let (mut erin_ws, _) = c.device(&erin).await;
    // bob blocked alice, alice blocked carol, and the conversation waits on dave's answer.
    // Only erin can be rung.
    c.block(&g.bob, c.s.alice).await;
    c.block(&g.alice, c.s.carol).await;
    sqlx::query(
        "UPDATE channel_members SET request = 'pending' WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(group.as_uuid())
    .bind(g.dave_id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();

    assert_eq!(c.join(&g.alice, group).await.status(), StatusCode::OK);
    expect_ring(&mut erin_ws, group, c.s.alice).await;
    let mut told = Vec::new();
    for who in everyone {
        assert!(
            matches!(c.ring(&g.alice, group, who).await, Answer::Rests(1..=2)),
            "each as if the call's start had rung them"
        );
    }
    tokio::time::sleep(Duration::from_millis(2100)).await;
    for who in everyone {
        assert_eq!(c.ring(&g.alice, group, who).await, DONE);
        told.push(next_rung(&mut alice_ws, WAIT).await);
        let after = c.ring(&g.alice, group, who).await;
        assert!(matches!(after, Answer::Rests(1..=2)), "{after:?}");
        // Someone never rung has nothing to decline: it changes nothing either.
        if who == c.s.bob {
            assert_eq!(c.decline(&g.bob, group).await, StatusCode::NO_CONTENT);
            let after = c.ring(&g.alice, group, who).await;
            assert!(matches!(after, Answer::Rests(1..=2)), "{after:?}");
        }
    }
    assert_eq!(told, everyone.map(|who| Some((group, who))));
    assert_eq!(next_declined(&mut alice_ws, QUIET).await, None);

    expect_ring_end(&mut erin_ws, group, RingEnd::TimedOut).await;
    expect_ring(&mut erin_ws, group, c.s.alice).await;
    for ws in [&mut bob_ws, &mut carol_ws, &mut dave_ws] {
        expect_no_ring(ws, "alice may not ring them").await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ring_a_block_ended_leaves_them_in_peace_as_long_as_any(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let g = c.everyone().await;
    let (_alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    c.block(&g.bob, c.s.alice).await;
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Ended).await;
    // Neither free at once, which would say that it doesn't ring him any more, nor at rest
    // for as long as after a decline.
    let after = c.ring(&g.alice, g.group, c.s.bob).await;
    assert!(matches!(after, Answer::Rests(31..=40)), "{after:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_landing_while_someone_is_rung_again_leaves_no_ring(pool: PgPool) {
    let (mut config, pause) = pausing();
    config.ring_rests = no_rests().ring_rests;
    let c = Arc::new(Ctx::with_config(pool, config).await);
    let g = c.everyone().await;
    let (mut alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let starting = paused_join(&c, &g.alice, g.group);
    pause.reached().await;
    pause.release();
    assert_eq!(starting.await.unwrap(), StatusCode::OK);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Declined).await;

    let ringing = tokio::spawn({
        let (c, alice, group, bob) = (c.clone(), g.alice.clone(), g.group, c.s.bob);
        async move { c.ring(&alice, group, bob).await }
    });
    pause.reached().await;
    c.block(&g.bob, c.s.alice).await;
    pause.release();
    assert_eq!(ringing.await.unwrap(), DONE, "as if it rang him");
    assert_eq!(
        next_rung(&mut alice_ws, WAIT).await,
        Some((g.group, c.s.bob))
    );
    expect_no_ring(&mut bob_ws, "he just blocked her").await;
    assert!(c.srv.state().hub.rings_of(c.s.bob).is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_someone_in_the_call_rings_and_only_the_conversations_people(pool: PgPool) {
    let c = Ctx::with_config(pool, no_rests()).await;
    let g = c.everyone().await;
    let dm = c.conversation(&g.alice, &[c.s.bob]).await;
    let (_alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (_carol_ws, _) = c.device(&g.carol).await;
    assert_eq!(
        c.ring(&g.alice, dm, c.s.bob).await,
        NOT_FOUND,
        "nothing is going on there"
    );
    assert_eq!(c.join(&g.alice, dm).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, dm, c.s.alice).await;
    let carol = c.ring(&g.carol, dm, c.s.bob).await;
    assert_eq!(carol, NOT_FOUND, "carol isn't in the conversation");
    let stranger = c.ring(&g.alice, dm, c.s.carol).await;
    assert_eq!(stranger, NOT_FOUND, "nor can she be rung");
    let nobody = c.ring(&g.alice, dm, UserId::new()).await;
    assert_eq!(nobody, stranger, "and that says nothing about who exists");
    assert_eq!(c.ring(&g.alice, dm, c.s.alice).await, NOT_FOUND, "herself");
    assert_eq!(c.decline(&g.bob, dm).await, StatusCode::NO_CONTENT);
    assert_eq!(c.ring(&g.alice, dm, c.s.bob).await, DONE, "only bob can be");
    let channel = c.ring(&g.alice, c.s.a_general, c.s.bob).await;
    assert_eq!(channel, NOT_FOUND, "a channel has no call to ring for");

    // bob is in the conversation, but not in its call.
    assert_eq!(c.ring(&g.bob, dm, c.s.alice).await, NOT_FOUND);
    // Nor is alice, once she's in another.
    assert_eq!(c.join(&g.bob, dm).await.status(), StatusCode::OK);
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    c.leave(&g.bob).await;
    assert_eq!(c.ring(&g.alice, dm, c.s.bob).await, NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_rang_someone_again_takes_that_ring_along_when_leaving(pool: PgPool) {
    let c = Ctx::with_config(pool, no_rests()).await;
    let g = c.everyone().await;
    let (_alice_ws, _) = c.device(&g.alice).await;
    let (mut bob_ws, _) = c.device(&g.bob).await;
    let (_carol_ws, _) = c.device(&g.carol).await;
    let (mut dave_ws, _) = c.device(&g.dave).await;
    assert_eq!(c.join(&g.alice, g.group).await.status(), StatusCode::OK);
    assert_eq!(c.join(&g.carol, g.group).await.status(), StatusCode::OK);
    expect_ring(&mut bob_ws, g.group, c.s.alice).await;
    expect_ring(&mut dave_ws, g.group, c.s.alice).await;
    assert_eq!(c.decline(&g.bob, g.group).await, StatusCode::NO_CONTENT);
    expect_ring_end(&mut bob_ws, g.group, RingEnd::Declined).await;
    assert_eq!(c.ring(&g.carol, g.group, c.s.bob).await, DONE);
    expect_ring(&mut bob_ws, g.group, c.s.carol).await;

    c.leave(&g.carol).await;
    expect_ring_end(&mut bob_ws, g.group, RingEnd::CallerLeft).await;
    expect_no_ring(&mut dave_ws, "alice still rings dave").await;
    c.leave(&g.alice).await;
    expect_ring_end(&mut dave_ws, g.group, RingEnd::CallerLeft).await;
}
