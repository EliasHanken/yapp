//! What plays in each voice room, and what comes next. One task per room plays its queue, and
//! goes when there has been nothing to play for a while.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use anyhow::Result;
use time::OffsetDateTime;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};
use yapp_bot::types::{ChannelId, ErrorCode, MessageId, UserId};
use yapp_bot::{Client, Panel};
use yapp_bot_voice::{Done, JoinError, Over, PipeSource, Room, State, Voice};

use crate::library::Song;
use crate::page;
use crate::radio::{self, News};
use crate::settings::Station;
use crate::sound;

/// The most that wait in a room.
pub const LONGEST_QUEUE: usize = 100;
/// The most that one person has waiting.
pub const MOST_OF_ONE: usize = 20;
/// How long the bot stays in a room where nobody hears it: nobody listens, or nobody is there.
const UNHEARD: Duration = match cfg!(test) {
    true => Duration::from_secs(1),
    false => Duration::from_secs(5 * 60),
};
/// A station may say something new all the time: that's shown at most this often.
const SAID_EVERY: Duration = Duration::from_secs(10);
/// How long the bot stays in a room without anything to play.
const STAYS: Duration = Duration::from_secs(120);

/// The card changes at most this often: the server takes a few changes a second in a channel, and
/// several in a row are one to whoever looks.
const CARD_EVERY: Duration = Duration::from_secs(1);
/// How often a change of it is tried.
const CARD_TRIES: usize = 5;
/// How often adding a tune begins again because the bot was just going.
const LEAVES_AS_IT_COMES: usize = 3;

/// Something to play.
#[derive(Debug, Clone)]
pub enum Tune {
    Song(Arc<Song>),
    Station(Arc<Station>),
}

impl Tune {
    pub fn title(&self) -> String {
        match self {
            Tune::Song(song) => song.title.clone(),
            Tune::Station(station) => crate::words::tidy(&station.name),
        }
    }

    pub fn artist(&self) -> Option<&str> {
        match self {
            Tune::Song(song) => song.artist.as_deref(),
            Tune::Station(_) => None,
        }
    }
}

/// A tune that somebody chose.
#[derive(Debug, Clone)]
pub struct Chosen {
    pub tune: Tune,
    pub by: UserId,
}

/// How it is in a room, to be shown.
#[derive(Debug, Clone)]
pub struct Shown {
    pub now: Option<Now>,
    pub next: Vec<Chosen>,
    /// What went wrong last.
    pub trouble: Option<String>,
}

/// What plays.
#[derive(Debug, Clone)]
pub struct Now {
    /// Which one it is of all that ever played: Skip is for this one only.
    pub number: u64,
    pub chosen: Chosen,
    /// What a station says it plays.
    pub said: Option<String>,
    pub length: Option<Duration>,
    pub position: Duration,
    pub paused: bool,
    /// Whether somebody listens. If not, a song waits.
    pub listened: bool,
}

/// All rooms the bot plays in.
#[derive(Clone)]
pub struct Jukebox(Arc<Inner>);

/// [`Jukebox`], without keeping it.
pub struct WeakJukebox(Weak<Inner>);

impl WeakJukebox {
    pub fn upgrade(&self) -> Option<Jukebox> {
        self.0.upgrade().map(Jukebox)
    }
}

struct Inner {
    client: Client,
    voice: Voice,
    /// The page beside a chat, to be drawn again when something changed.
    panel: Panel,
    desks: Mutex<HashMap<ChannelId, Arc<Desk>>>,
    numbers: Arc<AtomicU64>,
}

/// What the bot has for one room.
pub struct Desk {
    room: Room,
    table: Mutex<Table>,
    /// Rings when `table` changed.
    changed: Notify,
    /// Rings when the card shows what isn't so any more.
    card_due: Notify,
    /// The last number that was skipped.
    skipped: watch::Sender<u64>,
    /// The last number given to a tune, in any room.
    numbers: Arc<AtomicU64>,
}

#[derive(Default)]
struct Table {
    now: Option<(u64, Chosen, Option<Duration>)>,
    said: Option<String>,
    next: VecDeque<Chosen>,
    trouble: Option<String>,
    /// The message that shows how it is, in the room's own chat.
    card: Option<MessageId>,
    /// The bot goes: nothing is taken any more.
    closed: bool,
}

impl Jukebox {
    pub fn new(client: Client, voice: Voice, panel: Panel) -> Jukebox {
        let desks = Mutex::default();
        let inner = Inner {
            client,
            voice,
            panel,
            desks,
            // Cards from before a restart are still in the chats: their numbers don't come again.
            numbers: Arc::new(AtomicU64::new(
                OffsetDateTime::now_utc().unix_timestamp() as u64 * 1_000,
            )),
        };
        Jukebox(Arc::new(inner))
    }

    pub fn downgrade(&self) -> WeakJukebox {
        WeakJukebox(Arc::downgrade(&self.0))
    }

    /// The desk of a room the bot is in.
    pub fn desk(&self, room: ChannelId) -> Option<Arc<Desk>> {
        self.any_desk(room).filter(|desk| !desk.table().closed)
    }

    /// Adds `tunes` to what plays in `room`, and enters it first if the bot isn't there. How many
    /// there was a place for.
    pub async fn add(&self, room: ChannelId, tunes: Vec<Chosen>) -> Result<usize, JoinError> {
        // The bot may be going just now: then it comes back in once it has gone.
        for _ in 0..LEAVES_AS_IT_COMES {
            let entered = self.0.voice.join(room).await?;
            let desk = self.any_desk(room);
            if let Some(desk) = desk.filter(|desk| desk.table().closed) {
                desk.room.ended().await;
            }
            if matches!(entered.state(), State::Over(_)) {
                continue;
            }
            if let Some(taken) = self.desk_for(entered).take(&tunes) {
                return Ok(taken);
            }
        }
        Err(JoinError::Left)
    }

    /// The last desk of `room`, closed or not.
    fn any_desk(&self, room: ChannelId) -> Option<Arc<Desk>> {
        let desks = self.0.desks.lock().unwrap_or_else(PoisonError::into_inner);
        desks.get(&room).cloned()
    }

    /// The open desk of the room that was entered, with its tasks.
    fn desk_for(&self, entered: Room) -> Arc<Desk> {
        let mut desks = self.0.desks.lock().unwrap_or_else(PoisonError::into_inner);
        let there = desks.get(&entered.channel());
        if let Some(desk) = there.filter(|desk| !desk.table().closed) {
            return Arc::clone(desk);
        }
        let channel = entered.channel();
        let desk = Arc::new(Desk {
            room: entered,
            table: Mutex::default(),
            changed: Notify::new(),
            card_due: Notify::new(),
            skipped: watch::Sender::new(0),
            numbers: Arc::clone(&self.0.numbers),
        });
        desks.insert(channel, Arc::clone(&desk));
        tokio::spawn(self.clone().keep(Arc::clone(&desk)));
        tokio::spawn(self.clone().keep_card(Arc::clone(&desk)));
        tokio::spawn(self.clone().go_if_unheard(Arc::clone(&desk)));
        desk
    }

    /// Leaves every room, when the bot stops.
    pub async fn leave(&self) {
        let desks: Vec<_> = {
            let desks = self.0.desks.lock().unwrap_or_else(PoisonError::into_inner);
            desks.values().cloned().collect()
        };
        for desk in desks {
            desk.close(None);
            self.show_card(&desk).await;
        }
        self.0.voice.leave_all().await;
    }

    /// Ends what plays and forgets what's next, at once. The bot leaves in a moment.
    pub fn stop(&self, desk: Arc<Desk>) {
        self.close(desk, None);
    }

    fn close(&self, desk: Arc<Desk>, why: Option<&'static str>) {
        desk.close(why);
        self.show(&desk);
        tokio::spawn(async move { desk.room.leave().await });
    }

    /// Goes once nobody heard it for a while: a station isn't read for nobody, and a queue from
    /// yesterday doesn't begin because somebody joins. It comes back when it's asked to play.
    async fn go_if_unheard(self, desk: Arc<Desk>) {
        let is_heard = |state| state == State::In { listened: true };
        loop {
            let state = desk.room.until(|state| !is_heard(state)).await;
            if matches!(state, State::Over(_)) {
                return;
            }
            if timeout(UNHEARD, desk.room.until(is_heard)).await.is_err() {
                return self.close(desk, Some("Nobody listened, so the music stopped."));
            }
        }
    }

    /// Deletes a card that another one took the place of.
    pub fn take_away(&self, room: ChannelId, card: MessageId) {
        let client = self.0.client.clone();
        tokio::spawn(async move {
            for _ in 0..CARD_TRIES {
                match client.delete(room, card).await {
                    Err(e) if e.is(ErrorCode::RateLimited) => sleep(CARD_EVERY).await,
                    Err(e) if !e.is(ErrorCode::NotFound) => {
                        return tracing::warn!("an old card couldn't be deleted: {e}");
                    }
                    _ => return,
                }
            }
        });
    }

    /// Plays what's on `desk` until there's nothing for a while, or the bot is sent out.
    async fn keep(self, desk: Arc<Desk>) {
        let over = loop {
            let Some((number, chosen)) = desk.begin_next() else {
                self.show(&desk);
                tokio::select! {
                    () = desk.changed.notified() => {}
                    over = desk.room.ended() => break over,
                    () = sleep(STAYS) => {
                        if desk.close_if_done() {
                            desk.room.leave().await;
                            break Over::Left;
                        }
                    }
                }
                continue;
            };
            if let Some(over) = self.play(&desk, number, chosen).await {
                break over;
            }
        };
        desk.close(match over {
            Over::Left => None,
            Over::SentOut => Some("Somebody sent the music out."),
            Over::NotAllowed => Some("The music may not play here any more."),
            Over::Replaced => Some("The music plays from another computer now."),
            Over::Empty => Some("Nobody was here, so the music stopped."),
        });
        self.show(&desk);
    }

    /// Plays one tune to its end. If the bot isn't in the room any more, why.
    async fn play(&self, desk: &Desk, number: u64, chosen: Chosen) -> Option<Over> {
        let title = chosen.tune.title();
        let mut skipped = desk.skipped.subscribe();
        self.show(desk);
        let opened = tokio::select! {
            () = skip_of(&mut skipped, number) => return None,
            over = desk.room.ended() => return Some(over),
            opened = open(&chosen.tune) => opened,
        };
        let (sound, length, mut news) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                tracing::warn!("{title}: {e:#}");
                desk.went_wrong(Some(format!("{title} can't be played.")));
                return None;
            }
        };
        if let Some(now) = &mut desk.table().now {
            now.2 = length;
        }
        let mut playing = desk.room.play(sound);
        desk.room.playing(&match chosen.tune.artist() {
            Some(artist) => format!("{title} – {artist}"),
            None => title.clone(),
        });
        let (mut is_skipped, mut show) = (false, true);
        // When what a station said was shown last, and when that's due again.
        let (mut said_at, mut said_due) = (None::<Instant>, None::<Instant>);
        loop {
            if std::mem::replace(&mut show, true) {
                self.show(desk);
            }
            let was = desk.room.state();
            tokio::select! {
                done = &mut playing => {
                    desk.went_wrong(news.and_then(|news| news.borrow().ended.clone()));
                    return match done {
                        Done::Over => Some(desk.room.ended().await),
                        _ => None,
                    };
                }
                () = desk.changed.notified() => {}
                () = skip_of(&mut skipped, number), if !is_skipped => {
                    is_skipped = true;
                    desk.room.stop();
                }
                () = sleep_until(said_due.unwrap_or_else(Instant::now)), if said_due.is_some() => {
                    (said_at, said_due) = (Some(Instant::now()), None);
                }
                said = said(&mut news) => {
                    if let Some(said) = &said {
                        desk.room.playing(&format!("{title}: {said}"));
                    }
                    desk.table().said = said;
                    let next = said_at.map_or_else(Instant::now, |at| at + SAID_EVERY);
                    said_due = Some(next);
                    show = false;
                }
                _ = desk.room.until(|state| state != was) => {}
            }
        }
    }

    /// Has the page and the card show how it is, in a moment.
    fn show(&self, desk: &Desk) {
        self.0.panel.changed_everywhere();
        desk.card_due.notify_one();
    }

    /// Changes the card each time it's due, until the desk is closed.
    async fn keep_card(self, desk: Arc<Desk>) {
        loop {
            desk.card_due.notified().await;
            let last = desk.table().closed;
            self.show_card(&desk).await;
            if last {
                return;
            }
            sleep(CARD_EVERY).await;
        }
    }

    /// Changes the card to how it is now, also if the server says that it's too soon.
    async fn show_card(&self, desk: &Desk) {
        for _ in 0..CARD_TRIES {
            let card = desk.table().card;
            let Some(card) = card else { return };
            let message = page::card(&desk.shown());
            let changed = self.0.client.edit(desk.room.channel(), card, message).await;
            let Err(e) = changed else { return };
            if e.is(ErrorCode::NotFound) {
                // Somebody deleted it: the next song brings a new one.
                desk.forget_card(card);
                return;
            }
            if !e.is(ErrorCode::RateLimited) {
                tracing::warn!("the card couldn't be changed: {e}");
                return;
            }
            sleep(CARD_EVERY).await;
        }
    }
}

impl Desk {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What went wrong with the song that's over, if anything did. Once the desk is closed it says
    /// why that is instead.
    fn went_wrong(&self, what: Option<String>) {
        let mut table = self.table();
        if !table.closed {
            table.trouble = what;
        }
    }

    /// Adds as many of `tunes` as there's a place for, and says how many. Nothing if it's closed.
    fn take(&self, tunes: &[Chosen]) -> Option<usize> {
        let mut table = self.table();
        if table.closed {
            return None;
        }
        let before = table.next.len();
        for tune in tunes {
            let theirs = table.next.iter().filter(|other| other.by == tune.by);
            if table.next.len() >= LONGEST_QUEUE || theirs.count() >= MOST_OF_ONE {
                break;
            }
            table.next.push_back(tune.clone());
        }
        self.changed.notify_one();
        Some(table.next.len() - before)
    }

    /// The next tune, with its number.
    fn begin_next(&self) -> Option<(u64, Chosen)> {
        let mut table = self.table();
        let next = table.next.pop_front();
        let next = next.map(|chosen| (self.numbers.fetch_add(1, Relaxed) + 1, chosen));
        table.now = next.clone().map(|(number, chosen)| (number, chosen, None));
        table.said = None;
        next
    }

    /// Whether nothing is left: then nothing is taken any more either.
    fn close_if_done(&self) -> bool {
        let mut table = self.table();
        table.closed = table.next.is_empty();
        table.closed
    }

    fn close(&self, why: Option<&str>) {
        let mut table = self.table();
        table.now = None;
        table.next.clear();
        // The first reason is the one: leaving is what comes of it.
        if !std::mem::replace(&mut table.closed, true) {
            table.trouble = why.map(str::to_owned);
        }
    }

    pub fn pause(&self) {
        self.room.pause();
        self.changed.notify_one();
    }

    pub fn resume(&self) {
        self.room.resume();
        self.changed.notify_one();
    }

    /// Ends what plays, or is opened to be played: the next one begins, also if this one was
    /// paused.
    pub fn skip(&self) {
        let number = self.table().now.as_ref().map(|now| now.0);
        if let Some(number) = number {
            self.skip_only(number);
        }
    }

    /// [`Self::skip`], if it's `number` that plays.
    pub fn skip_only(&self, number: u64) {
        let table = self.table();
        if table.now.as_ref().is_some_and(|now| now.0 == number) {
            self.skipped.send_replace(number);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.room.is_paused()
    }

    /// Whether a card shows how it is.
    pub fn has_card(&self) -> bool {
        self.table().card.is_some()
    }

    /// `card` shows how it is from now on, instead of the one that this gives back.
    pub fn shown_on(&self, card: MessageId) -> Option<MessageId> {
        let old = self.table().card.replace(card);
        self.card_due.notify_one();
        old
    }

    /// `card` isn't there any more.
    fn forget_card(&self, card: MessageId) {
        self.table().card.take_if(|shown| *shown == card);
    }

    /// How it is now.
    pub fn shown(&self) -> Shown {
        let table = self.table();
        let now = table.now.clone().map(|(number, chosen, length)| Now {
            number,
            chosen,
            said: table.said.clone(),
            length,
            position: self.room.position(),
            paused: self.room.is_paused(),
            listened: self.room.state() == State::In { listened: true },
        });
        Shown {
            now,
            next: table.next.iter().cloned().collect(),
            trouble: table.trouble.clone(),
        }
    }
}

type Opened = (PipeSource, Option<Duration>, Option<watch::Receiver<News>>);

async fn open(tune: &Tune) -> Result<Opened> {
    match tune {
        Tune::Song(song) => {
            let opened = sound::open(&song.path).await?;
            Ok((opened.sound, opened.length, None))
        }
        Tune::Station(station) => {
            let (sound, news) = radio::play(Arc::clone(station));
            Ok((sound, None, Some(news)))
        }
    }
}

/// Waits until the tune `number` is skipped.
async fn skip_of(skipped: &mut watch::Receiver<u64>, number: u64) {
    if skipped.wait_for(|last| *last >= number).await.is_err() {
        std::future::pending().await
    }
}

/// Waits for what a station says next. For good if it's no station, or it says no more.
async fn said(news: &mut Option<watch::Receiver<News>>) -> Option<String> {
    if let Some(news) = news
        && news.changed().await.is_ok()
    {
        return news.borrow_and_update().title.clone();
    }
    std::future::pending().await
}
