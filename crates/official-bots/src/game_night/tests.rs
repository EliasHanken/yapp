//! The desk against a server in memory, in made-up time: a whole quiz passes in a moment.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use yapp_bot::Message;
use yapp_bot::types::{ChannelId, ComponentDto, MessageId, UserId, WidgetNode};

use super::desk::{Desk, Kind, MOST_ON};
use super::game::Person;
use super::game::Press::{self, Again, Answer, Drop as Disc, Join};
use super::game::tests::person;
use super::questions::QUESTIONS;
use super::words;
use crate::kit::fake::{Fake, HOUR, MINUTE};

const SECOND: Duration = Duration::from_secs(1);

/// A bot running; dropped, it's gone as a killed process is.
struct Running {
    server: Fake,
    desk: Arc<Desk<Fake>>,
    keeper: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.keeper.abort();
    }
}

fn run(server: &Fake) -> Running {
    let desk = Arc::new(Desk::new(server.clone(), Arc::default()));
    Running {
        server: server.clone(),
        keeper: tokio::spawn(Arc::clone(&desk).keep()),
        desk,
    }
}

impl Running {
    /// `host` starts a game in `channel`; its message.
    async fn start(
        &self,
        kind: Kind,
        host: &Person,
        channel: ChannelId,
    ) -> Result<MessageId, &'static str> {
        let start = self.desk.start(kind, host.clone(), channel).await?;
        let message = MessageId::new();
        self.server.state().may_write(None).unwrap();
        start.posted(message);
        Ok(message)
    }

    async fn press(&self, on: MessageId, who: &Person, press: Press) -> Option<&'static str> {
        self.desk.press(on, who.clone(), press).await
    }

    /// Bo and Ada play `columns` in turn on `duel`, Bo first.
    async fn play(&self, duel: MessageId, bo: &Person, ada: &Person, columns: &[usize]) {
        for (turn, column) in columns.iter().copied().enumerate() {
            let who = [bo, ada][turn % 2];
            assert_eq!(self.press(duel, who, Disc { turn, column }).await, None);
            tokio::time::sleep(2 * SECOND).await;
        }
    }

    /// What the message says now.
    fn says(&self, message: MessageId) -> String {
        self.server.card(message).unwrap().body
    }

    /// The scores of `channel` as they'd be posted: each row's label and who it's about.
    async fn scores(&self, channel: ChannelId) -> Vec<(String, UserId)> {
        match self.desk.scores(UserId::new(), channel).await {
            Ok(message) => people(&message),
            Err(why) => {
                assert_eq!(why, words::NO_SCORES);
                Vec::new()
            }
        }
    }
}

fn people(message: &Message) -> Vec<(String, UserId)> {
    let cards = message.components.iter().filter_map(|c| match c {
        ComponentDto::Card(card) => Some(&card.content),
        _ => None,
    });
    cards
        .flatten()
        .filter_map(|n| match n {
            WidgetNode::People { label, ids } => Some((label.clone().unwrap(), ids[0])),
            _ => None,
        })
        .collect()
}

/// Bo, first, wins with these.
const WINS: &[usize] = &[0, 0, 1, 1, 2, 2, 3];

#[tokio::test(start_paused = true)]
async fn a_duel_from_the_question_to_the_scores() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (person("Ada"), person("Bo"), ChannelId::new());
    let duel = bot.start(Kind::Duel, &ada, here).await.unwrap();
    assert_eq!(bot.press(duel, &bo, Join).await, None);
    tokio::time::sleep(SECOND).await;
    bot.play(duel, &bo, &ada, WINS).await;
    assert!(
        bot.says(duel).contains("Bo wins in 7 moves."),
        "{}",
        bot.says(duel)
    );
    assert_eq!(
        bot.scores(here).await,
        [("1. 3 points, 1 win".to_owned(), bo.id)]
    );
    // One change a move, and nothing refused.
    let state = bot.server.state();
    assert_eq!((state.edits.len(), state.not_written), (8, 0));
}

#[tokio::test(start_paused = true)]
async fn of_two_taking_a_duel_at_once_one_plays_and_the_other_is_told() {
    let bot = run(&Fake::new());
    let duel = bot
        .start(Kind::Duel, &person("Ada"), ChannelId::new())
        .await;
    let duel = duel.unwrap();
    let (bo, cy) = (person("Bo"), person("Cy"));
    let both = tokio::join!(bot.press(duel, &bo, Join), bot.press(duel, &cy, Join));
    let mut both = [both.0, both.1];
    both.sort_unstable();
    assert_eq!(both, [None, Some(words::TAKEN)]);
}

/// Play the quiz on `quiz` to its end: everyone answers each question `after` it opened,
/// always at the same place.
async fn answer_all(bot: &Running, quiz: MessageId, round: u32, who: &[Person], after: Duration) {
    for question in 0..5 {
        let which = format!("Question {} of 5", question + 1);
        let open = || {
            let now = bot.server.card(quiz).unwrap();
            now.body.starts_with(&which) && !now.body.contains("It's **")
        };
        while !open() {
            tokio::time::sleep(SECOND / 10).await;
        }
        tokio::time::sleep(after).await;
        for (n, who) in who.iter().enumerate() {
            let press = Answer {
                round,
                question,
                place: n % 4,
            };
            assert_eq!(bot.press(quiz, who, press).await, None);
        }
    }
    tokio::time::sleep(12 * SECOND).await;
}

#[tokio::test(start_paused = true)]
async fn a_quiz_from_the_start_to_the_scores_and_another() {
    let bot = run(&Fake::new());
    let who: Vec<Person> = ["Ada", "Bo", "Cy", "Di"].map(person).to_vec();
    let here = ChannelId::new();
    let quiz = bot.start(Kind::Quiz, &who[0], here).await.unwrap();
    tokio::time::sleep(19 * SECOND).await;
    assert!(bot.server.card(quiz).is_none(), "people still join");
    tokio::time::sleep(2 * SECOND).await;
    answer_all(&bot, quiz, 1, &who, 2 * SECOND).await;
    assert!(bot.says(quiz).contains("points."), "{}", bot.says(quiz));
    // Four places, all taken each time: someone was right five times.
    let first = bot.scores(here).await;
    assert!(first[0].0.starts_with("1. 3 points, 1 win"), "{first:?}");

    assert_eq!(bot.press(quiz, &who[1], Again).await, None);
    tokio::time::sleep(3 * SECOND).await;
    assert!(bot.says(quiz).starts_with("Bo starts a quiz"));
    answer_all(&bot, quiz, 2, &who, SECOND).await;
    // None of the ten questions came twice.
    let state = bot.server.state();
    let mut asked: Vec<&str> = (QUESTIONS.iter().map(|q| q.ask))
        .filter(|ask| state.edits.iter().any(|(.., m)| m.body.contains(ask)))
        .collect();
    asked.dedup();
    assert_eq!((asked.len(), state.not_written), (10, 0));
}

/// Every change of a message while a question is open, seen by someone who knows them all.
#[tokio::test(start_paused = true)]
async fn nothing_people_can_see_gives_the_answer_away() {
    let bot = run(&Fake::new());
    let who: Vec<Person> = ["Ada", "Bo", "Cy", "Di"].map(person).to_vec();
    let quiz = bot
        .start(Kind::Quiz, &who[0], ChannelId::new())
        .await
        .unwrap();
    tokio::time::sleep(21 * SECOND).await;
    // Slowly, so that the message also says who answered and that time runs out.
    let slow = who[..3].to_vec();
    bot.press(quiz, &who[3], Join).await;
    answer_all(&bot, quiz, 1, &slow, 5 * SECOND).await;
    let state = bot.server.state();
    let mut open = 0;
    for (_, _, m) in &state.edits {
        let Some(q) = QUESTIONS.iter().find(|q| m.body.contains(q.ask)) else {
            continue;
        };
        if m.body.contains("It's **") {
            continue;
        }
        open += 1;
        let parts = serde_json::to_string(&m.components).unwrap();
        let (_, text) = m.body.split_once(": ").unwrap();
        assert_eq!(text, q.ask, "the question and nothing else");
        assert!(!parts.contains(q.why) && !parts.contains('✓') && !parts.contains("right"));
        // The right answer is a button like the others, and only that.
        assert_eq!(parts.matches("\"answer:").count(), 4);
    }
    assert!(open > 5, "more than each question once: {open}");
}

#[tokio::test(start_paused = true)]
async fn killed_in_the_middle_a_duel_goes_on_where_people_see_it() {
    let server = Fake::new();
    let bot = run(&server);
    let (ada, bo, here) = (person("Ada"), person("Bo"), ChannelId::new());
    let duel = bot.start(Kind::Duel, &ada, here).await.unwrap();
    bot.press(duel, &bo, Join).await;
    tokio::time::sleep(SECOND).await;
    bot.play(duel, &bo, &ada, &WINS[..6]).await;
    drop(bot);
    tokio::time::sleep(2 * MINUTE).await;
    let bot = run(&server);
    let turn = WINS.len() - 1;
    tokio::time::sleep(2 * MINUTE).await;
    // A whole new three minutes, since nobody could play meanwhile.
    let last = Disc { turn, column: 3 };
    assert_eq!(bot.press(duel, &bo, last).await, None);
    tokio::time::sleep(2 * SECOND).await;
    assert!(bot.says(duel).contains("Bo wins in 7 moves."));

    // Restarted again and again, it counts once.
    drop(bot);
    for _ in 0..3 {
        let bot = run(&server);
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(
            bot.scores(here).await,
            [("1. 3 points, 1 win".to_owned(), bo.id)]
        );
    }
}

impl Running {
    /// Wait until `message` says `what`.
    async fn comes_to_say(&self, message: MessageId, what: &str) {
        let said = async {
            while !(self.server.card(message)).is_some_and(|m| m.body.contains(what)) {
                tokio::time::sleep(SECOND / 100).await;
            }
        };
        tokio::time::timeout(MINUTE, said).await.unwrap();
    }

    /// A duel in `here` that Bo wins with one more move, which is this.
    async fn nearly_won(&self, here: ChannelId) -> (MessageId, Person, Press) {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let duel = self.start(Kind::Duel, &ada, here).await.unwrap();
        self.press(duel, &bo, Join).await;
        tokio::time::sleep(SECOND).await;
        let turn = WINS.len() - 1;
        self.play(duel, &bo, &ada, &WINS[..turn]).await;
        let column = WINS[turn];
        (duel, bo, Disc { turn, column })
    }
}

const WON: &str = "Bo wins in 7 moves.";

fn a_win(bo: &Person) -> Vec<(String, UserId)> {
    vec![("1. 3 points, 1 win".to_owned(), bo.id)]
}

/// Whoever asks for the scores as soon as they see who won finds it there.
#[tokio::test(start_paused = true)]
async fn once_a_duel_shows_who_won_it_has_counted() {
    let (bot, here) = (run(&Fake::new()), ChannelId::new());
    let (duel, bo, last) = bot.nearly_won(here).await;
    bot.server.state().slow = SECOND;
    bot.press(duel, &bo, last).await;
    bot.comes_to_say(duel, WON).await;
    bot.server.state().slow = Duration::ZERO;
    assert_eq!(bot.scores(here).await, a_win(&bo));
}

#[tokio::test(start_paused = true)]
async fn once_a_quiz_shows_who_won_it_has_counted() {
    let (bot, here) = (run(&Fake::new()), ChannelId::new());
    let who: Vec<Person> = ["Ada", "Bo", "Cy", "Di"].map(person).to_vec();
    let quiz = bot.start(Kind::Quiz, &who[0], here).await.unwrap();
    tokio::time::sleep(21 * SECOND).await;
    bot.server.state().slow = SECOND;
    tokio::join!(answer_all(&bot, quiz, 1, &who, SECOND), async {
        bot.comes_to_say(quiz, "points.").await;
        bot.server.state().slow = Duration::ZERO;
        assert_eq!(bot.scores(here).await[0].0, "1. 3 points, 1 win");
    });
}

/// Who won is no secret for as long as the scores can't be kept, and it counts later.
#[tokio::test(start_paused = true)]
async fn a_win_shows_though_the_scores_cant_be_kept_and_counts_once_they_can() {
    for broken in ["scores:", "channels"] {
        let (bot, here) = (run(&Fake::new()), ChannelId::new());
        let (duel, bo, last) = bot.nearly_won(here).await;
        bot.server.state().broken = Some(broken);
        bot.press(duel, &bo, last).await;
        tokio::time::sleep(2 * SECOND).await;
        assert!(bot.says(duel).contains(WON), "{}", bot.says(duel));
        tokio::time::sleep(MINUTE).await;
        bot.server.state().broken = None;
        tokio::time::sleep(10 * SECOND).await;
        assert_eq!(bot.scores(here).await, a_win(&bo));
    }
}

#[tokio::test(start_paused = true)]
async fn killed_before_the_win_shows_it_still_counts_once() {
    let (server, here) = (Fake::new(), ChannelId::new());
    let bot = run(&server);
    let (duel, bo, last) = bot.nearly_won(here).await;
    server.state().no_edits = true;
    // Twice at once, as an app that tries again may.
    tokio::join!(bot.press(duel, &bo, last), bot.press(duel, &bo, last));
    tokio::time::sleep(20 * SECOND).await;
    assert!(!bot.says(duel).contains(WON));
    assert_eq!(bot.scores(here).await, a_win(&bo), "counted already");
    drop(bot);
    server.state().no_edits = false;
    let bot = run(&server);
    bot.comes_to_say(duel, WON).await;
    tokio::time::sleep(MINUTE).await;
    assert_eq!(bot.scores(here).await, a_win(&bo));
}

#[tokio::test(start_paused = true)]
async fn while_the_server_is_away_nobody_loses_time() {
    let bot = run(&Fake::new());
    let who: Vec<Person> = ["Ada", "Bo"].map(person).to_vec();
    let quiz = bot
        .start(Kind::Quiz, &who[0], ChannelId::new())
        .await
        .unwrap();
    bot.press(quiz, &who[1], Join).await;
    tokio::time::sleep(19 * SECOND).await;
    bot.server.state().down = true;
    tokio::time::sleep(5 * MINUTE).await;
    bot.server.state().down = false;
    tokio::time::sleep(10 * SECOND).await;
    assert!(
        bot.says(quiz).starts_with("Question 1 of 5"),
        "{}",
        bot.says(quiz)
    );
    answer_all(&bot, quiz, 1, &who, SECOND).await;
    assert!(bot.says(quiz).contains("quiz") || bot.says(quiz).contains("first place"));
}

#[tokio::test(start_paused = true)]
async fn left_alone_every_game_ends_and_nothing_is_kept_of_it() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (person("Ada"), person("Bo"), ChannelId::new());
    let open = bot.start(Kind::Duel, &ada, here).await.unwrap();
    let left = bot.start(Kind::Duel, &bo, here).await.unwrap();
    bot.press(left, &ada, Join).await;
    let quiz = bot.start(Kind::Quiz, &ada, here).await.unwrap();
    tokio::time::sleep(HOUR).await;
    assert_eq!(bot.says(open), "Ada's duel is off: nobody played.");
    assert!(bot.says(left).contains("Called off, since it went quiet."));
    assert_eq!(bot.says(quiz), "The quiz is over: nobody was playing.");
    for message in [open, left, quiz] {
        assert!(!bot.desk.has(message));
        let last = bot.server.card(message).unwrap();
        let button = |c: &ComponentDto| matches!(c, ComponentDto::Button(_));
        assert!(!last.components.iter().any(button), "{last:?}");
        assert_eq!(
            bot.press(message, &person("Cy"), Join).await,
            Some(words::OVER)
        );
    }
    let state = bot.server.state();
    assert_eq!(state.kept.keys().collect::<Vec<_>>(), ["asked"]);
    assert!(state.posts.is_empty(), "it never posts by itself");
}

#[tokio::test(start_paused = true)]
async fn a_deleted_message_ends_its_game_and_makes_room() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (person("Ada"), person("Bo"), ChannelId::new());
    let duel = bot.start(Kind::Duel, &ada, here).await.unwrap();
    bot.server.state().deleted.insert(duel);
    bot.press(duel, &bo, Join).await;
    tokio::time::sleep(2 * SECOND).await;
    assert!(!bot.desk.has(duel));
    assert!(bot.server.state().kept.is_empty());
    assert!(bot.start(Kind::Duel, &ada, here).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn so_many_games_at_once_and_no_more() {
    let bot = run(&Fake::new());
    let (ada, here) = (person("Ada"), ChannelId::new());
    bot.start(Kind::Duel, &ada, here).await.unwrap();
    let elsewhere = bot.start(Kind::Duel, &ada, ChannelId::new()).await;
    assert_eq!(elsewhere, Err(words::ONE_EACH));
    bot.start(Kind::Duel, &person("Bo"), here).await.unwrap();
    let third = bot.start(Kind::Duel, &person("Cy"), here).await;
    assert_eq!(third, Err(words::TWO_DUELS_HERE));
    bot.start(Kind::Quiz, &ada, here).await.unwrap();
    let second = bot.start(Kind::Quiz, &person("Bo"), here).await;
    assert_eq!(second, Err(words::ONE_QUIZ_HERE));
    for _ in 3..MOST_ON {
        let started = bot.start(Kind::Duel, &person("Di"), ChannelId::new()).await;
        started.unwrap();
    }
    let more = bot.start(Kind::Duel, &person("Ed"), ChannelId::new()).await;
    assert_eq!(more, Err(words::BUSY));
    tokio::time::sleep(HOUR).await;
    assert!(bot.start(Kind::Duel, &ada, here).await.is_ok());
}

/// A rematch and another quiz are new games: they wait while the channel is full.
#[tokio::test(start_paused = true)]
async fn playing_again_keeps_to_the_limits_too() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (person("Ada"), person("Bo"), ChannelId::new());
    let duel = bot.start(Kind::Duel, &ada, here).await.unwrap();
    bot.press(duel, &bo, Join).await;
    tokio::time::sleep(SECOND).await;
    bot.play(duel, &bo, &ada, WINS).await;
    for name in ["Cy", "Di"] {
        bot.start(Kind::Duel, &person(name), here).await.unwrap();
    }
    assert_eq!(bot.press(duel, &bo, Again).await, None);
    let full = bot.press(duel, &ada, Again).await;
    assert_eq!(full, Some(words::TWO_DUELS_HERE));
}

#[tokio::test(start_paused = true)]
async fn scores_stay_in_their_own_channel() {
    let bot = run(&Fake::new());
    let (ada, bo) = (person("Ada"), person("Bo"));
    let (private, public) = (ChannelId::new(), ChannelId::new());
    let duel = bot.start(Kind::Duel, &ada, private).await.unwrap();
    bot.press(duel, &bo, Join).await;
    tokio::time::sleep(SECOND).await;
    bot.play(duel, &bo, &ada, WINS).await;
    assert!(bot.scores(public).await.is_empty());
    assert_eq!(bot.scores(private).await.len(), 1);
    // Someone who lost the channel isn't named there any more.
    bot.server.state().gone.insert(bo.id);
    tokio::time::sleep(MINUTE).await;
    assert!(bot.scores(private).await.is_empty());
}

/// Six people at a quiz and four more at two duels, all as fast as they can: the bot stays
/// within what the server lets it do, and every game gets to its end.
#[tokio::test(start_paused = true)]
async fn a_busy_evening_stays_within_the_limits() {
    let bot = Arc::new(run(&Fake::new()));
    let here = ChannelId::new();
    let crowd: Vec<Person> = (0..6).map(|n| person(&format!("p{n}"))).collect();
    let mut duels = Vec::new();
    for _ in 0..2 {
        let (ada, bo) = (person("Ada"), person("Bo"));
        let duel = bot.start(Kind::Duel, &ada, here).await.unwrap();
        bot.press(duel, &bo, Join).await;
        let bot = Arc::clone(&bot);
        duels.push(tokio::spawn(async move {
            // Up and down the columns, a move every two seconds: no fours for a while.
            for (turn, column) in [0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1].into_iter().enumerate() {
                let who = [&bo, &ada][turn % 2];
                bot.press(duel, who, Disc { turn, column }).await;
                tokio::time::sleep(2 * SECOND).await;
            }
            tokio::time::sleep(MINUTE).await;
            assert!(
                bot.says(duel).contains("Ada played 2."),
                "{}",
                bot.says(duel)
            );
        }));
    }
    let quiz = bot.start(Kind::Quiz, &crowd[0], here).await.unwrap();
    for who in &crowd {
        bot.press(quiz, who, Join).await;
    }
    tokio::time::sleep(21 * SECOND).await;
    answer_all(&bot, quiz, 1, &crowd, 3 * SECOND).await;
    for duel in duels {
        duel.await.unwrap();
    }
    let says = bot.says(quiz);
    assert!(says.ends_with("points."), "{says}");
    let state = bot.server.state();
    assert_eq!((state.not_written, state.not_stored), (0, 0));
}
