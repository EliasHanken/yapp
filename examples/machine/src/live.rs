//! A log of the machine's as live lines on a panel: people follow it as it's written, and
//! nothing of it is kept. Put a [`sheet`] for it on the page, and give what [`log`] answers to
//! [`yapp_bot::Bot::live_lines`].
//!
//! The machine is asked only while somebody looks: its `follow` begins with the first one who
//! comes and ends with the last one who left.

use std::time::Duration;

use tokio::time::sleep;
use yapp_bot::{LinesWriter, LiveLines, Sheet};

use crate::state::Id;
use crate::{Line, Machine};

/// How many lines whoever comes to look gets first.
const LAST: u16 = 200;
/// How long to wait before asking a machine again that stopped telling.
const AGAIN: Duration = Duration::from_secs(5);

/// How a line of a log is shown. A log has things in it that aren't for everybody: begin with
/// [`Line::shown`], which hides the secrets and addresses it recognises.
pub type Shown = fn(&Line) -> yapp_bot::Line;

/// The sheet for the log `log` on a page, under the name `title`. At first only people who may
/// manage channels can follow it, until one of them opens it to everyone there.
pub fn sheet(log: &Id, title: &str) -> Sheet {
    Sheet::live(log.as_str(), title)
}

/// What's on the [`sheet`] of the log `log` of `machine`, on panel `panel`: its last lines, and
/// then each new one, as `shown` has them.
pub fn log(machine: Machine, log: Id, panel: &str, shown: Shown) -> LiveLines {
    LiveLines::new(panel, log.as_str())
        .while_watched(move |to| follow(machine.clone(), log.clone(), shown, to))
}

/// Somebody looks: tell `to` what's written until this is dropped.
async fn follow(machine: Machine, log: Id, shown: Shown, to: LinesWriter) {
    loop {
        match machine.follow(&log, LAST).await {
            Ok(mut following) => {
                // Its last lines come first, also the second time round.
                to.begin_anew();
                loop {
                    match following.next().await {
                        Ok(Some(line)) => to.write(shown(&line)),
                        Ok(None) => break,
                        Err(e) => {
                            tracing::warn!("following {log} ended: {e:#}");
                            break;
                        }
                    }
                }
            }
            Err(e) => tracing::warn!("{e:#}"),
        }
        sleep(AGAIN).await;
    }
}
