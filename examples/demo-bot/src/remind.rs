//! `/remind who when [what]`: a reminder for someone in the workspace, posted in the
//! channel when it's due. Its options are typed (M3 slice 11): the server has already
//! checked that `who` is a member and `when` a time ahead within a year, so the bot
//! only reads them. Reminders live in memory: a demo, they're gone if the bot restarts.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::{BotMemberDto, ChannelId};
use yapp_bot::{Client, Interaction, Message, Result};

/// The most reminders waiting at once, so a busy channel can't pile up timers.
pub const MAX_WAITING: usize = 200;

/// The reminders waiting, shared by every use of the command.
#[derive(Clone, Default)]
pub struct Waiting(Arc<AtomicUsize>);

/// `/remind`.
pub async fn command(waiting: Waiting, i: Interaction) -> Result<()> {
    let (Some(who), Some(at)) = (i.person_option("who").cloned(), i.time_option("when")) else {
        return i
            .reply_private("Say who and when, like /remind @bob tomorrow 9:00 stretch")
            .await;
    };
    let what = i.text_option("what").unwrap_or("this").to_owned();
    if waiting.0.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
        waiting.0.fetch_sub(1, Ordering::SeqCst);
        return i
            .reply_private("Too many reminders are waiting. Try again later.")
            .await;
    }
    let from = i.user().display_name.clone();
    let wait: Duration = (at - OffsetDateTime::now_utc())
        .try_into()
        .unwrap_or_default();
    let (client, channel) = (i.client().clone(), i.channel_id());
    let said = confirmation(&who, wait);
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        remind(&client, channel, &who, &from, &what).await;
        waiting.0.fetch_sub(1, Ordering::SeqCst);
    });
    i.reply_private(said).await
}

async fn remind(client: &Client, channel: ChannelId, who: &BotMemberDto, from: &str, what: &str) {
    if let Err(e) = client.post(channel, reminder(who, from, what)).await {
        tracing::warn!("posting a reminder: {e}");
    }
}

/// What's posted when it's due.
pub fn reminder(who: &BotMemberDto, from: &str, what: &str) -> Message {
    Message::text(format!(
        "@{}, {from} asked me to remind you: {what}",
        who.username
    ))
}

/// What the person who set it sees: when, from now (the bot doesn't know their zone).
pub fn confirmation(who: &BotMemberDto, wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    let (n, unit) = match minutes {
        0..60 => (minutes, "minute"),
        60..2880 => ((minutes + 30) / 60, "hour"),
        _ => ((minutes + 720) / 1440, "day"),
    };
    let plural = if n == 1 { "" } else { "s" };
    format!("I'll remind @{} in {n} {unit}{plural}.", who.username)
}

#[cfg(test)]
mod tests {
    use yapp_bot::types::UserId;

    use super::*;

    fn bob() -> BotMemberDto {
        BotMemberDto {
            id: UserId::new(),
            username: "bob".into(),
            display_name: "Bob".into(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn a_reminder_mentions_who_and_says_who_asked() {
        assert_eq!(
            reminder(&bob(), "Alice", "stretch").body,
            "@bob, Alice asked me to remind you: stretch"
        );
        let said = |secs| confirmation(&bob(), Duration::from_secs(secs));
        assert_eq!(said(59), "I'll remind @bob in 1 minute.");
        assert_eq!(said(25 * 60), "I'll remind @bob in 25 minutes.");
        assert_eq!(said(90 * 60), "I'll remind @bob in 2 hours.");
        assert_eq!(said(3 * 86_400), "I'll remind @bob in 3 days.");
    }
}
