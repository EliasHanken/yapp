//! The desk against a server in memory, in made-up time: hours pass in a moment.
#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use yapp_bot::types::{ChannelId, ClientMessageId, ComponentDto, ErrorCode, MessageId, UserId};
use yapp_bot::{Error, Message, Result};
use yapp_domain::mentioned_names;

use super::desk::{Desk, MOST, MOST_OF_ONE};
use super::game::{AHEAD, Answer, Game, MAX_IN, Person, Phase};
use super::server::Server;
use super::words;

const NOW: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

/// The server: what's stored, posted and shown outlives a desk.
#[derive(Clone)]
struct Fake {
    began: Instant,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    kept: HashMap<String, serde_json::Value>,
    posts: Vec<(ClientMessageId, String)>,
    /// Every change of a card, and when.
    edits: Vec<(Instant, MessageId, Message)>,
    /// People who can't read the channel any more, and cards that are deleted.
    gone: HashSet<UserId>,
    deleted: HashSet<MessageId>,
    /// Nothing answers.
    down: bool,
    /// Storage doesn't take anything.
    full: bool,
    /// The next post arrives, but the answer to it is lost.
    lose_answer: bool,
    /// When the bot stored something, and wrote something: limited as the server does.
    stored: VecDeque<Instant>,
    /// How often it was over the limit of storage.
    not_stored: usize,
    writes: VecDeque<Instant>,
    /// The last write in each channel that wasn't an answer.
    last_in: HashMap<ChannelId, Instant>,
}

impl State {
    /// 60 changes of storage a minute.
    fn may_store(&mut self) -> Result<()> {
        if let Err(e) = room(&mut self.stored, 60, MINUTE) {
            self.not_stored += 1;
            return Err(e);
        }
        self.stored.push_back(Instant::now());
        Ok(())
    }

    /// 30 writes a minute and 5,000 a day; and in one `channel`, unless it's an answer to
    /// someone, one a second.
    fn may_write(&mut self, channel: Option<ChannelId>) -> Result<()> {
        room(&mut self.writes, 5000, 24 * HOUR)?;
        room(&mut self.writes, 30, MINUTE)?;
        let now = Instant::now();
        if let Some(channel) = channel {
            let last = self.last_in.get(&channel);
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                return Err(too_many(Duration::from_secs(1)));
            }
            self.last_in.insert(channel, now);
        }
        self.writes.push_back(now);
        Ok(())
    }
}

/// Whether fewer than `most` of `uses` are in the last `window`.
fn room(uses: &mut VecDeque<Instant>, most: usize, window: Duration) -> Result<()> {
    uses.retain(|at| at.elapsed() < 24 * HOUR);
    match uses.iter().rev().nth(most - 1) {
        Some(at) if at.elapsed() < window => Err(too_many(window - at.elapsed())),
        _ => Ok(()),
    }
}

fn too_many(retry_after: Duration) -> Error {
    Error::Api {
        status: 429,
        code: ErrorCode::RateLimited,
        message: "too many".into(),
        retry_after: Some(Duration::from_secs(retry_after.as_secs() + 1)),
    }
}

impl Fake {
    fn new() -> Fake {
        Fake {
            began: Instant::now(),
            state: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// A request on its way: others get their turn.
    async fn travel(&self) -> Result<()> {
        tokio::time::sleep(Duration::from_millis(5)).await;
        match self.state().down {
            true => Err(Error::Network("nobody there".into())),
            false => Ok(()),
        }
    }

    fn posts(&self) -> Vec<String> {
        self.state().posts.iter().map(|(_, p)| p.clone()).collect()
    }

    /// What `card` says now, if it ever changed.
    fn card(&self, card: MessageId) -> Option<Message> {
        let state = self.state();
        let of = state.edits.iter().rev().find(|(_, m, _)| *m == card);
        of.map(|(_, _, new)| new.clone())
    }
}

fn refused(status: u16, code: ErrorCode) -> Error {
    Error::Api {
        status,
        code,
        message: "no".into(),
        retry_after: None,
    }
}

impl Server for Fake {
    fn now(&self) -> OffsetDateTime {
        NOW + self.began.elapsed()
    }

    async fn stored<T: DeserializeOwned + Send>(&self, key: &str) -> Result<Option<T>> {
        self.travel().await?;
        let kept = self.state().kept.get(key).cloned();
        Ok(kept.map(|v| serde_json::from_value(v).unwrap()))
    }

    async fn store<T: Serialize + Sync>(&self, key: &str, value: &T) -> Result<()> {
        self.travel().await?;
        if self.state().full {
            return Err(refused(429, ErrorCode::RateLimited));
        }
        self.state().may_store()?;
        let value = serde_json::to_value(value).unwrap();
        assert!(value.to_string().len() <= 16 * 1024, "too large to keep");
        self.state().kept.insert(key.to_owned(), value);
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<()> {
        self.travel().await?;
        self.state().may_store()?;
        self.state().kept.remove(key);
        Ok(())
    }

    async fn readers(&self, _: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        self.travel().await?;
        assert!(people.len() <= 100);
        let state = self.state();
        let there = people.iter().filter(|p| !state.gone.contains(p));
        Ok(there.copied().collect())
    }

    async fn edit(&self, channel: ChannelId, message: MessageId, new: Message) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
        if state.deleted.contains(&message) {
            return Err(refused(404, ErrorCode::NotFound));
        }
        state.may_write(Some(channel))?;
        state.edits.push((Instant::now(), message, new));
        Ok(())
    }

    async fn post_once(
        &self,
        channel: ChannelId,
        id: ClientMessageId,
        message: Message,
    ) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
        state.may_write(Some(channel))?;
        if state.posts.iter().all(|(known, _)| *known != id) {
            state.posts.push((id, message.body));
        }
        match std::mem::take(&mut state.lose_answer) {
            true => Err(Error::Network("cut off".into())),
            false => Ok(()),
        }
    }
}

/// A bot running; dropped, it's gone as a killed process is.
struct Running {
    desk: Arc<Desk<Fake>>,
    keeper: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.keeper.abort();
    }
}

fn start(server: &Fake) -> Running {
    let desk = Arc::new(Desk::new(server.clone()));
    Running {
        keeper: tokio::spawn(Arc::clone(&desk).keep()),
        desk,
    }
}

fn person(name: &str) -> Person {
    Person {
        id: UserId::new(),
        username: name.into(),
    }
}

impl Running {
    /// `asker` asks, for `needed` people `ahead` from now; its card.
    async fn ask(&self, asker: &Person, ahead: Option<Duration>, needed: u32) -> MessageId {
        let now = self.desk.server.now();
        let at = ahead.map(|ahead| now + ahead);
        let game = Game::new("Valorant".into(), at, needed, asker.clone(), now);
        let room = self.desk.room(asker.id).await.unwrap();
        let (card, shown) = (MessageId::new(), words::message(&game, now));
        room.take(ChannelId::new(), card, game, shown).await;
        card
    }

    async fn is_in(&self, card: MessageId, who: &Person) -> Option<&'static str> {
        self.desk.answer(card, who.clone(), Answer::In).await
    }
}

/// Let what's under way happen.
async fn settle() {
    tokio::time::sleep(Duration::from_secs(4)).await;
}

#[tokio::test(start_paused = true)]
async fn two_at_once_for_the_last_place_one_gets_it_and_the_other_is_told() {
    let server = Fake::new();
    let bot = start(&server);
    let card = bot.ask(&person("ada"), None, 50).await;
    for n in 1..MAX_IN - 1 {
        let who = person(&format!("p{n}"));
        assert_eq!(bot.is_in(card, &who).await, None);
    }
    let (bo, cy) = (person("bo"), person("cy"));
    let both = tokio::join!(bot.is_in(card, &bo), bot.is_in(card, &cy));
    let mut both = [both.0, both.1];
    both.sort_unstable();
    assert_eq!(both, [None, Some(words::FULL)]);
    settle().await;
    assert_eq!(server.posts().len(), 1);
    assert_eq!(mentioned_names(&server.posts()[0]).len(), MAX_IN);
}

#[tokio::test(start_paused = true)]
async fn many_at_once_make_one_message_and_nobody_else_is_mentioned() {
    let server = Fake::new();
    let bot = start(&server);
    let card = bot.ask(&person("ada"), Some(3 * HOUR), 5).await;
    bot.desk.answer(card, person("di"), Answer::Maybe).await;
    let presses: Vec<_> = (0..9)
        .map(|n| {
            let (desk, who) = (Arc::clone(&bot.desk), person(&format!("p{n}")));
            tokio::spawn(async move { desk.answer(card, who, Answer::In).await })
        })
        .collect();
    for press in presses {
        assert_eq!(press.await.unwrap(), None);
    }
    settle().await;
    let posts = server.posts();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(posts[0].starts_with("It's on: Valorant, in 3 hours."));
    let named = mentioned_names(&posts[0]);
    assert!(named.len() >= 5 && !named.contains(&"di".to_owned()));

    // Ten minutes before, once more, and that's all there ever is.
    tokio::time::sleep(3 * HOUR - 11 * MINUTE).await;
    assert_eq!(server.posts().len(), 1);
    tokio::time::sleep(6 * HOUR).await;
    let posts = server.posts();
    assert_eq!(posts.len(), 2, "{posts:?}");
    assert!(
        posts[1].starts_with("Valorant starts in 10 minutes."),
        "{}",
        posts[1]
    );
    assert_eq!(mentioned_names(&posts[1]).len(), 10);
}

#[tokio::test(start_paused = true)]
async fn an_answer_is_kept_before_its_acknowledged_and_a_restart_forgets_nothing() {
    let server = Fake::new();
    let bot = start(&server);
    let (bo, cy) = (person("bo"), person("cy"));
    let card = bot.ask(&person("ada"), Some(3 * HOUR), 3).await;
    bot.is_in(card, &bo).await;
    // Killed the moment the button stopped spinning.
    drop(bot);
    let bot = start(&server);
    assert_eq!(bot.is_in(card, &cy).await, None);
    settle().await;
    assert_eq!(bot.desk.phase(card), Some(Phase::On));
    let posts = server.posts();
    assert_eq!(mentioned_names(&posts[0]), ["ada", "bo", "cy"]);
    let shown = server.card(card).unwrap();
    assert!(shown.body.starts_with("It's on"), "{}", shown.body);

    // Restarted any number of times, nobody hears it twice.
    drop(bot);
    for _ in 0..5 {
        let bot = start(&server);
        settle().await;
        drop(bot);
    }
    assert_eq!(server.posts().len(), 1);
    // Away over the ten minutes before, it reminds them when it's back.
    tokio::time::sleep(3 * HOUR - 5 * MINUTE).await;
    let bot = start(&server);
    settle().await;
    drop(bot);
    let bot = start(&server);
    settle().await;
    assert_eq!(server.posts().len(), 2, "{:?}", server.posts());
    // Away until it was over: the card closes, and nobody is pinged about the past.
    drop(bot);
    tokio::time::sleep(5 * HOUR).await;
    let bot = start(&server);
    settle().await;
    assert_eq!(server.posts().len(), 2);
    assert_eq!(bot.desk.phase(card), None);
    let shown = server.card(card).unwrap();
    assert!(shown.body.starts_with("Valorant is over"), "{}", shown.body);
}

#[tokio::test(start_paused = true)]
async fn a_message_whose_answer_was_lost_isnt_sent_twice() {
    let server = Fake::new();
    let bot = start(&server);
    server.state().lose_answer = true;
    let card = bot.ask(&person("ada"), None, 2).await;
    bot.is_in(card, &person("bo")).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(server.posts().len(), 1);
    // Gone before it could try again; the next one tries, under the same id.
    drop(bot);
    let _bot = start(&server);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(server.posts().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn whoever_left_is_taken_off_and_never_mentioned() {
    let server = Fake::new();
    let bot = start(&server);
    let (bo, cy) = (person("bo"), person("cy"));
    let card = bot.ask(&person("ada"), Some(3 * HOUR), 3).await;
    bot.is_in(card, &bo).await;
    server.state().gone.insert(bo.id);
    // The third says yes, but Bo is gone: it isn't on.
    bot.is_in(card, &cy).await;
    settle().await;
    assert!(server.posts().is_empty(), "{:?}", server.posts());
    assert_eq!(bot.desk.phase(card), Some(Phase::Asking));

    // On its own the card finds out within minutes.
    server.state().gone.insert(cy.id);
    tokio::time::sleep(3 * MINUTE).await;
    let shown = server.card(card).unwrap();
    assert!(shown.body.contains("1 of 3 in"), "{}", shown.body);
}

#[tokio::test(start_paused = true)]
async fn deleting_the_card_ends_the_game_without_a_word() {
    let server = Fake::new();
    let bot = start(&server);
    let ada = person("ada");
    let card = bot.ask(&ada, Some(HOUR), 2).await;
    settle().await;
    server.state().deleted.insert(card);
    bot.is_in(card, &person("bo")).await;
    settle().await;
    assert!(server.posts().is_empty());
    assert_eq!(bot.desk.phase(card), None);
    assert_eq!(server.state().kept.keys().collect::<Vec<_>>(), ["games"]);
    assert_eq!(bot.is_in(card, &person("cy")).await, Some(words::OVER));
}

#[tokio::test(start_paused = true)]
async fn only_the_asker_cancels_and_whoever_presses_on_is_told_once() {
    let server = Fake::new();
    let bot = start(&server);
    let (ada, bo) = (person("ada"), person("bo"));
    let card = bot.ask(&ada, Some(3 * HOUR), 2).await;
    assert_eq!(bot.desk.cancel(card, bo.id).await, Some(words::NOT_YOURS));
    assert_eq!(
        bot.desk.cancel(card, bo.id).await,
        None,
        "told a moment ago"
    );
    bot.is_in(card, &bo).await;
    settle().await;
    assert_eq!(bot.desk.cancel(card, ada.id).await, None);
    settle().await;
    let posts = server.posts();
    assert_eq!(posts[1..], ["Valorant is cancelled.\n@bo"]);
    let shown = server.card(card).unwrap();
    assert_eq!(
        shown.body.split(" · ").next(),
        Some("Valorant is cancelled")
    );
    let buttons = |c: &ComponentDto| matches!(c, ComponentDto::Button(_));
    assert!(!shown.components.iter().any(buttons));
    // Nothing is kept of it, and the ten minutes before pass in silence.
    assert_eq!(server.state().kept["games"], serde_json::json!([]));
    tokio::time::sleep(6 * HOUR).await;
    assert_eq!(server.posts().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_busy_card_changes_every_three_seconds_and_ends_up_right() {
    let server = Fake::new();
    let bot = start(&server);
    // The busy one comes first in every round.
    let one = bot.ask(&person("ada"), None, 50).await;
    let two = bot.ask(&person("eve"), None, 50).await;
    let (card, quiet) = (one.min(two), one.max(two));
    for n in 0..40 {
        bot.is_in(card, &person(&format!("p{n}"))).await;
        if n == 20 {
            bot.is_in(quiet, &person("fay")).await;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    tokio::time::sleep(10 * Duration::from_secs(1)).await;
    let state = server.state();
    let times: Vec<Instant> = state.edits.iter().map(|(at, ..)| *at).collect();
    assert!(times.len() < 9, "{} changes", times.len());
    let apart = times.windows(2).map(|w| w[1] - w[0]).min().unwrap();
    assert!(apart >= Duration::from_millis(2900), "{apart:?}");
    let last = |card| state.edits.iter().rposition(|(_, m, _)| *m == card);
    assert!(
        last(quiet) < last(card),
        "the quiet one had its turn meanwhile"
    );
    drop(state);
    assert!(server.card(card).unwrap().body.contains("41 of 50"));
    assert!(server.card(quiet).unwrap().body.contains("2 of 50"));
}

#[tokio::test(start_paused = true)]
async fn when_the_server_takes_nothing_answers_still_count_and_are_kept_later() {
    let server = Fake::new();
    let bot = start(&server);
    let card = bot.ask(&person("ada"), Some(HOUR), 3).await;
    settle().await;
    server.state().full = true;
    assert_eq!(bot.is_in(card, &person("bo")).await, None);
    // One asked just then is on the list later, or a restart would lose it.
    let late = bot.ask(&person("di"), Some(HOUR), 3).await;
    server.state().full = false;
    tokio::time::sleep(MINUTE).await;
    drop(bot);
    let bot = start(&server);
    // And a server that's away for a while is waited for.
    server.state().down = true;
    assert_eq!(bot.is_in(card, &person("cy")).await, Some(words::STARTING));
    server.state().down = false;
    tokio::time::sleep(MINUTE).await;
    assert_eq!(bot.is_in(card, &person("cy")).await, None);
    assert_eq!(bot.is_in(late, &person("ed")).await, None);
    settle().await;
    assert_eq!(mentioned_names(&server.posts()[0]), ["ada", "bo", "cy"]);
}

#[tokio::test(start_paused = true)]
async fn three_a_person_and_twenty_in_all_until_one_is_over() {
    let server = Fake::new();
    let bot = start(&server);
    let ada = person("ada");
    let first = bot.ask(&ada, None, 2).await;
    for _ in 1..MOST_OF_ONE {
        bot.ask(&ada, None, 2).await;
    }
    let why = bot.desk.room(ada.id).await.err().unwrap();
    assert!(why.contains("3 open"), "{why}");
    bot.desk.cancel(first, ada.id).await;
    assert!(bot.desk.room(ada.id).await.is_ok());

    for n in MOST_OF_ONE - 1..MOST {
        bot.ask(&person(&format!("p{n}")), None, 2).await;
    }
    let why = bot.desk.room(UserId::new()).await.err().unwrap();
    assert!(why.contains("20 open"), "{why}");
    tokio::time::sleep(3 * HOUR).await;
    assert!(bot.desk.room(UserId::new()).await.is_ok());
    assert_eq!(server.state().kept.len(), 1, "only the empty list");
    assert!(server.posts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_card_deleted_after_its_on_reminds_nobody() {
    let server = Fake::new();
    let bot = start(&server);
    let card = bot.ask(&person("ada"), Some(3 * HOUR), 2).await;
    bot.is_in(card, &person("bo")).await;
    settle().await;
    assert_eq!(server.posts().len(), 1);
    server.state().deleted.insert(card);
    tokio::time::sleep(4 * HOUR).await;
    assert_eq!(server.posts().len(), 1, "{:?}", server.posts());
    assert_eq!(bot.desk.phase(card), None);
}

#[tokio::test(start_paused = true)]
async fn a_card_found_deleted_as_it_changes_ends_the_game() {
    let server = Fake::new();
    let bot = start(&server);
    // Not enough for a message: only the card changes.
    let card = bot.ask(&person("ada"), Some(3 * HOUR), 5).await;
    server.state().deleted.insert(card);
    bot.is_in(card, &person("bo")).await;
    settle().await;
    assert_eq!(bot.desk.phase(card), None);
    assert_eq!(server.state().kept["games"], serde_json::json!([]));
    assert_eq!(server.state().kept.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelled_before_its_on_went_out_nobody_hears_of_it() {
    // At every moment of the second or two it takes to say it.
    for after in (0..2500).step_by(5) {
        let server = Fake::new();
        let bot = start(&server);
        let ada = person("ada");
        let card = bot.ask(&ada, Some(3 * HOUR), 2).await;
        settle().await;
        bot.is_in(card, &person("bo")).await;
        tokio::time::sleep(Duration::from_millis(after)).await;
        let already = server.posts().len();
        assert_eq!(bot.desk.cancel(card, ada.id).await, None);
        tokio::time::sleep(MINUTE).await;
        let posts = server.posts();
        // The one on its way as Cancel was pressed can't be held back: it's put right.
        match posts.len() {
            0 => assert_eq!(already, 0),
            2 => assert_eq!(posts[1], "Valorant is cancelled.\n@bo", "{after}"),
            _ => panic!("{after} ms: {posts:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancelled_while_its_unknown_whether_people_heard_theyre_told_only_that() {
    let server = Fake::new();
    let bot = start(&server);
    let ada = person("ada");
    let card = bot.ask(&ada, Some(3 * HOUR), 2).await;
    settle().await;
    server.state().lose_answer = true;
    bot.is_in(card, &person("bo")).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(server.posts().len(), 1);
    bot.desk.cancel(card, ada.id).await;
    tokio::time::sleep(MINUTE).await;
    assert_eq!(server.posts()[1..], ["Valorant is cancelled.\n@bo"]);
}

#[tokio::test(start_paused = true)]
async fn one_person_pressing_on_for_hours_keeps_nobody_from_hearing() {
    let server = Fake::new();
    let bot = start(&server);
    let busy = bot.ask(&person("eve"), Some(20 * HOUR), 50).await;
    let card = bot.ask(&person("ada"), Some(HOUR), 2).await;
    bot.is_in(card, &person("bo")).await;
    settle().await;
    assert_eq!(server.posts().len(), 1);
    let mallory = person("mallory");
    let began = Instant::now();
    let mut heard = None;
    // As fast as the server lets one person press.
    for n in 0.. {
        if began.elapsed() >= 2 * HOUR {
            break;
        }
        let answer = [Answer::In, Answer::Cant][n % 2];
        let (desk, who) = (Arc::clone(&bot.desk), mallory.clone());
        tokio::spawn(async move { desk.answer(busy, who, answer).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        if heard.is_none() && server.posts().len() > 1 {
            heard = Some(began.elapsed());
        }
    }
    // Due after 50 minutes.
    assert!(heard.is_some_and(|h| h < 51 * MINUTE), "{heard:?}");
}

#[tokio::test(start_paused = true)]
async fn asking_at_once_keeps_to_the_limit() {
    let server = Fake::new();
    let bot = start(&server);
    let ada = person("ada");
    let one = || async {
        let now = bot.desk.server.now();
        let game = Game::new("Valorant".into(), None, 2, ada.clone(), now);
        let Ok(room) = bot.desk.room(ada.id).await else {
            return 0;
        };
        // The card is on its way.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let shown = words::message(&game, now);
        room.take(ChannelId::new(), MessageId::new(), game, shown)
            .await;
        1
    };
    let (a, b, c, d, e) = tokio::join!(one(), one(), one(), one(), one());
    assert_eq!(a + b + c + d + e, MOST_OF_ONE);
}

#[tokio::test(start_paused = true)]
async fn wrong_commands_for_hours_keep_nobody_from_hearing() {
    let server = Fake::new();
    let bot = start(&server);
    let card = bot.ask(&person("ada"), Some(5 * HOUR), 2).await;
    bot.is_in(card, &person("bo")).await;
    settle().await;
    let crowd: Vec<Person> = (0..5).map(|n| person(&format!("p{n}"))).collect();
    let began = Instant::now();
    let mut told = 0;
    while began.elapsed() < 5 * HOUR {
        for who in &crowd {
            // Told privately, which the server counts as a write.
            if bot.desk.tell(who.id, words::NAMELESS).is_some() {
                server.state().may_write(None).unwrap();
                told += 1;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        if began.elapsed() > 4 * HOUR + 51 * MINUTE {
            assert_eq!(server.posts().len(), 2, "reminded within a minute");
        }
    }
    assert!((200..400).contains(&told), "{told}");
}

#[tokio::test(start_paused = true)]
async fn changing_ones_mind_again_and_again_is_put_off_and_cancelling_never() {
    let server = Fake::new();
    let bot = start(&server);
    let (ada, bo) = (person("ada"), person("bo"));
    let card = bot.ask(&ada, None, 5).await;
    let mut said = Vec::new();
    for n in 0..10 {
        let answer = [Answer::Maybe, Answer::In][n % 2];
        said.push(bot.desk.answer(card, ada.clone(), answer).await);
    }
    assert_eq!(said[..6], [None; 6]);
    assert_eq!(
        said[6..],
        [Some(words::TOO_OFTEN), None, None, None],
        "told once"
    );
    // It's only them, and only for a moment.
    assert_eq!(bot.is_in(card, &bo).await, None);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(bot.desk.answer(card, ada.clone(), Answer::Cant).await, None);
    settle().await;
    let shown = server.card(card).unwrap();
    assert!(shown.body.contains("1 of 5 in"), "{}", shown.body);
    assert_eq!(bot.desk.cancel(card, ada.id).await, None);
    settle().await;
    assert_eq!(bot.desk.phase(card), None);
}

#[tokio::test(start_paused = true)]
async fn asking_and_cancelling_over_and_over_is_put_off() {
    let server = Fake::new();
    let bot = start(&server);
    let ada = person("ada");
    for _ in 0..5 {
        let card = bot.ask(&ada, None, 2).await;
        assert_eq!(bot.desk.cancel(card, ada.id).await, None);
    }
    let why = bot.desk.room(ada.id).await.err();
    assert_eq!(why.as_deref(), Some(words::ASKED_A_LOT));
    assert!(bot.desk.room(UserId::new()).await.is_ok());
    tokio::time::sleep(10 * MINUTE).await;
    assert!(bot.desk.room(ada.id).await.is_ok());
}

#[test]
fn a_game_is_at_most_two_weeks_ahead() {
    let asked = |when| super::asked("Valorant", when, Some(5.0), person("ada"), NOW);
    assert!(asked(None).is_ok());
    assert_eq!(asked(Some(NOW + AHEAD)).unwrap().at, Some(NOW + AHEAD));
    let second = Duration::from_secs(1);
    assert_eq!(
        asked(Some(NOW + AHEAD + second)),
        Err(words::TOO_FAR.into())
    );
}

#[tokio::test(start_paused = true)]
async fn a_crowd_pressing_on_for_hours_keeps_nobody_from_hearing() {
    let server = Fake::new();
    let bot = start(&server);
    let mut busy = Vec::new();
    for _ in 0..3 {
        busy.push(bot.ask(&person("eve"), Some(20 * HOUR), 50).await);
    }
    let card = bot.ask(&person("ada"), Some(6 * HOUR), 2).await;
    bot.is_in(card, &person("bo")).await;
    settle().await;
    let crowd: Vec<Person> = (0..15).map(|n| person(&format!("p{n}"))).collect();
    let began = Instant::now();
    let mut round = 0;
    while server.posts().len() < 2 {
        assert!(began.elapsed() < 5 * HOUR + 52 * MINUTE, "not reminded");
        for (n, who) in crowd.iter().enumerate() {
            let answer = [Answer::In, Answer::Cant][(round / 3) % 2];
            let (desk, who, on) = (Arc::clone(&bot.desk), who.clone(), busy[(n + round) % 3]);
            tokio::spawn(async move { desk.answer(on, who, answer).await });
            // Never two at the same moment, which would be stored as one.
            tokio::time::sleep(Duration::from_secs(10) / 15).await;
        }
        round += 1;
    }
    assert!(server.posts()[1].starts_with("Valorant starts in 10 minutes"));
    assert_eq!(
        server.state().not_stored,
        0,
        "room was left for the messages"
    );
}
