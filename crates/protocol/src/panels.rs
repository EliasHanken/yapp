//! Panels ([`PANELS`](crate::version::PANELS), docs/plans/2026-12-23-app-panels.md): a page
//! that a bot keeps in a channel, on a tab beside the chat. A person adds the panel, the bot
//! sends the page as blocks ([`WidgetNode`]), the server keeps the newest one, and the app
//! draws it in its own style.
//!
//! For bots: `GET /v1/bot/panels` ([`BotPanelsResponse`]) and `PUT`/`DELETE
//! /v1/bot/channels/{id}/panels/{panel_id}` ([`SetPanelRequest`]). For people: `GET`/`POST
//! /v1/channels/{id}/panels` ([`PanelsResponse`], [`AddPanelRequest`]), `GET …/available`
//! ([`AvailablePanelsResponse`]), and `GET`/`PATCH`/`DELETE …/{installation}/{panel_id}`
//! ([`PanelAnswer`], [`ChangePanelRequest`]); lines that come live are apart
//! ([`crate::live_lines`]). A press is a widget's
//! ([`InteractRequest::WidgetButton`](crate::interactions::InteractRequest::WidgetButton)),
//! with the panel's id as `widget_id`.
//!
//! Ids are never sent with a name: each reader's app names only the people its reader may see.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, Known, UserId};

use crate::agent_tabs::{JobDto, JobMadeDto, PanelJobDto};
use crate::http::UserDto;
use crate::interactions::ButtonStyle;
use crate::widgets::WidgetNode;

/// One row of [`WidgetNode::Rows`], on a panel or in a card: a person in a score list, a lift, a
/// machine, a task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelRow {
    /// The bot's own name for it, used once on the page: the app follows a row by it.
    pub id: String,
    /// A place or a day, before everything: "1", "Fri".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<RowIcon>,
    /// Shown as their picture, and their name if there's no title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Under the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// On the right: "14", "3.6 of 4 GB".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Under the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_note: Option<String>,
    /// A moment in the reader's own zone: the value if there's none, else under it, after
    /// `value_note` ("since 20:41").
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<RowTone>,
    /// How full, from 0 to 100. The bot decides what full means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar: Option<u8>,
    /// It has a beginning and an end: the app moves the bar and counts down by itself. An app
    /// from before this shows `bar`, standing still, so a bot sends that too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<Runs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<RowButton>,
}

impl PanelRow {
    /// A row with only its `id`; it needs a title or a person too.
    pub fn new(id: impl Into<String>) -> Self {
        PanelRow {
            id: id.into(),
            ..PanelRow::default()
        }
    }
}

/// From when to when something goes on: a print, a break, a countdown. What comes after only
/// the bot knows, so an app never says that it's done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Runs {
    #[serde(with = "time::serde::rfc3339")]
    pub from: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub until: OffsetDateTime,
}

/// A row's button. A press names the row, so the same `custom_id` may be on every row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowButton {
    pub custom_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "ButtonStyle::is_secondary")]
    pub style: ButtonStyle,
    /// The people it's on for ("I'm in"): they see it pressed in. What the next press does
    /// is the bot's to decide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<UserId>,
}

impl RowButton {
    /// A plain button, on for nobody.
    pub fn new(custom_id: impl Into<String>, label: impl Into<String>) -> Self {
        RowButton {
            custom_id: custom_id.into(),
            label: label.into(),
            style: ButtonStyle::default(),
            on: Vec::new(),
        }
    }
}

/// How the thing on a row is doing: the bot chooses a meaning, the app its shape and colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowTone {
    Good,
    /// Working on something.
    Busy,
    /// It runs, but something's wrong.
    Warning,
    Bad,
    /// Off on purpose.
    Off,
    /// We don't know: nobody can reach it, or no answer yet.
    Unsure,
    /// A tone a newer server knows: shown as none. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl RowTone {
    /// Every tone a bot may send, by its word.
    pub const WORDS: &[&str] = &["good", "busy", "warning", "bad", "off", "unsure"];

    /// What it says to whoever can't see its shape; nothing for one this build doesn't know.
    pub fn word(self) -> Option<&'static str> {
        Some(match self {
            RowTone::Good => "good",
            RowTone::Busy => "busy",
            RowTone::Warning => "something's wrong",
            RowTone::Bad => "bad",
            RowTone::Off => "off",
            RowTone::Unsure => "not known",
            RowTone::Unknown => return None,
        })
    }
}

/// A picture for a row, from the app's own set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowIcon {
    Person,
    People,
    Clock,
    Calendar,
    Place,
    Home,
    Car,
    Food,
    Game,
    Trophy,
    Music,
    Book,
    Computer,
    Tool,
    Money,
    Star,
    /// This and `Box` came with `panels.v2`.
    Code,
    Box,
    /// An icon a newer server knows: shown as none. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl RowIcon {
    /// Every icon a bot may send, by its word.
    pub const WORDS: &[&str] = &[
        "person", "people", "clock", "calendar", "place", "home", "car", "food", "game", "trophy",
        "music", "book", "computer", "tool", "money", "star", "code", "box",
    ];

    /// Whether only a server with `panels.v2` takes it.
    pub fn is_second(self) -> bool {
        matches!(self, RowIcon::Code | RowIcon::Box)
    }
}

/// Who sees a panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelState {
    /// Everyone who reads the channel.
    Shown,
    /// Only the person who added it sees its page.
    Trying,
    /// A state a newer server knows: an app shows no tab for it, since it may be one not
    /// everyone should see. Never sent, and refused in requests.
    #[serde(other)]
    Unknown,
}

impl Known for PanelState {
    fn is_known(&self) -> bool {
        *self != PanelState::Unknown
    }
}

/// Why a panel isn't there, or isn't running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelGone {
    /// Someone took it out of the channel.
    Removed,
    /// Its app was switched off, paused or uninstalled.
    Stopped,
    /// Its bot can't read the channel any more.
    BotLeft,
    /// A reason a newer server knows.
    #[serde(other)]
    Unknown,
}

/// `GET /v1/bot/panels`: where people added the bot's panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPanelsResponse {
    pub panels: Vec<BotPanelDto>,
}

/// One place a panel of the bot's is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotPanelDto {
    pub channel_id: ChannelId,
    /// Its id in the manifest.
    pub panel_id: String,
    pub state: PanelState,
    pub rev: u64,
}

/// `PUT /v1/bot/channels/{id}/panels/{panel_id}`: the page as it is now. The server checks
/// it with `crates/app-content`, from the raw JSON, so its answer can name every field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPanelRequest {
    pub content: Vec<WidgetNode>,
    /// For how many seconds this page holds. Older than that, it's shown as quiet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_for: Option<u32>,
}

/// The answer to [`SetPanelRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPanelResponse {
    pub rev: u64,
    /// False for the same page again: `rev` is as it was.
    pub changed: bool,
    /// Words the server changed so that the page could be shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mended: Vec<PageProblem>,
}

/// The answer to `DELETE /v1/bot/channels/{id}/panels/{panel_id}`: nothing is on it now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearPanelResponse {
    pub rev: u64,
}

/// Something about a page, for whoever makes it: where, what, and what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageProblem {
    /// `content[2].rows[0].title`.
    pub at: String,
    pub what: String,
    pub fix: String,
}

/// `GET /v1/channels/{id}/panels`: the channel's panels, without their pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelsResponse {
    pub panels: Vec<PanelDto>,
}

/// A panel in a channel. Others' trials, and panels that aren't running, are only told to
/// those who may remove them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelDto {
    pub installation_id: InstallationId,
    pub panel_id: String,
    /// From the approved manifest, or what the job of an agent's tab is called.
    pub title: String,
    pub bot: UserDto,
    pub state: PanelState,
    /// Why it isn't running, if it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<PanelGone>,
    pub rev: u64,
    /// Nobody if their account is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<UserId>,
    /// Since when the server has heard nothing new, if that's too long.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub quiet_since: Option<OffsetDateTime>,
    /// The ids of its live sheets that everyone who reads the channel may look at, not only those
    /// who may manage channels ([`crate::live_lines::OpenLinesRequest`]). One may be on its page
    /// no more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_sheets: Vec<String>,
    /// It's an agent's tab for one job, and no panel of an app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<PanelJobDto>,
}

/// `GET /v1/channels/{id}/panels/available`: what someone who manages the channel may add.
/// Those that are in the channel already, a trial too, aren't among them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailablePanelsResponse {
    pub panels: Vec<AvailablePanelDto>,
    /// How many more the channel has room for.
    pub left: u32,
}

/// A panel an installed app has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailablePanelDto {
    pub installation_id: InstallationId,
    pub panel_id: String,
    pub title: String,
    pub bot: UserDto,
    /// Whether its bot can read the channel: it must before the panel can be added.
    pub bot_reads: bool,
}

/// `GET /v1/channels/{id}/panels/{installation}/{panel_id}?rev=`: the page, or that the
/// reader has it already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelAnswer {
    Page {
        rev: u64,
        #[serde(deserialize_with = "crate::widgets::as_shown")]
        content: Vec<WidgetNode>,
        #[serde(with = "time::serde::rfc3339")]
        changed_at: OffsetDateTime,
        /// When the bot last sent it, changed or not.
        #[serde(with = "time::serde::rfc3339")]
        sent_at: OffsetDateTime,
        #[serde(
            default,
            with = "time::serde::rfc3339::option",
            skip_serializing_if = "Option::is_none"
        )]
        quiet_since: Option<OffsetDateTime>,
        /// What time it is on the server's clock, for [`PanelRow::runs`]: a reader's own may
        /// be wrong. Servers from before don't say.
        #[serde(
            default,
            with = "time::serde::rfc3339::option",
            skip_serializing_if = "Option::is_none"
        )]
        now: Option<OffsetDateTime>,
        /// More of an agent's job than `content` has room for. Nothing for any other panel, and for
        /// a tab from before this.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<JobDto>,
    },
    /// The page is still the one of the `rev` asked with.
    Unchanged {
        rev: u64,
        #[serde(with = "time::serde::rfc3339")]
        sent_at: OffsetDateTime,
        #[serde(
            default,
            with = "time::serde::rfc3339::option",
            skip_serializing_if = "Option::is_none"
        )]
        quiet_since: Option<OffsetDateTime>,
        /// Instead of the [`JobDto::made`] that came with the page: it's what this reader sees now.
        #[serde(default, skip_serializing_if = "JobMadeDto::is_empty")]
        made: JobMadeDto,
    },
    /// The bot has sent nothing yet, or took its page back.
    Nothing { rev: u64 },
    /// An answer a newer server gives: the app says that this panel needs a newer YAPP.
    #[serde(other)]
    Unknown,
}

/// `POST /v1/channels/{id}/panels`: put a panel in the channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddPanelRequest {
    pub installation_id: InstallationId,
    pub panel_id: String,
    #[serde(deserialize_with = "crate::strict::known")]
    pub state: PanelState,
}

/// `PATCH /v1/channels/{id}/panels/{installation}/{panel_id}`: show a trial to everyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePanelRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub state: PanelState,
}

/// A panel that isn't there any more, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelWent {
    pub installation_id: InstallationId,
    pub panel_id: String,
    pub why: PanelGone,
}

/// The data of `panel.added` and `panel.removed`: a hint for the bot to ask
/// `GET /v1/bot/panels` or to set its page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelEventData {
    pub channel_id: ChannelId,
    pub panel_id: String,
}
