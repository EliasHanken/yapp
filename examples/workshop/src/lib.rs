//! **Workshop**: a 3D printer, lamps, a door and a heater on a panel. All of it is pretend:
//! where the real ones would be asked or told something is [`shop`].
//!
//! - [`shop`]: how things are, from what people did and the time.
//! - [`page`]: what the panel shows.
//! - here: the buttons, and saying in the chat that a print is done.
//!
//! README.md says how to run it and how to make it yours.

pub mod page;
pub mod shop;

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::ChannelId;
use yapp_bot::{Bot, Client, Interaction, Panel, Result};

use shop::{Printing, Shop};

/// As the manifest calls it.
const PANEL: &str = "workshop";
/// How often to look at the printer and the heater. The page is only sent when it changed.
const EVERY: Duration = Duration::from_secs(5);

/// What a button does. False if there was nothing to do.
type Act = fn(&mut Shop, &str, OffsetDateTime) -> bool;

/// The bot on `client`.
pub async fn bot(client: Client) -> Result<Bot> {
    let panel = Panel::new(PANEL, |client: Client, channel| async move {
        let shop: Shop = client.stored(&key(channel)).await?.unwrap_or_default();
        Ok(page::page(&shop, OffsetDateTime::now_utc()))
    })
    .every(EVERY);
    // What was being printed when the bot stopped is still to be announced.
    for place in client.panels().await? {
        tokio::spawn(announce(client.clone(), place.channel_id));
    }
    let does = |act: Act| {
        let panel = panel.clone();
        move |pressed| press(pressed, panel.clone(), act)
    };
    Ok(Bot::new(client)
        .panel(&panel)
        .button(page::PRINT, does(|shop, _, now| shop.printer.start(now)))
        .button(page::SWITCH, does(switch))
        .button(page::WARMER, does(|shop, _, now| warm(shop, 10, now)))
        .button(page::COOLER, does(|shop, _, now| warm(shop, -10, now))))
}

fn switch(shop: &mut Shop, row: &str, now: OffsetDateTime) -> bool {
    match row {
        page::LAMPS => shop.lamps_on = !shop.lamps_on,
        page::WORK_LIGHT => shop.work_light_on = !shop.work_light_on,
        page::DOOR => shop.door.press(now),
        _ => return false,
    }
    true
}

fn warm(shop: &mut Shop, by: i32, now: OffsetDateTime) -> bool {
    shop.heater.want(by, now);
    true
}

async fn press(pressed: Interaction, panel: Panel, act: Act) -> Result<()> {
    let (client, channel) = (pressed.client().clone(), pressed.channel_id());
    let row = pressed.row().unwrap_or_default().to_owned();
    let now = OffsetDateTime::now_utc();
    let change = |shop: &mut Shop| {
        let before = shop.printer.started;
        let did = act(shop, &row, now);
        (did, shop.printer.started > before)
    };
    let (did, prints) = client.update(&key(channel), change).await?;
    panel.changed(channel);
    if prints {
        tokio::spawn(announce(client, channel));
    }
    match did {
        true => pressed.ack().await,
        false => pressed.reply_private("Somebody was quicker.").await,
    }
}

/// Wait until the printer in `channel` is done, and say so there.
async fn announce(client: Client, channel: ChannelId) {
    if let Err(e) = when_done(&client, channel).await {
        tracing::warn!(error = %e, "a print nobody heard of");
    }
}

async fn when_done(client: &Client, channel: ChannelId) -> Result<()> {
    let shop: Shop = client.stored(&key(channel)).await?.unwrap_or_default();
    let now = OffsetDateTime::now_utc();
    let Some(done) = shop.printer.done_at(now) else {
        return Ok(());
    };
    tokio::time::sleep((done - now).unsigned_abs()).await;
    if let Printing::Done { what } = shop.printer.now(done) {
        let news = format!("**{what}** is done and still warm. The bed is free.");
        client.post(channel, news).await?;
    }
    Ok(())
}

/// Where a channel's shop is kept.
fn key(channel: ChannelId) -> String {
    format!("shop:{channel}")
}
