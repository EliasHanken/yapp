//! `/daily` against a server in memory, in made-up time.
#![allow(clippy::unwrap_used)]

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use time::macros::date;
use tokio::task::JoinHandle;
use yapp_bot::Message;
use yapp_bot::types::{ChannelId, ComponentDto, MessageId, UserId, WidgetNode};

use super::super::panel::News;
use super::super::share::Shares;
use super::super::words;
use super::{Daily, Taken};
use crate::kit::fake::{Fake, HOUR, MINUTE};
use crate::kit::server::Server;

const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_secs(24 * 3600);

/// A bot running; dropped, it's gone as a killed process is.
struct Running {
    server: Fake,
    shares: Arc<Shares>,
    daily: Arc<Daily<Fake>>,
    keeper: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.keeper.abort();
    }
}

fn run(server: &Fake) -> Running {
    let shares = Arc::new(Shares::default());
    let daily = Arc::new(Daily::new(
        server.clone(),
        Arc::clone(&shares),
        News::channel().0,
    ));
    Running {
        server: server.clone(),
        shares,
        keeper: tokio::spawn(Arc::clone(&daily).keep()),
        daily,
    }
}

/// What the channel saw of a result.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    New(MessageId, Message),
    OnCard,
}

impl Seen {
    fn posted(self) -> (MessageId, Message) {
        match self {
            Seen::New(id, message) => (id, message),
            Seen::OnCard => panic!("on a card that's there"),
        }
    }
}

impl Running {
    /// `who` uses `/daily` with `text`.
    async fn paste(
        &self,
        who: UserId,
        channel: ChannelId,
        text: &str,
    ) -> Result<Seen, Cow<'static, str>> {
        match self.daily.paste(who, channel, text).await? {
            Taken::OnCard => Ok(Seen::OnCard),
            Taken::Post(post) => {
                // On its way to the channel.
                tokio::time::sleep(Duration::from_millis(20)).await;
                let (id, message) = (MessageId::new(), post.message.clone());
                self.server.state().may_write(None).unwrap();
                post.posted(id).await;
                Ok(Seen::New(id, message))
            }
        }
    }

    async fn standings(&self, channel: ChannelId) -> Result<Message, &'static str> {
        self.daily.standings(UserId::new(), channel).await
    }
}

/// What a card says: its headings, and its groups of people.
fn lines(message: &Message) -> Vec<(String, Vec<UserId>)> {
    let cards = message.components.iter().filter_map(|c| match c {
        ComponentDto::Card(card) => Some(&card.content),
        _ => None,
    });
    let nodes = cards.flatten().filter_map(|n| match n {
        WidgetNode::Heading { text } => Some((text.clone(), Vec::new())),
        WidgetNode::People { label, ids } => Some((label.clone().unwrap(), ids.clone())),
        _ => None,
    });
    nodes.collect()
}

fn line(says: &str, who: &[UserId]) -> (String, Vec<UserId>) {
    (says.to_owned(), who.to_vec())
}

const SQUARES: &str = "\n\n⬛🟨⬛⬛🟩\n🟩🟩🟩🟩🟩";

#[tokio::test(start_paused = true)]
async fn a_puzzle_has_one_card_that_each_result_changes() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let first = bot
        .paste(ada, here, &format!("Somegame 1,234 4/6*{SQUARES}"))
        .await;
    let (card, message) = first.unwrap().posted();
    assert_eq!(message.body, "Somegame 1234: 1 person so far, best 4/6.");
    assert_eq!(lines(&message), [line("4/6, 3 points", &[ada])]);
    tokio::time::sleep(MINUTE).await;
    let second = bot.paste(bo, here, "somegame 1 234 X/6").await;
    assert_eq!(second, Ok(Seen::OnCard));
    let message = bot.server.card(card).unwrap();
    assert_eq!(message.body, "Somegame 1234: 2 people so far, best 4/6.");
    assert_eq!(
        lines(&message),
        [line("4/6, 3 points", &[ada]), line("X/6, no points", &[bo])]
    );
    // The squares are nowhere.
    let state = bot.server.state();
    let kept = serde_json::to_string(&state.kept).unwrap();
    assert!(!kept.contains('⬛') && !kept.contains('🟩'), "{kept}");
}

#[tokio::test(start_paused = true)]
async fn what_doesnt_count_is_said_in_a_line() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let said = async |who, text| bot.paste(who, here, text).await.unwrap_err();
    assert_eq!(said(ada, "I won!").await, words::NO_RESULT);
    let two = "Somegame 1234 3/6\nOthergame 9 3/6";
    assert_eq!(said(ada, two).await, words::ONE_AT_A_TIME);
    assert!(bot.server.state().kept.is_empty());
    bot.paste(ada, here, "Somegame 1234 3/6").await.unwrap();
    assert_eq!(said(ada, "Somegame 1234 3/6").await, words::SAME_RESULT);
    assert_eq!(said(ada, "Somegame 1230 1/6").await, words::TOO_OLD);
    assert_eq!(said(bo, "Somegame 9999 1/6").await, words::ANOTHER_DAY);
    tokio::time::sleep(11 * MINUTE).await;
    assert_eq!(said(ada, "Somegame 1234 1/6").await, words::FIRST_STAYS);
    // The example that's given can be read.
    let example = words::NO_RESULT.split(": ").last().unwrap();
    let there = ChannelId::new();
    assert!(bot.paste(ada, there, example).await.is_ok());
}

/// Two press enter in the same moment: both count, on one card.
#[tokio::test(start_paused = true)]
async fn two_at_once_share_a_card() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let (one, two) = tokio::join!(
        bot.paste(ada, here, "Somegame 1234 3/6"),
        bot.paste(bo, here, "Somegame 1234 5/6")
    );
    let (card, _) = one.unwrap().posted();
    assert_eq!(two, Ok(Seen::OnCard));
    let message = bot.server.card(card).unwrap();
    assert_eq!(
        lines(&message),
        [line("3/6, 4 points", &[ada]), line("5/6, 2 points", &[bo])]
    );
}

#[tokio::test(start_paused = true)]
async fn after_a_restart_in_between_the_card_goes_on() {
    let server = Fake::new();
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let bot = run(&server);
    let (card, _) = (bot.paste(ada, here, "Somegame 1234 3/6").await)
        .unwrap()
        .posted();
    drop(bot);
    let bot = run(&server);
    let second = bot.paste(bo, here, "Somegame 1234 3/6").await;
    assert_eq!(second, Ok(Seen::OnCard));
    let message = server.card(card).unwrap();
    assert_eq!(lines(&message), [line("3/6, 4 points", &[ada, bo])]);
}

/// Killed after the result was kept and before its card was there: nothing is lost, and
/// pasting it again brings the card.
#[tokio::test(start_paused = true)]
async fn killed_before_the_card_the_result_still_counts_once() {
    let server = Fake::new();
    let (ada, here) = (UserId::new(), ChannelId::new());
    let bot = run(&server);
    let taken = bot.daily.paste(ada, here, "Somegame 1234 3/6").await;
    assert!(matches!(taken, Ok(Taken::Post(_))));
    drop(taken);
    drop(bot);
    let bot = run(&server);
    let again = bot.paste(ada, here, "Somegame 1234 3/6").await;
    let (_, message) = again.unwrap().posted();
    assert_eq!(lines(&message), [line("3/6, 4 points", &[ada])]);
}

/// Killed before a second result was on the card: pasting it again puts it there.
#[tokio::test(start_paused = true)]
async fn killed_before_the_card_changed_pasting_again_changes_it() {
    let server = Fake::new();
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let bot = run(&server);
    let first = bot.paste(ada, here, "Somegame 1234 3/6").await;
    let (card, _) = first.unwrap().posted();
    server.state().no_edits = true;
    let second = bot.paste(bo, here, "Somegame 1234 3/6").await;
    assert_eq!(second, Ok(Seen::OnCard));
    drop(bot);
    server.state().no_edits = false;
    assert_eq!(server.card(card), None);
    let bot = run(&server);
    let again = bot.paste(bo, here, "Somegame 1234 3/6").await;
    assert_eq!(again, Err(words::SAME_RESULT.into()));
    let message = server.card(card).unwrap();
    assert_eq!(lines(&message), [line("3/6, 4 points", &[ada, bo])]);
}

#[tokio::test(start_paused = true)]
async fn a_card_thats_hours_old_gets_a_new_one() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let first = bot.paste(ada, here, "Somegame 1234 3/6").await;
    let (card, _) = first.unwrap().posted();
    tokio::time::sleep(4 * HOUR).await;
    let second = bot.paste(bo, here, "Somegame 1234 3/6").await;
    let (new, message) = second.unwrap().posted();
    assert_ne!(new, card);
    assert_eq!(lines(&message), [line("3/6, 4 points", &[ada, bo])]);
}

/// What storage has under any key, in one text.
fn all_kept(server: &Fake) -> String {
    serde_json::to_string(&server.state().kept).unwrap()
}

/// `Rude 10` is pasted, and its card deleted after `wait`.
async fn rude(bot: &Running, who: UserId, here: ChannelId, wait: Duration) {
    let first = bot.paste(who, here, "Rude 10 3/6").await;
    let (card, _) = first.unwrap().posted();
    tokio::time::sleep(wait).await;
    bot.server.state().deleted.insert(card);
}

/// A moderator deletes the card of a rude name: it doesn't come back with the next result,
/// of this puzzle or a later one, however old the card is. Elsewhere it's a game like any
/// other.
#[tokio::test(start_paused = true)]
async fn a_deleted_card_is_noticed_however_old_it_is() {
    for (wait, next) in [
        (2 * SECOND, "RUDE 10 3/6"),
        (DAY, "Rude 11 3/6"),
        (2 * DAY, "Rude 12 3/6"),
        (20 * DAY, "Rude 30 3/6"),
    ] {
        let bot = run(&Fake::new());
        let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
        rude(&bot, ada, here, wait).await;
        let until = bot.server.now().date() + 7 * DAY;
        for who in [bo, ada] {
            let more = bot.paste(who, here, next).await;
            assert_eq!(more, Err(words::hidden(until).into()), "{next}");
        }
        assert_eq!(bot.standings(here).await, Err(words::NO_DAILY));
        assert!(bot.paste(bo, ChannelId::new(), next).await.is_ok());
    }
}

/// The server takes its time to say whether the last card is there: the next puzzle's waits
/// for that.
#[tokio::test(start_paused = true)]
async fn a_slow_look_at_the_last_card_is_waited_for() {
    for deleted in [true, false] {
        let bot = run(&Fake::new());
        let (ada, here) = (UserId::new(), ChannelId::new());
        let first = bot.paste(ada, here, "Rude 10 3/6").await;
        let (card, _) = first.unwrap().posted();
        tokio::time::sleep(DAY).await;
        if deleted {
            bot.server.state().deleted.insert(card);
        }
        bot.server.state().slow_looks = 3 * SECOND;
        let until = bot.server.now().date() + 7 * DAY;
        match bot.paste(ada, here, "Rude 11 3/6").await {
            Ok(Seen::New(..)) => assert!(!deleted, "it came back"),
            other => assert_eq!((other, deleted), (Err(words::hidden(until).into()), true)),
        }
    }
}

/// It doesn't say in time: no card comes until it's known, and the result counts once.
#[tokio::test(start_paused = true)]
async fn no_card_comes_while_nobody_knows_whether_the_last_one_was_deleted() {
    for deleted in [true, false] {
        let bot = run(&Fake::new());
        let (ada, here) = (UserId::new(), ChannelId::new());
        let first = bot.paste(ada, here, "Rude 10 3/6").await;
        let (card, _) = first.unwrap().posted();
        tokio::time::sleep(DAY).await;
        if deleted {
            bot.server.state().deleted.insert(card);
        }
        bot.server.state().slow_looks = 9 * SECOND;
        let until = bot.server.now().date() + 7 * DAY;
        for _ in 0..2 {
            let began = tokio::time::Instant::now();
            let next = bot.paste(ada, here, "Rude 11 3/6").await;
            assert_eq!(next, Err(words::NO_CARD_YET.into()));
            assert!(began.elapsed() < 20 * SECOND, "{:?}", began.elapsed());
            if deleted {
                break;
            }
        }
        bot.server.state().slow_looks = Duration::ZERO;
        tokio::time::sleep(MINUTE).await;
        let again = bot.paste(ada, here, "Rude 11 3/6").await;
        if deleted {
            assert_eq!(again, Err(words::hidden(until).into()));
            continue;
        }
        let (_, message) = again.unwrap().posted();
        assert_eq!(lines(&message), [line("3/6, 4 points", &[ada])]);
        let shown = lines(&bot.standings(here).await.unwrap());
        assert!(shown.contains(&line("December: 1. 8 points", &[ada])));
    }
}

/// Games being played leave a little for the look before a new card.
#[tokio::test(start_paused = true)]
async fn the_next_puzzles_card_comes_while_games_are_played() {
    let bot = run(&Fake::new());
    let (ada, here) = (UserId::new(), ChannelId::new());
    bot.paste(ada, here, "Somegame 100 3/6").await.unwrap();
    tokio::time::sleep(DAY).await;
    for _ in 0..20 {
        bot.shares.count_post();
    }
    let next = bot.paste(ada, here, "Somegame 101 3/6").await;
    next.unwrap().posted();
}

/// Then it's hidden for a week, and until someone plays it again. The results stay.
#[tokio::test(start_paused = true)]
async fn a_game_whose_card_is_deleted_is_hidden_for_a_week() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    rude(&bot, ada, here, 2 * SECOND).await;
    let hidden = words::hidden(bot.server.now().date() + 7 * DAY);
    for days in [0, 6] {
        tokio::time::sleep(days * DAY).await;
        let more = bot.paste(bo, here, "Rude 10 3/6").await;
        assert_eq!(more, Err(hidden.clone().into()));
    }
    tokio::time::sleep(DAY).await;
    assert_eq!(bot.standings(here).await, Err(words::NO_DAILY));
    let back = bot.paste(bo, here, "Rude 17 2/6").await;
    back.unwrap().posted();
    let shown = lines(&bot.standings(here).await.unwrap());
    // What bo pasted meanwhile doesn't count.
    assert!(shown.contains(&line("December: 1. 5 points", &[bo])));
    assert!(shown.contains(&line("December: 2. 4 points", &[ada])));
}

#[test]
fn whats_hidden_says_until_when() {
    let says = "This game's card was deleted here, so it's off in this channel until 2 January.";
    assert_eq!(words::hidden(date!(2027 - 01 - 02)), says);
}

/// Ada and bo have 4 points each on the first day; what December's list says days later,
/// after `meanwhile` and once bo has 4 more.
async fn december(bot: &Running, meanwhile: impl AsyncFn([UserId; 2], ChannelId)) -> [bool; 2] {
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    for who in [ada, bo] {
        bot.paste(who, here, "Somegame 100 3/6").await.unwrap();
        tokio::time::sleep(2 * SECOND).await;
    }
    meanwhile([ada, bo], here).await;
    bot.paste(bo, here, "Somegame 103 3/6").await.unwrap();
    let shown = lines(&bot.standings(here).await.unwrap());
    [
        line("December: 1. 8 points", &[bo]),
        line("December: 2. 4 points", &[ada]),
    ]
    .map(|says| shown.contains(&says))
}

/// The bot can't see the channel for days: nothing is lost or hidden.
#[tokio::test(start_paused = true)]
async fn the_bot_losing_the_channel_for_a_while_costs_nothing() {
    let bot = run(&Fake::new());
    let kept = december(&bot, async |_, here| {
        bot.server.state().locked.insert(here);
        tokio::time::sleep(3 * DAY).await;
        bot.server.state().locked.clear();
    });
    assert_eq!(kept.await, [true, true]);
}

/// Someone can't for days: they aren't named meanwhile, and lose nothing.
#[tokio::test(start_paused = true)]
async fn losing_access_for_a_while_costs_nothing() {
    let bot = run(&Fake::new());
    let kept = december(&bot, async |[ada, _], here| {
        bot.server.state().gone.insert(ada);
        tokio::time::sleep(3 * DAY).await;
        let shown = lines(&bot.standings(here).await.unwrap());
        assert!(shown.iter().all(|(_, who)| !who.contains(&ada)));
        bot.server.state().gone.clear();
        tokio::time::sleep(2 * MINUTE).await;
    });
    assert_eq!(kept.await, [true, true]);
}

/// Looking whether a card is there doesn't change it.
#[tokio::test(start_paused = true)]
async fn a_card_nobody_adds_to_isnt_edited() {
    let bot = run(&Fake::new());
    let (ada, here) = (UserId::new(), ChannelId::new());
    bot.paste(ada, here, "Somegame 100 3/6").await.unwrap();
    tokio::time::sleep(MINUTE).await;
    bot.standings(here).await.unwrap();
    tokio::time::sleep(5 * DAY).await;
    bot.paste(ada, here, "Somegame 105 3/6").await.unwrap();
    assert!(bot.server.state().edits.is_empty());
}

/// Nobody pastes after the card was deleted: the list drops it, and so does the next day.
#[tokio::test(start_paused = true)]
async fn a_deleted_card_is_noticed_without_a_result() {
    let bot = run(&Fake::new());
    let (ada, listed, quiet) = (UserId::new(), ChannelId::new(), ChannelId::new());
    for here in [listed, quiet] {
        let first = bot.paste(ada, here, "Rude 1234 3/6").await;
        let (card, _) = first.unwrap().posted();
        bot.server.state().deleted.insert(card);
    }
    tokio::time::sleep(2 * SECOND).await;
    assert!(bot.standings(listed).await.is_ok());
    tokio::time::sleep(MINUTE).await;
    assert_eq!(bot.standings(listed).await, Err(words::NO_DAILY));
    tokio::time::sleep(DAY + HOUR).await;
    assert_eq!(bot.standings(quiet).await, Err(words::NO_DAILY));
}

/// The game is hidden even if storage fails just then.
#[tokio::test(start_paused = true)]
async fn a_deleted_card_is_tried_again_when_storage_fails() {
    let bot = run(&Fake::new());
    let (ada, here) = (UserId::new(), ChannelId::new());
    let first = bot.paste(ada, here, "Rude 1234 3/6").await;
    let (card, _) = first.unwrap().posted();
    bot.server.state().deleted.insert(card);
    tokio::time::sleep(2 * SECOND).await;
    // Everything can be read, and nothing stored.
    let list = bot.standings(here).await;
    bot.server.state().full = true;
    assert!(list.is_ok());
    tokio::time::sleep(MINUTE).await;
    bot.server.state().full = false;
    tokio::time::sleep(2 * MINUTE).await;
    assert_eq!(bot.standings(here).await, Err(words::NO_DAILY));
}

/// `Game 2 100` is puzzle 100 of `Game 2`, or 2100 of `Game`: what's played here says it.
#[tokio::test(start_paused = true)]
async fn a_name_with_a_number_is_read_as_its_played_here() {
    let bot = run(&Fake::new());
    let (ada, bo) = (UserId::new(), UserId::new());
    let (one, two, new) = (ChannelId::new(), ChannelId::new(), ChannelId::new());
    let first = async |here, text| {
        let seen = bot.paste(ada, here, text).await;
        seen.unwrap().posted().1.body
    };
    first(two, "Game 2 99 3/6").await;
    let body = first(two, "Game 2 100 3/6").await;
    assert_eq!(body, "Game 2 100: 1 person so far, best 3/6.");
    first(one, "Game 2,099 3/6").await;
    let body = first(one, "Game 2 100 3/6").await;
    assert_eq!(body, "Game 2100: 1 person so far, best 3/6.");
    assert_eq!(bot.paste(bo, two, "Game 2 100 4/6").await, Ok(Seen::OnCard));
    let body = first(new, "Game 2 100 3/6").await;
    assert_eq!(body, "Game 2100: 1 person so far, best 3/6.");
}

#[tokio::test(start_paused = true)]
async fn who_left_isnt_named_or_counted() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    let first = bot.paste(ada, here, "Somegame 1234 2/6").await;
    let (card, _) = first.unwrap().posted();
    bot.server.state().gone.insert(ada);
    tokio::time::sleep(2 * SECOND).await;
    bot.paste(bo, here, "Somegame 1234 5/6").await.unwrap();
    let message = bot.server.card(card).unwrap();
    assert_eq!(message.body, "Somegame 1234: 1 person so far, best 5/6.");
    assert_eq!(lines(&message), [line("5/6, 2 points", &[bo])]);
    let shown = bot.standings(here).await.unwrap();
    let named: Vec<UserId> = lines(&shown).into_iter().flat_map(|(_, who)| who).collect();
    assert_eq!(named, [bo; 3]);
    bot.server.state().gone.insert(bo);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(bot.standings(here).await, Err(words::NO_DAILY));
}

/// One person with far-away numbers, again and again, changes nothing for the others.
#[tokio::test(start_paused = true)]
async fn one_person_cant_move_the_day() {
    let bot = run(&Fake::new());
    let who: [UserId; 5] = std::array::from_fn(|_| UserId::new());
    let here = ChannelId::new();
    for ada in who {
        bot.paste(ada, here, "Somegame 100 4/6").await.unwrap();
        tokio::time::sleep(2 * SECOND).await;
    }
    for day in 1..4 {
        tokio::time::sleep(DAY).await;
        for number in [9_999_999, 5000, 104 + day] {
            let far = format!("Somegame {number} 1/6");
            let far = bot.paste(who[0], here, &far).await;
            assert_eq!(far, Err(words::ANOTHER_DAY.into()));
        }
        for ada in &who[1..] {
            let right = format!("Somegame {} 4/6", 100 + day);
            assert!(bot.paste(*ada, here, &right).await.is_ok());
            tokio::time::sleep(2 * SECOND).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_list_shows_the_last_puzzle_the_week_and_the_month() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    assert_eq!(bot.standings(here).await, Err(words::NO_DAILY));
    for (who, text) in [
        (ada, "Somegame 100 3/6"),
        (bo, "Somegame 100 4/6"),
        (bo, "Other Game 7 1/5"),
    ] {
        bot.paste(who, here, text).await.unwrap();
        tokio::time::sleep(2 * SECOND).await;
    }
    tokio::time::sleep(DAY).await;
    bot.paste(bo, here, "Somegame 101 5/6").await.unwrap();
    let shown = bot.standings(here).await.unwrap();
    assert_eq!(
        shown.body,
        "Daily scores in this channel: Somegame 101, Other Game 7."
    );
    assert_eq!(
        lines(&shown),
        [
            line("Somegame 101", &[]),
            line("5/6, 2 points", &[bo]),
            line("This week: 1. 5 points", &[bo]),
            line("This week: 2. 4 points", &[ada]),
            line("December: 1. 5 points", &[bo]),
            line("December: 2. 4 points", &[ada]),
            line("Other Game 7", &[]),
            line("1/5, 5 points", &[bo]),
            line("This week: 1. 5 points", &[bo]),
            line("December: 1. 5 points", &[bo]),
        ]
    );
    assert_eq!(bot.standings(here).await, Err(words::SCORES_ABOVE));
    // Another channel has its own.
    assert_eq!(bot.standings(ChannelId::new()).await, Err(words::NO_DAILY));
}

/// However many games and people, the list is one card.
#[tokio::test(start_paused = true)]
async fn the_list_fits_a_card() {
    for games in 1..=5 {
        let bot = run(&Fake::new());
        let here = ChannelId::new();
        // Each game is started by someone else.
        for name in &["a", "b", "c", "d", "e"][..games] {
            let text = format!("Game{name} 100 20/20");
            bot.paste(UserId::new(), here, &text).await.unwrap();
            tokio::time::sleep(6 * MINUTE).await;
        }
        for n in 0..45 {
            let who = UserId::new();
            for game in 0..games {
                let text = format!(
                    "Game{} 100 {}/20",
                    ["a", "b", "c", "d", "e"][game],
                    1 + n % 15
                );
                bot.paste(who, here, &text).await.unwrap();
                tokio::time::sleep(6 * MINUTE).await;
            }
        }
        let shown = bot.standings(here).await.unwrap();
        let lines = lines(&shown);
        let dividers = games.min(3) - 1;
        assert!(lines.len() + dividers <= 32, "{games}: {}", lines.len());
        let people: usize = lines.iter().map(|(_, who)| who.len()).sum();
        assert!(people <= 100, "{games}: {people}");
        assert_eq!(shown.body.contains(" more."), games > 3);
    }
}

/// The card can't change (games go first, or the server doesn't answer): the result counts,
/// the person is answered in time, and the card changes once for all that waited.
#[tokio::test(start_paused = true)]
async fn a_card_that_cant_change_now_does_soon() {
    let bot = run(&Fake::new());
    let here = ChannelId::new();
    let first = bot.paste(UserId::new(), here, "Somegame 100 3/6").await;
    let (card, _) = first.unwrap().posted();
    for _ in 0..15 {
        bot.shares.count_post();
    }
    for _ in 0..3 {
        let began = tokio::time::Instant::now();
        let next = bot.paste(UserId::new(), here, "Somegame 100 3/6").await;
        assert_eq!(next, Ok(Seen::OnCard));
        assert!(began.elapsed() < 2 * SECOND);
    }
    assert_eq!(bot.server.card(card), None);
    tokio::time::sleep(2 * MINUTE).await;
    let message = bot.server.card(card).unwrap();
    assert!(message.body.contains("4 people"), "{}", message.body);
    assert_eq!(bot.server.state().edits.len(), 1);

    bot.server.state().no_edits = true;
    let next = bot.paste(UserId::new(), here, "Somegame 100 3/6").await;
    assert_eq!(next, Ok(Seen::OnCard));
    tokio::time::sleep(MINUTE).await;
    bot.server.state().no_edits = false;
    tokio::time::sleep(MINUTE).await;
    let message = bot.server.card(card).unwrap();
    assert!(message.body.contains("5 people"), "{}", message.body);
}

/// What doesn't count takes nothing from the others' share.
#[tokio::test(start_paused = true)]
async fn refused_pastes_leave_room_for_everyone_else() {
    let bot = run(&Fake::new());
    let here = ChannelId::new();
    let text = "Somegame 100 3/6";
    for _ in 0..10 {
        let ada = UserId::new();
        assert!(bot.paste(ada, here, text).await.is_ok());
        for _ in 0..9 {
            assert_eq!(
                bot.paste(ada, here, text).await,
                Err(words::SAME_RESULT.into())
            );
        }
        assert_eq!(
            bot.paste(ada, here, text).await,
            Err(words::PASTED_A_LOT.into())
        );
    }
    assert!(bot.paste(UserId::new(), here, text).await.is_ok());
}

/// Made-up games stop at one person's share, and the one people play is still there.
#[tokio::test(start_paused = true)]
async fn made_up_games_leave_the_real_one_alone() {
    let bot = run(&Fake::new());
    let (joker, here) = (UserId::new(), ChannelId::new());
    for _ in 0..2 {
        let real = bot.paste(UserId::new(), here, "Somegame 100 3/6").await;
        assert!(real.is_ok());
        tokio::time::sleep(2 * SECOND).await;
    }
    for name in ["ga", "gb", "gc", "gd"] {
        let text = format!("{name} 100 3/6");
        assert!(bot.paste(joker, here, &text).await.is_ok());
    }
    let more = bot.paste(joker, here, "ge 100 3/6").await;
    assert_eq!(more, Err(words::STARTED_ENOUGH.into()));
    assert!(bot.paste(joker, here, "Somegame 100 3/6").await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn when_storage_fails_nothing_shows_and_it_can_be_pasted_again() {
    let bot = run(&Fake::new());
    let (ada, here) = (UserId::new(), ChannelId::new());
    bot.server.state().full = true;
    let text = "Somegame 100 3/6";
    assert_eq!(
        bot.paste(ada, here, text).await,
        Err(words::NOT_KEPT.into())
    );
    bot.server.state().full = false;
    bot.server.state().down = true;
    assert_eq!(
        bot.paste(ada, here, text).await,
        Err(words::NOT_KEPT.into())
    );
    bot.server.state().down = false;
    assert!(bot.paste(ada, here, text).await.is_ok());
}

/// Half a year of games in channels that come and go leaves no more than the last months.
/// Nobody plays any more: what's too old goes all the same, in every channel.
#[tokio::test(start_paused = true)]
async fn old_results_are_deleted() {
    let bot = run(&Fake::new());
    let who = UserId::new();
    for name in ["Somegame", "Othergame", "Thirdgame"] {
        let text = format!("{name} 100 3/6");
        bot.paste(who, ChannelId::new(), &text).await.unwrap();
    }
    // December's stay through January, for last month's list.
    tokio::time::sleep(30 * DAY).await;
    assert_eq!(bot.server.state().kept.len(), 4);
    tokio::time::sleep(12 * DAY).await;
    let kept = all_kept(&bot.server);
    assert!(
        !kept.contains(&who.to_string()) && !kept.contains("game"),
        "{kept}"
    );
}

/// A bot that's restarted often never gets to the end of a day: it tidies up at the start.
#[tokio::test(start_paused = true)]
async fn old_results_are_deleted_at_the_start() {
    let server = Fake::new();
    let who = UserId::new();
    let bot = run(&server);
    (bot.paste(who, ChannelId::new(), "Somegame 100 3/6").await).unwrap();
    drop(bot);
    tokio::time::sleep(50 * DAY).await;
    server.state().down = true;
    let _bot = run(&server);
    tokio::time::sleep(HOUR).await;
    assert!(all_kept(&server).contains(&who.to_string()));
    server.state().down = false;
    tokio::time::sleep(2 * MINUTE).await;
    let kept = all_kept(&server);
    assert!(!kept.contains(&who.to_string()), "{kept}");
}

/// Who doesn't play any more goes with their last results, though others play on.
#[tokio::test(start_paused = true)]
async fn who_stopped_playing_is_forgotten_with_their_results() {
    let bot = run(&Fake::new());
    let (ada, bo, here) = (UserId::new(), UserId::new(), ChannelId::new());
    bot.paste(ada, here, "Somegame 100 3/6").await.unwrap();
    for number in 101..145 {
        tokio::time::sleep(DAY).await;
        let text = format!("Somegame {number} 3/6");
        bot.paste(bo, here, &text).await.unwrap();
    }
    tokio::time::sleep(DAY).await;
    let kept = all_kept(&bot.server);
    assert!(!kept.contains(&ada.to_string()), "{kept}");
    assert!(kept.contains(&bo.to_string()), "{kept}");
}
