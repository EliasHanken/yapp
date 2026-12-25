//! A log of the machine's as live lines on a panel: people follow it as it's written, and
//! nothing of it is kept. Put a [`yapp_bot::Sheet::live`] with the same id on the page, and give
//! what [`log`] answers to [`yapp_bot::Bot::live_lines`].
//!
//! The machine is asked only while somebody looks: its `follow` begins with the first one who
//! comes and ends with the last one who left.

use std::time::Duration;

use tokio::time::sleep;
use yapp_bot::types::LineMark;
use yapp_bot::{LinesWriter, LiveLines};

use crate::state::Id;
use crate::watch::Sign;
use crate::{Line, Machine};

/// How many lines whoever comes to look gets first.
const LAST: u16 = 200;
/// The most characters of a line: what a sheet shows.
const LINE: usize = 400;
/// How long to wait before asking a machine again that stopped telling.
const AGAIN: Duration = Duration::from_secs(5);

/// The log `log` of `machine` for the live sheet `sheet` of panel `panel`: its last lines, and
/// then each new one. A line with one of `signs` in it is marked as what went wrong.
pub fn log(
    machine: Machine,
    log: Id,
    (panel, sheet): (&str, &str),
    signs: &'static [Sign],
) -> LiveLines {
    LiveLines::new(panel, sheet)
        .while_watched(move |to| follow(machine.clone(), log.clone(), signs, to))
}

/// Somebody looks: tell `to` what's written until this is dropped.
async fn follow(machine: Machine, log: Id, signs: &'static [Sign], to: LinesWriter) {
    loop {
        match machine.follow(&log, LAST).await {
            Ok(mut following) => {
                // Its last lines come first, also the second time round.
                to.begin_anew();
                loop {
                    match following.next().await {
                        Ok(Some(line)) => to.write(shown(&line, signs)),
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

/// A line of a log for a sheet: its words alone, without the secrets and addresses we
/// recognise ([`Line::shown`]), and marked if it has one of `signs` in it.
pub fn shown(line: &Line, signs: &[Sign]) -> yapp_bot::Line {
    let sheets = yapp_bot::Line::new(line.shown(LINE));
    match signs.iter().any(|sign| sign.is_in(&line.plain())) {
        true => sheets.mark(LineMark::Bad),
        false => sheets,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use yapp_bot::{PanelPage, Sheet};

    use super::*;

    const SIGNS: &[Sign] = &[Sign {
        words: &["/ERROR]", "Out of memory"],
        means: None,
        helps: None,
    }];

    /// How a line would stand on a page.
    fn written(raw: &str) -> String {
        let line = Line {
            at: None,
            raw: raw.to_owned(),
        };
        let sheet = Sheet::new("log", "Log").line(shown(&line, SIGNS));
        let page = PanelPage::new().lines([sheet]).into_request();
        serde_json::to_string(&page.content).unwrap()
    }

    #[test]
    fn a_line_is_shown_without_its_secrets_and_marked_if_it_went_wrong() {
        let plain = written("[20:41:07] [Server/INFO]: Mira joined from 192.0.2.7");
        assert!(plain.contains(r#""lines":["[20:41:07] [Server/INFO]: Mira joined from hidden"]"#));
        let wrong = written("[20:41:09] [Server/\u{1b}[31mERROR]: Out of memory");
        assert!(wrong.contains(r#""mark":"bad""#), "{wrong}");
        assert!(wrong.contains("[Server/ERROR]: Out of memory"), "{wrong}");
        // A player who writes the words isn't the game.
        let said = written("[20:41:10] [Server/INFO]: <Robin> Out of memory lol");
        assert!(!said.contains("mark"), "{said}");
    }
}
