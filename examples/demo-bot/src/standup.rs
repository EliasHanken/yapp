//! `/standup`: a message in the channel with a card, and a live widget in its Details
//! panel, both showing who has checked in today. The command opens today's standup; the
//! **Check in** button on either adds whoever pressed it and redraws both in place.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use time::{Date, OffsetDateTime};
use yapp_bot::types::{ChannelId, ErrorCode};
use yapp_bot::{Client, Error, Interaction, Result};

use crate::board::{Boards, CheckedIn, Opened, Opening, WIDGET, day_name};

/// The standups, shared by the handlers.
pub type Shared = Arc<Mutex<Boards>>;

/// How many times a redraw waits out the channel's rate limit before giving up.
const REDRAW_TRIES: u32 = 5;

/// `/standup`, used at `now`. Answers before it draws anything else: the person is waiting, 3 s at most.
pub async fn command(boards: Shared, now: OffsetDateTime, i: Interaction) -> Result<()> {
    let (channel, client) = (i.channel_id(), i.client().clone());
    let people = people(&client).await;
    let announcement = {
        let mut boards = lock(&boards);
        match boards.open(channel, now.date()).0 {
            Opened::AlreadyOpen => None,
            Opened::New => {
                let opening = Opening {
                    who: i.user().display_name.clone(),
                    at: now,
                };
                boards.opened(channel, opening);
                boards.board(channel).and_then(|b| b.announcement(people))
            }
        }
    };
    match announcement {
        Some(message) => {
            let posted = i.reply(message).await?;
            lock(&boards).announced(channel, posted.id);
        }
        None => {
            i.reply_private("Today's standup is open in this channel's Details panel.")
                .await?;
        }
    }
    redraw(&client, channel, &boards, people).await
}

/// **Check in** at `now`, on the message or the widget. Answers first, then redraws for everyone.
pub async fn check_in(boards: Shared, now: OffsetDateTime, i: Interaction) -> Result<()> {
    let (channel, client) = (i.channel_id(), i.client().clone());
    let (checked, day) = {
        let user = i.user();
        let mut boards = lock(&boards);
        let (checked, board) = boards.check_in(channel, now.date(), user.id, &user.display_name);
        (checked, board.day)
    };
    i.reply_private(answer(checked, day, now.date())).await?;
    match checked {
        CheckedIn::New => {
            let people = people(&client).await;
            redraw(&client, channel, &boards, people).await
        }
        CheckedIn::Already => Ok(()),
    }
}

/// What whoever pressed **Check in** hears. A standup from an earlier day says which, so
/// that nobody takes it for today's.
fn answer(checked: CheckedIn, day: Date, today: Date) -> String {
    match (checked, day == today) {
        (CheckedIn::New, true) => "You're checked in. Have a good day!".into(),
        (CheckedIn::Already, true) => "You've already checked in today.".into(),
        (CheckedIn::New, false) => format!(
            "You're checked in to the standup of {}. /standup opens today's.",
            day_name(day)
        ),
        (CheckedIn::Already, false) => format!(
            "You've already checked in to the standup of {}. /standup opens today's.",
            day_name(day)
        ),
    }
}

/// Draw `channel`'s board as it is now, out of the workspace's `people`: the message's
/// card, then the widget, which is drawn whatever became of the message.
async fn redraw(client: &Client, channel: ChannelId, boards: &Shared, people: usize) -> Result<()> {
    let message = patiently(|| async {
        let shown = lock(boards)
            .board(channel)
            .and_then(|b| b.message.zip(b.announcement(people)));
        match shown {
            Some((message, now)) => match client.edit(channel, message, now).await {
                // Someone deleted it, a moderator say.
                Err(Error::Api {
                    code: ErrorCode::NotFound,
                    ..
                }) => {
                    lock(boards).message_gone(channel, message);
                    Ok(())
                }
                edited => edited.map(drop),
            },
            None => Ok(()),
        }
    })
    .await;
    let widget = patiently(|| async {
        let content = lock(boards).board(channel).map(|b| b.widget(people));
        match content {
            Some(content) => (client.set_widget(channel, WIDGET, content).await).map(drop),
            None => Ok(()),
        }
    })
    .await;
    message.and(widget)
}

/// `draw`, waiting out the channel's limit: a bot may write once a second in a channel,
/// so two check-ins in the same second meet it. The later one waits as the server asks,
/// then draws the board as it is by then, which has both.
async fn patiently<F>(mut draw: impl FnMut() -> F) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    for _ in 1..REDRAW_TRIES {
        match draw().await {
            Err(Error::Api {
                code: ErrorCode::RateLimited,
                retry_after,
                ..
            }) => tokio::time::sleep(retry_after.unwrap_or(Duration::from_secs(1))).await,
            other => return other,
        }
    }
    draw().await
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

fn lock(boards: &Shared) -> std::sync::MutexGuard<'_, Boards> {
    boards.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn a_check_in_on_an_earlier_days_standup_says_which_day() {
        let (wed, thu) = (date!(2026 - 12 - 16), date!(2026 - 12 - 17));
        assert_eq!(
            answer(CheckedIn::New, wed, wed),
            "You're checked in. Have a good day!"
        );
        assert_eq!(
            answer(CheckedIn::New, wed, thu),
            "You're checked in to the standup of Wed 16 Dec. /standup opens today's."
        );
        assert_eq!(
            answer(CheckedIn::Already, wed, thu),
            "You've already checked in to the standup of Wed 16 Dec. /standup opens today's."
        );
    }
}
