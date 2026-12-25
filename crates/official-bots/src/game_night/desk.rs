//! The games on messages in one workspace: what people press, and [`Desk::keep`], which
//! runs each game until it's over.
//!
//! - **Presses** change a game in memory, one at a time, so of two at the same moment one is
//!   first.
//! - **A game's own task** does the rest: it lets time pass, keeps the game in the bot's
//!   storage, then changes the message. The message never shows what isn't kept, so after a
//!   restart a game goes on from what people see.
//! - **Scores** count once a game, however often it's tried, and before the message says who
//!   won: people ask for them then. If they can't be kept just now, who won shows all the
//!   same, and they count later.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;
use yapp_bot::types::{ChannelId, MessageId, UserId};
use yapp_bot::{Error, Message};

use super::duel::Duel;
use super::game::{Game, Outcome, Person, Press, Refused};
use super::panel::News;
use super::questions::deal;
use super::quiz::{LENGTH, Quiz};
use super::scores::{Channels, Scores};
use super::share::{List, Share, Shares};
use super::words;
use crate::kit::server::{Server, Trouble};

/// Messages with a game or a button to play again, at once in a workspace: each has a
/// place in storage.
pub const PLACES: usize = 24;
/// Games being played at once in a workspace, and of one kind in a channel.
pub const MOST_ON: usize = 6;
const QUIZZES_HERE: usize = 1;
const DUELS_HERE: usize = 2;
/// Between two changes of a message for what nobody waits for (who joined or answered).
const NEWS_EVERY: Duration = Duration::from_millis(2500);
/// How long a press waits for a bot that's still starting.
const PATIENCE: Duration = Duration::from_secs(2);
/// The longest to wait before trying again, whatever the server says.
const TRY_AGAIN: Duration = Duration::from_secs(60);

/// How many people one question about who can read a channel may name.
const ASK: usize = 100;

/// Where things are kept.
const ASKED: &str = "asked";
pub(super) const CHANNELS: &str = "channels";

fn game_key(place: usize) -> String {
    format!("game:{place}")
}

pub(super) fn scores_key(channel: ChannelId) -> String {
    format!("scores:{channel}")
}

/// Which game to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Duel,
    Quiz,
}

impl Kind {
    fn of(game: &Game) -> Kind {
        match game {
            Game::Duel(_) => Kind::Duel,
            Game::Quiz(_) => Kind::Quiz,
        }
    }

    /// What it's called, also in a button's name.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Duel => "duel",
            Kind::Quiz => "quiz",
        }
    }

    pub fn called(word: &str) -> Option<Kind> {
        [Kind::Duel, Kind::Quiz]
            .into_iter()
            .find(|kind| kind.word() == word)
    }
}

/// A game as it's kept, with the message it's on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    channel: ChannelId,
    message: MessageId,
    #[serde(flatten)]
    game: Game,
}

/// A message with a game.
struct Table {
    /// Which of the [`PLACES`] it's kept in.
    place: usize,
    channel: ChannelId,
    message: MessageId,
    live: Mutex<Live>,
    /// Someone pressed something.
    pressed: Notify,
}

struct Live {
    game: Game,
    /// What the message says, and at which stage; none when the bot doesn't know (it just
    /// started).
    shown: Option<(Message, Stage)>,
}

type Stage = (u32, usize, u8);

impl Table {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_on(&self) -> bool {
        self.live().game.is_on()
    }
}

pub struct Desk<S> {
    pub server: S,
    shares: Arc<Shares>,
    /// For the panel: a game was counted, or is no longer the last.
    news: News,
    open: Mutex<BTreeMap<MessageId, Arc<Table>>>,
    /// Held while a game starts, so limits hold and no place is taken twice.
    starting: tokio::sync::Mutex<()>,
    /// Held while the scores change in storage.
    books: tokio::sync::Mutex<()>,
    /// New games, for [`Self::keep`] to run.
    seated: mpsc::UnboundedSender<Arc<Table>>,
    seats: Mutex<Option<mpsc::UnboundedReceiver<Arc<Table>>>>,
    /// The games from before are here.
    ready: watch::Sender<bool>,
}

impl<S: Server> Desk<S> {
    pub fn new(server: S, shares: Arc<Shares>, news: News) -> Desk<S> {
        let (seated, seats) = mpsc::unbounded_channel();
        Desk {
            server,
            shares,
            news,
            open: Mutex::default(),
            starting: tokio::sync::Mutex::new(()),
            books: tokio::sync::Mutex::new(()),
            seated,
            seats: Mutex::new(Some(seats)),
            ready: watch::Sender::new(false),
        }
    }

    fn open(&self) -> MutexGuard<'_, BTreeMap<MessageId, Arc<Table>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the games from before are here, waiting a moment if they aren't yet.
    async fn is_ready(&self) -> bool {
        let mut ready = self.ready.subscribe();
        let ready = ready.wait_for(|ready| *ready);
        tokio::time::timeout(PATIENCE, ready).await.is_ok()
    }

    // ---- what people do --------------------------------------------------------------

    /// A new game of `host`'s for a message in `channel`, or why there can't be one.
    pub async fn start(
        &self,
        kind: Kind,
        host: Person,
        channel: ChannelId,
    ) -> Result<Start<'_, S>, &'static str> {
        if !self.is_ready().await {
            return Err(words::STARTING);
        }
        let hold = self.starting.lock().await;
        self.may_start(kind, host.id, channel)?;
        let place = {
            let open = self.open();
            let free = |place: &usize| open.values().all(|t| t.place != *place);
            (0..PLACES).find(free).ok_or(words::BUSY)?
        };
        let share = self.shares.start(host.id).ok_or(words::STARTED_A_LOT)?;
        let now = self.server.now();
        let mut asked = None;
        let mut game = match kind {
            Kind::Duel => Game::Duel(Duel::new(host, now)),
            Kind::Quiz => {
                let dealt = self.deal().await;
                asked = dealt.asked;
                Game::Quiz(Quiz::new(host, &dealt.questions, now))
            }
        };
        game.seen(now);
        Ok(Start {
            message: game.message(now),
            desk: self,
            _hold: hold,
            place,
            channel,
            game,
            share,
            asked,
        })
    }

    /// Whether `host` may have another game of `kind` in `channel`; held by
    /// [`Self::starting`].
    fn may_start(&self, kind: Kind, host: UserId, channel: ChannelId) -> Result<(), &'static str> {
        let open = self.open();
        let on: Vec<&Arc<Table>> = open.values().filter(|t| t.is_on()).collect();
        let alike = |t: &&&Arc<Table>| Kind::of(&t.live().game) == kind;
        let here = on.iter().filter(alike).filter(|t| t.channel == channel);
        let (most, full) = match kind {
            Kind::Duel => (DUELS_HERE, words::TWO_DUELS_HERE),
            Kind::Quiz => (QUIZZES_HERE, words::ONE_QUIZ_HERE),
        };
        if here.count() >= most {
            return Err(full);
        }
        let own = on.iter().filter(alike);
        if own.filter(|t| t.live().game.host() == host).count() > 0 {
            return Err(words::ONE_EACH);
        }
        match on.len() >= MOST_ON {
            true => Err(words::BUSY),
            false => Ok(()),
        }
    }

    /// `who` pressed something on `message`. What to tell them privately, if anything: what
    /// counted shows on the message.
    pub async fn press(
        &self,
        message: MessageId,
        who: Person,
        press: Press,
    ) -> Option<&'static str> {
        if !self.is_ready().await {
            return self.tell(who.id, words::STARTING);
        }
        let Some(table) = self.open().get(&message).cloned() else {
            return self.tell(who.id, words::OVER);
        };
        let pressed = match press {
            Press::Again => self.again(&table, &who).await,
            press => table.live().game.press(&who, press, self.server.now()),
        };
        match pressed {
            Ok(true) => {
                table.pressed.notify_one();
                None
            }
            Ok(false) | Err(Refused::Stale) => None,
            Err(Refused::Because(why)) => self.tell(who.id, why),
        }
    }

    /// `who` wants to play once more on the same message. That's a new game: the limits
    /// hold.
    async fn again(&self, table: &Table, who: &Person) -> Result<bool, Refused> {
        let _hold = self.starting.lock().await;
        let kind = {
            let mut live = table.live();
            match &live.game {
                Game::Duel(duel) if duel.agreed_by(who.id) => Kind::Duel,
                Game::Quiz(quiz) if quiz.is_done() => Kind::Quiz,
                // Only asking for one, or not theirs to ask.
                _ => return live.game.press(who, Press::Again, self.server.now()),
            }
        };
        self.may_start(kind, who.id, table.channel)
            .map_err(Refused::Because)?;
        let share = self.shares.start(who.id);
        share.ok_or(Refused::Because(words::STARTED_A_LOT))?.used();
        let questions = match kind {
            Kind::Duel => Vec::new(),
            Kind::Quiz => {
                let dealt = self.deal().await;
                self.were_asked(dealt.asked).await;
                dealt.questions
            }
        };
        let now = self.server.now();
        let mut live = table.live();
        match &mut live.game {
            Game::Quiz(quiz) if quiz.is_done() => {
                *quiz = quiz.another(who.clone(), &questions, now);
                Ok(true)
            }
            // It closed meanwhile.
            Game::Quiz(_) => Err(Refused::Because(words::OVER)),
            game => game.press(who, Press::Again, now),
        }
    }

    /// `what`, if there's room to tell `who`: each time is a message.
    pub fn tell<T>(&self, who: UserId, what: T) -> Option<T> {
        self.shares.tell(who).then_some(what)
    }

    // ---- scores and questions --------------------------------------------------------

    /// The scores of `channel` as a message, for `who` to have posted; or why not.
    pub async fn scores(&self, who: UserId, channel: ChannelId) -> Result<Message, &'static str> {
        let mut scores = match self.server.stored::<Scores>(&scores_key(channel)).await {
            Ok(Some(scores)) => scores,
            Ok(None) => return Err(words::NO_SCORES),
            Err(_) => return Err(words::STARTING),
        };
        scores.turn(self.server.now());
        let there = self.server.readers(channel, &scores.people()).await;
        let there = there.map_err(|_| words::STARTING)?;
        let message = scores.message(&there).ok_or(words::NO_SCORES)?;
        match self.shares.list(who, channel, List::Games) {
            true => {
                self.shares.count_post();
                Ok(message)
            }
            false => Err(words::SCORES_ABOVE),
        }
    }

    /// The scores of `channel` as they are now, and who of those in them can read it.
    /// `also` too, if they can.
    pub async fn standing(
        &self,
        channel: ChannelId,
        also: impl IntoIterator<Item = UserId>,
    ) -> Result<(Scores, Vec<UserId>), Trouble> {
        let now = self.server.now();
        let scores = read(&self.server, &scores_key(channel)).await?;
        let mut scores: Scores = scores.unwrap_or_else(|| Scores::new(now));
        scores.turn(now);
        let mut people = scores.people();
        people.extend(also);
        people.sort_unstable();
        people.dedup();
        let there = readers(&self.server, channel, &people).await?;
        Ok((scores, there))
    }

    /// The games in `channel` that are over and still on their message, the last first.
    pub fn just_played(&self, channel: ChannelId) -> Vec<(MessageId, Kind, Outcome)> {
        let open = self.open();
        let here = open.values().rev().filter(|t| t.channel == channel);
        let over = here.filter_map(|table| {
            let game = &table.live().game;
            Some((table.message, Kind::of(game), game.outcome()?))
        });
        over.collect()
    }

    /// What's played in `channel`, or was a moment ago.
    pub fn last_kind(&self, channel: ChannelId) -> Option<Kind> {
        let open = self.open();
        let last = open.values().rev().find(|t| t.channel == channel);
        last.map(|table| Kind::of(&table.live().game))
    }

    /// Count what the game on `table` was worth.
    async fn count(&self, table: &Table, outcome: &Outcome) -> Result<(), Trouble> {
        let _books = self.books.lock().await;
        let now = self.server.now();
        let mut channels: Channels = read(&self.server, CHANNELS).await?.unwrap_or_default();
        let (news, old) = channels.played(table.channel, now);
        if news {
            self.server.store(CHANNELS, &channels).await?;
        }
        for channel in old {
            self.server.forget(&scores_key(channel)).await?;
        }
        let key = scores_key(table.channel);
        let scores: Option<Scores> = read(&self.server, &key).await?;
        let mut scores = scores.unwrap_or_else(|| Scores::new(now));
        scores.turn(now);
        if scores.count(table.message, outcome) {
            self.server.store(&key, &scores).await?;
        }
        Ok(())
    }

    /// The questions of a new quiz: those not asked for longest. Held by [`Self::starting`]
    /// until they count as asked ([`Self::were_asked`]).
    async fn deal(&self) -> Dealt {
        let mut asked: Option<Vec<u16>> = match read(&self.server, ASKED).await {
            Ok(asked) => Some(asked.unwrap_or_default()),
            Err(_) => None,
        };
        let questions = match &mut asked {
            Some(asked) => deal(asked, LENGTH),
            None => deal(&mut Vec::new(), LENGTH),
        };
        Dealt { questions, asked }
    }

    /// The quiz they were dealt for is on.
    async fn were_asked(&self, asked: Option<Vec<u16>>) {
        let Some(asked) = asked else { return };
        if self.server.store(ASKED, &asked).await.is_err() {
            tracing::debug!("game night: can't keep which questions were asked");
        }
    }

    // ---- what happens by itself ------------------------------------------------------

    /// Run the games, until dropped.
    pub async fn keep(self: Arc<Self>) {
        let seats = self
            .seats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut seats) = seats else { return };
        let mut wait = Duration::from_secs(1);
        while let Err(trouble) = self.load().await {
            tracing::info!(?trouble, "game night: can't read the open games yet");
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(30));
        }
        self.ready.send_replace(true);
        let mut running = JoinSet::new();
        loop {
            tokio::select! {
                Some(table) = seats.recv() => {
                    running.spawn(Arc::clone(&self).run(table));
                }
                Some(_) = running.join_next() => {}
            }
        }
    }

    /// Take up the games from before.
    async fn load(&self) -> Result<(), Trouble> {
        let mut kept = Vec::new();
        for place in 0..PLACES {
            if let Some(game) = read::<_, Kept>(&self.server, &game_key(place)).await? {
                kept.push((place, game));
            }
        }
        let now = self.server.now();
        for (
            place,
            Kept {
                channel,
                message,
                mut game,
            },
        ) in kept
        {
            game.wake(now);
            self.seat(place, channel, message, Live { game, shown: None });
        }
        Ok(())
    }

    fn seat(&self, place: usize, channel: ChannelId, message: MessageId, live: Live) {
        let table = Arc::new(Table {
            place,
            channel,
            message,
            live: Mutex::new(live),
            pressed: Notify::new(),
        });
        self.open().insert(message, Arc::clone(&table));
        // Only refused once the bot is gone, and then nothing runs any more.
        let _ = self.seated.send(table);
    }

    /// Run the game on `table` until nothing more can happen on its message.
    async fn run(self: Arc<Self>, table: Arc<Table>) {
        let mut done = Done::default();
        loop {
            match self.step(&table, &mut done).await {
                Ok(None) | Err(Trouble::Gone) => break,
                Ok(Some(wait)) => tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = table.pressed.notified() => {}
                },
                Err(Trouble::Later(wait)) => tokio::time::sleep(wait.min(TRY_AGAIN)).await,
                Err(Trouble::Never) => tokio::time::sleep(TRY_AGAIN).await,
            }
        }
        while let Err(Trouble::Later(wait)) = self.forget(table.place).await {
            tokio::time::sleep(wait.min(TRY_AGAIN)).await;
        }
        self.open().remove(&table.message);
        self.news.of(table.channel);
    }

    async fn forget(&self, place: usize) -> Result<(), Trouble> {
        self.server
            .forget(&game_key(place))
            .await
            .map_err(Trouble::from)
    }

    /// Do what's due for the game on `table`. How long until there's more, unless someone
    /// presses something; none when it's over.
    async fn step(&self, table: &Table, done: &mut Done) -> Result<Option<Duration>, Trouble> {
        let now = self.server.now();
        let (game, shown) = {
            let mut live = table.live();
            live.game.tick(now);
            (live.game.clone(), live.shown.clone())
        };
        let kept = Kept {
            channel: table.channel,
            message: table.message,
            game,
        };
        // What people picked isn't kept, so it isn't stored either.
        let value = serde_json::to_value(&kept).unwrap_or_default();
        if done.kept.as_ref() != Some(&value) {
            let stored = self.server.store(&game_key(table.place), &value).await;
            unless_never(stored.map_err(Trouble::from), "keep a game")?;
            done.kept = Some(value);
        }
        let game = kept.game;
        let mut counted = Ok(());
        if let Some(outcome) = game.outcome()
            && done.counted != Some(outcome.round)
        {
            counted = unless_never(self.count(table, &outcome).await, "count a game");
            if counted.is_ok() {
                done.counted = Some(outcome.round);
            }
        }
        let over = (done.counted, game.outcome().is_some());
        if done.told != over {
            done.told = over;
            self.news.of(table.channel);
        }
        let (message, stage) = (game.message(now), game.stage());
        let mut later = None;
        if shown.as_ref().map(|(m, _)| m) != Some(&message) {
            let awaited = shown.is_none_or(|(_, before)| before != stage);
            let paced = done
                .changed
                .map_or(Duration::ZERO, |at| NEWS_EVERY.saturating_sub(at.elapsed()));
            let may = match awaited || paced.is_zero() {
                true => self.shares.change(table.channel, awaited),
                false => Err(paced),
            };
            match may {
                Ok(()) => {
                    let edited = self
                        .server
                        .edit(table.channel, table.message, message.clone());
                    unless_never(edited.await.map_err(Trouble::from), "change a message")?;
                    done.changed = Some(Instant::now());
                    table.live().shown = Some((message, stage));
                }
                // Nobody's time runs while they wait for it.
                Err(wait) if awaited => return Ok(Some(wait)),
                Err(wait) => later = Some(wait),
            }
        }
        counted?;
        if game.is_closed() {
            return Ok(None);
        }
        let mut live = table.live();
        if live.game.stage() != stage {
            return Ok(Some(Duration::ZERO));
        }
        live.game.seen(now);
        let now = self.server.now();
        let next = Duration::try_from(live.game.next(now) - now).unwrap_or_default();
        let next = later.map_or(next, |later| next.min(later));
        Ok(Some(next.max(Duration::from_millis(1))))
    }

    /// Whether a game is still open on `message`.
    #[cfg(test)]
    pub fn has(&self, message: MessageId) -> bool {
        self.open().contains_key(&message)
    }
}

/// Which of `people` can still read `channel`, however many they are.
pub async fn readers<S: Server>(
    server: &S,
    channel: ChannelId,
    people: &[UserId],
) -> Result<Vec<UserId>, Trouble> {
    let mut there = Vec::new();
    for some in people.chunks(ASK) {
        there.extend(server.readers(channel, some).await?);
    }
    Ok(there)
}

/// What's kept under `key`; none too if this version can't read it.
pub async fn read<S: Server, T: serde::de::DeserializeOwned + Send>(
    server: &S,
    key: &str,
) -> Result<Option<T>, Trouble> {
    match server.stored(key).await {
        Err(Error::Decode(_)) => {
            tracing::warn!(key, "game night: something kept that can't be read");
            Ok(None)
        }
        other => other.map_err(Trouble::from),
    }
}

/// What a game's task did last.
#[derive(Default)]
struct Done {
    kept: Option<serde_json::Value>,
    /// When its message changed.
    changed: Option<Instant>,
    /// Which game on the message was counted.
    counted: Option<u32>,
    /// What the panel was told of: that, and whether the game is over.
    told: (Option<u32>, bool),
}

/// Go on if the server will never have it: the game is worth more than one change of it.
fn unless_never(result: Result<(), Trouble>, what: &str) -> Result<(), Trouble> {
    match result {
        Err(Trouble::Never) => {
            tracing::warn!("game night: the server won't let the bot {what}");
            Ok(())
        }
        other => other,
    }
}

/// A quiz's questions.
struct Dealt {
    questions: Vec<u16>,
    /// All that were asked, with these; none if that can't be read now.
    asked: Option<Vec<u16>>,
}

/// A game that's about to be posted. Dropped, it never was: nobody started one, and its
/// questions are still new.
pub struct Start<'a, S> {
    /// What to post.
    pub message: Message,
    desk: &'a Desk<S>,
    _hold: tokio::sync::MutexGuard<'a, ()>,
    place: usize,
    channel: ChannelId,
    game: Game,
    share: Share<'a>,
    asked: Option<Vec<u16>>,
}

impl<S: Server> Start<'_, S> {
    /// It was posted as `message`.
    pub async fn posted(self, message: MessageId) {
        self.share.used();
        self.desk.shares.count_post();
        let stage = self.game.stage();
        let live = Live {
            game: self.game,
            shown: Some((self.message, stage)),
        };
        self.desk.seat(self.place, self.channel, message, live);
        self.desk.were_asked(self.asked).await;
    }
}
