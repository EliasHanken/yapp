//! Lines that come live ([`LINES_LIVE`](crate::version::LINES_LIVE),
//! docs/plans/2026-12-25-lines-and-charts.md, section 3): a log that's followed as it's
//! written, on a sheet the panel's page says is [`live`](crate::lines::Sheet::live). They never
//! stand on the page and are never stored: the server holds the newest in memory while
//! somebody looks, and passes them on.
//!
//! - **An app** asks `GET …/panels/{installation}/{panel_id}/lines/{sheet}?run=&after=`
//!   ([`LinesAnswer`]) when someone turns to the sheet, asks again every minute while they look,
//!   and sends `DELETE` there when they turn away. New lines come as
//!   [`PanelLines`](crate::gateway::ServerFrame::PanelLines).
//! - **The bot** hears [`Watching`](crate::bot_gateway::BotServerFrame::Watching) when the
//!   first one looks and when the last one is gone, and sends its lines to `POST
//!   /v1/bot/channels/{id}/panels/{panel_id}/lines/{sheet}` ([`SendLinesRequest`]): with `start`
//!   first, from the last few it has. `409` says that nobody looks (any more): it stops until
//!   it hears again.
//! - **Who may look**: those who may manage channels, and everyone who reads the channel once
//!   one of them opened that sheet to them (`PUT` there, [`OpenLinesRequest`]). Those who look
//!   see each other, blocked or invisible ones too: the app says so before somebody looks.
//!
//! # Numbers
//!
//! A bot's lines are numbered from 1 in each `run`, those it skipped too. A [`LinesPart`] tells of
//! the numbers from `first - skipped` on. If that's not the one after the last an app has, it
//! missed something: it asks again with the `run` and the number it has (`after`). In an
//! answer it missed nothing: what comes before wasn't for them, as it was sent before the sheet
//! was opened.
//!
//! Lists of who looks are numbered too (`watching_rev`), and the highest is the newest. An app
//! that asks too often gets `429`, and stays among those who look until it may again.

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

use crate::lines::Line;

/// The most lines the server holds of one sheet; the oldest go first.
pub const LINES_HELD: usize = 500;
/// What they may weigh together, as JSON.
pub const LINES_HELD_BYTES: usize = 128 * 1024;
/// The most a bot may send at once, in bytes.
pub const LINES_SENT_BYTES: usize = 16 * 1024;

/// Lines that follow one another.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinesPart {
    /// The number of the first of `lines`, or the next one's if there are none.
    pub first: u64,
    /// So many before it are gone: the bot left them out, or the server let go of them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped: u64,
    pub lines: Vec<Line>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// `GET …/panels/{installation}/{panel_id}/lines/{sheet}?run=&after=`: what's on a live sheet
/// after the line the app has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LinesAnswer {
    /// You look at it now.
    Live {
        /// Another one than the app has means that the lines begin anew: it drops its own.
        run: u64,
        /// From the oldest; more than one if lines are gone in between.
        parts: Vec<LinesPart>,
        /// Who looks at it now, you too.
        watching: Vec<UserId>,
        /// The number of that list, as in
        /// [`PanelWatching`](crate::gateway::ServerFrame::PanelWatching).
        watching_rev: u64,
    },
    /// Only those who may manage channels see it.
    NotForYou,
    /// As many as may look at once do: at this sheet, in this community, on this server, or on
    /// your devices.
    Full,
    /// An answer a newer server gives: the app says that this sheet needs a newer YAPP.
    #[serde(other)]
    Unknown,
}

/// `POST /v1/bot/channels/{id}/panels/{panel_id}/lines/{sheet}`: what's new, the newest last.
/// The server reads the raw JSON, so its answer can name every line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendLinesRequest {
    /// These begin a new run: what was on the sheet goes. After the bot heard that somebody
    /// looks, when its program started again, or to clear the sheet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
    /// How many it left out just before these, to keep up.
    #[serde(default, skip_serializing_if = "is_none_skipped")]
    pub skipped: u32,
    pub lines: Vec<Line>,
}

fn is_none_skipped(n: &u32) -> bool {
    *n == 0
}

/// `PUT /v1/channels/{id}/panels/{installation}/{panel_id}/lines/{sheet}`: who may look at that
/// live sheet. Each one starts closed, also one that the bot adds later. Those it's opened to get
/// what the bot sends from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenLinesRequest {
    /// Everyone who reads the channel; else only those who may manage channels.
    pub everyone: bool,
}
