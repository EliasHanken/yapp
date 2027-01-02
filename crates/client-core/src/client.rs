//! The public client API that UIs and the CLI use.

use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use reqwest::Body;
use time::OffsetDateTime;
use tokio::sync::{Notify, broadcast, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;
use yapp_domain::{
    AttachmentId, BodyError, ChannelId, ChannelKind, ChannelMedium, ChannelName, ClientMessageId,
    DisplayName, InviteId, MAX_ATTACHMENTS_PER_MESSAGE, MessageBody, MessageId, NewPassword,
    PasskeyId, ReactionEmoji, RecoveryBatchId, Role, Seq, SessionId, UserId, Username, WorkspaceId,
    WorkspaceName,
};
use yapp_protocol::http::{
    AccountDto, AttachmentDto, CreateInviteRequest, CreateWorkspaceInviteRequest, ErrorCode,
    GifChange, InviteDto, InvitePreviewRequest, InvitePreviewResponse, ListInvitesResponse,
    LoginResponse, MemberDto, MessageDto, RecoverRequest, RegisterRequest, SessionDto, UserDto,
};
use yapp_protocol::roles::WentRoleDto;
use yapp_protocol::version::app_features;

use crate::account_key::AccountKey;
use crate::alone::AloneTimes;
use crate::api::{self, Api, ApiError, Page, Token, Upload};
use crate::app_settings::AppSettings;
use crate::cache::{
    Cache, DirectView, MessageView, Mute, SearchHit, Timeline, TimelineView, WorkspaceView,
};
use crate::call::{CallEngine, OneCall};
use crate::downloaded;
use crate::engine::{self, Shared, now_ms};
use crate::error::{ClientError, Result, UploadKind, login_error};
use crate::hidden_notes::{StuckFile, name_of, read_to_send};
use crate::known_servers::KnownServers;
use crate::marks::List;
use crate::paths::{attachments_dir, cache_path, instance_dir};
use crate::reads::{self, PendingReads};
use crate::recovery_codes::RecoveryCodes;
use crate::server_address::is_this_computer;
use crate::session::{SavedSession, SessionStorage, TokenStore};
use crate::{kept_here, open_here};

/// How to reach a server and where to keep local data.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// e.g. `https://chat.example.org`; plain `http://` only for a server on this computer.
    pub server_origin: Url,
    pub data_dir: PathBuf,
    pub request_timeout: Duration,
    /// How often the gateway link is checked: a ping goes out each time, and a link
    /// that said nothing since the last check is dropped as dead, so a server or
    /// network that stops answering shows as offline within two checks.
    pub link_check: Duration,
    /// The settings of the whole app, which all its clients share. Without them, each account
    /// keeps its own.
    pub app_settings: Option<AppSettings>,
    /// Where the saved session lives. [`ClientConfig::new`] uses a file.
    pub token_store: TokenStore,
    /// Names this client in the User-Agent, which labels its sessions in the session
    /// list, e.g. `YAPP desktop`. The OS is appended.
    pub client_name: String,
    /// Certificates (DER) to trust besides the system's, e.g. a private certificate
    /// authority. Usually empty.
    pub extra_root_certs: Vec<Vec<u8>>,
    /// Connects the audio of the voice seat this device holds ([`crate::call`]). Without
    /// one, voice works as before, with no sound.
    pub call_engine: Option<Arc<dyn CallEngine>>,
    /// What all clients of an app share, so that one of them at a time has a call. Without it,
    /// this one's calls go on beside any others.
    pub one_call: Option<OneCall>,
    /// Makes text of speech on this computer ([`crate::speech`]). Without one, asking a bot aloud
    /// says that it isn't there.
    pub speech: Option<crate::speech::Speech>,
    /// What this app tells a server it speaks: [`app_features`]. A test names more, to try
    /// what's still switched off.
    pub features: Vec<&'static str>,
    /// How long you stay in a call alone before you leave it by yourself.
    pub alone: AloneTimes,
}

impl ClientConfig {
    pub fn new(server_origin: Url, data_dir: PathBuf) -> Self {
        Self {
            server_origin,
            data_dir,
            request_timeout: Duration::from_secs(10),
            link_check: Duration::from_secs(10),
            app_settings: None,
            token_store: TokenStore::File,
            client_name: "YAPP".into(),
            extra_root_certs: Vec::new(),
            call_engine: None,
            one_call: None,
            speech: None,
            features: app_features(),
            alone: AloneTimes::default(),
        }
    }
}

/// An account to create with an invite.
pub struct NewAccount<'a> {
    /// The invite link, or just its code.
    pub invite: &'a str,
    pub username: &'a str,
    pub display_name: &'a str,
    pub password: &'a str,
}

/// A link a workspace's owner or admin makes ([`ClientHandle::create_workspace_invite`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInvite {
    pub max_uses: u32,
    pub expires_in_hours: u32,
    /// It also creates accounts: the owner only, where
    /// [`may_make_sign_up_links`](ClientHandle::may_make_sign_up_links) says so.
    pub creates_accounts: bool,
    /// The public channel people who use it open first.
    pub landing: Option<ChannelId>,
}

impl WorkspaceInvite {
    /// A link that lets existing accounts join.
    pub fn join_link(max_uses: u32, expires_in_hours: u32) -> WorkspaceInvite {
        WorkspaceInvite {
            max_uses,
            expires_in_hours,
            creates_accounts: false,
            landing: None,
        }
    }

    /// A link that also lets people without an account sign up.
    pub fn sign_up_link(max_uses: u32, expires_in_hours: u32) -> WorkspaceInvite {
        WorkspaceInvite {
            creates_accounts: true,
            ..WorkspaceInvite::join_link(max_uses, expires_in_hours)
        }
    }
}

/// A workspace joined with a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinedWorkspace {
    pub workspace: WorkspaceId,
    /// The channel the link names, if it's still there and public: open it first.
    pub landing: Option<ChannelId>,
}

/// A new account, signed in, with its recovery codes to show once (none from a server
/// that makes none).
pub struct SignedUp {
    pub client: ClientHandle,
    pub recovery_codes: Option<RecoveryCodes>,
}

impl std::fmt::Debug for SignedUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedUp")
            .field("user", &self.client.user().username)
            .field("recovery_codes", &self.recovery_codes)
            .finish()
    }
}

/// A new invite. `link` is the secret to share; the server shows it only this once.
pub struct CreatedInvite {
    pub link: String,
    pub invite: InviteDto,
}

impl std::fmt::Debug for CreatedInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedInvite")
            .field("link", &"<redacted>")
            .field("invite", &self.invite)
            .finish()
    }
}

/// What signing out left on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftHere {
    Nothing,
    /// The same account signed in here since, so all that's kept is that session's.
    SignedInSince,
    /// The account's messages, drafts and files, for the client that still uses them:
    /// another copy of the app, or the command line.
    ForAnotherClient,
}

/// Gateway connection state as a UI shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Online,
    Offline {
        retry_in_ms: u64,
    },
    /// The session is no longer valid; the user must log in again.
    AuthExpired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    Connection(ConnectionState),
    /// The server had this device connect afresh, at once, and it stayed
    /// [`ConnectionState::Online`]: what isn't told live may have changed meanwhile, as
    /// when coming online.
    Renewed,
    /// A workspace's custom emoji changed (or may have, after a reconnect): ask for them
    /// again with [`ClientHandle::custom_emoji`].
    CustomEmojiChanged {
        workspace_id: WorkspaceId,
    },
    /// Stickers were added to or removed from a collection: ask for it again with
    /// [`ClientHandle::stickers`]. After a reconnect any may have changed unnoticed.
    StickersChanged(crate::stickers::Stickers),
    /// A channel's messages changed (a root's thread summary, and reactions on replies
    /// in its threads, included).
    MessagesChanged {
        channel_id: ChannelId,
    },
    /// The replies in the thread under `root` changed: one arrived, was edited or
    /// deleted, or yours changed delivery state.
    ThreadChanged {
        channel_id: ChannelId,
        root: MessageId,
    },
    ChannelsChanged,
    /// A lockdown of the workspace started or was lifted, or your time-out there began
    /// or ended (beta slice 5b): ask [`ClientHandle::lockdown`] and
    /// [`ClientHandle::timed_out_until`] again.
    PeaceChanged {
        workspace_id: WorkspaceId,
    },
    /// Messages held for review in the workspace changed (beta slice 5b): ask
    /// [`ClientHandle::held`] again. Only to those who work on reports there.
    HeldChanged {
        workspace_id: WorkspaceId,
    },
    /// The workspace's rules started or stopped waiting for you (beta slice 6): ask
    /// [`ClientHandle::rules_pending`] again.
    WelcomeChanged {
        workspace_id: WorkspaceId,
    },
    /// Joins to the workspace are spiking: a lockdown may be wise. Only to those who
    /// may start one; only a suggestion.
    LockdownSuggested {
        workspace_id: WorkspaceId,
        joins: u32,
    },
    /// Which threads you follow, or how far you've read one, changed (here, on another
    /// device, or in the list fetched on connecting); also when a followed thread's
    /// unread may have changed by reading it here.
    ThreadFollowsChanged,
    /// You muted or unmuted a channel or conversation here, or that went back: read them
    /// again. A mute from another device comes with [`Self::ChannelsChanged`].
    MutesChanged,
    /// Where you have read the channel up to moved (here or on another device).
    ReadChanged {
        channel_id: ChannelId,
        /// It was marked unread, so the mark went back: someone looking at the channel
        /// shouldn't read it again at once.
        marked_unread: bool,
    },
    /// Someone's name or picture changed (yours included).
    UserChanged {
        user_id: UserId,
    },
    /// Someone's status changed, or yours, or we lost track of everyone's (offline).
    PresenceChanged,
    /// You blocked or unblocked someone (here, or on another device since connecting).
    BlocksChanged,
    /// The number of report groups waiting for you in a workspace changed: ask
    /// [`ClientHandle::open_reports`].
    ReportsChanged {
        workspace_id: WorkspaceId,
    },
    /// Someone joined or left a voice channel you can see, changed their mute or
    /// deafen, or started or stopped sharing or watching a share; or you did; or we lost
    /// track (offline).
    VoiceChanged,
    /// `by` disconnected you from the voice room `channel_id` (`voice.host.v1`). You may
    /// join again.
    VoiceDisconnected {
        by: UserId,
        channel_id: ChannelId,
    },
    /// The server restarted, and your call in `channel_id` didn't get through it: you're
    /// out. Joining again is yours to do.
    CallLostToRestart {
        channel_id: ChannelId,
    },
    /// Who else is typing in a channel changed (see [`ClientHandle::typing_in`]).
    TypingChanged {
        channel_id: ChannelId,
    },
    /// The audio connection for your seat changed (see [`ClientHandle::call_state`]).
    CallChanged,
    /// Who is speaking in your call changed (see [`ClientHandle::speakers`]).
    SpeakingChanged,
    /// How your call is doing changed (see [`ClientHandle::call_stats`]): at most about
    /// once a second while a call is up, and once when it ends.
    CallStatsChanged,
    /// The delays in your call changed (see [`ClientHandle::voice_delays`]): with its
    /// samples (at most about once a second), when someone's figures arrive, when
    /// someone joins or leaves it, and once when it ends.
    VoiceDelaysChanged,
    /// The microphones and speakers there are changed, or your pick, or whether your
    /// pick is missing (see [`ClientHandle::audio_devices`]).
    AudioDevicesChanged,
    /// Your noise suppression choice changed, or what runs in your call, or why that's a
    /// fallback (see [`ClientHandle::noise_suppression`] and
    /// [`ClientHandle::noise_suppression_state`]).
    NoiseSuppressionChanged,
    /// Your choice to make everyone equally loud changed (see
    /// [`ClientHandle::even_voices`]).
    EvenVoicesChanged,
    /// Your choice to have shares get quieter while people talk changed (see
    /// [`ClientHandle::quieter_shares`]).
    QuieterSharesChanged,
    /// How loud someone is for you changed, or whether you've muted them for yourself
    /// (see [`ClientHandle::person_volume`]).
    PersonVolumesChanged,
    /// How this device plays sounds in calls changed (see
    /// [`ClientHandle::soundboard_prefs`]).
    SoundboardPrefsChanged,
    /// You put a bell on a voice room or took one off (see [`ClientHandle::room_bells`]).
    RoomBellsChanged,
    /// A sound for the app to play on the speakers chosen for calls: someone played it in
    /// your call, and nobody else is heard there now. Evened out as the call would.
    PlaySound(crate::call::SoundToPlay),
    /// Someone in your call played a sound, whether or not you hear it: show who and what.
    SoundPlayed {
        by: UserId,
        /// `None` for one this device doesn't know yet.
        name: Option<yapp_domain::SoundName>,
    },
    /// Someone in your call, maybe you, threw a reaction at a spot there: show it there for a
    /// moment. Nothing keeps it.
    ReactionThrown(yapp_protocol::thrown::ReactionThrownDto),
    /// The server's games were fetched ([`ClientHandle::games`]): do as
    /// [`ClientHandle::forget_gone_games`] says.
    GamesChanged,
    /// How it goes with a game here changed ([`ClientHandle::game_now`]).
    GameNowChanged {
        game: yapp_domain::GameId,
    },
    /// Who plays what in the channels you read changed ([`ClientHandle::games_played_in`]), or
    /// where you're seen playing ([`ClientHandle::shown_game`]).
    GameSeatsChanged,
    /// The game you play isn't shown at `place`, and goes on, only yours.
    GameNotShown {
        place: crate::GamePlace,
        why: crate::NotShown,
    },
    /// What [`ClientHandle::call_sounds`] says changed.
    CallSoundsChanged,
    /// A workspace's sounds changed: ask for them again with [`ClientHandle::sounds`].
    SoundsChanged {
        workspace_id: WorkspaceId,
    },
    /// Your own screen share started, stopped or changed (see
    /// [`ClientHandle::screen_share`]).
    ShareChanged,
    /// Whom you talk aside to changed, or how that stands ([`ClientHandle::talking_aside`]),
    /// or whom you can't hear ([`ClientHandle::unheard`]).
    AsideChanged,
    /// What you ask a bot aloud changed ([`ClientHandle::asking`]), or whether you could
    /// ([`ClientHandle::speech_readiness`]), or your choices about it.
    AskChanged,
    /// What you asked aloud is over. [`ClientHandle::asking`] says so already.
    AskEnded(crate::ask::AskEnd),
    /// Sharing your terminal got further, or who watches it changed
    /// ([`ClientHandle::your_terminal`]).
    TerminalChanged,
    /// The terminal you watch of `user_id` shows something else, or how watching it goes
    /// changed ([`ClientHandle::with_terminal`], [`ClientHandle::terminal_watch`]). Said
    /// again only once you looked.
    TerminalScreen {
        user_id: UserId,
    },
    /// A new frame of a share you watch is waiting (see [`ClientHandle::share_frame`]).
    /// Said once until it's taken, however many frames come meanwhile.
    ShareFrame {
        share: crate::call::ShareId,
    },
    /// The picture of a share you watch is smaller from now on, as your connection didn't carry
    /// the large one: it kept stopping. Said once, until you open that share again.
    ShareMadeSmaller {
        share: crate::call::ShareId,
    },
    /// Your own camera turned on, off or is starting (see [`ClientHandle::camera`]).
    CameraChanged,
    /// Your camera effect changed, or why it isn't running as chosen (see
    /// [`ClientHandle::camera_effect`] and [`ClientHandle::camera_effect_fallback`]).
    CameraEffectChanged,
    /// Your choices about cameras changed (see [`ClientHandle::camera_settings`]).
    CameraSettingsChanged,
    /// Whose cameras are received changed: someone turned theirs on or off, or the
    /// [bounded](crate::call::MAX_CAMERAS) choice moved (see
    /// [`ClientHandle::received_cameras`]).
    CamerasChanged,
    /// A new frame of a camera is waiting (see [`ClientHandle::camera_frame`]). Said
    /// once until it's taken, however many frames come meanwhile.
    CameraFrame {
        user_id: UserId,
    },
    /// A call in a conversation started ringing you (`ended` is `None`; also when the
    /// conversation now rings for another call), or stopped, and why (see
    /// [`ClientHandle::incoming_calls`]). Rings are kept through a dropped connection;
    /// one that stopped meanwhile ends with `RingEnd::Unknown` on reconnecting.
    RingChanged {
        channel_id: ChannelId,
        ended: Option<yapp_protocol::gateway::RingEnd>,
    },
    /// Who declined the call in a conversation you're in, or was rung again there, changed:
    /// someone did, was, or came in, or the call ended (see [`ClientHandle::declined_in`] and
    /// [`ClientHandle::rung_again_in`]).
    DeclinesChanged {
        channel_id: ChannelId,
    },
    /// An interaction in a channel was answered or failed, or an answer only you see
    /// came or went (see [`ClientHandle::interaction`] and
    /// [`ClientHandle::answer_cards`]).
    InteractionsChanged {
        channel_id: ChannelId,
    },
    /// What apps' widgets show in a channel changed: fetch them again if shown (see
    /// [`ClientHandle::widgets`]).
    WidgetsChanged {
        channel_id: ChannelId,
    },
    /// Which panels a channel has changed: fetch the list again if shown (see
    /// [`ClientHandle::panels`]). `went` are those that aren't there any more, and why.
    PanelsChanged {
        channel_id: ChannelId,
        went: Vec<yapp_protocol::panels::PanelWent>,
    },
    /// A panel this app looked at lately has another page, `rev`: fetch it if it's shown
    /// (see [`ClientHandle::panel`]).
    PanelChanged {
        channel_id: ChannelId,
        panel: crate::panels::PanelKey,
        rev: u64,
    },
    /// There's more on a live sheet you follow, somebody came or left, or how it goes changed:
    /// read it from its [`Following`](crate::live_lines::Following).
    LiveLinesChanged(Box<crate::live_lines::LinesPlace>),
    /// A page you have open changed: what's written, who's there, where their cursors are, or
    /// how it goes. Read it from its [`LiveDoc`](crate::live_docs::LiveDoc).
    LiveDocChanged(yapp_domain::DocId),
    /// Who has which docs of a workspace open changed
    /// ([`WatchingDocs::now`](crate::live_docs::WatchingDocs::now)).
    DocsOpenChanged(WorkspaceId),
    /// There's another "Your copy", of this doc, or for `None` one less: ask again
    /// ([`ClientHandle::doc_copies`]). It comes for docs that aren't open here too.
    DocCopiesChanged(Option<yapp_domain::DocId>),
    /// Where you were mentioned in docs may have changed: ask again
    /// ([`ClientHandle::doc_mentions`]).
    DocMentionsChanged,
    /// The list of a workspace's docs changed: fetch it again if it's shown.
    DocsChanged(WorkspaceId),
    /// The answer to your press on `panel` is this message in its channel: show it to
    /// someone still on the panel. It may still be on its way here.
    TakeThere {
        channel_id: ChannelId,
        panel: crate::panels::PanelKey,
        message: MessageId,
    },
    /// Your scheduled messages changed (#165): read them with
    /// [`ClientHandle::scheduled`]. `newly_failed` are those the server has just found it
    /// can't send: say so once.
    ScheduledChanged {
        newly_failed: Vec<yapp_protocol::scheduled::ScheduledMessageDto>,
    },
    /// Your reminders changed (`reminders.v1`): read them with
    /// [`ClientHandle::reminders`]. `newly_due` came due and this device hasn't told of
    /// them yet (each is told once per device); `cleared` were due and aren't any more
    /// (cleared here or on another device, or moved), so their notifications can go.
    RemindersChanged {
        newly_due: Vec<yapp_protocol::reminders::ReminderDto>,
        cleared: Vec<yapp_domain::MessageId>,
    },
    /// What's coming changed (`events.v1`): an event, who's going, or what's yours. Read it
    /// with [`ClientHandle::coming_events`]. `newly_due` start soon or are on and this
    /// device hasn't told of them yet (each is told once per device), with an empty name if
    /// you blocked their maker; the reminders on the messages `cleared` are over or put away, so their notifications can go.
    EventsChanged {
        newly_due: Vec<Arc<yapp_protocol::channel_events::EventDto>>,
        cleared: Vec<yapp_domain::MessageId>,
    },
    /// Your message requests changed (`dm_requests.v1`): one came, got a new message,
    /// or was accepted or ignored (here or on another device), or the list was fetched
    /// on connecting. Read them with [`ClientHandle::dm_requests`].
    DmRequestsChanged,
    /// Your friends or friend requests changed (`friends.v1`): a request came, was
    /// answered or cancelled, or a friendship began or ended (here, on another device or
    /// by the other person), or the lists were fetched on connecting. Read them with
    /// [`ClientHandle::friend_lists`].
    FriendsChanged,
    /// The friend `from` waves at you. `answers`: it answers a wave of yours, so it wants
    /// none back.
    Waved {
        from: UserId,
        answers: bool,
    },
    /// What a friend is doing changed, or what they see of you (`doing.v1`). Read it with
    /// [`ClientHandle::doing_of`] and [`ClientHandle::my_doing`].
    DoingChanged,
    /// What an agent does for a job in this channel changed, or is over (`agents.doing.v1`). Read it
    /// with [`ClientHandle::agent_doing`].
    AgentDoingChanged {
        channel_id: ChannelId,
    },
    /// Your passkeys changed (`passkeys.v1`): one was added, named, used or removed, here
    /// or on another device, or the list was read for the first time. Read them with
    /// [`ClientHandle::passkeys`]; [`ClientHandle::take_passkeys_added`] says whether to
    /// tell of a new one.
    PasskeysChanged,
    /// Whoever runs the server made a recovery code for this account:
    /// [`ClientHandle::take_recovery_code_made`] says when, once.
    RecoveryCodeMade,
    /// What needs you changed ([`ClientHandle::inbox`]): something came, was finished,
    /// put back, seen or taken away, on any of your devices.
    InboxChanged,
    /// The server refused to finish these (`done`), or to put them back: they're in
    /// Activity again as it has them. Say so where it's shown.
    InboxChangeRefused {
        rows: Vec<crate::inbox::InboxKey>,
        done: bool,
    },
    /// Your export (`account.v1`) is ready, or failed: read it with
    /// [`ClientHandle::export`], save it with [`ClientHandle::download_export`].
    ExportChanged(yapp_protocol::account::ExportDto),
}

/// `text` as a message's body, which may be blank only when it carries `attachments`
/// (at most [`MAX_ATTACHMENTS_PER_MESSAGE`]).
pub(crate) fn checked_body(text: &str, attachments: &[AttachmentDto]) -> Result<String> {
    let invalid = |why: String| ClientError::InvalidMessage(why);
    let body = MessageBody::parse_optional(text).map_err(|e| invalid(e.to_string()))?;
    if body.is_none() && attachments.is_empty() {
        return Err(invalid(BodyError::Empty.to_string()));
    }
    if attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(invalid(format!(
            "a message carries at most {MAX_ATTACHMENTS_PER_MESSAGE} files"
        )));
    }
    Ok(body.map(MessageBody::into_string).unwrap_or_default())
}

/// How a message goes, beyond its channel and contents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SendOptions {
    /// Answering this message, in the same channel (or thread).
    pub reply_to: Option<MessageId>,
    /// In the thread under this message.
    pub thread_root: Option<MessageId>,
    /// With `thread_root`: in the channel too, as one message shown in both.
    pub also_in_channel: bool,
    /// Without notifying anyone (#165): no ping or mention badge; still unread.
    pub silent: bool,
    /// Undo Send: held in the outbox this long, during which
    /// [`take_back`](ClientHandle::take_back) can still stop it. Text alone: a message
    /// with files goes at once.
    pub hold: Option<Duration>,
}

/// A message just queued by [`ClientHandle::send_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    pub message: ClientMessageId,
    /// Held for Undo Send: until when, on this computer's steady clock, it can surely
    /// still be taken back (the hold started before it was saved). Offer Undo until
    /// then, however long the save took.
    pub undo_until: Option<std::time::Instant>,
}

/// A logged-in client. Clones share one engine; `shutdown` or `logout` stops it for all.
#[derive(Clone)]
pub struct ClientHandle {
    pub(crate) shared: Arc<Shared>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

/// HTTPS to any server; plain HTTP only to this computer, since a bearer token must
/// never cross a network in cleartext.
pub(crate) fn check_origin(origin: &Url) -> Result<()> {
    match origin.scheme() {
        "https" if origin.host().is_some() => Ok(()),
        "http" if is_this_computer(origin) => Ok(()),
        "http" => Err(ClientError::UnsupportedOrigin(
            "use https:// (plain http:// works only for a server on this computer)".into(),
        )),
        _ => Err(ClientError::UnsupportedOrigin(
            "a server address starts with https://".into(),
        )),
    }
}

/// The cache preference that says this device asked the account to make recovery codes.
const CODES_ASKED: &str = "recovery_codes_asked";

pub(crate) fn session_storage(config: &ClientConfig) -> SessionStorage {
    let file = instance_dir(&config.data_dir, &config.server_origin).join("session.token");
    SessionStorage::new(&config.token_store, file, &config.server_origin)
}

impl Shared {
    /// Hold `lock` from now on, or with none let go: this client is closed.
    fn hold_open(&self, lock: Option<open_here::OpenHere>) {
        *(self.open_here.lock()).unwrap_or_else(std::sync::PoisonError::into_inner) = lock;
    }

    /// The server's folder.
    fn folder(&self) -> &Path {
        self.cache_path.parent().unwrap_or(&self.cache_path)
    }

    /// Of a client that's closed: with `kept_too`, delete what this account has here, then
    /// the saved session if it's still this client's own ([`kept_here::finish`]).
    ///
    /// All of it stays if the same account signed in here since. If whose session is saved
    /// can't be told, it stays for the next start to look at, and that's an error.
    fn delete_saved(&self, kept_too: bool) -> Result<LeftHere> {
        let Some(storage) = &self.storage else {
            return Ok(LeftHere::Nothing);
        };
        let (folder, me) = (self.folder(), self.user.id);
        let own = kept_here::hash_of(self.api.token().expose());
        let (since, marked) = {
            let _alone = open_here::at_the_session(folder);
            let saved = storage.load_unless_corrupt();
            let since = saved.map(|saved| {
                saved.is_some_and(|s| s.user.id == me && kept_here::hash_of(&s.token) != own)
            });
            // Where a sign-in, which takes it away, can't come between.
            let marks = kept_too && !matches!(since, Ok(true));
            (since, marks.then(|| kept_here::mark(folder, me, &own)))
        };
        self.hold_open(None);
        if since? {
            return Ok(LeftHere::SignedInSince);
        }
        let Some(marked) = marked else {
            let _alone = open_here::at_the_session(folder);
            kept_here::delete_session(storage, &own)?;
            return Ok(LeftHere::Nothing);
        };
        kept_here::sign_out(folder, storage, me, &own, marked)
    }

    /// [`kept_here::settle`] this account's mark, once this client is closed.
    fn settle_mark(&self) {
        if let Some(storage) = &self.storage
            && let Err(e) = kept_here::settle(self.folder(), storage, self.user.id)
        {
            tracing::warn!(error = %e, "couldn't finish an account's sign-out");
        }
    }
}

pub(crate) fn http_client(config: &ClientConfig) -> Result<api::Http> {
    api::http_client(
        config.request_timeout,
        &api::user_agent(&config.client_name),
        &config.extra_root_certs,
        &config.features,
    )
}

/// How long signing out waits until what's written in docs is sent.
const DOCS_SENT_WITHIN: Duration = Duration::from_secs(2);

impl ClientHandle {
    /// Log in with a password, save the session, and start syncing. An account with
    /// two-step sign-in answers [`ClientError::TwoFactorRequired`] to a right password
    /// without a `code`: ask for it, and log in again with both. A wrong code is
    /// [`ClientError::Refused`] with [`crate::two_factor::WRONG_CODE`].
    pub async fn login(
        config: ClientConfig,
        username: &str,
        password: &str,
        code: Option<&str>,
    ) -> Result<ClientHandle> {
        check_origin(&config.server_origin)?;
        let code = code.map(crate::two_factor::checked_code).transpose()?;
        let http = http_client(&config)?;
        let resp = api::login(
            &http.client,
            &config.server_origin,
            username,
            password,
            code,
        )
        .await
        .map_err(login_error)?;
        Self::signed_in(config, http, resp, false)
    }

    /// Create an account with an invite, save its session, and start syncing. The
    /// account is created on `config`'s server; an invite link naming another server is
    /// the caller's to follow. Its recovery codes come with it, this once (none from a
    /// server that makes none).
    pub async fn register(config: ClientConfig, account: NewAccount<'_>) -> Result<SignedUp> {
        check_origin(&config.server_origin)?;
        let invite =
            yapp_protocol::invite::parse(account.invite).ok_or(ClientError::NotAnInvite)?;
        let invalid = |e: &dyn std::fmt::Display| ClientError::InvalidAccount(e.to_string());
        let username = Username::parse(account.username).map_err(|e| invalid(&e))?;
        let display_name = DisplayName::parse(account.display_name).map_err(|e| invalid(&e))?;
        let password = NewPassword::parse(account.password)
            .map_err(|e| ClientError::InvalidPassword(e.to_string()))?;
        let http = http_client(&config)?;
        let req = RegisterRequest {
            invite: invite.code,
            username: username.as_str().to_owned(),
            display_name: display_name.as_str().to_owned(),
            password: password.as_str().to_owned(),
        };
        let mut resp = api::register(&http.client, &config.server_origin, &req)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::InvalidInvite,
                    ..
                } => ClientError::InvalidInvite,
                ApiError::Status {
                    code: ErrorCode::UsernameTaken,
                    ..
                } => ClientError::UsernameTaken,
                ApiError::Status {
                    code: ErrorCode::InvalidRequest,
                    message,
                    ..
                } => ClientError::InvalidAccount(message),
                other => other.into(),
            })?;
        let codes = resp.recovery_codes.take();
        let client = Self::signed_in(config, http, resp, codes.is_some())?;
        let recovery_codes = codes.map(|c| RecoveryCodes::new(c.batch, c.recovery_codes));
        Ok(SignedUp {
            client,
            recovery_codes,
        })
    }

    /// What the invite `code` on `config`'s server is for, asked before joining or signing
    /// up with it; nothing is used. `Ok(None)` from a server too old to say; an unusable
    /// code is [`ClientError::InvalidInvite`].
    pub async fn preview_invite(
        config: ClientConfig,
        code: &str,
    ) -> Result<Option<InvitePreviewResponse>> {
        check_origin(&config.server_origin)?;
        let http = http_client(&config)?;
        let req = InvitePreviewRequest {
            code: code.to_owned(),
        };
        match api::preview_invite(&http.client, &config.server_origin, &req).await {
            Ok(preview) => Ok(Some(preview)),
            Err(e) => match ClientError::from(e) {
                ClientError::ServerOutdated => Ok(None),
                other => Err(other),
            },
        }
    }

    /// The picture on the icon of the workspace that invite leads to, asked for like
    /// [`preview_invite`](Self::preview_invite), once that said there is one.
    pub async fn invite_picture(config: ClientConfig, code: &str) -> Result<Vec<u8>> {
        check_origin(&config.server_origin)?;
        let http = http_client(&config)?;
        let req = InvitePreviewRequest {
            code: code.to_owned(),
        };
        let asked = api::invite_picture(
            &http.client,
            &config.server_origin,
            &req,
            yapp_domain::MAX_ICON_BYTES,
        );
        Ok(asked.await?)
    }

    /// Set a new password with a recovery code, when the old one is forgotten, and sign
    /// in, also with a code whoever runs the server made, after which none are left and
    /// [`ClientHandle::recovery_codes_asked`] is `false`, so the app asks for new ones.
    /// Every other session of the account ends, and two-step sign-in is turned off
    /// ([`ClientHandle::take_two_factor_turned_off`] says so once). A wrong, used or
    /// unknown code and an unknown username are all [`ClientError::InvalidRecovery`].
    pub async fn recover(
        config: ClientConfig,
        username: &str,
        recovery_code: &str,
        new_password: &str,
    ) -> Result<ClientHandle> {
        check_origin(&config.server_origin)?;
        let new = NewPassword::parse(new_password)
            .map_err(|e| ClientError::InvalidPassword(e.to_string()))?;
        let code = yapp_protocol::recovery::canonical(recovery_code)
            .ok_or(ClientError::InvalidRecovery)?;
        let http = http_client(&config)?;
        let req = RecoverRequest {
            username: username.trim().to_owned(),
            recovery_code: code,
            new_password: new.as_str().to_owned(),
        };
        let resp = api::recover(&http.client, &config.server_origin, &req)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::InvalidRequest,
                    message,
                    ..
                } => ClientError::InvalidPassword(message),
                other => other.into(),
            })?;
        let client = Self::signed_in(config, http, resp, false)?;
        // "Later", said before the password was forgotten, isn't said now.
        client.forget_codes_asked().await;
        Ok(client)
    }

    /// Save a new session and start syncing with it. `codes_unsaved`: it just signed up,
    /// and the recovery codes it was given aren't confirmed as saved yet.
    ///
    /// Nothing here waits: a sign-in that's given up is whole by then, or not here at all.
    pub(crate) fn signed_in(
        config: ClientConfig,
        http: api::Http,
        resp: LoginResponse,
        codes_unsaved: bool,
    ) -> Result<ClientHandle> {
        let landing = resp.landing_channel_id;
        let deletion_cancelled = resp.deletion_cancelled;
        let two_factor_turned_off = resp.two_factor_turned_off;
        let passkeys_removed = resp.passkeys_removed;
        let bots_and_webhooks_ended = resp.bots_and_webhooks_ended;
        let saved = SavedSession {
            token: resp.token,
            user: resp.user,
            expires_at: resp.expires_at,
            recovery_codes_unsaved: codes_unsaved,
        };
        let folder = instance_dir(&config.data_dir, &config.server_origin);
        let storage = session_storage(&config);
        let handle = Self::start(&config, http.clone(), &saved)?;
        *handle
            .shared
            .landing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            landing.map(|channel| crate::landing::Landing::new(channel, std::time::Instant::now()));
        handle
            .shared
            .deletion_cancelled
            .store(deletion_cancelled, std::sync::atomic::Ordering::Release);
        handle
            .shared
            .two_factor_turned_off
            .store(two_factor_turned_off, std::sync::atomic::Ordering::Release);
        handle.shared.bots_and_webhooks_ended.store(
            bots_and_webhooks_ended,
            std::sync::atomic::Ordering::Release,
        );
        handle
            .shared
            .passkeys
            .removed
            .store(passkeys_removed, std::sync::atomic::Ordering::Release);
        if passkeys_removed {
            handle.shared.passkey_here(false);
        }
        let me = saved.user.id;
        let replaced = {
            let _alone = open_here::at_the_session(&folder);
            let last = storage.load();
            let saved = storage.save(&saved);
            saved.map(|()| (kept_here::takes_over(&folder, me, &last), last))
        };
        match replaced {
            Ok((gave_way, last)) => {
                kept_here::make_room(&folder, &storage, gave_way);
                if let Ok(Some(last)) = last {
                    handle.end_replaced(&config, http, last);
                }
            }
            Err(e) => {
                // It would go on out of sight, and count as open.
                crate::spawning::spawn(async move {
                    if let Err(e) = handle.undo_sign_in().await {
                        tracing::warn!(error = %e, "couldn't take back a sign-in");
                    }
                });
                return Err(e);
            }
        }
        Ok(handle)
    }

    /// End the session a new sign-in replaced, at the server. Only once the new one is
    /// saved: a client still open with the old one signs out then, and has to find that
    /// what's kept here is in use ([`Shared::delete_saved`]). Tried once: if it can't be
    /// done, that session runs out by itself.
    fn end_replaced(&self, config: &ClientConfig, http: api::Http, replaced: SavedSession) {
        let origin = config.server_origin.clone();
        let api = Api::new(http, origin, Token::new(replaced.token));
        let ending = crate::spawning::spawn(async move {
            if let Err(e) = api.logout().await {
                tracing::warn!(error = %e, "could not revoke the replaced session");
            }
        });
        (self.tasks.lock())
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ending);
    }

    /// Resume the saved session, if there is a current one. Cached data is readable
    /// immediately; syncing starts in the background. Sign-outs that weren't finished are
    /// first ([`kept_here`]).
    pub async fn restore(config: ClientConfig) -> Result<Option<ClientHandle>> {
        check_origin(&config.server_origin)?;
        let at = config.clone();
        if (tokio::task::spawn_blocking(move || kept_here::settle_all(&at)).await).is_err() {
            tracing::warn!("finishing earlier sign-outs stopped");
        }
        let Some(saved) = session_storage(&config).load()? else {
            return Ok(None);
        };
        if saved.expires_at <= OffsetDateTime::now_utc() {
            return Ok(None);
        }
        let http = http_client(&config)?;
        Self::start(&config, http, &saved).map(Some)
    }

    /// What [`logout`](Self::logout) does, for a saved session that ran out:
    /// [`restore`](Self::restore) doesn't open that one. `None` if there's none.
    pub async fn logout_ended(config: ClientConfig) -> Result<Option<LeftHere>> {
        let deleting = tokio::task::spawn_blocking(move || {
            let folder = instance_dir(&config.data_dir, &config.server_origin);
            kept_here::sign_out_ended(&folder, &session_storage(&config))
        });
        deleting.await.map_err(|_| ClientError::Closed)?
    }

    fn start(config: &ClientConfig, http: api::Http, saved: &SavedSession) -> Result<ClientHandle> {
        let folder = instance_dir(&config.data_dir, &config.server_origin);
        let beside_another = open_here::is_open(&folder, saved.user.id);
        let open_here = open_here::beside_others(&folder, saved.user.id);
        let cache_file = cache_path(&config.data_dir, &config.server_origin, saved.user.id);
        let cache_was_here = cache_file.exists() && !kept_here::is_marked(&folder, saved.user.id);
        let mut cache = Cache::open(&cache_file)?;
        let known_servers = KnownServers::in_dir(&config.data_dir);
        if let Some(app_settings) = &config.app_settings {
            // From the server used last, and not from one just signed in to.
            if cache_was_here && known_servers.is_last_used(&config.server_origin) {
                app_settings.copy_from(&cache);
            }
            cache = cache.with_app_settings(app_settings.clone());
        }
        let api = Api::new(
            http,
            config.server_origin.clone(),
            Token::new(saved.token.clone()),
        );
        let shared = Self::shared(
            api,
            cache,
            saved.user.clone(),
            ConnectionState::Connecting,
            config.request_timeout,
            config.link_check,
            cache_file,
            Some(session_storage(config)),
            Some(known_servers),
            false,
        );
        shared.hold_open(open_here);
        crate::call::went_on_with::with(&shared);
        if beside_another {
            shared.voice.beside_another();
        }
        (shared.cache_was_here).store(cache_was_here, std::sync::atomic::Ordering::Release);
        // Listening before anything can happen, so nothing is missed.
        let inbox_events = shared.events.subscribe();
        let voice_events = shared.events.subscribe();
        let mut tasks = vec![
            crate::spawning::spawn(engine::gateway_loop(shared.clone())),
            crate::spawning::spawn(engine::outbox_loop(shared.clone())),
            crate::spawning::spawn(engine::hole_filler(shared.clone())),
            crate::spawning::spawn(reads::read_sync_loop(shared.clone())),
            crate::spawning::spawn(crate::inbox::watch(shared.clone(), inbox_events)),
            crate::spawning::spawn(crate::inbox::run(shared.clone())),
            crate::spawning::spawn(crate::channel_events::run(shared.clone())),
            crate::spawning::spawn(crate::games::seats::run(shared.clone())),
            crate::spawning::spawn(crate::games::scores::run(shared.clone())),
            crate::spawning::spawn(crate::profile_extras::local_time_loop(shared.clone())),
            crate::spawning::spawn(crate::alone::run(
                shared.clone(),
                config.alone,
                voice_events,
            )),
        ];
        shared.recovery_codes_unsaved.store(
            saved.recovery_codes_unsaved,
            std::sync::atomic::Ordering::Relaxed,
        );
        if let Some(speech) = config.speech.clone() {
            let language = crate::ask::language(&shared.cache);
            shared.calls.asks.set_speech(speech, language.as_deref());
        }
        if let Some(one_call) = config.one_call.clone() {
            shared.calls.share_one_call(one_call);
        }
        if let Some(call_engine) = config.call_engine.clone() {
            let commands = shared.calls.set_engine(call_engine.clone());
            tasks.push(crate::spawning::spawn(crate::call::ready::when_calm(
                shared.clone(),
                call_engine.clone(),
            )));
            tasks.push(crate::spawning::spawn(crate::call::run(
                shared.clone(),
                call_engine,
                commands,
            )));
            tasks.extend(crate::call::terminals::start(&shared));
        }
        Ok(ClientHandle {
            shared,
            tasks: Arc::new(Mutex::new(tasks)),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn shared(
        api: Api,
        cache: Cache,
        user: UserDto,
        initial: ConnectionState,
        request_timeout: Duration,
        link_check: Duration,
        cache_path: PathBuf,
        storage: Option<SessionStorage>,
        known_servers: Option<KnownServers>,
        offline: bool,
    ) -> Arc<Shared> {
        let (events, _) = broadcast::channel(1024);
        let (state, _) = watch::channel(initial);
        let friends = crate::friends::Friends::restored(&cache);
        let channel_events = crate::channel_events::ChannelEvents::restored(&cache);
        let passkeys = crate::passkeys::Passkeys::restored(&cache);
        let cancel = CancellationToken::new();
        let inbox = crate::inbox::InboxState::restored(&cache);
        let blocks = crate::moderation::Blocks::restored(&cache);
        let extras = crate::profile_extras::Mine::restored(&cache, user.id);
        Arc::new(Shared {
            account: AccountKey::new(api.base(), user.id),
            open_here: Default::default(),
            cache_was_here: Default::default(),
            api,
            cache,
            user,
            events,
            state,
            renewing: Default::default(),
            outbox_wake: Notify::new(),
            marks: Default::default(),
            pending_reads: PendingReads::default(),
            reads_wake: Notify::new(),
            reads_turn: Default::default(),
            calls_end: cancel.child_token(),
            cancel,
            request_timeout,
            link_check,
            cache_path,
            kept_files: Default::default(),
            looked: Default::default(),
            storage,
            known_servers,
            offline,
            presence: Default::default(),
            blocks,
            peace: Default::default(),
            welcome: Default::default(),
            rooms: Default::default(),
            tones: Default::default(),
            looks: Default::default(),
            waves: Default::default(),
            doings: Default::default(),
            agent_doings: Default::default(),
            link_cards: Default::default(),
            repositories: Default::default(),
            kept_out: Default::default(),
            access: Default::default(),
            sections: Default::default(),
            scheduled: Default::default(),
            reminders: Default::default(),
            voice: Default::default(),
            rings: Default::default(),
            declines: Default::default(),
            rings_again: Default::default(),
            calls: Default::default(),
            alone: Default::default(),
            custom_emoji: Default::default(),
            soundboard: Default::default(),
            thrown: Default::default(),
            room_bells: Default::default(),
            games: Default::default(),
            game_seats: Default::default(),
            game_scores: Default::default(),
            play_cards: Default::default(),
            upload_limit: Default::default(),
            server_threads: Default::default(),
            server_threads_also: Default::default(),
            server_timed_mute: Default::default(),
            server_files_and_links: Default::default(),
            server_mark_unread: Default::default(),
            server_thread_follows: Default::default(),
            server_forward: Default::default(),
            server_moderation: Default::default(),
            open_reports: Default::default(),
            server_reminders: Default::default(),
            server_forums: Default::default(),
            server_crash_reports: Default::default(),
            server_call_answers: Default::default(),
            server_profile_extras: Default::default(),
            extras,
            server_welcome: Default::default(),
            server_docs: Default::default(),
            server_doc_trees: Default::default(),
            server_doc_access: Default::default(),
            server_doc_search: Default::default(),
            server_agents: Default::default(),
            agents: Default::default(),
            server_agents_write: Default::default(),
            server_agents_ways: Default::default(),
            server_keys: Default::default(),
            server_live_docs: Default::default(),
            server_doc_comments: Default::default(),
            server_deletes_comments: Default::default(),
            server_two_factor: Default::default(),
            server_doc_pictures: Default::default(),
            passkeys,
            server_webhooks: Default::default(),
            server_roles: Default::default(),
            server_rooms: Default::default(),
            server_dm_requests: Default::default(),
            server_voice_ping: Default::default(),
            server_camera: Default::default(),
            server_terminal: Default::default(),
            server_terminal_watching: Default::default(),
            server_mcp: Default::default(),
            server_apps_dev: Default::default(),
            server_official_apps: Default::default(),
            server_bot_voice: Default::default(),
            server_voice_messages: Default::default(),
            server_soundboard: Default::default(),
            server_games: Default::default(),
            server_game_programs: Default::default(),
            server_panels: Default::default(),
            server_agents_tab: Default::default(),
            server_makes_apps: Default::default(),
            server_makes_bots: Default::default(),
            dm_requests: Default::default(),
            server_friends: Default::default(),
            server_direct_calls: Default::default(),
            hosting: Default::default(),
            friends,
            inbox,
            follow_fetch: Default::default(),
            following: Default::default(),
            public_origin: Default::default(),
            server_version: Default::default(),
            landing: Default::default(),
            deletion_cancelled: Default::default(),
            two_factor_turned_off: Default::default(),
            bots_and_webhooks_ended: Default::default(),
            recovery_code_made: Default::default(),
            directory_stored: Default::default(),
            recovery_codes_unsaved: Default::default(),
            thread_catch_up: Default::default(),
            typists: Default::default(),
            interactions: Default::default(),
            polls: Default::default(),
            live_lines: Default::default(),
            live_docs: Default::default(),
            live_docs_jobs: Default::default(),
            channel_events,
            directory_order: Default::default(),
            backlog: Default::default(),
        })
    }

    /// Open an existing cache with no network at all (benchmarks, fixtures). Reads work
    /// as usual; `connection()` stays `Offline` and sends stay `Pending`.
    pub async fn open_offline(cache_path: &Path, user: UserId) -> Result<ClientHandle> {
        let nowhere = Url::parse("http://offline.invalid")
            .map_err(|e| ClientError::Corrupt(e.to_string()))?;
        Self::without_tasks(cache_path, user, nowhere)
    }

    /// [`open_offline`](Self::open_offline), whose requests go to `origin`: for an app's
    /// tests with a small server of their own.
    #[cfg(feature = "testing")]
    pub fn open_offline_at(cache_path: &Path, user: UserId, origin: Url) -> Result<ClientHandle> {
        Self::without_tasks(cache_path, user, origin)
    }

    /// A client for `origin` that nothing runs for: no gateway, outbox or other task.
    pub(crate) fn without_tasks(
        cache_path: &Path,
        user: UserId,
        origin: Url,
    ) -> Result<ClientHandle> {
        let cache = Cache::open(cache_path)?;
        let user = cache.user(user)?.unwrap_or_else(|| UserDto {
            id: user,
            username: "offline".into(),
            display_name: "Offline".into(),
            avatar: None,
            bot: false,
        });
        let api = Api::new(
            api::http_client(
                Duration::from_secs(1),
                &api::user_agent("YAPP"),
                &[],
                &app_features(),
            )?,
            origin,
            Token::new(String::new()),
        );
        let shared = Self::shared(
            api,
            cache,
            user,
            ConnectionState::Offline { retry_in_ms: 0 },
            Duration::from_secs(1),
            Duration::from_secs(10),
            cache_path.to_path_buf(),
            None,
            None,
            true,
        );
        Ok(ClientHandle {
            shared,
            tasks: Arc::new(Mutex::new(Vec::new())),
        })
    }

    /// Your id (cheap: for checks per message).
    pub fn user_id(&self) -> UserId {
        self.shared.user.id
    }

    /// Whose this client is: what the whole app keeps of it goes by this, never by an id alone.
    pub fn account_key(&self) -> AccountKey {
        self.shared.account
    }

    /// Your username (it never changes), which mentions of you use.
    pub fn username(&self) -> &str {
        &self.shared.user.username
    }

    /// You, as others see you now (your name and picture follow your changes).
    pub fn user(&self) -> UserDto {
        match self.shared.cache.user(self.shared.user.id) {
            Ok(Some(me)) => me,
            _ => self.shared.user.clone(),
        }
    }

    pub fn workspaces(&self) -> Result<Vec<WorkspaceView>> {
        let me = &self.shared.user;
        let blocked = self.shared.blocks.all();
        let mut all =
            (self.shared.cache).workspaces(me.id, &me.username, |user| blocked.contains(&user))?;
        let access = &self.shared.access;
        self.shared.api.trying_out().show_in(&mut all, access);
        Ok(all)
    }

    pub fn open_channel(&self, channel: ChannelId) -> Result<TimelineView> {
        self.shared.cache.open_channel(channel)
    }

    /// The cached replies in the thread under `root`, a message in `channel`. Fetch them
    /// with [`refresh_thread`](Self::refresh_thread) on opening it.
    pub fn open_thread(&self, channel: ChannelId, root: MessageId) -> Result<TimelineView> {
        self.shared
            .cache
            .open_timeline(Timeline::Thread { channel, root })
    }

    /// The root of the thread with the most replies in `channel` among those cached, if
    /// any (the thread benchmarks open it).
    pub fn busiest_thread(&self, channel: ChannelId) -> Result<Option<MessageId>> {
        self.shared.cache.busiest_thread(channel)
    }

    /// The cached message with server id `id`.
    pub fn message(&self, id: MessageId) -> Result<Option<MessageView>> {
        self.shared.cache.message(id)
    }

    /// Which of `messages` were deleted, as this device knows.
    pub fn deleted_among(&self, messages: &[MessageId]) -> Result<HashSet<MessageId>> {
        self.shared.cache.deleted_among(messages)
    }

    /// The cached message at row `local_id`, sent or not.
    pub fn message_at(&self, local_id: i64) -> Result<Option<MessageView>> {
        self.shared.cache.message_at(local_id)
    }

    /// Whether the server has threads (`threads.v1`), as of the last connection; false
    /// until connected once.
    pub fn server_has_threads(&self) -> bool {
        self.shared
            .server_threads
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has threads, as `ready` would,
    /// for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_threads(&self, has: bool) {
        self.shared
            .server_threads
            .store(has, std::sync::atomic::Ordering::Relaxed);
    }

    /// The message in `channel` whose thread had a reply most recently, as held here.
    pub fn latest_thread(&self, channel: ChannelId) -> Result<Option<MessageView>> {
        match self.shared.cache.latest_thread(channel)? {
            Some(root) => self.message(root),
            None => Ok(None),
        }
    }

    /// Whether the server takes a thread reply also sent to the channel
    /// (`threads.also.v1`): offer "Also send to #channel" only then.
    pub fn server_takes_also_in_channel(&self) -> bool {
        self.shared
            .server_threads_also
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Catch the thread under `root` up, with its root's summary: on opening it, since
    /// replies sent while this app was away aren't replayed (only their summary is).
    /// Show the thread from the cache first: this needs a connection. Returns how many
    /// replies arrived.
    pub async fn refresh_thread(&self, channel: ChannelId, root: MessageId) -> Result<usize> {
        crate::threads::catch_up(&self.shared, channel, root).await
    }

    /// Fetch the page of replies before the newest run held in the thread under `root`.
    /// Returns how many arrived (0 once the thread's start is held). Needs a connection.
    pub async fn load_older_in_thread(&self, channel: ChannelId, root: MessageId) -> Result<usize> {
        crate::threads::load_older(&self.shared, channel, root).await
    }

    /// The replies the cache lacks at the end of the thread under `root`, as far as its
    /// summary says; `None` when caught up or not known.
    pub fn thread_hole(&self, root: MessageId) -> Result<Option<RangeInclusive<Seq>>> {
        self.shared.cache.thread_hole(root)
    }

    /// The thread the app shows (`None` once closed): while connected, it is kept caught
    /// up, as threads you're in are, also after a reconnect.
    pub fn show_thread(&self, thread: Option<(ChannelId, MessageId)>) {
        self.shared.lock_catch_up().show(thread);
    }

    /// Queue a message. Returns once it is durably in the outbox (shown as pending),
    /// not when the server acknowledges it.
    pub async fn send_message(&self, channel: ChannelId, text: &str) -> Result<ClientMessageId> {
        self.send_message_with(channel, text, Vec::new()).await
    }

    /// Send text, files uploaded with [`upload_attachment`](Self::upload_attachment), or
    /// both. Queued and delivered like any message; the text may be blank if there are
    /// files.
    pub async fn send_message_with(
        &self,
        channel: ChannelId,
        text: &str,
        attachments: Vec<AttachmentDto>,
    ) -> Result<ClientMessageId> {
        let queued = self.send_with(channel, text, attachments, SendOptions::default());
        Ok(queued.await?.message)
    }

    /// [`send_message_with`](Self::send_message_with), answering the message `to` in
    /// the same channel. The reply shows its quote at once.
    pub async fn send_reply(
        &self,
        channel: ChannelId,
        to: MessageId,
        text: &str,
        attachments: Vec<AttachmentDto>,
    ) -> Result<ClientMessageId> {
        let options = SendOptions {
            reply_to: Some(to),
            ..SendOptions::default()
        };
        Ok(self
            .send_with(channel, text, attachments, options)
            .await?
            .message)
    }

    /// Queue a reply in the thread under `root` (a message in `channel`), quoting
    /// `quote` (the root, or a reply in the thread) if given. Shown in the thread at
    /// once, pending, never in the channel (ADR-0015).
    pub async fn send_in_thread(
        &self,
        channel: ChannelId,
        root: MessageId,
        text: &str,
        quote: Option<MessageId>,
    ) -> Result<ClientMessageId> {
        let options = SendOptions {
            reply_to: quote,
            thread_root: Some(root),
            ..SendOptions::default()
        };
        Ok(self
            .send_with(channel, text, Vec::new(), options)
            .await?
            .message)
    }

    /// Queue text, files or both in `channel`, as `options` say: the one way every send
    /// above goes.
    pub async fn send_with(
        &self,
        channel: ChannelId,
        text: &str,
        attachments: Vec<AttachmentDto>,
        options: SendOptions,
    ) -> Result<Queued> {
        self.queue(channel, text, attachments, options, None).await
    }

    /// [`Self::send_with`], with what you chose for the agent that it's an order to.
    pub(crate) async fn queue(
        &self,
        channel: ChannelId,
        text: &str,
        attachments: Vec<AttachmentDto>,
        options: SendOptions,
        choice: Option<crate::agents::AgentChoice>,
    ) -> Result<Queued> {
        let body = checked_body(text, &attachments)?;
        let hold = options.hold.filter(|_| attachments.is_empty());
        // Read together: the hold ends at the same moment by both clocks.
        let (started, started_ms) = (std::time::Instant::now(), now_ms());
        let held_until_ms = hold.map(|hold| {
            started_ms.saturating_add(i64::try_from(hold.as_millis()).unwrap_or(i64::MAX))
        });
        let draft = crate::cache::Draft {
            body,
            attachments,
            reply_to: options.reply_to,
            thread_root: options.thread_root,
            also_in_channel: options.thread_root.is_some() && options.also_in_channel,
            silent: options.silent,
            held_until_ms,
            choice,
            post_title: None,
        };
        let message = self.enqueue(channel, draft).await?;
        Ok(Queued {
            message,
            undo_until: hold.and_then(|hold| started.checked_add(hold)),
        })
    }

    /// The server this client talks to, as an origin (`https://chat.example.org`).
    pub fn server_address(&self) -> String {
        self.origin()
    }

    /// The server's version, such as `0.0.1 (abc1234)`, as it said on connecting; kept
    /// after a disconnect. `None` before the first connection and from older servers.
    pub fn server_version(&self) -> Option<String> {
        self.shared
            .server_version
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The largest file the server takes with a message, in bytes; known once it has
    /// said so on connecting.
    pub fn upload_limit(&self) -> Option<u64> {
        match self
            .shared
            .upload_limit
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            0 => None,
            limit => Some(limit),
        }
    }

    /// Upload the file at `path` to send in `channel`, a picture or video without its
    /// hidden notes. Needs a connection (uploads are not queued). What was sent is kept here
    /// too, so showing it needs no download.
    pub async fn upload_attachment(
        &self,
        channel: ChannelId,
        path: &Path,
    ) -> Result<AttachmentDto> {
        self.upload_file(channel, path, &[], Body::from).await
    }

    pub(crate) async fn upload_file(
        &self,
        channel: ChannelId,
        path: &Path,
        approved: &[StuckFile],
        goes_as: impl FnOnce(Bytes) -> Body,
    ) -> Result<AttachmentDto> {
        let name = name_of(path);
        // Before reading a file that's too large to send.
        self.check_upload_size(tokio::fs::metadata(path).await?.len())?;
        let bytes = read_to_send(path, approved).await?;
        self.upload_as(channel, Upload::File(&name), bytes, goes_as)
            .await
    }

    /// Whether `size` bytes can be uploaded as a file, as far as the server said. Refused
    /// here when it said it would refuse it: sending it anyway can end in a reset
    /// connection instead of the server's answer (seen on Windows).
    pub(crate) fn check_upload_size(&self, size: u64) -> Result<()> {
        self.check_size(UploadKind::File, size)
    }

    fn check_size(&self, what: UploadKind, size: u64) -> Result<()> {
        match self.limit_for(what) {
            Some(max) if size > max => Err(self.file_too_large(what)),
            _ => Ok(()),
        }
    }

    /// The most bytes `what` may have, as far as is known.
    fn limit_for(&self, what: UploadKind) -> Option<u64> {
        let limit = self.upload_limit();
        match what {
            UploadKind::File | UploadKind::Sticker => limit,
            UploadKind::VoiceMessage => {
                use yapp_protocol::voice_messages::MAX_BYTES;
                Some(limit.map_or(MAX_BYTES, |limit| limit.min(MAX_BYTES)))
            }
        }
    }

    fn file_too_large(&self, what: UploadKind) -> ClientError {
        ClientError::FileTooLarge {
            what,
            max_bytes: self.limit_for(what),
        }
    }

    /// Upload `bytes` as `what` to send in `channel`, and keep them here too: what
    /// [`upload_attachment`](Self::upload_attachment) does with a file's contents.
    pub(crate) async fn upload_bytes(
        &self,
        channel: ChannelId,
        what: Upload<'_>,
        bytes: Vec<u8>,
    ) -> Result<AttachmentDto> {
        self.upload_as(channel, what, bytes, Body::from).await
    }

    /// [`Self::upload_bytes`], sent as what `goes_as` makes of them.
    async fn upload_as(
        &self,
        channel: ChannelId,
        what: Upload<'_>,
        bytes: Vec<u8>,
        goes_as: impl FnOnce(Bytes) -> Body,
    ) -> Result<AttachmentDto> {
        self.check_size(what.kind(), bytes.len() as u64)?;
        // Shared from here on: sending and keeping it takes no second copy in memory.
        let bytes = Bytes::from(bytes);
        let uploaded = match self
            .shared
            .api
            .upload_attachment(channel, what, goes_as(bytes.clone()))
            .await
            .map_err(ClientError::from)
        {
            // The server's answer has no limit in it; say the one it gave on connecting.
            Err(ClientError::FileTooLarge { .. }) => return Err(self.file_too_large(what.kind())),
            other => other?,
        };
        self.keep_attachment(&uploaded, bytes).await?;
        Ok(uploaded)
    }

    /// A local copy of `file`, downloaded the first time and kept after that.
    pub async fn attachment_file(&self, file: &AttachmentDto) -> Result<PathBuf> {
        let what = UploadKind::File;
        self.attachment_file_within(file, what, None).await
    }

    /// [`Self::attachment_file`] for a video that's to be played. No server that checked it
    /// says so of a larger one: that isn't worth downloading, and one that turns out to be
    /// is given up on the way.
    pub async fn video_file(&self, file: &AttachmentDto) -> Result<PathBuf> {
        let (what, max_bytes) = (UploadKind::File, Some(yapp_protocol::videos::MAX_BYTES));
        if max_bytes.is_some_and(|max| file.size > max) {
            return Err(ClientError::FileTooLarge { what, max_bytes });
        }
        self.attachment_file_within(file, what, max_bytes).await
    }

    /// [`Self::attachment_file`], refused as too large a `what` if it's longer than
    /// `max_bytes`.
    pub(crate) async fn attachment_file_within(
        &self,
        file: &AttachmentDto,
        what: UploadKind,
        max_bytes: Option<u64>,
    ) -> Result<PathBuf> {
        let fetch = async {
            let api = &self.shared.api;
            let bytes = api.download_attachment(file.id, max_bytes).await?;
            bytes.ok_or(ClientError::FileTooLarge { what, max_bytes })
        };
        let path = self.attachment_path(file);
        self.shared.kept_files.get(path, fetch).await
    }

    /// Save `file` where the person chose, `dest`, replacing a file that's there. It's
    /// marked as downloaded, like every file from somebody else.
    pub async fn save_attachment(&self, file: &AttachmentDto, dest: PathBuf) -> Result<()> {
        let kept = self.attachment_file(file).await?;
        let saving = tokio::task::spawn_blocking(move || {
            downloaded::write(&dest, std::fs::File::open(kept)?)
        });
        Ok(saving.await.map_err(std::io::Error::other)??)
    }

    /// Where `file` is kept: by id, with an extension for images so viewers recognize
    /// them.
    fn attachment_path(&self, file: &AttachmentDto) -> PathBuf {
        let ext = match file.content_type.as_str() {
            "image/png" => ".png",
            "image/jpeg" => ".jpg",
            "image/gif" => ".gif",
            "image/webp" => ".webp",
            _ => "",
        };
        attachments_dir(&self.shared.cache_path).join(format!("{}{ext}", file.id))
    }

    /// Write `bytes` as `file`'s local copy, whole or not at all, if it has none.
    pub(crate) async fn keep_attachment(
        &self,
        file: &AttachmentDto,
        bytes: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<PathBuf> {
        let path = self.attachment_path(file);
        self.shared.kept_files.get(path, async { Ok(bytes) }).await
    }

    /// Replace the text of one of your sent messages. Shown here as soon as the server
    /// accepts it; others see it live. Needs a connection (edits are not queued).
    pub async fn edit_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        text: &str,
    ) -> Result<()> {
        MessageBody::parse(text).map_err(|e| ClientError::InvalidMessage(e.to_string()))?;
        self.edit_message_with(channel, message, text, &[], GifChange::Keep)
            .await
    }

    /// Edit a message's text, remove some of its files (deleted for good) and keep,
    /// remove or swap its GIF. The text may be blank while a file or a GIF remains; the
    /// server refuses an edit that leaves nothing.
    pub async fn edit_message_with(
        &self,
        channel: ChannelId,
        message: MessageId,
        text: &str,
        remove: &[AttachmentId],
        gif: GifChange,
    ) -> Result<()> {
        let body = MessageBody::parse_optional(text)
            .map_err(|e| ClientError::InvalidMessage(e.to_string()))?;
        let edited = self
            .shared
            .api
            .edit_message(
                channel,
                message,
                body.as_ref().map_or("", MessageBody::as_str),
                remove,
                gif,
            )
            .await?;
        self.apply_change(edited).await
    }

    /// You have read `channel` up to its newest message: unread clears here at once and
    /// on your other devices soon after (also after being offline).
    pub async fn mark_read(&self, channel: ChannelId) -> Result<()> {
        if let Some(seq) = self.shared.cache.mark_read_to_newest(channel).await? {
            self.shared.queue_read(channel, seq);
            let _ = self.shared.events.send(ClientEvent::ReadChanged {
                channel_id: channel,
                marked_unread: false,
            });
        }
        Ok(())
    }

    /// You have read `channel` up to the message at `seq`, not yet what's after it: for
    /// reading on from where you stopped. The mark never goes back.
    pub async fn mark_read_to(&self, channel: ChannelId, seq: Seq) -> Result<()> {
        if self.shared.cache.set_read(channel, seq).await? {
            self.shared.queue_read(channel, seq);
            let _ = self.shared.events.send(ClientEvent::ReadChanged {
                channel_id: channel,
                marked_unread: false,
            });
        }
        Ok(())
    }

    /// Mark `channel` unread from the message at `from` on, on all your devices: your read
    /// mark goes back to just before it (never forward). Needs a connection and a server
    /// that [marks unread](Self::server_has_mark_unread) ([`ClientError::ServerOutdated`]
    /// otherwise). A read of yours still waiting to be sent never undoes it. Your own
    /// messages after `from` still read what came before them, as replying does.
    pub async fn mark_unread(&self, channel: ChannelId, from: Seq) -> Result<()> {
        if !self.server_has_mark_unread() {
            return Err(ClientError::ServerOutdated);
        }
        let Some(back) = from
            .get()
            .checked_sub(1)
            .and_then(|s| Seq::try_from(s).ok())
        else {
            return Ok(());
        };
        let _turn = self.shared.reads_turn.lock().await;
        self.shared
            .pending_reads
            .moved_back(channel, back, self.shared.api.mark_unread(channel, from))
            .await?;
        if self.shared.cache.set_read_back(channel, back).await? {
            let _ = self.shared.events.send(ClientEvent::ReadChanged {
                channel_id: channel,
                marked_unread: true,
            });
        }
        Ok(())
    }

    /// Whether the server marks unread (`read.unread.v1`), as of the last connection:
    /// offer "Mark unread" only then; false until connected once.
    pub fn server_has_mark_unread(&self) -> bool {
        self.shared
            .server_mark_unread
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What you typed in the composer of `timeline` (a channel, or a thread) and haven't
    /// sent, on this device.
    pub fn draft(&self, timeline: Timeline) -> Result<String> {
        self.shared.cache.draft(timeline)
    }

    /// Keep `text` as `timeline`'s unsent draft on this device ('' drops it).
    pub async fn save_draft(&self, timeline: Timeline, text: &str) -> Result<()> {
        self.shared.cache.save_draft(timeline, text).await
    }

    /// Take what you hadn't sent in channels that went, once: those `known` doesn't know
    /// any more, as the lists last read here say.
    pub fn take_unsent(&self, known: impl Fn(ChannelId) -> bool) -> Vec<crate::cache::Unsent> {
        self.shared.cache.take_unsent(known)
    }

    /// Take `dir` as the server's list, for tests of apps built on this.
    #[cfg(feature = "testing")]
    pub async fn list_for_tests(
        &self,
        dir: yapp_protocol::http::ListWorkspacesResponse,
    ) -> Result<()> {
        self.shared.store_directory(dir).await
    }

    /// Others' messages in `channel` you haven't read (as in the sidebar lists).
    pub fn unread(&self, channel: ChannelId) -> Result<u32> {
        self.shared.cache.unread(channel, self.shared.user.id)
    }

    /// How many of `channel`'s unread messages mention you, less those you finished in
    /// Activity or read in their thread, and those of people you blocked: its red count.
    pub fn unread_mentions(&self, channel: ChannelId) -> Result<u32> {
        let (me, blocked) = (&self.shared.user, self.shared.blocks.all());
        (self.shared.cache)
            .unread_mentions(channel, me.id, &me.username, |user| blocked.contains(&user))
    }

    /// How many of the conversation `channel`'s unread messages were to reach you
    /// ([`DirectView::waiting`](crate::cache::DirectView::waiting)).
    pub fn waiting(&self, channel: ChannelId) -> Result<u32> {
        let blocked = self.shared.blocks.all();
        (self.shared.cache).waiting(channel, self.shared.user.id, |user| blocked.contains(&user))
    }

    /// Where you have read `channel` up to: later messages from others are new.
    pub fn read_up_to(&self, channel: ChannelId) -> Result<Seq> {
        self.shared.cache.read_up_to(channel, self.shared.user.id)
    }

    /// Whether this device holds everything you haven't read in `channel`; if not,
    /// [`Self::load_unread`] fetches it.
    pub fn holds_unread(&self, channel: ChannelId) -> Result<bool> {
        self.shared.cache.holds_unread(channel, self.shared.user.id)
    }

    /// The channels whose newest messages are still on their way here, as just after
    /// connecting: there may be more unread than [`Self::unread`] says.
    pub fn still_catching_up(&self) -> Result<HashSet<ChannelId>> {
        self.shared.cache.still_catching_up()
    }

    /// Others' messages in `channel` after `after` that this device holds, newest
    /// first, at most `limit` (to tell what arrived since then).
    pub fn others_messages_after(
        &self,
        channel: ChannelId,
        after: Seq,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        (self.shared.cache).others_messages_after(channel, self.shared.user.id, after, limit)
    }

    /// Others' replies in the thread under `root` after `after`, in the same way.
    pub fn others_replies_after(
        &self,
        root: MessageId,
        after: Seq,
        limit: usize,
    ) -> Result<Vec<MessageView>> {
        (self.shared.cache).others_replies_after(root, self.shared.user.id, after, limit)
    }

    /// Delete a message: your own, or any in a workspace channel you own or administer.
    /// It disappears here as soon as the server accepts it, and live for others.
    pub async fn delete_message(&self, channel: ChannelId, message: MessageId) -> Result<()> {
        let tombstone = self.shared.api.delete_message(channel, message).await?;
        self.apply_change(tombstone).await
    }

    /// Whether what you change shows before the server answers: only while connected, or it
    /// would look saved, and not while trying out a role, when nothing you press counts.
    pub(crate) fn shows_at_once(&self) -> bool {
        self.connection() == ConnectionState::Online && !self.shared.api.trying_out().is_on()
    }

    /// Add (`on`) or remove your reaction on a message. While connected it shows here from
    /// this call on, before what it returns is awaited; others see it live. If the server
    /// refuses, it goes back and the error says why. Changed again meanwhile, the newest is
    /// what counts, and says whether that worked.
    pub fn react(
        &self,
        channel: ChannelId,
        message: MessageId,
        emoji: &ReactionEmoji,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let (sh, emoji) = (self.shared.clone(), emoji.clone());
        let look = self.shared.clone();
        let change = sh.cache.over().reactions.change(
            (message, emoji.clone()),
            self.shows_at_once().then_some(on),
            move || look.messages_changed(channel),
        );
        async move {
            let ask = async {
                let answer = sh.api.react(channel, message, &emoji, on).await?;
                let (rev, reactions) = (answer.rev, answer.reactions);
                let own = sh.cache.apply_own_reactions(message, rev, reactions);
                own.await.map(drop)
            };
            change.settle(ask).await
        }
    }

    /// A message the server just answered with, sent by us: into the cache now rather
    /// than waiting for the gateway to bring it.
    pub(crate) async fn apply_sent(&self, message: MessageDto) -> Result<()> {
        self.apply_change(message).await
    }

    pub(crate) async fn apply_change(&self, message: MessageDto) -> Result<()> {
        let channel = message.channel_id;
        crate::channel_events::message_came(&self.shared, &message);
        self.shared.cache.apply_messages(vec![message]).await?;
        self.shared.messages_changed(channel);
        Ok(())
    }

    /// Send a body that skips client-side validation, to exercise server rejection.
    #[cfg(feature = "testing")]
    pub async fn send_unchecked_for_tests(
        &self,
        channel: ChannelId,
        text: &str,
    ) -> Result<ClientMessageId> {
        let draft = crate::cache::Draft {
            body: text.to_owned(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
            held_until_ms: None,
            choice: None,
            post_title: None,
        };
        self.enqueue(channel, draft).await
    }

    pub(crate) async fn enqueue(
        &self,
        channel: ChannelId,
        draft: crate::cache::Draft,
    ) -> Result<ClientMessageId> {
        // It would only wait here, and go out once you stop.
        self.ensure_not_trying_out()?;
        let key = ClientMessageId::new();
        let (thread_root, also) = (draft.thread_root, draft.also_in_channel);
        self.shared
            .cache
            .enqueue_text(channel, key, draft, self.shared.user.clone(), now_ms())
            .await?;
        self.shared.local_changed(channel, thread_root, also);
        self.shared.outbox_wake.notify_one();
        Ok(key)
    }

    /// Save `message` in `channel` to come back to (`on`), or unsave it. Needs a
    /// connection; kept on the server, so your other devices see it too. It
    /// [is so here](Self::is_saved) from this call on, and goes back if the server
    /// refuses; the newest change counts, as in [`Self::react`].
    pub fn save_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.change_mark(List::Saved, channel, message, on)
    }

    /// Put `message` in `channel` on `list` (`on`), or take it off.
    fn change_mark(
        &self,
        list: List,
        channel: ChannelId,
        message: MessageId,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let (sh, look) = (self.shared.clone(), self.shared.clone());
        let shows = self.shows_at_once().then_some(on);
        let change = (sh.marks.on_their_way).change((list, message), shows, move || {
            look.messages_changed(channel);
        });
        async move {
            let ask = async {
                match list {
                    List::Saved => sh.api.save_message(channel, message, on).await?,
                    List::PinnedIn(_) => sh.api.pin_message(channel, message, on).await?,
                }
                sh.marks.changed(list, message, on);
                Ok(())
            };
            change.settle(ask).await
        }
    }

    /// Your saved messages you can still read, newest saved first, from the server.
    pub async fn saved(&self) -> Result<Vec<MessageDto>> {
        let begun = self.shared.marks.begin(List::Saved);
        let messages = self.shared.api.saved().await?;
        (self.shared.marks).read(List::Saved, begun, messages.iter().map(|m| m.id));
        Ok(messages)
    }

    /// Whether you saved `message`, as far as [`Self::saved`] was read.
    pub fn is_saved(&self, message: MessageId) -> bool {
        self.shared.marks.has(List::Saved, message)
    }

    /// Mute (`on`) or unmute a channel or conversation, on all your devices. While
    /// connected it's in [`workspaces`](Self::workspaces) and [`directs`](Self::directs)
    /// from this call on, before what it returns is awaited, and goes back if the server
    /// refuses; the newest change counts, as in [`Self::react`].
    pub fn set_muted(
        &self,
        channel: ChannelId,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.change_mute(channel, on, None)
    }

    /// Mute `channel` (`on`), for `seconds` if given, or unmute it.
    fn change_mute(
        &self,
        channel: ChannelId,
        on: bool,
        seconds: Option<u32>,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let ends = |s| OffsetDateTime::now_utc() + time::Duration::seconds(i64::from(s));
        let mute = Mute {
            on,
            until: seconds.map(ends),
        };
        let (client, look) = (self.clone(), self.shared.clone());
        let shows = self.shows_at_once().then_some(mute);
        let change = (self.shared.cache.over().mutes).change(channel, shows, move || {
            let _ = look.events.send(ClientEvent::MutesChanged);
        });
        async move {
            let ask = async {
                let sh = &client.shared;
                match seconds {
                    Some(seconds) => sh.api.mute_for(channel, seconds).await?,
                    None => sh.api.set_muted(channel, on).await?,
                }
                sh.cache.set_mute(channel, mute).await?;
                // The list has the server's own time for its end.
                client.read_changed_list().await;
                Ok(())
            };
            change.settle(ask).await
        }
    }

    /// Mute a channel or conversation for `how_long` (rounded up to a second, at most
    /// [`MUTE_FOR_MAX_SECONDS`](yapp_protocol::http::MUTE_FOR_MAX_SECONDS)), or until you
    /// unmute (`None`), on all your devices, shown as [`Self::set_muted`] is. A mute for a
    /// while needs a server that [mutes for a while](Self::server_has_timed_mute): an older
    /// one refuses it here ([`ClientError::ServerOutdated`]) rather than mute for longer
    /// than asked.
    pub fn mute_for(
        &self,
        channel: ChannelId,
        how_long: Option<std::time::Duration>,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let seconds = how_long.map(|how_long| {
            let seconds = how_long.as_secs() + u64::from(how_long.subsec_nanos() > 0);
            u32::try_from(seconds)
                .unwrap_or(u32::MAX)
                .clamp(1, yapp_protocol::http::MUTE_FOR_MAX_SECONDS)
        });
        let can = seconds.is_none() || self.server_has_timed_mute();
        let mutes = can.then(|| self.change_mute(channel, true, seconds));
        async move {
            match mutes {
                Some(mutes) => mutes.await,
                None => Err(ClientError::ServerOutdated),
            }
        }
    }

    /// Whether the server mutes for a while (`mute.timed.v1`), as of the last connection:
    /// offer "Mute for 1 hour…" only then; false until connected once.
    pub fn server_has_timed_mute(&self) -> bool {
        self.shared
            .server_timed_mute
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Rename a workspace channel (owners and admins; the name must be free). In
    /// [`workspaces`](Self::workspaces) when this returns; others see it live.
    pub async fn rename_channel(&self, channel: ChannelId, name: &str) -> Result<()> {
        self.shared.api.rename_channel(channel, name).await?;
        self.refresh_workspaces().await
    }

    /// Set a workspace channel's topic (owners and admins; '' clears it). In
    /// [`workspaces`](Self::workspaces) when this returns; others see it live.
    pub async fn set_topic(&self, channel: ChannelId, topic: &str) -> Result<()> {
        self.shared.api.set_topic(channel, topic).await?;
        self.refresh_workspaces().await
    }

    /// Pin `message` in `channel` (`on`) or unpin it: owners and admins in a workspace's
    /// channels, anyone in a conversation. Needs a connection. Shown and taken back as
    /// [`Self::save_message`] is.
    pub fn pin_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.change_mark(List::PinnedIn(channel), channel, message, on)
    }

    /// `channel`'s pinned messages, newest pinned first, from the server.
    pub async fn pins(&self, channel: ChannelId) -> Result<Vec<MessageDto>> {
        let list = List::PinnedIn(channel);
        let begun = self.shared.marks.begin(list);
        let messages = self.shared.api.pins(channel).await?;
        (self.shared.marks).read(list, begun, messages.iter().map(|m| m.id));
        Ok(messages)
    }

    /// Whether `message` is pinned in `channel`, as far as [`Self::pins`] was read.
    pub fn is_pinned(&self, channel: ChannelId, message: MessageId) -> bool {
        self.shared.marks.has(List::PinnedIn(channel), message)
    }

    /// Messages that mention you across every channel this device holds, newest first,
    /// at most `limit`; not from people you've blocked.
    pub fn mentions(&self, limit: usize) -> Result<Vec<crate::cache::Mention>> {
        let sh = &self.shared;
        let blocked = |author| sh.blocks.contains(author);
        sh.cache
            .mentions(sh.user.id, &sh.user.username, limit, blocked)
    }

    /// The newest message mentioning you in `scope` (a channel's own messages, or one
    /// thread's), not from people you've blocked.
    pub fn newest_mention_in(
        &self,
        scope: crate::cache::MentionScope,
    ) -> Result<Option<crate::cache::Mention>> {
        let sh = &self.shared;
        let blocked = |author| sh.blocks.contains(author);
        let found = (sh.cache).mentions_in(sh.user.id, &sh.user.username, 1, scope, blocked)?;
        Ok(found.into_iter().next())
    }

    /// The current state of one of this user's sends (pending, sent with a seq, or failed).
    pub fn sent_message(&self, key: ClientMessageId) -> Result<Option<MessageView>> {
        self.shared
            .cache
            .message_by_client_id(self.shared.user.id, key)
    }

    /// Queue a failed message again.
    pub async fn retry(&self, local_id: i64) -> Result<()> {
        self.ensure_not_trying_out()?;
        self.shared.cache.requeue(local_id, now_ms()).await?;
        self.shared.outbox_wake.notify_one();
        Ok(())
    }

    /// Fetch one page of older history. Returns how many messages arrived (0 once the
    /// channel's history is complete).
    pub async fn load_older(&self, channel: ChannelId) -> Result<usize> {
        let sh = &self.shared;
        let n = if !sh.cache.has_sent_messages(channel)? {
            let page = sh.api.history(channel, Page::Latest).await?;
            let n = page.messages.len();
            sh.cache
                .adopt_latest_page(Timeline::Channel(channel), page.messages)
                .await?;
            n
        } else if let Some(before) = sh.cache.older_cursor(channel)? {
            let page = sh.api.history(channel, Page::Before(before)).await?;
            let n = page.messages.len();
            sh.cache.apply_messages(page.messages).await?;
            n
        } else {
            0
        };
        if n > 0 {
            sh.messages_changed(channel);
        }
        Ok(n)
    }

    /// Cached messages matching `query`: words, with `from:` and `in:` filters (see
    /// [`crate::ParsedQuery`]). Not events that are [hidden](Self::event_is_hidden).
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.search_since(query, None, limit)
    }

    /// [`Self::search`], only messages sent at `since_ms` (Unix time) or later: where
    /// `when:` in the query starts in the person's time zone.
    pub fn search_since(
        &self,
        query: &str,
        since_ms: Option<i64>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let parsed = crate::ParsedQuery::parse(query);
        let query = crate::cache::MessageQuery {
            text: &parsed.text,
            from: parsed.from.as_deref(),
            channel: parsed.channel.as_deref(),
            since_ms,
        };
        let mut hits = self.shared.cache.search_filtered(&query, limit)?;
        hits.retain(|h| h.event.as_ref().is_none_or(|e| !self.event_is_hidden(e)));
        Ok(hits)
    }

    pub fn events(&self) -> broadcast::Receiver<ClientEvent> {
        self.shared.events.subscribe()
    }

    pub fn connection(&self) -> ConnectionState {
        self.shared.state.borrow().clone()
    }

    /// Pretend to be connected, for an app's tests with an offline client: what is asked
    /// of the server then fails on the way.
    #[cfg(feature = "testing")]
    pub fn pretend_online(&self) {
        self.shared.state.send_replace(ConnectionState::Online);
    }

    /// Who this is, and whether they may administer the instance (invites).
    pub async fn account(&self) -> Result<AccountDto> {
        Ok(self.shared.api.account().await?)
    }

    /// Create an invite (instance admins). People who use it join `workspace`, if given.
    pub async fn create_invite(
        &self,
        workspace: Option<WorkspaceId>,
        max_uses: u32,
        expires_in_hours: u32,
    ) -> Result<CreatedInvite> {
        let req = CreateInviteRequest {
            workspace_id: workspace,
            max_uses: Some(max_uses),
            expires_in_hours: Some(expires_in_hours),
        };
        let created = self.shared.api.create_invite(&req).await?;
        Ok(CreatedInvite {
            link: yapp_protocol::invite::link(&self.link_origin(), &created.code),
            invite: created.invite,
        })
    }

    /// Create a workspace you own, with a `#general` channel. It is in
    /// [`workspaces`](Self::workspaces) when this returns.
    pub async fn create_workspace(&self, name: &str) -> Result<WorkspaceId> {
        let name =
            WorkspaceName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let created = self.shared.api.create_workspace(name.as_str()).await?;
        self.refresh_workspaces().await?;
        Ok(created.id)
    }

    /// Create a channel (owners and admins). It is in [`workspaces`](Self::workspaces)
    /// when this returns; other members' clients pick it up live.
    pub async fn create_channel(
        &self,
        workspace: WorkspaceId,
        name: &str,
        kind: ChannelKind,
        medium: ChannelMedium,
    ) -> Result<ChannelId> {
        let name = ChannelName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let id = self
            .shared
            .api
            .create_channel(workspace, name.as_str(), kind, medium)
            .await?;
        self.refresh_workspaces().await?;
        Ok(id)
    }

    /// Your direct-message conversations, newest first.
    pub fn directs(&self) -> Result<Vec<DirectView>> {
        let blocked = self.shared.blocks.all();
        (self.shared.cache).directs(self.shared.user.id, |user| blocked.contains(&user))
    }

    /// Your conversations, who talked last first, as far as this device holds their messages:
    /// [`directs`](Self::directs) has them by when they were begun.
    pub fn directs_lately(&self) -> Result<Vec<ChannelId>> {
        self.shared.cache.directs_lately()
    }

    /// The conversation with exactly these people, created if needed; it is in
    /// [`directs`](Self::directs) when this returns.
    pub async fn open_direct(&self, users: &[UserId]) -> Result<ChannelId> {
        let id = self.shared.api.open_direct(users).await?;
        self.refresh_workspaces().await?;
        Ok(id)
    }

    /// Everyone you can message: the people you share a workspace with.
    pub async fn people(&self) -> Result<Vec<UserDto>> {
        let asked = Instant::now();
        let people = self.shared.api.people().await?;
        self.shared.learn_people(&people, asked).await;
        Ok(people)
    }

    /// The members of a workspace you belong to, owner first.
    pub async fn members(&self, workspace: WorkspaceId) -> Result<Vec<MemberDto>> {
        let asked = Instant::now();
        let members = self.shared.api.members(workspace).await?;
        let people = members.iter().map(|m| &m.user);
        self.shared.learn_people(people, asked).await;
        self.shared.keep_everyone(workspace, &members, asked).await;
        Ok(members)
    }

    /// Those of `people` who are members of `workspace`, asking for no more than them.
    pub async fn members_among(
        &self,
        workspace: WorkspaceId,
        people: &[UserId],
    ) -> Result<Vec<MemberDto>> {
        let (first_asked, mut found) = (Instant::now(), Vec::new());
        for some in people.chunks(yapp_protocol::http::MAX_MEMBERS_NAMED) {
            let asked = Instant::now();
            let members = self.shared.api.members_among(workspace, some).await?;
            let people = members.iter().map(|m| &m.user);
            self.shared.learn_people(people, asked).await;
            found.extend(members.into_iter().filter(|m| some.contains(&m.user.id)));
        }
        (self
            .shared
            .keep_members(workspace, people, &found, first_asked))
        .await;
        Ok(found)
    }

    /// Give a member another built-in role. Answers which of their custom roles went with
    /// it: someone made less than they were keeps none that turns anything on.
    pub async fn set_role(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        role: Role,
    ) -> Result<Vec<WentRoleDto>> {
        Ok(self.shared.api.set_role(workspace, user, role).await?.went)
    }

    /// Remove someone from a workspace, or leave it by naming yourself. Their devices
    /// (and yours, when leaving) drop its channels and messages.
    pub async fn remove_member(&self, workspace: WorkspaceId, user: UserId) -> Result<()> {
        self.shared.api.remove_member(workspace, user).await?;
        if user == self.shared.user.id {
            self.refresh_workspaces().await?;
        }
        Ok(())
    }

    /// Who can read a channel or conversation.
    pub async fn channel_members(&self, channel: ChannelId) -> Result<Vec<UserDto>> {
        let asked = Instant::now();
        let people = self.shared.api.channel_members(channel).await?;
        self.shared.learn_people(&people, asked).await;
        self.shared.keep_readers(channel, &people, asked).await;
        Ok(people)
    }

    /// Add someone from the workspace to a private channel you are in.
    pub async fn add_channel_member(&self, channel: ChannelId, user: UserId) -> Result<()> {
        Ok(self
            .shared
            .api
            .set_channel_member(channel, user, true)
            .await?)
    }

    /// Remove someone from a private channel (owner and admins), or leave it.
    pub async fn remove_channel_member(&self, channel: ChannelId, user: UserId) -> Result<()> {
        self.shared
            .api
            .set_channel_member(channel, user, false)
            .await?;
        if user == self.shared.user.id {
            self.refresh_workspaces().await?;
        }
        Ok(())
    }

    /// Refetch the workspace and channel list now, rather than at the next resync.
    pub(crate) async fn refresh_workspaces(&self) -> Result<()> {
        Ok(self.shared.refresh_directory().await?)
    }

    /// A link to `workspace` (owner and admins; a sign-up link, the owner only).
    pub async fn create_workspace_invite(
        &self,
        workspace: WorkspaceId,
        invite: &WorkspaceInvite,
    ) -> Result<CreatedInvite> {
        let req = CreateWorkspaceInviteRequest {
            max_uses: Some(invite.max_uses),
            expires_in_hours: Some(invite.expires_in_hours),
            creates_accounts: invite.creates_accounts,
            landing_channel_id: invite.landing,
        };
        let created = self
            .shared
            .api
            .create_workspace_invite(workspace, &req)
            .await?;
        Ok(CreatedInvite {
            link: yapp_protocol::invite::link(&self.link_origin(), &created.code),
            invite: created.invite,
        })
    }

    /// Usable invites into `workspace` (owner and admins), and whether its owner may make
    /// sign-up links there.
    pub async fn workspace_invites(&self, workspace: WorkspaceId) -> Result<ListInvitesResponse> {
        Ok(self.shared.api.workspace_invites(workspace).await?)
    }

    pub async fn revoke_workspace_invite(
        &self,
        workspace: WorkspaceId,
        id: InviteId,
    ) -> Result<()> {
        Ok(self
            .shared
            .api
            .revoke_workspace_invite(workspace, id)
            .await?)
    }

    /// Join a workspace with a pasted invite link (or bare code) for this server; it is in
    /// [`workspaces`](Self::workspaces) when this returns.
    pub async fn join_workspace(&self, invite: &str) -> Result<JoinedWorkspace> {
        let parsed = yapp_protocol::invite::parse(invite).ok_or(ClientError::NotAnInvite)?;
        if let Some(server) = parsed.server
            && !self.is_this_server(&server)
        {
            return Err(ClientError::Refused(format!(
                "this invite is for another server ({server})"
            )));
        }
        let joined = self.shared.api.join_workspace(&parsed.code).await?;
        self.refresh_workspaces().await?;
        Ok(JoinedWorkspace {
            workspace: joined.workspace_id,
            landing: joined.landing_channel_id,
        })
    }

    /// Where to open first after signing up with an invite that names a channel: given
    /// once the workspace list is held here (so the channel is too, if it still exists),
    /// and only soon after signing up; once, then `None`. Ask again on
    /// [`ClientEvent::ChannelsChanged`] until then.
    pub fn take_landing(&self) -> Option<ChannelId> {
        use crate::landing::Step;
        let listed = self
            .shared
            .directory_stored
            .load(std::sync::atomic::Ordering::Acquire);
        let mut landing = self
            .shared
            .landing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match landing.map(|l| l.step(listed, std::time::Instant::now()))? {
            Step::Wait => None,
            Step::Open(channel) => {
                *landing = None;
                Some(channel)
            }
            Step::Drop => {
                *landing = None;
                None
            }
        }
    }

    /// Signing in just now cancelled this account's deletion, asked for less than 7
    /// days ago: say so, once. Then `false`.
    pub fn take_deletion_cancelled(&self) -> bool {
        self.shared
            .deletion_cancelled
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    /// Whether you may make sign-up links in `workspace` now: you're its owner, and the
    /// server and an instance admin allow it there. Asked of the server each time.
    pub async fn may_make_sign_up_links(&self, workspace: WorkspaceId) -> Result<bool> {
        let listed = self.shared.api.workspaces().await?;
        Ok(listed
            .workspaces
            .iter()
            .any(|w| w.id == workspace && w.sign_up_allowed))
    }

    /// Whether `origin` (`https://chat.example.org`) is this client's server, as it
    /// reaches it or as people outside do.
    pub fn serves(&self, origin: &str) -> bool {
        self.is_this_server(origin)
    }

    /// This server's host (and port) as people know it: the public origin's when the
    /// server says one, else the one this client reaches.
    pub fn server_host(&self) -> String {
        let origin = self.public_origin().unwrap_or_else(|| self.origin());
        Url::parse(&origin)
            .ok()
            .and_then(|u| {
                let host = u.host_str()?.to_owned();
                Some(match u.port() {
                    Some(p) => format!("{host}:{p}"),
                    None => host,
                })
            })
            .unwrap_or(origin)
    }

    /// The `yapp://` link to `channel` on this server, as people outside reach it
    /// ([`yapp_protocol::invite::channel_link`]); `None` where the app couldn't open one
    /// (an http server that isn't this computer).
    pub fn channel_link(&self, channel: ChannelId) -> Option<String> {
        yapp_protocol::invite::channel_link(&self.link_origin(), channel)
    }

    /// The `yapp://` link to `message` in `channel` on this server
    /// ([`yapp_protocol::invite::message_link`]); `None` as for [`Self::channel_link`].
    pub fn message_link(&self, channel: ChannelId, message: MessageId) -> Option<String> {
        yapp_protocol::invite::message_link(&self.link_origin(), channel, message)
    }

    /// This server's origin, as this client reaches it.
    fn origin(&self) -> String {
        self.shared.api.base().origin().ascii_serialization()
    }

    /// Where people outside reach this server, as the server said in `ready`.
    fn public_origin(&self) -> Option<String> {
        self.shared
            .public_origin
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The origin invite links name: the server's public one when it gave one, so a
    /// link made on `127.0.0.1` behind a proxy works for others; otherwise this client's.
    pub(crate) fn link_origin(&self) -> String {
        self.public_origin().unwrap_or_else(|| self.origin())
    }

    /// Whether an invite link naming `server` is for this server: the address this
    /// client uses, or the public one.
    fn is_this_server(&self, server: &str) -> bool {
        let Some(server) = crate::engine::web_origin(server) else {
            return false;
        };
        server == self.origin() || self.public_origin().is_some_and(|p| p == server)
    }

    pub async fn invites(&self) -> Result<Vec<InviteDto>> {
        Ok(self.shared.api.invites().await?)
    }

    pub async fn revoke_invite(&self, id: InviteId) -> Result<()> {
        Ok(self.shared.api.revoke_invite(id).await?)
    }

    /// This account's signed-in sessions, newest first; the one this client uses is
    /// marked `current`.
    pub async fn sessions(&self) -> Result<Vec<SessionDto>> {
        Ok(self.shared.api.sessions().await?)
    }

    /// Sign out one of this account's other sessions (its live connections close).
    pub async fn revoke_session(&self, id: SessionId) -> Result<()> {
        Ok(self.shared.api.revoke_session(id).await?)
    }

    /// Ten new recovery codes; needs the password. They work, and the earlier ones end,
    /// once [`Self::confirm_recovery_codes`] says they're saved.
    pub async fn new_recovery_codes(&self, password: &str) -> Result<RecoveryCodes> {
        let fresh = self
            .shared
            .api
            .new_recovery_codes(password)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::WrongPassword,
                    ..
                } => ClientError::WrongPassword,
                other => other.into(),
            })?;
        Ok(RecoveryCodes::new(fresh.batch, fresh.recovery_codes))
    }

    /// The person saved the codes of `batch`: they work from now on, and the account's
    /// earlier ones end. Codes that waited too long or were replaced by newer ones are
    /// [`ClientError::RecoveryCodesExpired`].
    pub async fn confirm_recovery_codes(&self, batch: RecoveryBatchId) -> Result<()> {
        self.shared.api.confirm_recovery_codes(batch).await?;
        // The server has them; the hint here is only that.
        self.hint_codes_needed(false);
        // Running out one day asks again.
        self.forget_codes_asked().await;
        Ok(())
    }

    async fn forget_codes_asked(&self) {
        if let Err(e) = self.shared.cache.set_pref(CODES_ASKED, "").await {
            tracing::warn!(error = %e, "couldn't clear that recovery codes were asked for");
        }
    }

    /// Whether this device already asked this account to make recovery codes: it asks
    /// once, then leaves it to a quiet reminder in Settings (founder, 2026-12-18).
    pub fn recovery_codes_asked(&self) -> bool {
        self.shared
            .cache
            .pref(CODES_ASKED)
            .ok()
            .flatten()
            .is_some_and(|v| v == "yes")
    }

    /// This device asked this account to make recovery codes.
    pub async fn mark_recovery_codes_asked(&self) -> Result<()> {
        self.shared.cache.set_pref(CODES_ASKED, "yes").await
    }

    /// A hint, for showing "Make your recovery codes" without waiting: this account's
    /// codes weren't confirmed as saved when this app last knew. The server's answer is
    /// [`Self::recovery_codes_needed`].
    pub fn recovery_codes_unsaved(&self) -> bool {
        self.shared
            .recovery_codes_unsaved
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the account has no recovery codes it saved (the server counts only
    /// confirmed ones): signed up without saving them, on this device or another, or made
    /// before recovery codes. `None` when the server can't say (offline, or it makes
    /// none). The hint follows the answer.
    pub async fn recovery_codes_needed(&self) -> Option<bool> {
        let left = self.account().await.ok()?.recovery_codes_left?;
        let needed = left == 0;
        self.hint_codes_needed(needed);
        Some(needed)
    }

    /// Set the hint, here and in the saved session. Failing to save it is only logged:
    /// the server stays the truth, and the next answer from it saves it again.
    fn hint_codes_needed(&self, needed: bool) {
        let was = self
            .shared
            .recovery_codes_unsaved
            .swap(needed, std::sync::atomic::Ordering::Relaxed);
        if was != needed
            && let Err(e) = self.save_codes_hint(needed)
        {
            tracing::warn!(error = %e, "couldn't save whether recovery codes are needed");
        }
    }

    /// The saved session's [`SavedSession::recovery_codes_unsaved`], if the saved session
    /// is still this account's.
    fn save_codes_hint(&self, needed: bool) -> Result<()> {
        let Some(storage) = &self.shared.storage else {
            return Ok(());
        };
        let _alone = open_here::at_the_session(self.shared.folder());
        let Some(mut saved) = storage.load()? else {
            return Ok(());
        };
        if saved.user.id != self.user().id || saved.recovery_codes_unsaved == needed {
            return Ok(());
        }
        saved.recovery_codes_unsaved = needed;
        storage.save(&saved)
    }

    /// Ask for this account to be deleted, with its `password` and its `username` typed
    /// to confirm; `delete_messages` deletes every message it wrote too, afterwards, and
    /// `delete_comments` with them its comments in docs: only if whoever asks was told so,
    /// where [`ClientHandle::server_deletes_comments`].
    /// Every session ends at once, this one too: call [`ClientHandle::logout`] next to
    /// delete what this device holds. The account goes at the time returned, unless
    /// someone signs in to it before then. Refused while it owns a workspace or apps,
    /// or is the server's only admin ([`ClientError::Refused`], with why).
    pub async fn delete_account(
        &self,
        password: &str,
        username: &str,
        delete_messages: bool,
        delete_comments: bool,
    ) -> Result<OffsetDateTime> {
        let req = yapp_protocol::account::DeleteAccountRequest {
            password: password.to_owned(),
            username: username.trim().to_owned(),
            delete_messages,
            delete_comments,
        };
        let resp = self
            .shared
            .api
            .delete_account(&req)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::WrongPassword,
                    ..
                } => ClientError::WrongPassword,
                other => other.into(),
            })?;
        Ok(resp.delete_at)
    }

    /// Change the password. Every other session is signed out; this one stays. The
    /// server ends unused recovery codes too: [`Self::recovery_codes_needed`] then says
    /// whether to make new ones. And it removes your passkeys, except `keep_passkeys`.
    pub async fn change_password(
        &self,
        current: &str,
        new: &str,
        keep_passkeys: Vec<PasskeyId>,
    ) -> Result<()> {
        let new =
            NewPassword::parse(new).map_err(|e| ClientError::InvalidPassword(e.to_string()))?;
        self.shared
            .api
            .change_password(current, new.as_str(), keep_passkeys)
            .await
            .map_err(|e| match e {
                ApiError::Status {
                    code: ErrorCode::WrongPassword,
                    ..
                } => ClientError::WrongPassword,
                other => other.into(),
            })
    }

    /// Revoke the session on the server (best effort), then delete all local data for
    /// this account: its cache, its files and the saved session. What's written in docs is
    /// sent first, for two seconds at the most; what isn't by then is deleted as well, so
    /// ask [`Self::unsent_docs`] before calling this. What another client still
    /// uses stays for now, and the answer says so. On an error not all of it is gone, and
    /// after [`ClientError::NotAllDeleted`] the next start tries again. An offline handle
    /// (a fixture or benchmark cache) has no session and owns no files: it only closes.
    ///
    /// Your call ends when this is called, not once the server has answered: with it go
    /// your microphone, camera and share, and a preview of your camera.
    pub fn logout(self) -> impl Future<Output = Result<LeftHere>> + Send {
        crate::call::ready::leaving(&self.shared);
        self.shared.calls_end.cancel();
        self.sign_out()
    }

    async fn sign_out(self) -> Result<LeftHere> {
        if self.shared.offline {
            self.shutdown().await;
            return Ok(LeftHere::Nothing);
        }
        crate::live_docs::all_sent(&self.shared, DOCS_SENT_WITHIN).await;
        self.end_session().await;
        self.delete_saved(true).await
    }

    /// Undo signing in, for when nobody waited for it: its session ends, and what it saved
    /// here goes. Not what was here before it: an account's messages, drafts and what
    /// wasn't sent yet. Nor what another client uses.
    pub async fn undo_sign_in(self) -> Result<()> {
        if self.shared.offline {
            self.shutdown().await;
            return Ok(());
        }
        self.end_session().await;
        let was_here = (self.shared.cache_was_here).load(std::sync::atomic::Ordering::Acquire);
        self.delete_saved(!was_here).await.map(|_| ())
    }

    /// End the session at the server, if it answers, and stop syncing.
    async fn end_session(&self) {
        if let Err(e) = self.shared.api.logout().await {
            tracing::warn!(error = %e, "server logout failed; going on here anyway");
        }
        self.stop().await;
    }

    /// Close, then [`Shared::delete_saved`].
    async fn delete_saved(&self, kept_too: bool) -> Result<LeftHere> {
        self.close_files().await;
        let sh = self.shared.clone();
        let deleting = tokio::task::spawn_blocking(move || sh.delete_saved(kept_too));
        deleting.await.map_err(|_| ClientError::Closed)?
    }

    /// Close what's kept here. A download or upload still going may end later than this.
    async fn close_files(&self) {
        self.shared.cache.close().await;
        self.shared.kept_files.end().await;
    }

    /// This client's cache, to put things in as a server would, for an app's tests.
    #[cfg(feature = "testing")]
    pub fn cache_for_tests(&self) -> Cache {
        self.shared.cache.clone()
    }

    /// Stop syncing and close the cache. Pending sends stay queued on disk, unless the
    /// account signed out here meanwhile and this was its last client.
    pub async fn shutdown(self) {
        self.stop().await;
        self.close_files().await;
        self.shared.hold_open(None);
        let sh = self.shared.clone();
        if (tokio::task::spawn_blocking(move || sh.settle_mark()).await).is_err() {
            tracing::warn!("finishing an earlier sign-out stopped");
        }
    }

    /// Ends every task and waits for it, so each of them has to end once `cancel` is
    /// cancelled, whatever it's in the middle of (tests/closing.rs).
    async fn stop(&self) {
        self.shared.calls.one_call().closes(&self.shared);
        crate::call::ready::leaving(&self.shared);
        self.shared.cancel.cancel();
        let tasks: Vec<_> =
            std::mem::take(&mut *self.tasks.lock().unwrap_or_else(|p| p.into_inner()));
        for t in tasks {
            let _ = t.await;
        }
        self.shared.live_docs_jobs.end().await;
        self.shared.games.end().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server's gone by the time the replaced session would be ended there.
    #[tokio::test]
    async fn a_replaced_session_that_cant_be_ended_doesnt_keep_the_new_one_from_signing_in() {
        let dir = tempfile::tempdir().unwrap();
        // Nobody listens there.
        let nowhere = "http://127.0.0.1:9".parse().unwrap();
        let config = || ClientConfig::new(Url::clone(&nowhere), dir.path().into());
        let user = UserDto {
            id: UserId::new(),
            username: "ida".into(),
            display_name: "Ida".into(),
            avatar: None,
            bot: false,
        };
        let sign_in = |token: &str| {
            let resp = serde_json::json!({
                "token": token, "expires_at": "2099-01-01T00:00:00Z", "user": user,
            });
            let http = http_client(&config()).unwrap();
            let resp = serde_json::from_value(resp).unwrap();
            ClientHandle::signed_in(config(), http, resp, false).unwrap()
        };
        let first = sign_in("first");
        let second = sign_in("second");
        let saved = || session_storage(&config()).load().unwrap().map(|s| s.token);
        assert_eq!(saved().as_deref(), Some("second"));
        second.shutdown().await;
        assert_eq!(saved().as_deref(), Some("second"));
        assert_eq!(first.logout().await.unwrap(), LeftHere::SignedInSince);
    }
}
