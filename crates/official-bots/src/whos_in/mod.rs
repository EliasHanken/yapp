//! "Who's in?": `/whosin Valorant 21:00 5` asks, a card fills up as people press In, and
//! those who are in hear when there are enough and ten minutes before
//! (docs/plans/2026-12-22-official-bots.md). They meet in any voice channel; a room of
//! its own is the plan's slice 7.
//!
//! - [`game`]: one question and its rules. Knows no server.
//! - [`words`]: what it says.
//! - [`desk`]: a workspace's open games, kept in the bot's storage.
//!
//! It reads no messages. It knows who pressed what and what was typed into `/whosin`, and
//! forgets a game when its card closes, two hours after the start.

mod desk;
mod game;
mod server;
#[cfg(test)]
mod tests;
mod words;

use std::sync::Arc;

use tokio::task::JoinHandle;
use yapp_bot::types::BotMemberDto;
use yapp_bot::{Bot, Client, Interaction, Result};

use crate::OfficialBot;
use desk::Desk;
use game::{AHEAD, Answer, Game, Person};
use server::Server as _;

pub const WHOS_IN: OfficialBot = OfficialBot {
    manifest: include_str!("whos-in.toml"),
    id: "yapp.whos-in",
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
    let asks = Arc::clone(&open);
    let bot = Bot::new(client).command("whosin", move |i| ask(Arc::clone(&asks), i));
    let bot = [
        (words::IN, Answer::In),
        (words::MAYBE, Answer::Maybe),
        (words::CANT, Answer::Cant),
    ]
    .into_iter()
    .fold(bot, |bot, (route, answer)| {
        let open = Arc::clone(&open);
        bot.button(route, move |i| pressed(Arc::clone(&open), i, Some(answer)))
    });
    bot.button(words::CANCEL, move |i| pressed(Arc::clone(&open), i, None))
}

impl From<&BotMemberDto> for Person {
    fn from(user: &BotMemberDto) -> Person {
        Person {
            id: user.id,
            username: user.username.clone(),
        }
    }
}

/// `/whosin what when people`.
async fn ask(open: Arc<Open>, i: Interaction) -> Result<()> {
    let desk = &open.desk;
    let game = match asked(&i, desk.server.now()) {
        Ok(game) => game,
        Err(why) => return i.reply_private(why).await,
    };
    let room = match desk.room(i.user().id).await {
        Ok(room) => room,
        Err(why) => return i.reply_private(why).await,
    };
    let (channel, shown) = (i.channel_id(), words::message(&game, desk.server.now()));
    let posted = i.reply(shown.clone()).await?;
    room.take(channel, posted.id, game, shown).await;
    Ok(())
}

/// The game `i` asks for, or what's wrong with it.
fn asked(i: &Interaction, now: time::OffsetDateTime) -> Result<Game, String> {
    let what = words::name(i.text_option("what").unwrap_or_default())?;
    let needed = words::needed(i.number_option("people"))?;
    let at = i.time_option("when");
    if at.is_some_and(|at| at - now > AHEAD) {
        return Err(words::TOO_FAR.into());
    }
    Ok(Game::new(what, at, needed, i.user().into(), now))
}

/// A button: an answer, or Cancel.
async fn pressed(open: Arc<Open>, i: Interaction, answer: Option<Answer>) -> Result<()> {
    let Some(card) = i.message_id() else {
        return i.ack().await;
    };
    let told = match answer {
        Some(answer) => open.desk.answer(card, i.user().into(), answer).await,
        None => open.desk.cancel(card, i.user().id).await,
    };
    match told {
        Some(why) => i.reply_private(why).await,
        None => i.ack().await,
    }
}
