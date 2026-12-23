//! Portable YAPP client core (ADR-0005).
//!
//! Owns the local SQLite cache and outbox, the HTTP and gateway connections, and the
//! sync engine. UIs consume typed state and commands from here and never touch the
//! wire protocol or storage directly.

pub mod ai_tokens;
mod api;
mod appearance;
mod apps;
mod backlog;
pub mod cache;
pub mod call;
mod capture_prefs;
pub mod cards;
mod channel_bans;
mod client;
pub mod commands;
pub mod composer;
pub mod crash_reports;
mod custom_emoji;
mod declines;
mod developer;
mod directory;
mod dm_requests;
mod downloaded;
pub mod emoji;
mod engine;
pub mod error;
mod export;
mod fetching;
pub mod files_and_links;
mod follows;
pub mod format;
mod forums;
mod forwards;
pub mod friends;
pub mod gifs;
mod inbox;
mod input_sensitivity;
pub mod interactions;
mod kept_files;
mod landing;
mod left_at;
pub mod link_cards;
mod moderation;
mod notification_prefs;
pub mod passkeys;
pub mod paths;
mod peace;
mod pictures;
pub mod polls;
mod presence;
#[cfg(feature = "testing")]
mod pretend;
pub mod profile_extras;
mod profiles;
mod reads;
mod recovery_codes;
pub mod reminders;
mod reports;
mod rings;
pub mod role_rules;
mod roles;
mod rooms;
pub mod scheduled;
mod search;
mod sections;
pub mod server_address;
mod server_version;
mod session;
mod sound_prefs;
mod stickers;
mod threads;
mod tls;
mod tone;
mod trying_out;
pub mod two_factor;
mod typing;
mod undo_send;
pub mod updater;
mod voice;
mod voice_host;
mod voice_messages;
pub mod waves;
pub mod webhooks;
mod welcome;
mod word_filter;

pub use appearance::Appearance;
pub use call::{NoiseFallback, NoiseSuppression, NoiseSuppressionState};
pub use capture_prefs::QuickCapturePrefs;
pub use client::{
    ClientConfig, ClientEvent, ClientHandle, ConnectionState, CreatedInvite, JoinedWorkspace,
    NewAccount, Queued, SendOptions, SignedUp, WorkspaceInvite,
};
pub use custom_emoji::CustomEmojiList;
pub use error::{ClientError, UploadKind, size_text};
pub use inbox::{Inbox, InboxAbout, InboxKey, InboxPlace, InboxPlaceKind, InboxRow, InboxUndo};
pub use input_sensitivity::{InputSensitivity, THRESHOLD_MAX_DB, THRESHOLD_MIN_DB};
pub use left_at::LeftAt;
pub use notification_prefs::NotificationPrefs;
pub use pictures::{Picture, PictureHold, PictureSent, PictureTo};
pub use profiles::ProfileImage;
pub use recovery_codes::RecoveryCodes;
pub use rings::IncomingCall;
pub use search::{MAX_REVEAL_PAGES, ParsedQuery, Revealed, SearchScope, Sent};
pub use sections::{ChannelListPrefs, QUIET_AFTER_DAYS};
pub use session::TokenStore;
pub use sound_prefs::{SoundGroup, SoundPrefs};
pub use stickers::Stickers;
pub use tls::client_config as tls_client_config;
pub use trying_out::REFUSAL as TRYING_OUT;
pub use undo_send::{TakeBack, UndoSend};
pub use voice::{MOVED_PAUSE, MovedYou, VoiceChoice, VoiceInput};
pub use voice_host::{HeldBack, VoicePowers};
pub use voice_messages::VoiceSpeed;
pub use yapp_protocol::gateway::RingEnd;
