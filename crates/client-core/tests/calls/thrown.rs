//! Reactions thrown at a spot in a call (`voice.react.v1`), the app's side with a real server.

use tokio::sync::broadcast;
use yapp_domain::ReactionEmoji;
use yapp_protocol::thrown::{ReactionThrownDto, Spot, ThrowReactionRequest, ThrownAt};

use super::*;

/// The next reaction `events` tells of.
async fn thrown(events: &mut broadcast::Receiver<ClientEvent>) -> ReactionThrownDto {
    let next = async {
        loop {
            if let Ok(ClientEvent::ReactionThrown(thrown)) = events.recv().await {
                return thrown;
            }
        }
    };
    tokio::time::timeout(T, next).await.expect("a reaction")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reaction_you_throw_is_seen_by_everyone_in_your_call_and_you(pool: PgPool) {
    let env = env_with_pings(pool, ms(1_000)).await;
    let alice = device(&env, "alice", "alice", &Arc::new(FakeEngine::default())).await;
    let bob = device(&env, "bob", "bob", &Arc::new(FakeEngine::default())).await;
    assert!(alice.server_has_thrown_reactions());
    let lounge = voice_channel(&env, &alice).await;
    let at_bob = ThrowReactionRequest {
        user_id: env.s.bob,
        at: ThrownAt::Person,
        spot: Spot { x: 1_000, y: 9_000 },
        emoji: ReactionEmoji::parse("🎉").unwrap(),
    };
    let nowhere = alice.throw_reaction(at_bob.clone()).await;
    assert!(nowhere.is_err(), "she is in no call");

    for person in [&alice, &bob] {
        person.join_voice(lounge).await.unwrap();
        assert!(state_becomes(person, CallState::Connected).await);
    }
    // The one that was refused counts for a second.
    tokio::time::sleep(yapp_protocol::thrown::EVERY).await;
    let mut events = [alice.events(), bob.events()];
    let throw = || alice.throw_reaction(at_bob.clone());
    let all = tokio::join!(throw(), throw(), throw(), throw(), throw(), throw());
    let all = [all.0, all.1, all.2, all.3, all.4, all.5].map(|thrown| thrown.unwrap());
    assert_eq!(all, [true, true, true, true, true, false], "five a second");
    for events in &mut events {
        for _ in 0..5 {
            let thrown = thrown(events).await;
            assert_eq!((thrown.by, thrown.channel_id), (env.s.alice, lounge));
            assert_eq!((thrown.user_id, thrown.at), (at_bob.user_id, at_bob.at));
            assert_eq!((thrown.spot, &thrown.emoji), (at_bob.spot, &at_bob.emoji));
        }
    }
}
