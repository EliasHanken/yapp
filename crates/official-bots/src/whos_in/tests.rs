//! The desk against a server in memory, in made-up time: hours pass in a moment.
#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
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
use super::game::{Answer, Game, MAX_IN, Person, Phase};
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
        let value = serde_json::to_value(value).unwrap();
        assert!(value.to_string().len() <= 16 * 1024, "too large to keep");
        self.state().kept.insert(key.to_owned(), value);
        Ok(())
    }

    async fn forget(&self, key: &str) -> Result<()> {
        self.travel().await?;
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

    async fn edit(&self, _: ChannelId, message: MessageId, new: Message) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
        if state.deleted.contains(&message) {
            return Err(refused(404, ErrorCode::NotFound));
        }
        state.edits.push((Instant::now(), message, new));
        Ok(())
    }

    async fn post_once(&self, _: ChannelId, id: ClientMessageId, message: Message) -> Result<()> {
        self.travel().await?;
        let mut state = self.state();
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
    tokio::time::sleep(Duration::from_millis(500)).await;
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
