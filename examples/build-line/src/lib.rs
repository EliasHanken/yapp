//! **Build line**: what's being tested, what's red and who's on it, and a button that ships.
//! The builds are pretend: where yours would be asked is [`line`].
//!
//! - [`line`]: how the line is, from what people did and the time.
//! - [`page`]: what the panel shows.
//! - here: the buttons, and the news of a version.
//!
//! README.md says how to run it and how to make it yours.

pub mod line;
pub mod page;

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::ChannelId;
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use line::Line;

/// As the manifest calls it.
const PANEL: &str = "builds";
/// How often to look at the line. The page is only sent when it changed.
const EVERY: Duration = Duration::from_secs(5);

/// The bot on `client`.
pub fn bot(client: Client) -> Bot {
    let panel = Panel::new(PANEL, |client: Client, channel| async move {
        let mut line: Line = client.stored(&key(channel)).await?.unwrap_or_default();
        let now = line.go_on(OffsetDateTime::now_utc());
        Ok(page::page(&line, now))
    })
    .every(EVERY);
    let (pushed, taken, shipped) = (panel.clone(), panel.clone(), panel.clone());
    Bot::new(client)
        .panel(&panel)
        .button(page::PUSH, move |i| push(i, pushed.clone()))
        .button(page::TAKE, move |i| take(i, taken.clone()))
        .button(page::SHIP, move |i| ship(i, shipped.clone()))
}

async fn push(pressed: Interaction, panel: Panel) -> Result<()> {
    let push = |line: &mut Line| line.push(OffsetDateTime::now_utc());
    let did = change(&pressed, &panel, push).await?;
    answer(pressed, did).await
}

async fn take(pressed: Interaction, panel: Panel) -> Result<()> {
    let who = pressed.user().id;
    let take = |line: &mut Line| line.take(who, OffsetDateTime::now_utc());
    let did = change(&pressed, &panel, take).await?;
    answer(pressed, did).await
}

async fn ship(pressed: Interaction, panel: Panel) -> Result<()> {
    let who = pressed.user().id;
    let ship = |line: &mut Line| line.ship(who, OffsetDateTime::now_utc()).cloned();
    let Some(shipped) = change(&pressed, &panel, ship).await? else {
        return answer(pressed, false).await;
    };
    let (version, changes) = (
        page::version(shipped.version),
        page::changes(shipped.commits.len()),
    );
    let list = shipped.commits.iter().map(|commit| line::words(*commit));
    let list: String = list.map(|words| format!("\n- {words}")).collect();
    let news = format!("**{version} is out**, with {changes}:{list}");
    pressed.reply(news).await.map(drop)
}

/// Do `act` to the line of the channel where somebody pressed.
async fn change<R>(
    pressed: &Interaction,
    panel: &Panel,
    act: impl FnOnce(&mut Line) -> R,
) -> Result<R> {
    let channel = pressed.channel_id();
    let done = pressed.client().update(&key(channel), act).await?;
    panel.changed(channel);
    Ok(done)
}

async fn answer(pressed: Interaction, did: bool) -> Result<()> {
    match did {
        true => pressed.ack().await,
        false => {
            pressed
                .reply_private("That's done already, or somebody else is on it.")
                .await
        }
    }
}

/// Where a channel's line is kept.
fn key(channel: ChannelId) -> String {
    format!("line:{channel}")
}
