//! "Game night": small games in a channel (docs/plans/2026-12-23-game-night.md). `/duel` is
//! four in a row for two, `/quiz` five questions for everyone, and `/scores` who's ahead in
//! the channel this month. `/daily` takes results of puzzles played elsewhere.
//!
//! - [`game`]: what games have in common. Games know no server.
//! - [`duel`] and [`board`], [`quiz`] and [`questions`]: the two games and their words.
//! - [`scores`]: a channel's month.
//! - [`desk`]: a workspace's games as they're played, kept in the bot's storage.
//! - [`daily`]: results of daily puzzles, apart from the games.
//! - [`panel`]: "Scores", the page beside the chat.
//! - [`share`]: how much of the bot's limits each may use.
//!
//! It reads no messages and mentions nobody: whoever wants to play presses a button. Each
//! game stays on one message, which changes in place and ends by itself.

mod board;
mod daily;
mod desk;
mod duel;
mod game;
mod panel;
mod questions;
mod quiz;
mod scores;
mod seed;
mod share;
#[cfg(test)]
mod tests;
mod words;

use std::borrow::Cow;
use std::sync::Arc;

use tokio::task::JoinHandle;
use yapp_bot::interaction::PRIVATE_ONLY;
use yapp_bot::{Bot, Client, Interaction, Result};

use crate::OfficialBot;
use daily::{Daily, Taken};
use desk::{Desk, Kind};
use panel::News;
use share::Shares;

pub use seed::a_month_of_games;

pub const GAME_NIGHT: OfficialBot = OfficialBot {
    manifest: include_str!("game-night.toml"),
    id: "yapp.game-night",
    build: bot,
    page: None,
};

/// The desk, the daily results and their keepers, which stop with the bot: all go when the
/// last handler does.
struct Open {
    desk: Arc<Desk<Client>>,
    daily: Arc<Daily<Client>>,
    keepers: [JoinHandle<()>; 3],
}

impl Drop for Open {
    fn drop(&mut self) {
        self.keepers.iter().for_each(JoinHandle::abort);
    }
}

fn bot(client: Client) -> Bot {
    let shares = Arc::new(Shares::default());
    let (news, heard) = News::channel();
    let desk = Desk::new(client.clone(), Arc::clone(&shares), news.clone());
    let desk = Arc::new(desk);
    let daily = Arc::new(Daily::new(client.clone(), shares, news));
    let scores = panel::panel(&desk, &daily);
    let open = Arc::new(Open {
        keepers: [
            tokio::spawn(Arc::clone(&desk).keep()),
            tokio::spawn(Arc::clone(&daily).keep()),
            tokio::spawn(panel::keep(scores.clone(), heard)),
        ],
        desk,
        daily,
    });
    let (duels, quizzes, lists) = (Arc::clone(&open), Arc::clone(&open), Arc::clone(&open));
    let (results, again, rules) = (Arc::clone(&open), Arc::clone(&open), Arc::clone(&open));
    let bot = Bot::new(client)
        .panel(&scores)
        .button(words::PLAY, move |i| play_again(Arc::clone(&again), i))
        .button(words::RULES, move |i| tell_rules(Arc::clone(&rules), i))
        .command("duel", move |i| start(Arc::clone(&duels), i, Kind::Duel))
        .command("quiz", move |i| start(Arc::clone(&quizzes), i, Kind::Quiz))
        .command("scores", move |i| show_scores(Arc::clone(&lists), i))
        .command("daily", move |i| daily_result(Arc::clone(&results), i));
    words::ROUTES.into_iter().fold(bot, |bot, route| {
        let open = Arc::clone(&open);
        bot.button(route, move |i| pressed(Arc::clone(&open), i, route))
    })
}

/// `/duel` or `/quiz`, or a press on the panel.
async fn start(open: Arc<Open>, i: Interaction, kind: Kind) -> Result<()> {
    let desk = &open.desk;
    if i.private_only() {
        let told = desk.tell(i.user().id, PRIVATE_ONLY);
        return answer(i, told).await;
    }
    match desk.start(kind, i.user().into(), i.channel_id()).await {
        Ok(start) => {
            let message = start.message.clone();
            // Nothing may be posted (the panel is only being tried, say): there's no game then.
            let posted = match i.widget_id() {
                Some(_) => i.reply_and_show(message).await?,
                None => i.reply(message).await?,
            };
            start.posted(posted.id).await;
            Ok(())
        }
        Err(why) => {
            let told = desk.tell(i.user().id, why);
            answer(i, told).await
        }
    }
}

/// "Another duel" or "Start a quiz" on the panel.
async fn play_again(open: Arc<Open>, i: Interaction) -> Result<()> {
    match Kind::called(i.custom_data()) {
        Some(kind) => start(open, i, kind).await,
        None => i.ack().await,
    }
}

/// "The rules" on the panel.
async fn tell_rules(open: Arc<Open>, i: Interaction) -> Result<()> {
    let told = open.desk.tell(i.user().id, words::THE_RULES);
    answer(i, told).await
}

/// `/scores`.
async fn show_scores(open: Arc<Open>, i: Interaction) -> Result<()> {
    let desk = &open.desk;
    match desk.scores(i.user().id, i.channel_id()).await {
        Ok(message) => i.reply(message).await.map(drop),
        Err(why) => {
            let told = desk.tell(i.user().id, why);
            answer(i, told).await
        }
    }
}

/// `/daily`, with a result or with nothing.
async fn daily_result(open: Arc<Open>, i: Interaction) -> Result<()> {
    let (who, here) = (i.user().id, i.channel_id());
    let why: Cow<'static, str> = match i.text().trim() {
        "" => match open.daily.standings(who, here).await {
            Ok(message) => return i.reply(message).await.map(drop),
            Err(why) => why.into(),
        },
        text => match open.daily.paste(who, here, text).await {
            Ok(Taken::Post(post)) => {
                let posted = i.reply(post.message.clone()).await?;
                post.posted(posted.id).await;
                return Ok(());
            }
            Ok(Taken::OnCard) => words::ON_THE_CARD.into(),
            Err(why) => why,
        },
    };
    let told = open.desk.tell(who, why);
    answer(i, told).await
}

/// A button on a game.
async fn pressed(open: Arc<Open>, i: Interaction, route: &'static str) -> Result<()> {
    let (Some(message), Some(press)) = (i.message_id(), words::press(route, &i)) else {
        return i.ack().await;
    };
    let told = open.desk.press(message, i.user().into(), press).await;
    answer(i, told).await
}

/// Tell the person `why`, only them; without it, that it arrived.
async fn answer(i: Interaction, why: Option<impl Into<String>>) -> Result<()> {
    match why {
        Some(why) => i.reply_private(why).await,
        None => i.ack().await,
    }
}
