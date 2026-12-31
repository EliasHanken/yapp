//! Asking a bot aloud, against our real server: the words come as your message, and the others see
//! that you ask. The sound is made up, and so is what makes text of it.

use yapp_client_core::ask::{AskEnd, AskStep, ByHand};
use yapp_client_core::speech::made_up::MadeUpSpeech;
use yapp_client_core::{ClientConfig, ClientEvent};
use yapp_domain::UserId;

use super::*;

struct Asked {
    env: Env,
    alice: ClientHandle,
    bob: ClientHandle,
    engine: Arc<FakeEngine>,
    room: ChannelId,
    bot: UserId,
}

/// Alice and bob in a call, and a bot that reads the room.
async fn asked(pool: PgPool, words: &str) -> Asked {
    let (env, _) = env_with_media(pool).await;
    let bot = UserId::new();
    let made = "INSERT INTO users (id, username, display_name, password_hash, kind) \
                VALUES ($1, 'atlas-bot', 'Atlas', '', 'bot')";
    let made = sqlx::query(made).bind(bot.as_uuid()).execute(&env.pool);
    made.await.unwrap();
    let member = "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')";
    let member = sqlx::query(member).bind(env.s.ws_a.as_uuid());
    member.bind(bot.as_uuid()).execute(&env.pool).await.unwrap();
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        speech: Some(Arc::new(MadeUpSpeech::saying(words))),
        ..env.config(env.origin(), "alice")
    };
    let alice = signed_in(config, "alice").await;
    let bob = device(&env, "bob", "bob", &Arc::new(FakeEngine::default())).await;
    let room = voice_channel(&env, &alice).await;
    for one in [&alice, &bob] {
        one.join_voice(room).await.unwrap();
        assert!(state_becomes(one, CallState::Connected).await);
    }
    let there = alice.members(env.s.ws_a).await.unwrap().into_iter();
    let there = there.map(|member| member.user).collect();
    alice.pretend_people(there).await.unwrap();
    Asked {
        env,
        alice,
        bob,
        engine,
        room,
        bot,
    }
}

impl Asked {
    /// What bob sees of whom alice asks.
    async fn bob_sees(&self, asking: Option<UserId>) {
        let alice = self.alice.user_id();
        let seen = || {
            let seats = self.bob.voice_in(self.room);
            let seat = seats.iter().find(|seat| seat.user_id == alice);
            seat.and_then(|seat| seat.asking)
        };
        let same = eventually(T, || async { seen() == asking }).await;
        assert!(same, "bob sees {:?}", seen());
    }

    /// What everyone wrote in the room.
    async fn written(&self) -> Vec<(UserId, String)> {
        let sql = "SELECT author_id, body FROM messages WHERE channel_id = $1 ORDER BY id";
        let rows: Vec<(sqlx::types::Uuid, String)> = sqlx::query_as(sql)
            .bind(self.room.as_uuid())
            .fetch_all(&self.env.pool)
            .await
            .unwrap();
        let rows = rows.into_iter();
        rows.map(|(who, text)| (UserId::from_uuid(who), text))
            .collect()
    }

    async fn speaks(&self, words: &str) {
        self.alice.begin_ask(self.bot).unwrap();
        assert!(self.engine.voice.is_withheld());
        self.bob_sees(Some(self.bot)).await;
        self.engine.voice.says(words.split(' ').count());
        let said = || async {
            let now = self.alice.asking();
            now.is_some_and(|now| now.words.as_str() == words)
        };
        assert!(eventually(T, said).await, "{:?}", self.alice.asking());
        self.alice.let_go_of_ask();
        self.bob_sees(None).await;
    }

    /// It waits as `step` says, and all of it is on screen.
    async fn shows(&self, step: AskStep) {
        let is = || async { self.alice.asking().is_some_and(|now| now.step == step) };
        assert!(eventually(T, is).await, "{:?}", self.alice.asking());
        let now = self.alice.asking().unwrap();
        self.alice.ask_is_shown(&now, true);
    }

    async fn ends(&self, events: &mut tokio::sync::broadcast::Receiver<ClientEvent>) -> AskEnd {
        let end = async {
            loop {
                if let ClientEvent::AskEnded(end) = events.recv().await.unwrap() {
                    return end;
                }
            }
        };
        tokio::time::timeout(T, end).await.unwrap()
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_say_comes_as_your_message_and_the_others_see_whom_you_ask(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    let mut events = t.alice.events();
    t.speaks("add the boat").await;
    assert_eq!(t.written().await, [], "nothing goes before it was shown");
    t.shows(AskStep::Waiting).await;
    assert_eq!(t.ends(&mut events).await, AskEnd::Sent);
    let sent = [(t.alice.user_id(), "@atlas-bot add the boat".to_owned())];
    let came = eventually(T, || async { t.written().await == sent }).await;
    assert!(came, "{:?}", t.written().await);
    assert_eq!(t.alice.asked_last(), Some(t.bot));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn taken_back_in_time_nothing_ever_gets_to_the_server(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    let mut events = t.alice.events();
    t.speaks("add the boat").await;
    t.shows(AskStep::Waiting).await;
    t.alice.throw_ask_away();
    assert_eq!(t.ends(&mut events).await, AskEnd::ThrownAway);
    tokio::time::sleep(yapp_client_core::ask::HOLD + Duration::from_millis(500)).await;
    assert_eq!(t.written().await, []);
}

/// Muted for the call, you can still ask, and stay muted.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muted_stays_muted(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    t.alice.set_self_mute(true).await.unwrap();
    t.speaks("add the boat").await;
    let seats = t.bob.voice_in(t.room);
    let alice = seats.iter().find(|seat| seat.user_id == t.alice.user_id());
    assert!(alice.unwrap().self_mute);
    let calls = t.engine.calls.lock().unwrap();
    let last = calls[0].controls.last().unwrap();
    assert!(!last.send, "and the engine was never told otherwise");
}

/// Whom you ask was taken out of the workspace meanwhile: you're asked before it goes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_bot_that_went_meanwhile_is_no_reason_to_write_to_the_others(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    let mut events = t.alice.events();
    t.speaks("add the boat").await;
    let gone = sqlx::query("DELETE FROM memberships WHERE user_id = $1").bind(t.bot.as_uuid());
    gone.execute(&t.env.pool).await.unwrap();
    t.shows(AskStep::Waiting).await;
    t.shows(AskStep::ByHand(ByHand::BotGone)).await;
    tokio::time::sleep(yapp_client_core::ask::HOLD + Duration::from_millis(500)).await;
    assert_eq!(t.written().await, []);
    t.alice.send_ask();
    assert_eq!(
        t.ends(&mut events).await,
        AskEnd::Sent,
        "you may all the same"
    );
}

/// The first goes at once, as it was understood, and the others see whom you ask throughout.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_one_at_once_sends_the_first(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    let mut events = t.alice.events();
    t.speaks("add the").await;
    t.alice.begin_ask(t.bot).unwrap();
    assert_eq!(t.ends(&mut events).await, AskEnd::Sent);
    t.bob_sees(Some(t.bot)).await;
    let first = [(t.alice.user_id(), "@atlas-bot add the".to_owned())];
    let came = eventually(T, || async { t.written().await == first }).await;
    assert!(came, "{:?}", t.written().await);
    assert!(t.engine.voice.is_withheld() && t.alice.asking().is_some());
}

/// The key goes down as the call is still connecting: it comes up with your microphone shut, so
/// not even its first moment has anything of you.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_connects_while_you_hold_the_key_begins_shut(pool: PgPool) {
    let t = asked(pool, "add the boat").await;
    t.alice.leave_voice().await.unwrap();
    assert!(state_becomes(&t.alice, CallState::Idle).await);
    t.engine.hold.store(true, Ordering::SeqCst);
    let before = t.engine.attempts.load(Ordering::SeqCst);
    t.alice.join_voice(t.room).await.unwrap();
    let tries = || async { t.engine.attempts.load(Ordering::SeqCst) > before };
    assert!(eventually(T, tries).await);
    assert!(t.alice.begin_ask(t.bot).is_err(), "there's no call yet");
    let anew = || async { t.engine.attempts.load(Ordering::SeqCst) > before + 1 };
    assert!(eventually(T, anew).await, "begun anew");
    t.engine.hold.store(false, Ordering::SeqCst);
    t.engine.released.notify_waiters();
    assert!(state_becomes(&t.alice, CallState::Connected).await);
    let begins_with = {
        let calls = t.engine.calls.lock().unwrap();
        calls.last().unwrap().controls[0]
    };
    assert!(!begins_with.send);
    assert!(t.engine.voice.is_withheld());
    t.alice.let_go_of_ask();
    let heard = || async {
        let calls = t.engine.calls.lock().unwrap();
        !t.engine.voice.is_withheld() && calls.last().unwrap().controls.last().unwrap().send
    };
    assert!(eventually(T, heard).await, "let go of, it hears you");
}
