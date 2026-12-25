//! A panel with a log that comes live, for as long as somebody watches it and the bot runs
//! ([`super::bot`]): what a made-up game server prints, faster now and then, and now and then
//! something's wrong.

use std::time::Duration;

use yapp_bot::{Line, LiveLines};
use yapp_protocol::lines::{Ink, LineMark, Sheet};
use yapp_protocol::widgets::WidgetNode;

use super::text;

/// The channel with it.
pub const LIVE: &str = "panels-live";

pub(super) const PANEL: &str = "console";
const LOG: &str = "log";
/// What's there already for whoever comes to watch.
const BEFORE: u32 = 60;

pub(super) fn page() -> Vec<WidgetNode> {
    let sheet = Sheet {
        id: LOG.into(),
        title: "Game log".into(),
        live: true,
        ..Sheet::default()
    };
    vec![
        text("What the game server prints, as it's written."),
        WidgetNode::Lines {
            sheets: vec![sheet],
        },
    ]
}

pub(super) fn log() -> LiveLines {
    LiveLines::new(PANEL, LOG).while_watched(|to| async move {
        let mut i = 0;
        loop {
            to.write(line(i));
            if i >= BEFORE {
                let pause = if i % 40 < 12 { 60 } else { 900 };
                tokio::time::sleep(Duration::from_millis(pause)).await;
            }
            i += 1;
        }
    })
}

fn line(i: u32) -> Line {
    let time = format!("20:{:02}:{:02} ", 34 + i / 60 % 26, i % 60);
    let begun = |level: &str, ink| Line::new("").ink(time.clone(), Ink::Soft).ink(level, ink);
    let info = |words: String| begun("INFO ", Ink::Teal).text(words);
    match i {
        _ if i % 50 == 47 => begun("ERROR", Ink::Red)
            .text(" Couldn't save the world: the disk is full")
            .mark(LineMark::Bad),
        _ if i % 11 == 6 => {
            begun("WARN ", Ink::Yellow).text(format!(" Can't keep up, {} ticks behind", i % 90))
        }
        _ if i % 7 == 2 => info(format!(" Mira found {} diamonds", i % 5 + 2)),
        _ => info(format!(
            " Tick {} took {} ms",
            18_000 + i * 20,
            9 + i * 7 % 23
        )),
    }
}
