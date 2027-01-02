//! Make your own ([`APPS_MAKE`](crate::version::APPS_MAKE), docs/plans/2026-12-23-app-panels.md,
//! section 7): someone who can't write a manifest says a name and a channel, the server makes
//! the app, and a code links the computer that runs its program.
//!
//! For people: `POST /v1/channels/{id}/panels/make` ([`MakePanelRequest`]), `GET` and `POST
//! /v1/installations/{id}/link` ([`AppLinkDto`], [`LinkCodeDto`]), and `POST
//! /v1/installations/{id}/writes` and `/games`: its bot may write in the chat, or be the program of
//! the games that name it ([`RunGamesRequest`], [`InstallationDto::games`](crate::apps::InstallationDto::games)).
//! For people who want a bot that answers ([`APPS_ANSWER`](crate::version::APPS_ANSWER)): `POST
//! /v1/channels/{id}/bots/make` ([`MakeBotRequest`]), `GET /v1/installations/{id}/bot`
//! ([`MadeBotDto`]) and `POST /v1/installations/{id}/open`.
//! For the helper on that computer, without signing in: `POST
//! /v1/app-links` ([`TradeCodeRequest`]).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, GameId, InstallationId, UserId};

use crate::http::Redacted;
use crate::keys::Proof;

/// The longest a computer's name may be.
pub const COMPUTER_CHARS: usize = 40;

/// `POST /v1/channels/{id}/panels/make`: an app with one panel, which whoever makes it tries
/// in this channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakePanelRequest {
    /// The panel's name on its tab, and the bot's too, unless `bot` says another.
    pub name: String,
    /// The bot's name, if it isn't the panel's: "Print room" keeps the tab "Printers".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// The bot may write messages in the chat too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes: bool,
    /// Asked for ([`crate::keys`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// What was made, and the code that links a computer to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadePanelResponse {
    pub installation_id: InstallationId,
    pub panel_id: String,
    pub link: LinkCodeDto,
}

/// `POST /v1/installations/{id}/games`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunGamesRequest {
    /// The games that whoever says yes was shown. If others name the app by now, they're to look
    /// again (`409`).
    pub games: Vec<GameId>,
}

/// `POST /v1/channels/{id}/bots/make`: a bot with one command. It reads nothing that's written in
/// the chat, and only whoever makes it can use it until they open it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MakeBotRequest {
    pub name: String,
    /// What people type after the `/`, if it isn't the name in plain letters
    /// ([`yapp_domain::command_name`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Its answers may be for everyone in the channel too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes: bool,
    /// Asked for ([`crate::keys`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

/// What was made, and the code that links a computer to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBotResponse {
    pub installation_id: InstallationId,
    /// What people type, without the `/`.
    pub command: String,
    pub link: LinkCodeDto,
}

/// `GET /v1/installations/{id}/bot`, for its maker alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBotDto {
    pub command: String,
    /// Only its maker can use it so far.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trying: bool,
    /// When its program was last there, to about a minute. None before the first time.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heard_at: Option<OffsetDateTime>,
}

/// `POST /v1/installations/{id}/link` with a [`ProofRequest`](crate::keys::ProofRequest): a code
/// for one computer, shown this once. The code before it ends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCodeDto {
    /// `K7QM-4M2B`.
    pub code: String,
    #[serde(with = "time::serde::rfc3339")]
    pub runs_out_at: OffsetDateTime,
}

impl std::fmt::Debug for LinkCodeDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkCodeDto")
            .field("code", &Redacted)
            .field("runs_out_at", &self.runs_out_at)
            .finish()
    }
}

/// `GET /v1/installations/{id}/link`, for the app's maker alone: how linking it is going.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLinkDto {
    /// A code waits to be used, until then.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub code_runs_out_at: Option<OffsetDateTime>,
    /// The computer that has the bot's token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<LinkedComputerDto>,
    /// Where its panel is, if whoever asks sees it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<MadeWhereDto>,
}

/// The computer that used the last code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedComputerDto {
    /// As it calls itself.
    pub name: String,
    #[serde(with = "time::serde::rfc3339")]
    pub linked_at: OffsetDateTime,
    /// The panel got a page since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sent_a_page: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeWhereDto {
    pub channel_id: ChannelId,
    pub panel_id: String,
}

/// `POST /v1/app-links`: trade a code for its bot's token. Small letters, spaces and dashes in
/// the code don't matter.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TradeCodeRequest {
    pub code: String,
    /// What the computer calls itself, up to [`COMPUTER_CHARS`]: shown to the app's maker.
    pub computer: String,
}

impl std::fmt::Debug for TradeCodeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeCodeRequest")
            .field("code", &Redacted)
            .field("computer", &self.computer)
            .finish()
    }
}

/// The token, shown this once. The one before it stops working.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeCodeResponse {
    pub token: String,
    pub installation_id: InstallationId,
    /// The app's name.
    pub name: String,
    /// Who made it, and the code. The program is told, so that a button can be for them alone.
    pub maker: UserId,
}

impl std::fmt::Debug for TradeCodeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeCodeResponse")
            .field("token", &Redacted)
            .field("installation_id", &self.installation_id)
            .field("name", &self.name)
            .field("maker", &self.maker)
            .finish()
    }
}
