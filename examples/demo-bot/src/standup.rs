//! `/standup`: a live widget in the channel's Details panel. The command opens today's
//! standup and shows it; the widget's **Check in** button adds whoever pressed it and
//! redraws the widget for everyone, through the interaction.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use time::{Date, OffsetDateTime};
use yapp_bot::types::{ChannelId, ErrorCode};
use yapp_bot::{Client, Error, Interaction, Result};

use crate::board::{Boards, CheckedIn, Opened, WIDGET};

/// The standups, shared by the handlers.
pub type Shared = Arc<Mutex<Boards>>;

/// How many times a redraw waits out the channel's rate limit before giving up.
const REDRAW_TRIES: u32 = 5;

/// `/standup`. Answers first (the person is waiting, and has 3 s), then draws.
pub async fn command(boards: Shared, i: Interaction) -> Result<()> {
    let (channel, client) = (i.channel_id(), i.client().clone());
    let opened = lock(&boards).open(channel, today()).0;
    match opened {
        Opened::New => {
            let who = i.user().display_name.clone();
            i.reply(format!(
                "{who} opened today's standup: check in from this channel's Details panel."
            ))
            .await?;
        }
        Opened::AlreadyOpen => {
            i.reply_private("Today's standup is open in this channel's Details panel.")
                .await?;
        }
    }
    redraw(&client, channel, &boards).await
}

/// The widget's **Check in** button. Answers first, then redraws for everyone.
pub async fn check_in(boards: Shared, i: Interaction) -> Result<()> {
    let (channel, client) = (i.channel_id(), i.client().clone());
    let checked = {
        let user = i.user();
        lock(&boards)
            .check_in(channel, today(), user.id, &user.display_name)
            .0
    };
    match checked {
        CheckedIn::New => {
            i.reply_private("You're checked in. Have a good day!")
                .await?;
            redraw(&client, channel, &boards).await
        }
        CheckedIn::Already => i.reply_private("You've already checked in today.").await,
    }
}

/// Draw `channel`'s board as it is now, out of the workspace's people. A bot may write
/// once a second in a channel, so two check-ins in the same second meet the limit: the
/// later one waits as the server asks, then draws the board as it is by then, which
/// has both.
async fn redraw(client: &Client, channel: ChannelId, boards: &Shared) -> Result<()> {
    let people = people(client).await;
    for attempt in 1..=REDRAW_TRIES {
        let Some(content) = lock(boards).board(channel).map(|b| b.widget(people)) else {
            return Ok(());
        };
        match client.set_widget(channel, WIDGET, content).await {
            Err(Error::Api {
                code: ErrorCode::RateLimited,
                retry_after,
                ..
            }) if attempt < REDRAW_TRIES => {
                tokio::time::sleep(retry_after.unwrap_or(Duration::from_secs(1))).await;
            }
            other => return other.map(drop),
        }
    }
    Ok(())
}

/// The workspace's members who aren't bots; without `members:read`, nobody beyond who
/// checked in (the bar then shows everyone done).
async fn people(client: &Client) -> usize {
    match client.members().await {
        Ok(members) => members.iter().filter(|m| !m.bot).count(),
        Err(e) => {
            tracing::warn!(error = %e, "can't count the members; the bar counts check-ins only");
            0
        }
    }
}

/// Today, in UTC: a standup is a day's.
fn today() -> Date {
    OffsetDateTime::now_utc().date()
}

fn lock(boards: &Shared) -> std::sync::MutexGuard<'_, Boards> {
    boards.lock().unwrap_or_else(PoisonError::into_inner)
}
