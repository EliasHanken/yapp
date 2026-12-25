//! **Front desk**: people write down what they need with `/request`, and whoever can help
//! presses **I'll take it**. Everyone sees what waits, who has what, and for how long.
//!
//! - [`desk`]: the list and its rules.
//! - [`page`]: what the panel shows.
//! - here: the command and the button.
//!
//! README.md says how to run it and how to make it yours.

pub mod desk;
pub mod page;

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::ChannelId;
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use desk::{Desk, Pressed};

/// As the manifest calls it.
const PANEL: &str = "requests";
/// How often to see how long the oldest has waited.
const EVERY: Duration = Duration::from_secs(60);

/// The bot on `client`.
pub fn bot(client: Client) -> Bot {
    let panel = Panel::new(PANEL, |client: Client, channel| async move {
        let desk: Desk = client.stored(&key(channel)).await?.unwrap_or_default();
        Ok(page::page(&desk, OffsetDateTime::now_utc()))
    })
    .every(EVERY);
    let (asked, pressed) = (panel.clone(), panel.clone());
    Bot::new(client)
        .panel(&panel)
        .command("request", move |i| ask(i, asked.clone()))
        .button(page::PRESS, move |i| press(i, pressed.clone()))
}

async fn ask(asked: Interaction, panel: Panel) -> Result<()> {
    let what = asked.text_option("what").unwrap_or_else(|| asked.text());
    let what = what.trim().to_owned();
    if what.is_empty() {
        let hint = "Say what you need, like: /request a key for the shed";
        return asked.reply_private(hint).await;
    }
    let (channel, who) = (asked.channel_id(), asked.user().id);
    let add = |desk: &mut Desk| desk.ask(&what, who, OffsetDateTime::now_utc());
    let number = asked.client().update(&key(channel), add).await?;
    panel.changed(channel);
    match number {
        Some(_) => {
            asked
                .reply_private("It's on the list, on the Requests tab.")
                .await
        }
        None => {
            let full = "The list is full. Help with one, and there's room for yours.";
            asked.reply_private(full).await
        }
    }
}

async fn press(pressed: Interaction, panel: Panel) -> Result<()> {
    let (channel, who) = (pressed.channel_id(), pressed.user().id);
    let number = pressed.row().unwrap_or_default().to_owned();
    let press = |desk: &mut Desk| desk.press(&number, who);
    let came_to = pressed.client().update(&key(channel), press).await?;
    panel.changed(channel);
    match came_to {
        Pressed::Taken | Pressed::Done(..) => pressed.ack().await,
        Pressed::Theirs => pressed.reply_private("Somebody else is on that one.").await,
        Pressed::Gone => pressed.reply_private("That one is done already.").await,
    }
}

/// Where a channel's list is kept.
fn key(channel: ChannelId) -> String {
    format!("desk:{channel}")
}
