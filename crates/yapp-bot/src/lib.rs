//! `yapp-bot`: build YAPP bots in Rust (M3, ADR-0016).
//!
//! A bot is an app installed into a workspace. It gets **events** (what happened, as far
//! as its scopes and channels allow) by the **bot gateway**, a WebSocket it opens itself,
//! or by **signed webhooks**; it answers through the **bot API** with its token.
//!
//! - [`Bot`]: handlers for commands, buttons, selects and other events, and
//!   [`Bot::run`] to run them on the gateway ([`gateway`]: resumes after a drop and
//!   reconnects with backoff) or [`Bot::handle_webhook`] behind any HTTP server.
//! - [`Interaction`]: someone used the bot; answer once, in the channel or only to them. A
//!   handler that takes longer than three seconds gets two minutes by itself.
//! - [`Message`] and [`Card`]: what the bot says, with buttons, and a card that can show
//!   a time, a progress bar or who's in.
//! - [`Panel`], [`PanelPage`], [`Row`] and [`Sheet`]: a page the bot keeps on a tab beside a
//!   channel's chat ([`panel`]). [`LiveLines`]: a log on it that people follow as it's written.
//! - [`Client`]: the bot API (post, edit, delete, react, list members, set a widget,
//!   keep small values between runs).
//! - [`games`]: a game's own program, at the tables where people play it.
//! - [`voice`]: what a bot that plays sound in voice rooms hears and asks. It plays with
//!   `yapp-bot-voice`.
//! - [`webhook`]: verifying a webhook's signature (constant time, both secrets during a
//!   rotation, a five-minute replay window).
//! - [`types`]: the event and widget types, from `yapp-protocol`.
//! - [`tls`]: the TLS configuration the client uses, for tools that make their own
//!   connections to the same server (as `yapp-cli app dev` does).
//!
//! **Secrets are never printed.** [`BotToken`] and [`WebhookSecret`] have a redacting
//! `Debug` and no `Display`; errors never carry them. Read the token from an
//! environment variable or a `0600` file ([`BotToken::from_env`],
//! [`BotToken::from_file`]), never from a command-line flag. The gateway sends the token
//! in its opening request's header, never in a frame. One caution about logs: the
//! WebSocket library logs that request, headers included, at `trace`, so keep
//! `tungstenite` at `info` or quieter (the demo bot and `yapp-cli app new`'s template
//! do).

pub mod api;
pub mod bot;
pub mod card;
pub mod dedup;
pub mod error;
pub mod games;
pub mod gateway;
pub mod interaction;
mod later;
pub mod message;
pub mod panel;
pub mod secret;
pub mod tls;
pub mod voice;
pub mod webhook;

pub use api::{Client, Page};
pub use bot::{Bot, Dispatched};
pub use card::{Card, TestRun};
pub use error::{Error, Result};
pub use interaction::Interaction;
pub use later::WENT_WRONG;
pub use message::Message;
pub use panel::{Chart, Line, LinesWriter, LiveLines, Panel, PanelPage, Point, Row, Sheet};
pub use secret::{BotToken, WebhookSecret};
pub use voice::{HearsVoice, VoiceNews};
pub use webhook::{WebhookRequest, WebhookVerifier};

/// The wire types a bot handles, from `yapp-protocol` (not copies, so they can't drift).
pub mod types {
    pub use yapp_domain::AgentStopId;
    pub use yapp_domain::{
        AppId, ChannelId, ClientMessageId, DeliveryId, DocChange, DocEditId, DocId, DocPictureId,
        InstallationId, InteractionId, MessageId, UserId, WorkspaceId,
    };
    pub use yapp_protocol::agent_doing::{
        AgentDoingKind, HOLDS_FOR_S, MOST_HELPERS, SayAgentDoingRequest, helpers_of,
    };
    pub use yapp_protocol::agent_offer::{
        AgentEffortDto, AgentModelDto, AgentWay, MODEL_ID_CHARS, MODEL_NAME_CHARS, MOST_EFFORTS,
        MOST_MODELS, SayAgentOfferRequest, wrong_with_models, wrong_with_picks,
    };
    pub use yapp_protocol::agent_stops::BotStopDto;
    pub use yapp_protocol::agent_tabs::{
        FileIs, JobFile, JobFiles, JobHow, JobMade, JobPage, JobStep, LinesChanged, MakeTabRequest,
        StepCount, StepHow,
    };
    pub use yapp_protocol::agents::{
        AgentDocDto, AgentDocResponse, AgentReadersDto, COMPUTER_LABEL_CHARS, ChangeDocRequest,
        MAX_AGENT_PICTURE_BYTES, MakePageRequest,
    };
    pub use yapp_protocol::apps::BotSelfDto;
    pub use yapp_protocol::bot::{BotAuthorDto, BotHistoryResponse, BotMemberDto, BotMessageDto};
    pub use yapp_protocol::bot_voice::{BotVoiceRoomDto, PlaceEnded, PlaceResponse, SpeakPass};
    pub use yapp_protocol::docs::{DocPictureDto, picture_address};
    pub use yapp_protocol::events::{
        AppInstalledData, AppUninstalledData, EVENT_VERSION, Event, EventEnvelope,
        MemberJoinedData, MessageDeletedData, MessageEventData, ReactionAddedData,
    };
    pub use yapp_protocol::http::ErrorCode;
    pub use yapp_protocol::interactions::{
        ButtonStyle, CardDto, ChannelRefDto, ComponentDto, InteractionAction, InteractionData,
        NoteDto, OptionValue, OptionValueDto, SelectDto, SelectOptionDto,
    };
    pub use yapp_protocol::lines::{Ink, LineMark};
    pub use yapp_protocol::panels::{
        BotPanelDto, PageProblem, PanelEventData, PanelState, RowIcon, RowTone, SetPanelResponse,
    };
    pub use yapp_protocol::version::{
        AGENTS_DOING, AGENTS_PAGES, AGENTS_READERS, AGENTS_STOP, AGENTS_TAB, AGENTS_TAB_2,
        AGENTS_WAYS, BOT_FORWARDED, MESSAGE_CARDS_2,
    };
    pub use yapp_protocol::widgets::{KeyValueRow, WidgetDto, WidgetNode};
}
