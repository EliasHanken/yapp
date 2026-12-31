//! One thing you ask, from the key going down to the message on its way.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;
use yapp_domain::{ChannelId, UserId};

use super::text::{self, Message, Unsent};
use super::{AskEnd, AskStep, Asking, ByHand, HOLD, Shown, Wish, telling};
use crate::call::TakenVoice;
use crate::client::{ClientEvent, ClientHandle, SendOptions};
use crate::engine::Shared;
use crate::error::sentence;
use crate::speech::{Heard, Listening, NoSpeech, Speech, Words};

/// How long one can last. macOS stops at a minute.
const LONGEST: Duration = Duration::from_secs(50);
/// What you say is still heard for so long after you let go: the end of a word is on its way.
const AFTER: Duration = Duration::from_millis(200);
/// How long the system may take to begin. What it hands over later is thrown away.
const BEGINNING: Duration = Duration::from_secs(5);
/// How long it may take to see whether it still can at all, once it failed.
const LOOKING_AGAIN: Duration = Duration::from_secs(1);
/// How long the last words may take to be understood.
const UNDERSTANDING: Duration = Duration::from_secs(5);
/// How often your voice is handed on.
const EVERY: Duration = Duration::from_millis(20);
/// How long the server may take to say who reads the channel. Not known in time, it goes: the
/// message waits for the server like any other.
const LOOKING: Duration = Duration::from_secs(3);

pub(super) struct One {
    pub(super) client: ClientHandle,
    /// Which it is: once there's a newer one, that's what the app shows.
    pub(super) number: u64,
    pub(super) channel: ChannelId,
    pub(super) bot: UserId,
    pub(super) username: String,
    pub(super) wishes: watch::Receiver<Wish>,
    pub(super) shown: watch::Receiver<Shown>,
}

/// Why it's over before it was sent.
enum Over {
    ThrownAway,
    Failed(NoSpeech),
}

impl From<NoSpeech> for Over {
    fn from(why: NoSpeech) -> Self {
        Over::Failed(why)
    }
}

/// What came of its waiting.
enum Waited {
    /// It was in sight for long enough, or you sent it.
    Goes,
    NoRoom,
    ThrownAway,
}

impl One {
    /// Runs it. However that ends, even by a mistake of ours, it's over then, and the next can
    /// begin.
    pub(super) fn starts(self, speech: Speech, voice: Box<dyn TakenVoice>) {
        let (sh, number) = (self.client.shared.clone(), self.number);
        let running = crate::spawning::spawn(self.run(speech, voice));
        crate::spawning::spawn(async move {
            let end = running.await;
            let end = end.unwrap_or_else(|_| AskEnd::Failed(NoSpeech::Failed.to_string()));
            is_over(&sh, number, end);
        });
    }

    async fn run(mut self, speech: Speech, voice: Box<dyn TakenVoice>) -> AskEnd {
        match self.understand(speech, voice).await {
            Ok(words) => self.send(words).await,
            Err(Over::ThrownAway) => AskEnd::ThrownAway,
            Err(Over::Failed(why)) => {
                // Whether it can at all may have changed: the app says so from now on.
                // What hangs may hang here too. It goes on then, and says it once it knows.
                let client = self.client.clone();
                let look = crate::spawning::spawn(async move { client.look_at_speech().await });
                let look = tokio::time::timeout(LOOKING_AGAIN, look);
                tokio::select! {
                    biased;
                    () = wished(&mut self.wishes, Wish::ThrowAway) => AskEnd::ThrownAway,
                    _ = look => AskEnd::Failed(why.to_string()),
                }
            }
        }
    }

    /// Listens until you let go, and comes back with what was understood. However it goes, nothing
    /// you say after it is listened to, and the others see that.
    async fn understand(
        &mut self,
        speech: Speech,
        voice: Box<dyn TakenVoice>,
    ) -> Result<Words, Over> {
        let listened = self.listen(speech, voice).await;
        not_asking_any_more(&self.client.shared, self.number);
        let listening = listened?;
        let last = tokio::time::timeout(UNDERSTANDING, listening.finish());
        tokio::select! {
            biased;
            () = wished(&mut self.wishes, Wish::ThrowAway) => Err(Over::ThrownAway),
            last = last => match last {
                Ok(words) => Ok(words?),
                Err(_) => Err(NoSpeech::Failed.into()),
            },
        }
    }

    /// Hands your voice on for as long as you hold it. Nothing has it once this is over.
    async fn listen(
        &mut self,
        speech: Speech,
        mut voice: Box<dyn TakenVoice>,
    ) -> Result<Box<dyn Listening>, Over> {
        let began = Instant::now();
        let (heard, mut news) = Heard::channel();
        // The system may take its time over it. What you say meanwhile waits.
        let beginning = tokio::task::spawn_blocking(move || speech.listen(heard));
        let mut listening = tokio::select! {
            biased;
            () = self.is_for_nothing() => return Err(Over::ThrownAway),
            begun = tokio::time::timeout(BEGINNING, beginning) => {
                let begun = begun.map_err(|_| NoSpeech::Failed)?;
                begun.map_err(|_| NoSpeech::Failed)??
            }
        };
        let mut said = Vec::new();
        let mut ticks = tokio::time::interval(EVERY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut let_go = None;
        loop {
            tokio::select! {
                biased;
                // Not once the port let go of its end: `finish` has the last word then.
                Some(understood) = news.recv() => {
                    let words = understood?;
                    self.shows(|asking| asking.words = words);
                }
                _ = ticks.tick() => {}
            }
            let wish = *self.wishes.borrow_and_update();
            if wish == Wish::ThrowAway || !self.is_in_the_call() {
                return Err(Over::ThrownAway);
            }
            let is_for_others = self.client.shared.calls.aside_key.now().is_down();
            if wish == Wish::Send || is_for_others {
                // The next one has your voice already, or those you talk aside to.
                return Ok(listening);
            }
            if let Some(rate) = voice.said(&mut said) {
                listening.hear(&said, rate);
                said.clear();
                self.shows(|asking| {
                    if asking.step == AskStep::Opening {
                        asking.step = AskStep::Listening;
                    }
                });
            }
            let now = Instant::now();
            let lasted = now - began >= LONGEST;
            if let_go.is_none() && (wish == Wish::LetGo || lasted) {
                let_go = Some(now);
                if wish != Wish::LetGo {
                    self.waits_for_you();
                }
                self.shows(|asking| asking.step = AskStep::Understanding);
            }
            if let_go.is_some_and(|at| now - at >= AFTER) {
                return Ok(listening);
            }
        }
    }

    /// Comes back once you threw it away, or left.
    async fn is_for_nothing(&mut self) {
        while self.is_in_the_call() {
            tokio::select! {
                biased;
                () = wished(&mut self.wishes, Wish::ThrowAway) => return,
                () = tokio::time::sleep(EVERY) => {}
            }
        }
    }

    fn is_in_the_call(&self) -> bool {
        let sh = &self.client.shared;
        sh.voice.here() == Some(self.channel) && sh.calls.asks.lock().voice.is_some()
    }

    /// It never goes by itself from here on.
    fn waits_for_you(&self) {
        let mut inner = self.client.shared.calls.asks.lock();
        if let Some(now) = inner.if_newest(self.number) {
            now.goes_by_itself = false;
        }
    }

    /// Changes what the app is shown of it, unless that's a newer one, and tells it.
    fn shows(&self, change: impl FnOnce(&mut Asking)) {
        let sh = &self.client.shared;
        {
            let mut inner = sh.calls.asks.lock();
            let Some(now) = inner.if_newest(self.number) else {
                return;
            };
            let before = now.asking.clone();
            change(&mut now.asking);
            if now.asking == before {
                return;
            }
            // Nobody has seen it like this yet.
            now.is_shown(Shown::Not);
        }
        let _ = sh.events.send(ClientEvent::AskChanged);
    }

    /// Whether there's a newer one, which the app shows instead.
    fn is_newest(&self) -> bool {
        let mut inner = self.client.shared.calls.asks.lock();
        inner.if_newest(self.number).is_some()
    }

    /// Whether it may go without your doing.
    fn goes_by_itself(&self) -> bool {
        let mut inner = self.client.shared.calls.asks.lock();
        (inner.if_newest(self.number)).is_none_or(|now| now.goes_by_itself)
    }

    /// Shows what was understood, and sends it once it could be read, unless it's taken back.
    async fn send(&mut self, words: Words) -> AskEnd {
        let Message { said, text } = match text::message(&self.username, words.as_str()) {
            Ok(message) => message,
            Err(Unsent::Nothing) => return AskEnd::Nothing,
            Err(Unsent::LoosensAnAgent) => {
                let why = format!(
                    "Write “@{} auto” yourself: a word heard wrong mustn't change what an agent \
                     does without asking.",
                    self.username
                );
                return AskEnd::Failed(why);
            }
            Err(Unsent::NamesOthers) => {
                let why = format!(
                    "That would mention somebody besides @{}: not sent.",
                    self.username
                );
                return AskEnd::Failed(why);
            }
        };
        let words = Words::new(&said);
        // Here and not in the outbox, as a written one waits (`undo_send`): that's on the disk,
        // and an app that quits meanwhile would send it whenever it starts next.
        let mut by_hand = (!self.goes_by_itself()).then_some(ByHand::Lasted);
        loop {
            if by_hand.is_some() {
                self.waits_for_you();
            }
            self.shows(|asking| {
                asking.words = words.clone();
                asking.step = by_hand.map_or(AskStep::Waiting, AskStep::ByHand);
            });
            match self.waits(by_hand.is_none()).await {
                Waited::Goes => {}
                Waited::NoRoom => {
                    by_hand = Some(ByHand::TooLong);
                    continue;
                }
                Waited::ThrownAway => return AskEnd::ThrownAway,
            }
            if by_hand == Some(ByHand::BotGone) {
                break;
            }
            let is_gone = tokio::select! {
                biased;
                () = wished(&mut self.wishes, Wish::ThrowAway) => return AskEnd::ThrownAway,
                is_gone = bot_is_gone(&self.client, self.channel, self.bot) => is_gone,
            };
            if !is_gone {
                break;
            }
            if !self.is_newest() {
                let why = format!(
                    "@{} can't read that chat any more: not sent.",
                    self.username
                );
                return AskEnd::Failed(why);
            }
            by_hand = Some(ByHand::BotGone);
            self.asks_you_again();
        }
        let sent = (self.client).send_with(self.channel, &text, vec![], SendOptions::default());
        match sent.await {
            Ok(_) => AskEnd::Sent,
            Err(e) => AskEnd::Failed(sentence(&e.to_string())),
        }
    }

    /// Until it goes: because you say so, or `by_itself` once all of it was in sight for [`HOLD`]
    /// without a break.
    async fn waits(&mut self, by_itself: bool) -> Waited {
        loop {
            let shown = *self.shown.borrow_and_update();
            if by_itself && shown == Shown::InPart {
                return Waited::NoRoom;
            }
            tokio::select! {
                biased;
                () = wished(&mut self.wishes, Wish::Send) => {
                    return match *self.wishes.borrow() {
                        Wish::ThrowAway => Waited::ThrownAway,
                        _ => Waited::Goes,
                    };
                }
                Ok(()) = self.shown.changed() => {}
                () = tokio::time::sleep(HOLD), if by_itself && shown == Shown::Whole => {
                    return Waited::Goes;
                }
            }
        }
    }

    /// That you sent it was before you knew something: it takes another yes.
    fn asks_you_again(&self) {
        let mut inner = self.client.shared.calls.asks.lock();
        if let Some(now) = inner.if_newest(self.number) {
            now.wish.send_if_modified(|wish| {
                let was = *wish == Wish::Send;
                if was {
                    *wish = Wish::LetGo;
                }
                was
            });
        }
    }
}

/// Comes back once you want `wish`, or what goes over it; never, if you don't.
async fn wished(wishes: &mut watch::Receiver<Wish>, wish: Wish) {
    if wishes.wait_for(|now| *now >= wish).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Whether the server says that `bot` doesn't read `channel`.
async fn bot_is_gone(client: &ClientHandle, channel: ChannelId, bot: UserId) -> bool {
    let readers = tokio::time::timeout(LOOKING, client.channel_members(channel));
    match readers.await {
        Ok(Ok(readers)) => readers.iter().all(|one| one.id != bot),
        _ => false,
    }
}

/// The others see it, unless you speak to one again already.
fn not_asking_any_more(sh: &Arc<Shared>, number: u64) {
    let mut inner = sh.calls.asks.lock();
    if inner.if_newest(number).is_some() {
        telling::say(sh, None);
    }
}

fn is_over(sh: &Arc<Shared>, number: u64, end: AskEnd) {
    not_asking_any_more(sh, number);
    {
        let mut inner = sh.calls.asks.lock();
        if inner.if_newest(number).is_some() {
            inner.now = None;
        }
    }
    let _ = sh.events.send(ClientEvent::AskChanged);
    let _ = sh.events.send(ClientEvent::AskEnded(end));
}
