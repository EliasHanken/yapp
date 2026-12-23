//! "Game night": small games in a channel (docs/plans/2026-12-23-game-night.md). `/duel` is
//! four in a row for two, `/quiz` five questions for everyone, and `/scores` who's ahead in
//! the channel this month.
//!
//! - [`game`]: what games have in common. Games know no server.
//! - [`duel`] and [`board`], [`quiz`] and [`questions`]: the two games and their words.
//! - [`scores`]: a channel's month.
//! - [`desk`]: a workspace's games as they're played, kept in the bot's storage.
//! - [`share`]: how much of the bot's limits each may use.
//!
//! It reads no messages and mentions nobody: whoever wants to play presses a button. Each
//! game stays on one message, which changes in place and ends by itself.

mod board;
mod desk;
mod duel;
mod game;
mod questions;
mod quiz;
mod scores;
mod share;
#[cfg(test)]
mod tests;
mod words;

use std::sync::Arc;

use tokio::task::JoinHandle;
use yapp_bot::{Bot, Client, Interaction, Result};

use crate::OfficialBot;
use desk::{Desk, Kind};

pub const GAME_NIGHT: OfficialBot = OfficialBot {
    manifest: include_str!("game-night.toml"),
    id: "yapp.game-night",
    build: bot,
};

/// The desk and its keeper, which stops with the bot: both go when the last handler does.
struct Open {
    desk: Arc<Desk<Client>>,
    keeper: JoinHandle<()>,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.keeper.abort();
    }
}

fn bot(client: Client) -> Bot {
    let desk = Arc::new(Desk::new(client.clone()));
    let open = Arc::new(Open {
        keeper: tokio::spawn(Arc::clone(&desk).keep()),
        desk,
    });
    let (duels, quizzes, scores) = (Arc::clone(&open), Arc::clone(&open), Arc::clone(&open));
    let bot = Bot::new(client)
        .command("duel", move |i| start(Arc::clone(&duels), i, Kind::Duel))
        .command("quiz", move |i| start(Arc::clone(&quizzes), i, Kind::Quiz))
        .command("scores", move |i| show_scores(Arc::clone(&scores), i));
    words::ROUTES.into_iter().fold(bot, |bot, route| {
        let open = Arc::clone(&open);
        bot.button(route, move |i| pressed(Arc::clone(&open), i, route))
    })
}

/// `/duel` or `/quiz`.
async fn start(open: Arc<Open>, i: Interaction, kind: Kind) -> Result<()> {
    let desk = &open.desk;
    match desk.start(kind, i.user().into(), i.channel_id()).await {
        Ok(start) => {
            let posted = i.reply(start.message.clone()).await?;
            start.posted(posted.id);
            Ok(())
        }
        Err(why) => {
            let told = desk.tell(i.user().id, why);
            answer(i, told).await
        }
    }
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

/// A button on a game.
async fn pressed(open: Arc<Open>, i: Interaction, route: &'static str) -> Result<()> {
    let (Some(message), Some(press)) = (i.message_id(), words::press(route, &i)) else {
        return i.ack().await;
    };
    let told = open.desk.press(message, i.user().into(), press).await;
    answer(i, told).await
}

/// Tell the person `why`, only them; without it, that it arrived.
async fn answer(i: Interaction, why: Option<&'static str>) -> Result<()> {
    match why {
        Some(why) => i.reply_private(why).await,
        None => i.ack().await,
    }
}
