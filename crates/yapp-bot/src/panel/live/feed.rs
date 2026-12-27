//! Sends a bot's live lines, while somebody looks.
//!
//! The rules:
//! 1. **One task for a channel's lines while somebody looks there.** It runs what's followed
//!    ([`LiveLines::while_watched`]) and sends; both end with it.
//! 2. **One post at a time for a sheet.** Lines are gathered for half a second, so the server
//!    gets two posts a second at most. Only the last lines for somebody who just came go at
//!    once.
//! 3. **The server says that nobody looks (`409`):** it ends, until the server says otherwise.
//!    If it said so already while that answer was on its way, it goes on with a beginning.
//! 4. **The server can't be reached, or says to wait:** it waits, and what wasn't sent counts
//!    as left out. If that was the beginning, the last lines go again.
//! 5. **The server won't have the lines:** they're dropped, and the log says why.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::{Id, JoinSet};
use tokio::time::{Instant, sleep, sleep_until};
use yapp_domain::ChannelId;
use yapp_protocol::live_lines::SendLinesRequest;

use super::{LinesWriter, LiveLines, Next};
use crate::api::Client;
use crate::error::{Error, Result};

/// How long lines are gathered before they're sent: the server takes two posts a second for
/// a sheet.
const GATHER: Duration = Duration::from_millis(500);
/// After the server couldn't be reached, or failed.
const TRY_AGAIN: Duration = Duration::from_secs(2);
/// If the server says to wait, but not how long.
const WAIT: Duration = Duration::from_secs(1);

/// What sending lines takes of the server.
pub(crate) trait Server: Clone + Send + Sync + 'static {
    fn send_lines(
        &self,
        channel: ChannelId,
        panel: &str,
        sheet: &str,
        lines: &SendLinesRequest,
    ) -> impl Future<Output = Result<()>> + Send;
}

impl Server for Client {
    async fn send_lines(
        &self,
        channel: ChannelId,
        panel: &str,
        sheet: &str,
        lines: &SendLinesRequest,
    ) -> Result<()> {
        Client::send_lines(self, channel, panel, sheet, lines).await
    }
}

/// Send the lines of `all` wherever somebody looks, for as long as this is polled. `bell` rings
/// when the server said something about who looks.
pub(crate) async fn keep<S: Server>(all: &[LiveLines], server: &S, bell: &Notify) -> Infallible {
    let mut tasks = JoinSet::new();
    let mut theirs: HashMap<Id, (usize, ChannelId)> = HashMap::new();
    loop {
        for (i, lines) in all.iter().enumerate() {
            for channel in lines.to_keep() {
                let task = tasks.spawn(watched(lines.clone(), channel, server.clone()));
                theirs.insert(task.id(), (i, channel));
            }
        }
        tokio::select! {
            () = bell.notified() => {}
            Some(ended) = tasks.join_next_with_id() => {
                let (task, broke) = match ended {
                    Ok((task, ())) => (task, false),
                    Err(e) => (e.id(), true),
                };
                let Some((i, channel)) = theirs.remove(&task) else {
                    continue;
                };
                if broke {
                    let (panel, sheet) = (all[i].panel(), all[i].sheet());
                    tracing::error!(panel, sheet, %channel,
                        "what follows a bot's live lines broke: none come until somebody looks anew");
                }
                all[i].kept_no_more(channel, broke);
            }
        }
    }
}

/// Somebody looks at `lines` in `channel`: follow and send until nobody does.
async fn watched<S: Server>(lines: LiveLines, channel: ChannelId, server: S) {
    let sending = send(&lines, channel, &server);
    let Some(follow) = &lines.follow else {
        return sending.await;
    };
    lines.forget(channel);
    let to = LinesWriter {
        lines: lines.clone(),
        channel,
    };
    let following = follow(to);
    tokio::pin!(sending);
    tokio::select! {
        () = &mut sending => {}
        // The log ended: what it wrote still goes out.
        () = following => sending.await,
    }
}

async fn send<S: Server>(lines: &LiveLines, channel: ChannelId, server: &S) {
    let wake = lines.wake(channel);
    // Not before: the server takes the next post only then.
    let mut free = Instant::now();
    loop {
        match lines.next(channel) {
            Next::Stop => return,
            Next::Wait => {
                wake.notified().await;
                continue;
            }
            Next::Gather => sleep(GATHER).await,
            Next::Send => sleep_until(free).await,
        }
        let Some(sent) = lines.take(channel) else {
            continue;
        };
        free = Instant::now() + GATHER;
        let (panel, sheet) = (lines.panel(), lines.sheet());
        let Err(e) = server.send_lines(channel, panel, sheet, &sent).await else {
            continue;
        };
        match e {
            // Nobody looks, or there's no such sheet any more.
            Error::Api {
                status: 404 | 409, ..
            } => {
                if lines.nobody_looks(channel) {
                    return;
                }
            }
            Error::Api {
                status: 429,
                retry_after,
                ..
            } => {
                lines.lost(channel, &sent);
                sleep(retry_after.unwrap_or(WAIT)).await;
            }
            e if e.is_trouble() => {
                tracing::debug!(panel, sheet, error = %e, "live lines didn't get through");
                lines.lost(channel, &sent);
                sleep(TRY_AGAIN).await;
            }
            // The bot may not, whatever it sends.
            Error::Api {
                status: 401 | 403, ..
            } => {
                tracing::warn!(panel, sheet, error = %e, "this bot may not send live lines");
                return lines.give_up(channel);
            }
            e => {
                tracing::warn!(panel, sheet, error = %e, "the server won't have these live lines");
                let dropped = SendLinesRequest {
                    start: false,
                    ..sent
                };
                lines.lost(channel, &dropped);
            }
        }
    }
}
