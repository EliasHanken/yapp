//! The server restarts under a call that is direct (ADR-0013, `calls/restart.rs`): what
//! brings their voices goes on while it's away. Nobody can say meanwhile whether it still
//! may, so each side ends it as its seat comes back, or doesn't, and makes it anew once the
//! server says so.

use yapp_protocol::http::VoiceStateDto;
use yapp_server::app::Config;

use super::*;

/// Time to take a seat back on a slow machine.
const LONG: Duration = Duration::from_secs(60);
/// Longer than the wait before another try.
const ANOTHER_TRY: Duration = Duration::from_secs(6);

impl Two {
    /// The server stops, `meanwhile` happens to the one with the higher id, and nothing
    /// comes of that for either while it's away.
    async fn server_goes(&mut self, meanwhile: &str) {
        let before = [self.low.asked(0), self.high.asked(0)];
        self.env.stop_server().await;
        support::gone_offline(&[&self.low.app, &self.high.app]).await;
        if !meanwhile.is_empty() {
            sqlx::query(sqlx::AssertSqlSafe(meanwhile))
                .bind(self.high.id.as_uuid())
                .execute(&self.env.pool)
                .await
                .unwrap();
        }
        tokio::time::sleep(ms(500)).await;
        assert_eq!([self.low.asked(0), self.high.asked(0)], before);
    }

    /// It starts, with seats to take back for `moment`.
    async fn server_comes(&mut self, moment: Duration) {
        let config = Config {
            media: Some(self.media.clone()),
            voice_reclaim: moment,
            ..support::server_config()
        };
        self.env.start_server_with(config).await;
    }

    /// `side` has its seat again, in the same call.
    async fn is_back(&self, side: &Side) {
        let back = || async {
            side.app.voice_known() && self.env.hub.voice_channel_of(side.id) == Some(self.room)
        };
        let debug = || side.app.voice_debug();
        assert!(eventually(BACK_ONLINE, back).await, "{}", debug());
        let call = side.engine.call(0).unwrap();
        assert!(side.engine.placed() == 1 && !call.2, "the call goes on");
    }

    /// Neither tells the other anything any more, for longer than a try waits.
    async fn nothing_begins(&self) {
        let made = |side: &Side| {
            let asked = side.asked(0);
            let makes = |a: &&Asked| matches!(a, Asked::Offer(..) | Asked::Answer(..));
            asked.iter().filter(makes).count()
        };
        let before = [made(&self.low), made(&self.high)];
        tokio::time::sleep(ANOTHER_TRY).await;
        assert_eq!([made(&self.low), made(&self.high)], before);
        assert_eq!([self.sent_by(&self.low), self.sent_by(&self.high)], [0, 0]);
    }

    /// What each engine was asked, and whom each app sees in the call.
    fn as_seen(&self) -> String {
        let of = |side: &Side| {
            let seats = side.app.voice_in(self.room);
            let sees: Vec<_> = seats.iter().map(|seat| seat.user_id).collect();
            (side.id, side.asked(0), sees)
        };
        format!("low {:?}, high {:?}", of(&self.low), of(&self.high))
    }

    /// They hear each other directly in the call from before the restart, by a new try. The
    /// server offers it to each as their seat comes back, so the first new one may give way
    /// to another.
    async fn directly_again(&self) {
        for side in [&self.low, &self.high] {
            let told = Mutex::new(None);
            let listens = || async {
                match side.asked(0).last() {
                    Some(Asked::Listen(of, true)) => *of > FIRST,
                    Some(Asked::Accept(of, _) | Asked::Answer(of, ..)) => {
                        let news = told.lock().unwrap().replace(*of) != Some(*of);
                        if news {
                            side.says(0, *of, DirectNews::Works);
                        }
                        false
                    }
                    _ => false,
                }
            };
            assert!(eventually(T * 3, listens).await, "{}", self.as_seen());
        }
        let (low, high) = (self.low.asked(0), self.high.asked(0));
        let [.., Asked::Accept(of, answer), Asked::Listen(..)] = &low[..] else {
            panic!("{low:?}");
        };
        let [.., Asked::Answer(theirs, _, offer), Asked::Listen(..)] = &high[..] else {
            panic!("{high:?}");
        };
        assert_eq!(offer, &format!("offer 0/{}", of.0), "the new one");
        assert_eq!(answer, &format!("answer 0/{}", theirs.0));
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_direct_call_goes_on_while_the_server_is_away_and_is_made_anew(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    two.server_goes("").await;
    two.server_comes(LONG).await;
    two.is_back(&two.low).await;
    two.is_back(&two.high).await;
    two.directly_again().await;
    two.env.stop_server().await;
}

/// Whichever it is, its seat says who else is there: nobody yet. The other's app knows
/// nothing of it, and the engine tells it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_is_back_first_ends_it_until_the_other_is(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    two.high.proxy.set_accepting(false);
    two.server_goes("").await;
    two.server_comes(LONG).await;
    two.is_back(&two.low).await;
    two.low.closes(0).await;
    let theirs = two.high.asked(0);
    assert_eq!(theirs.last(), Some(&Asked::Listen(FIRST, true)), "offline");
    two.high.says(0, FIRST, DirectNews::Over);
    two.nothing_begins().await;

    two.high.proxy.set_accepting(true);
    two.is_back(&two.high).await;
    two.directly_again().await;
    two.env.stop_server().await;
}

/// The answer that gives the first one their seat back says that nobody else is there. It comes
/// once the other is back and the server has said by the gateway that they may: it's old.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_from_before_the_other_was_back_doesnt_end_it_again(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    two.high.proxy.set_accepting(false);
    let reclaim = format!("PUT /v1/channels/{}/voice/reclaim", two.room);
    two.low.proxy.hold_answers(Some(&reclaim));
    two.server_goes("").await;
    two.server_comes(LONG).await;
    let seated = || async { two.env.hub.voice_channel_of(two.low.id) == Some(two.room) };
    assert!(eventually(BACK_ONLINE, seated).await);
    two.high.proxy.set_accepting(true);
    two.is_back(&two.high).await;
    let sees = || async { two.low.app.voice_in(two.room).len() == 2 };
    assert!(eventually(T, sees).await, "{}", two.as_seen());

    // Told to the server only once the answer was taken in.
    two.low.app.set_self_mute(true).await.unwrap();
    let muted = || async {
        let seats = two.env.hub.voice_states(&[two.room]);
        let low = |seat: &&VoiceStateDto| seat.user_id == two.low.id;
        seats.iter().find(low).is_some_and(|seat| seat.self_mute)
    };
    assert!(!muted().await, "the answer is still on its way");
    two.low.proxy.hold_answers(None);
    assert!(eventually(T, muted).await, "{}", two.low.app.voice_debug());
    assert!(sees().await, "{}", two.as_seen());
    two.directly_again().await;
    two.env.stop_server().await;
}

/// The answer that gives them their seat back comes after the offer the other one made of the
/// same word: that offer is the one to answer, as no other follows.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_after_their_offer_doesnt_end_what_was_begun_with_it(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    two.high.proxy.set_accepting(false);
    two.server_goes("").await;
    two.server_comes(LONG).await;
    two.is_back(&two.low).await;
    two.low.closes(0).await;
    let reclaim = format!("PUT /v1/channels/{}/voice/reclaim", two.room);
    two.high.proxy.hold_answers(Some(&reclaim));
    two.high.proxy.set_accepting(true);
    let begun = Asked::Answer(SECOND, two.low.id.to_string(), "offer 0/2".into());
    let answers = || async { two.high.asked(0).last() == Some(&begun) };
    assert!(eventually(BACK_ONLINE, answers).await, "{}", two.as_seen());
    two.high.proxy.hold_answers(None);
    two.is_back(&two.high).await;
    two.directly_again().await;
    assert_eq!(
        two.low.offers_made(0),
        2,
        "one before the restart, one after"
    );
    two.env.stop_server().await;
}

/// Without an answer in time nobody has a seat, so there's no call to be direct in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn too_late_it_ends_with_the_call(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    two.server_goes("").await;
    two.server_comes(Duration::ZERO).await;
    for side in [&two.low, &two.high] {
        let hung_up = || async { side.engine.call(0).unwrap().2 };
        assert!(eventually(BACK_ONLINE, hung_up).await);
        assert_eq!(side.app.voice_here(), None);
    }
    two.nothing_begins().await;
    two.env.stop_server().await;
}

/// Signed out, they take no seat back: whoever is there hears them directly no more, even if
/// their app holds on to its end.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_signed_out_meanwhile_isnt_heard_directly_any_more(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    let signed_out = "UPDATE sessions SET revoked_at = now() WHERE user_id = $1";
    two.server_goes(signed_out).await;
    two.server_comes(LONG).await;
    two.is_back(&two.low).await;
    two.low.closes(0).await;
    assert_eq!(two.env.hub.voice_channel_of(two.high.id), None);
    two.nothing_begins().await;
    two.env.stop_server().await;
}

/// The call goes on, through the media server: neither may be offered it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_never_chosen_meanwhile_ends_it_on_both_sides(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    let never = "UPDATE users SET direct_connections = 'never' WHERE id = $1";
    two.server_goes(never).await;
    two.server_comes(LONG).await;
    for side in [&two.low, &two.high] {
        two.is_back(side).await;
        side.closes(0).await;
    }
    two.nothing_begins().await;
    two.env.stop_server().await;
}

/// Their second offer waits its turn as the server goes, and is due while it's away. The new one
/// has given nobody a seat yet, nor asked its rule.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_offer_from_before_the_restart_is_never_answered(pool: PgPool) {
    let mut two = Two::new(pool).await;
    two.directly().await;
    let signal = r#"{"v":1,"id":7,"kind":"offer","sdp":"from before"}"#;
    let before = ServerFrame::CallSignal {
        channel_id: two.room,
        from: two.low.id,
        signal: signal.into(),
    };
    two.high.app.pretend_server_says(before).await;
    two.media.slow.store(true, Ordering::SeqCst);
    two.server_goes("").await;
    // Its turn comes with no server there to ask.
    let there_is = [two.low.asked(0), two.high.asked(0)];
    tokio::time::sleep(ANOTHER_TRY).await;
    assert_eq!([two.low.asked(0), two.high.asked(0)], there_is);
    two.server_comes(LONG).await;
    // For both of them, and for the server, which looks by itself too.
    let asked = || async { two.media.waiting.load(Ordering::SeqCst) >= 3 };
    assert!(eventually(BACK_ONLINE, asked).await);
    tokio::time::sleep(ANOTHER_TRY).await;
    assert_eq!([two.low.asked(0), two.high.asked(0)], there_is);

    two.media.slow.store(false, Ordering::SeqCst);
    two.is_back(&two.low).await;
    two.is_back(&two.high).await;
    two.directly_again().await;
    let old = |a: &Asked| matches!(a, Asked::Answer(_, _, offer) if offer == "from before");
    assert!(!two.high.asked(0).iter().any(old));
    two.env.stop_server().await;
}
