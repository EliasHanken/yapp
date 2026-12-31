//! Asking aloud with made-up sound, in a call that isn't connected to anything. That the message
//! gets there, and what others see of it, is `tests/calls/ask.rs`.

use std::time::Duration;

use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;

use super::pretend::PretendVoice;
use super::*;
use crate::speech::Standing;
use crate::speech::made_up::{MadeUpSpeech, SOUND_OF_A_WORD};

struct Call {
    client: ClientHandle,
    voice: PretendVoice,
    speech: MadeUpSpeech,
    bot: UserId,
    person: UserId,
    events: Receiver<ClientEvent>,
    _dir: tempfile::TempDir,
}

impl Call {
    /// Waits until so many of what listens hang while they begin, on threads of their own.
    async fn are_hanging(&self, count: usize) {
        let began = std::time::Instant::now();
        while self.speech.hanging() != count {
            assert!(began.elapsed() < Duration::from_secs(5), "never {count}");
            tokio::task::yield_now().await;
        }
    }

    async fn new(words: &str) -> Call {
        let dir = tempfile::tempdir().expect("a folder");
        let cache = dir.path().join("cache.db");
        let client = ClientHandle::open_offline(&cache, UserId::new());
        let client = client.await.expect("a client");
        let speech = MadeUpSpeech::saying(words);
        let voice = client.pretend_speech(speech.clone(), &Handle::current());
        let (bot, person) = (UserId::new(), UserId::new());
        let known = [(bot, "atlas-bot", true), (person, "bo", false)];
        for (id, name, is_bot) in known {
            let one = UserDto {
                id,
                username: name.into(),
                display_name: name.into(),
                bot: is_bot,
                avatar: None,
            };
            client.shared.cache.store_user(one).await.expect("kept");
        }
        let events = client.events();
        let call = Call {
            client,
            voice,
            speech,
            bot,
            person,
            events,
            _dir: dir,
        };
        call.joins(ChannelId::new());
        call
    }

    fn joins(&self, channel: ChannelId) {
        let voice = &self.client.shared.voice;
        let ticket = voice.begin_join_as(channel, false);
        voice.joined_room(self.client.user_id(), channel, vec![], None, ticket);
    }

    /// Until `is` holds of what's shown.
    async fn comes_to(&self, what: &str, is: impl Fn(Option<Asking>) -> bool) {
        for _ in 0..6_000 {
            if is(self.client.asking()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}: {:?}", self.client.asking());
    }

    /// It's as `step` says.
    async fn is(&self, step: AskStep) {
        let what = format!("{step:?}");
        self.comes_to(&what, |now| now.is_some_and(|now| now.step == step))
            .await;
    }

    /// All of it is on screen, or as much as there's room for.
    fn shows(&self, whole: bool) {
        let now = self.client.asking().expect("something to show");
        self.client.ask_is_shown(&now, whole);
    }

    /// You hold the key and say the first `words`, and they're understood.
    async fn holds_and_says(&self, words: &str) {
        self.client.begin_ask(self.bot).expect("begun");
        self.voice.says(words.split(' ').count());
        self.understood(words).await;
    }

    /// You hold it still, and nothing listens: whatever you say, the call doesn't hear it, until
    /// you let go.
    async fn is_silent_until_let_go(&self, what: &str) {
        let before = self.voice.let_out();
        for _ in 0..5 {
            assert!(self.client.asking_silences_you(), "{what}");
            assert!(!self.voice.is_listened_to(), "{what}");
            assert!(!self.speech.is_listening(), "{what}");
            self.voice.says(1);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(self.voice.let_out(), before, "{what}: the call heard it");
        self.client.let_go_of_ask();
        assert!(!self.client.asking_silences_you(), "{what}");
        self.voice.says(1);
        assert_eq!(self.voice.let_out(), before + 1, "{what}, let go of");
    }

    async fn understood(&self, words: &str) {
        self.comes_to(words, |now| {
            now.is_some_and(|now| now.words.as_str() == words)
        })
        .await;
    }

    async fn ends(&mut self) -> AskEnd {
        let end = self.ends_beside().await;
        assert_eq!(self.client.asking(), None);
        end
    }

    /// The same, with another going on maybe.
    async fn ends_beside(&mut self) -> AskEnd {
        // By a real clock: the test's own runs on while the cache's thread still writes.
        let (late, mut too_late) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(30));
            drop(late);
        });
        loop {
            tokio::select! {
                news = self.events.recv() => {
                    if let ClientEvent::AskEnded(end) = news.expect("an event") {
                        return end;
                    }
                }
                _ = &mut too_late => panic!("it doesn't end"),
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_words_show_as_you_speak_and_the_call_hears_nothing_meanwhile() {
    let call = Call::new("open the garage").await;
    call.client.begin_ask(call.bot).expect("begun");
    assert!(call.voice.is_withheld(), "from the moment that returned");
    assert_eq!(
        call.client.asking().map(|now| now.step),
        Some(AskStep::Opening)
    );
    call.voice.says(1);
    call.understood("open").await;
    call.voice.says(1);
    call.understood("open the").await;
    let now = call.client.asking().expect("going on");
    assert_eq!((now.to, now.step), (call.bot, AskStep::Listening));
    assert!(call.voice.is_withheld());
}

#[tokio::test(start_paused = true)]
async fn letting_go_shows_what_was_understood_before_it_goes() {
    let mut call = Call::new("open the garage").await;
    call.client.begin_ask(call.bot).expect("begun");
    call.voice.says(2);
    call.understood("open the").await;
    // The end of a word is still on its way as you let go.
    call.voice.says(1);
    call.client.let_go_of_ask();
    call.is(AskStep::Waiting).await;
    let shown = call.client.asking().expect("shown");
    assert_eq!(shown.words.as_str(), "open the garage");
    assert!(
        !call.voice.is_withheld(),
        "and your voice is the call's again"
    );
    assert!(!call.speech.is_listening());
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway, "taken back");
}

#[tokio::test(start_paused = true)]
async fn thrown_away_at_any_time_its_gone() {
    let mut call = Call::new("open the garage").await;
    for let_go in [false, true] {
        call.client.begin_ask(call.bot).expect("begun");
        call.voice.says(2);
        call.understood("open the").await;
        if let_go {
            call.client.let_go_of_ask();
        }
        call.client.throw_ask_away();
        // What comes after doesn't bring it back.
        call.client.let_go_of_ask();
        assert_eq!(call.ends().await, AskEnd::ThrownAway);
        assert!(!call.voice.is_withheld() && !call.speech.is_listening());
    }
    // Still holding the key, nobody hears you.
    call.holds_and_says("open the").await;
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
    call.is_silent_until_let_go("Escape").await;
}

/// All that can end it, or keep it from beginning, while the key is down.
#[tokio::test(start_paused = true)]
async fn whatever_becomes_of_it_the_call_hears_nothing_while_you_hold_the_key() {
    let mut call = Call::new("open the garage").await;
    call.speech.breaks_off(Some(NoSpeech::Failed));
    call.client.begin_ask(call.bot).expect("begun");
    call.voice.says(1);
    let failed = || AskEnd::Failed(NoSpeech::Failed.to_string());
    assert_eq!(call.ends().await, failed());
    call.is_silent_until_let_go("it broke off").await;
    call.speech.breaks_off(None);

    call.speech.is(Readiness::Not(NoSpeech::DictationOff));
    call.client.begin_ask(call.bot).expect("not looked at yet");
    let why = AskEnd::Failed(NoSpeech::DictationOff.to_string());
    assert_eq!(call.ends().await, why);
    call.is_silent_until_let_go("it never began to listen")
        .await;
    let refused = call.client.begin_ask(call.bot);
    assert_eq!(refused, Err(NoSpeech::DictationOff.into()));
    call.is_silent_until_let_go("refused").await;
    call.speech.is(Readiness::ToAsk);
    call.client.look_at_speech().await;
    assert_eq!(call.client.begin_ask(call.bot), Err(AskError::ToAllow));
    call.is_silent_until_let_go("a question first").await;
    call.client.allow_speech().await.expect("allowed");
    assert_eq!(call.client.begin_ask(call.person), Err(AskError::NotABot));
    call.is_silent_until_let_go("nobody to ask").await;

    call.holds_and_says("open").await;
    call.is(AskStep::ByHand(ByHand::Lasted)).await;
    call.is_silent_until_let_go("it was full").await;
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
}

/// The connection comes back, or you go to another room, with the key still down.
#[tokio::test(start_paused = true)]
async fn the_next_call_hears_nothing_of_you_either_until_you_let_go() {
    let mut call = Call::new("open the garage").await;
    let old = call.voice.clone();
    for room in [None, Some(ChannelId::new())] {
        call.holds_and_says("open").await;
        call.client.shared.calls.asks.voice_is(None);
        if let Some(room) = room {
            call.joins(room);
        }
        assert_eq!(call.ends().await, AskEnd::ThrownAway);
        assert!(call.client.asking_silences_you(), "with no call at all");
        call.voice = PretendVoice::default();
        let new = Arc::new(call.voice.clone());
        call.client.shared.calls.asks.voice_is(Some(new));
        call.is_silent_until_let_go("the next call").await;
    }
    assert_eq!(old.let_out(), 0);
}

/// What was understood goes without another word, and nothing you say falls between the two.
#[tokio::test(start_paused = true)]
async fn asking_again_at_once_sends_what_you_asked_before_and_loses_no_word() {
    let mut call = Call::new("open the garage").await;
    for is_understood in [false, true] {
        let heard = call.speech.heard();
        call.holds_and_says("open").await;
        call.client.let_go_of_ask();
        if is_understood {
            call.is(AskStep::Waiting).await;
        }
        call.client.begin_ask(call.bot).expect("the second");
        call.voice.says(3);
        // Nothing is connected here, so sending it says that it couldn't.
        let AskEnd::Failed(_) = call.ends_beside().await else {
            panic!("the first was to go");
        };
        call.understood("open the garage").await;
        assert_eq!(call.speech.heard() - heard, 4 * SOUND_OF_A_WORD);
        assert_eq!(call.voice.let_out(), 0);
        assert!(call.client.asking_silences_you());
        call.client.let_go_of_ask();
        call.client.throw_ask_away();
        assert_eq!(call.ends().await, AskEnd::ThrownAway);
    }
}

/// One that's for you to send isn't sent by asking again.
#[tokio::test(start_paused = true)]
async fn asking_again_sends_nothing_that_waits_for_your_yes() {
    let mut call = Call::new("open the garage").await;
    call.holds_and_says("open").await;
    call.client.let_go_of_ask();
    call.is(AskStep::Waiting).await;
    call.shows(false);
    call.is(AskStep::ByHand(ByHand::TooLong)).await;
    assert_eq!(call.client.begin_ask(call.bot), Err(AskError::Waits));
    call.is_silent_until_let_go("one waits").await;
    call.is(AskStep::ByHand(ByHand::TooLong)).await;
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
}

/// macOS may never begin. Escape ends that at once, and so does time; the call hears you once you
/// let go, and the next question is a new one.
#[tokio::test(start_paused = true)]
async fn one_that_never_begins_ends_all_the_same() {
    let mut call = Call::new("open the garage").await;
    call.speech.hangs(true);
    for (hanging, by_hand) in [(1, true), (2, false)] {
        call.client.begin_ask(call.bot).expect("begun");
        call.voice.says(1);
        call.are_hanging(hanging).await;
        call.is(AskStep::Opening).await;
        match by_hand {
            true => call.client.throw_ask_away(),
            // While something hangs the clock stands, so it's moved by hand.
            false => tokio::time::advance(Duration::from_secs(10)).await,
        }
        let end = call.ends().await;
        match by_hand {
            true => assert_eq!(end, AskEnd::ThrownAway),
            false => assert_eq!(end, AskEnd::Failed(NoSpeech::Failed.to_string())),
        }
        assert_eq!(call.speech.hanging(), hanging, "it didn't wait for that");
        assert!(!call.voice.is_listened_to(), "nothing has your voice");
        assert!(call.client.asking_silences_you(), "you hold it still");
        call.client.let_go_of_ask();
        assert!(!call.voice.is_withheld());
    }
    call.speech.hangs(false);
    call.holds_and_says("open the").await;
    call.client.let_go_of_ask();
    call.is(AskStep::Waiting).await;
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
    // Nor does it wait for that once you left.
    call.are_hanging(0).await;
    call.speech.hangs(true);
    call.client.begin_ask(call.bot).expect("begun");
    call.are_hanging(1).await;
    call.is(AskStep::Opening).await;
    call.client.shared.voice.leave_here(call.client.user_id());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
    assert_eq!(call.speech.hanging(), 1);
    call.speech.hangs(false);
}

/// The time runs only while all of it is in front of you, and from the beginning each time.
#[tokio::test(start_paused = true)]
async fn it_goes_only_after_all_of_it_was_in_sight_for_long_enough() {
    let mut call = Call::new("open the garage").await;
    call.holds_and_says("open the").await;
    let before = call.client.asking().expect("listening");
    call.client.let_go_of_ask();
    call.is(AskStep::Waiting).await;
    let long = HOLD * 10;
    tokio::time::sleep(long).await;
    call.is(AskStep::Waiting).await;
    call.client.ask_is_shown(&before, true);
    tokio::time::sleep(long).await;
    call.is(AskStep::Waiting).await;
    for _ in 0..3 {
        call.shows(true);
        tokio::time::sleep(HOLD - Duration::from_millis(100)).await;
        call.client.ask_is_out_of_sight();
        tokio::time::sleep(long).await;
        call.is(AskStep::Waiting).await;
    }
    call.shows(true);
    let since = Instant::now();
    assert!(matches!(call.ends().await, AskEnd::Failed(_)), "it goes");
    assert!(since.elapsed() >= HOLD);
}

/// Too long to be shown, or full before you let go: never by itself, however long it's there.
#[tokio::test(start_paused = true)]
async fn what_you_have_to_send_yourself_never_goes_by_itself() {
    let mut call = Call::new("on and on").await;
    for why in [ByHand::TooLong, ByHand::Lasted] {
        call.holds_and_says("on and").await;
        if why == ByHand::TooLong {
            call.client.let_go_of_ask();
            call.is(AskStep::Waiting).await;
            call.shows(false);
        }
        call.is(AskStep::ByHand(why)).await;
        call.client.let_go_of_ask();
        call.shows(true);
        tokio::time::sleep(HOLD * 10).await;
        call.is(AskStep::ByHand(why)).await;
        call.client.send_ask();
        assert!(matches!(call.ends().await, AskEnd::Failed(_)), "it goes");
    }
}

/// What you say aside after you let go is for those you chose, and not for the bot.
#[tokio::test(start_paused = true)]
async fn talking_aside_right_after_it_isnt_part_of_what_you_ask() {
    let call = Call::new("open the garage").await;
    call.holds_and_says("open").await;
    call.client.let_go_of_ask();
    call.client.hold_aside(true);
    call.voice.says(2);
    call.is(AskStep::Waiting).await;
    let shown = call.client.asking().expect("shown");
    assert_eq!(shown.words.as_str(), "open");
}

/// Ours, or the port's: the next one can begin all the same.
#[tokio::test(start_paused = true)]
async fn a_mistake_in_it_doesnt_keep_the_next_from_beginning() {
    let mut call = Call::new("open the garage").await;
    call.speech.panics(true);
    call.holds_and_says("open").await;
    call.client.let_go_of_ask();
    assert!(matches!(call.ends().await, AskEnd::Failed(_)));
    assert!(!call.voice.is_withheld() && !call.speech.is_listening());
    call.speech.panics(false);
    call.holds_and_says("open the").await;
}

#[tokio::test(start_paused = true)]
async fn it_ends_with_the_call_it_was_in() {
    let mut call = Call::new("open the garage").await;
    let leaves: [fn(&Call); 3] = [
        |call| call.client.shared.voice.leave_here(call.client.user_id()),
        |call| call.joins(ChannelId::new()),
        |call| call.client.shared.calls.asks.voice_is(None),
    ];
    for leave in leaves {
        call.joins(ChannelId::new());
        call.holds_and_says("open").await;
        leave(&call);
        assert_eq!(call.ends().await, AskEnd::ThrownAway);
        assert!(!call.speech.is_listening());
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_said_is_nothing_sent() {
    let mut call = Call::new("open the garage").await;
    call.client.begin_ask(call.bot).expect("begun");
    call.client.let_go_of_ask();
    assert_eq!(call.ends().await, AskEnd::Nothing);
}

/// Held for good, as by Enter: before macOS stops listening, what there is is shown.
#[tokio::test(start_paused = true)]
async fn one_that_lasts_too_long_waits_for_you_to_send_it() {
    let mut call = Call::new("on and on").await;
    let began = Instant::now();
    call.client.begin_ask(call.bot).expect("begun");
    call.voice.says(3);
    let listens = |now: Option<Asking>| now.is_some_and(|now| now.step.is_listening());
    while listens(call.client.asking()) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(began.elapsed() < Duration::from_secs(55));
    call.is(AskStep::ByHand(ByHand::Lasted)).await;
    let shown = call.client.asking().expect("shown");
    assert_eq!(shown.words.as_str(), "on and on");
    call.client.throw_ask_away();
    assert_eq!(call.ends().await, AskEnd::ThrownAway);
}

#[tokio::test(start_paused = true)]
async fn why_it_cant_begin_is_said() {
    let call = Call::new("open").await;
    let begin = |to| {
        let begun = call.client.begin_ask(to);
        call.client.let_go_of_ask();
        begun
    };
    assert_eq!(begin(call.person), Err(AskError::NotABot));
    assert_eq!(begin(UserId::new()), Err(AskError::NotABot), "a stranger");
    call.client.hold_aside(true);
    assert_eq!(begin(call.bot), Err(AskError::Busy), "talking aside");
    call.client.hold_aside(false);
    for (readiness, why) in [
        (Readiness::ToAsk, AskError::ToAllow),
        (
            Readiness::Not(NoSpeech::NotThisLanguage),
            NoSpeech::NotThisLanguage.into(),
        ),
        (
            Readiness::Not(NoSpeech::DictationOff),
            NoSpeech::DictationOff.into(),
        ),
    ] {
        call.speech.is(readiness);
        call.client.look_at_speech().await;
        assert_eq!(begin(call.bot), Err(why));
    }
    assert_eq!(call.speech.asked(), 0, "nobody was asked by looking");
    call.client.allow_speech().await.expect("allowed");
    call.voice.may_not_speak();
    assert_eq!(begin(call.bot), Err(AskError::MayNotSpeak));
    call.client.shared.voice.leave_here(call.client.user_id());
    assert_eq!(begin(call.bot), Err(AskError::NotInCall));
    assert_eq!(call.voice.times_listened_to(), 0);
}

/// Nothing is fetched by looking or by asking, only by a yes of its own.
#[tokio::test(start_paused = true)]
async fn a_language_that_needs_a_model_waits_for_your_yes_and_is_remembered() {
    let call = Call::new("heis").await;
    let norwegian = || "Norwegian".to_owned();
    call.speech.knows(vec![Language {
        id: "nb-NO".into(),
        name: norwegian(),
        standing: Standing::ToFetch,
    }]);
    let (client, speech) = (&call.client, &call.speech);
    speech.is(Readiness::ToFetch {
        language: norwegian(),
    });
    client.choose_speech_language("nb-NO").await.expect("kept");
    assert_eq!(speech.chosen().as_deref(), Some("nb-NO"));
    assert_eq!(language(&client.shared.cache).as_deref(), Some("nb-NO"));
    assert_eq!(client.speech_languages().len(), 1);
    assert_eq!(
        client.begin_ask(call.bot),
        Err(AskError::ToFetch(norwegian()))
    );
    assert_eq!((speech.fetched(), call.voice.times_listened_to()), (0, 0));
    client.fetch_speech().await.expect("fetched");
    assert_eq!(speech.fetched(), 1);
    client.begin_ask(call.bot).expect("now it can");
}

#[tokio::test(start_paused = true)]
async fn one_at_a_time_and_nobody_is_talked_aside_to_meanwhile() {
    let call = Call::new("open").await;
    call.client.begin_ask(call.bot).expect("begun");
    assert_eq!(call.client.begin_ask(call.bot), Err(AskError::Busy));
    call.client.hold_aside(true);
    let key = call.client.shared.calls.aside_key.now();
    assert!(!key.is_down(), "the other key does nothing");
}

/// What the port can't do any more only shows as it's to begin, or at the end.
#[tokio::test(start_paused = true)]
async fn a_port_that_fails_is_said_in_a_sentence_and_nothing_is_sent() {
    let mut call = Call::new("open").await;
    call.speech.is(Readiness::Not(NoSpeech::DictationOff));
    call.client.begin_ask(call.bot).expect("not looked at yet");
    let why = AskEnd::Failed(NoSpeech::DictationOff.to_string());
    assert_eq!(call.ends().await, why);
    let now = call.client.speech_readiness();
    assert_eq!(now, Some(Readiness::Not(NoSpeech::DictationOff)), "looked");
    assert!(!call.voice.is_listened_to());

    let mut call = Call::new("open").await;
    call.speech.fails(NoSpeech::Failed);
    call.client.begin_ask(call.bot).expect("begun");
    call.voice.says(1);
    call.understood("open").await;
    call.client.let_go_of_ask();
    assert_eq!(
        call.ends().await,
        AskEnd::Failed(NoSpeech::Failed.to_string())
    );
}

/// The system may take its time over a look. What it saw then says nothing of now.
#[tokio::test]
async fn a_late_look_doesnt_undo_what_was_seen_since() {
    let call = Call::new("open").await;
    call.speech.is(Readiness::ToAsk);
    call.speech.holds_the_next_look();
    let client = call.client.clone();
    let late = tokio::spawn(async move { client.look_at_speech().await });
    let began = std::time::Instant::now();
    while !call.speech.look_is_held() {
        assert!(began.elapsed() < Duration::from_secs(5), "never looked");
        tokio::task::yield_now().await;
    }
    call.client.allow_speech().await.expect("allowed");
    let is_ready = |now| matches!(now, Some(Readiness::Ready { .. }));
    assert!(is_ready(call.client.speech_readiness()), "allowed");
    call.speech.lets_the_look_go();
    late.await.expect("looked");
    let now = call.client.speech_readiness();
    assert!(is_ready(now.clone()), "it was allowed since, not {now:?}");
}

#[tokio::test(start_paused = true)]
async fn an_agent_isnt_let_loose_by_a_word() {
    let mut call = Call::new("Auto.").await;
    call.client.begin_ask(call.bot).expect("begun");
    call.voice.says(1);
    call.understood("Auto.").await;
    call.client.let_go_of_ask();
    let AskEnd::Failed(why) = call.ends().await else {
        panic!("sent");
    };
    assert!(why.contains("@atlas-bot auto"), "{why}");
}
