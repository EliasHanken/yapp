use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use yapp_protocol::http::{ErrorBody, ErrorCode, ErrorDetail, RateLimitKind};
use yapp_protocol::panels::PageProblem;

use crate::storage::PutError;

/// Errors surfaced to API callers (ADR-0007). `Internal` details are logged, never sent.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found")]
    NotFound,
    #[error("unauthorized")]
    Unauthorized,
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("payload too large")]
    PayloadTooLarge,
    /// The body isn't in a format this endpoint reads; the message says which to send.
    #[error("{0}")]
    UnsupportedMediaType(&'static str),
    /// `limit` says which per-person limit it was; none for signing in.
    #[error("rate limited")]
    RateLimited {
        retry_after_s: u64,
        limit: Option<RateLimitKind>,
    },
    #[error("current password is wrong")]
    WrongPassword,
    #[error("forbidden")]
    Forbidden,
    /// They see the channel, and this is only for some roles there (`channel.access.v1`).
    #[error("{}", .0.refusal())]
    LimitedHere(yapp_domain::ChannelUse),
    /// The community turned playing together off (`games.together.v1`).
    #[error("games are turned off in this community's channels")]
    GamesOff,
    /// Whoever runs the community paused this game there. `forbidden`, as above: an app shows
    /// the words of such a refusal, and takes a `conflict` here for a full channel.
    #[error("this game is paused here")]
    GamePaused,
    #[error("invite is invalid, used or expired")]
    InvalidInvite,
    /// It has as many accounts as it takes (`--max-accounts`). `conflict`, whose message apps
    /// since 0.0.8 show as it stands: a code of its own would read "Server error" in them.
    #[error(
        "this server is full and takes no new accounts right now. Your invite isn't used up. \
         Ask whoever runs the server to make room, then try again"
    )]
    ServerFull,
    /// One answer for an unknown user, a wrong code and a used one.
    #[error("that username and recovery code don't work")]
    InvalidRecovery,
    #[error("those recovery codes are no longer waiting to be saved")]
    RecoveryCodesExpired,
    /// One answer for every link code that gives nothing: unknown, used, run out, or its maker
    /// may not any more. Its page tells the maker which.
    #[error("this code doesn't work. It works once, for 10 minutes: get a new one in YAPP")]
    InvalidLinkCode,
    #[error("sign-up links aren't allowed in this workspace")]
    SignUpOff,
    #[error("username is taken")]
    UsernameTaken,
    #[error("a channel with that name exists")]
    NameTaken,
    #[error("a role with that name exists")]
    RoleNameTaken,
    #[error("this server has no such endpoint")]
    UnknownEndpoint,
    /// An app's manifest has problems, one line per field.
    #[error("{0}")]
    InvalidManifest(String),
    #[error("another app already uses that manifest id")]
    AppIdTaken,
    #[error(
        "the app isn't as you saw it: look again at its version, what it may do and what it asks a yes for"
    )]
    ManifestChanged,
    #[error("this app is switched off on this server")]
    AppKilled,
    #[error("this app's developer paused it")]
    AppPaused,
    #[error("this app is disabled")]
    AppDisabled,
    /// Said to an agent's program alone.
    #[error("agents are stopped here")]
    AgentsStopped,
    #[error("that's an app's bot: uninstall the app instead")]
    UninstallApp,
    /// The app is installed where that conflicts; the message says where.
    #[error("{0}")]
    AppInstalled(&'static str),
    /// A bot asked for something its approved scopes don't allow.
    #[error("this needs the {0} scope")]
    MissingScope(yapp_app_manifest::Scope),
    /// An interaction was answered already, or its time ran out.
    #[error("this interaction was answered already, or its time to answer ran out")]
    InteractionExpired,
    /// A panel's page that can't be shown, and all that's wrong with it.
    #[error("{}", need_a_change(.0.len()))]
    InvalidPage(Vec<PageProblem>),
    /// A bot's answer for the channel, to a press on a widget or panel by someone who
    /// may only look there.
    #[error(
        "whoever used the bot may not start things in this channel, or not any more: answer \
         them alone, with `ephemeral`"
    )]
    PrivateOnly,
    /// A bot went over one of its installation's limits.
    #[error("over this app's limit of {}", .0.limit)]
    BotLimited(crate::apps::limits::Refused),
    /// A service we rely on failed; the message says which, in plain words.
    #[error("{0}")]
    Unavailable(&'static str),
    /// The poll has ended (#161).
    #[error("this poll has ended")]
    PollClosed,
    /// Someone voted, so the poll's options are fixed (#161).
    #[error("someone has voted, so the options can't change; the question can")]
    PollLocked,
    /// It was done already, such as closing a report that's closed (beta slice 5a).
    #[error("{0}")]
    Conflict(&'static str),
    /// Words an agent named don't stand in the page exactly once (`agents.write.v1`), and the
    /// lines that come nearest.
    #[error("{message}")]
    WordsChanged { message: String, near: Vec<String> },
    /// Somebody else has the task an agent wanted: the sentence says who.
    #[error("{0}")]
    TaskTaken(String),
    /// Why a bot can't play in a voice room now (`bots.voice.v1`): each has a code of its own.
    #[error("nobody is in that room")]
    RoomEmpty,
    #[error("as many bots play in that room as may")]
    BotsFull,
    #[error("it plays in as many rooms as it may")]
    TooManyRooms,
    /// Closing a channel this way would take it from these people, who stand above whoever
    /// asks (`channel.access.v1`). All of them read it, as whoever asks does.
    #[error(
        "{0} would lose this channel, and you can't take it from someone above you: \
             add them by name, or list a role they have"
    )]
    ShutsOut(String),
    /// Timed out in this workspace until then (beta slice 5b).
    #[error("you're timed out here until {0}")]
    TimedOut(time::OffsetDateTime),
    /// Muted for everyone in this workspace's voice rooms until then (`voice.host.v1`).
    #[error("a moderator muted you here until {0}")]
    VoiceMuted(time::OffsetDateTime),
    /// The word filter refused it (beta slice 5b): the workspace's note, for the sender.
    /// `400`, so older apps mark the message failed rather than send it again.
    #[error("{0}")]
    Filtered(String),
    /// Not an error: the word filter held the message for review. Apps on
    /// `moderation.v1` are answered `202` with it where posting is handled; anywhere it
    /// reaches as an error it reads as [`AppError::Filtered`] with
    /// [`HELD_FOR_OLDER_APPS`], so no app shows a held message as sent.
    #[error("{HELD_FOR_OLDER_APPS}")]
    Held(Box<yapp_protocol::peace::HeldDto>),

    /// The workspace has rules this person hasn't agreed to (beta slice 6). Said so an
    /// app without `welcome.v1`, which shows the message, points its person somewhere.
    #[error("read and agree to this workspace's rules first (update YAPP if you can't see them)")]
    RulesNotAccepted,
    /// The password was right, and the account uses two-step sign-in: the code is next.
    /// `update_app` for an app without `two_factor.v1`, which can't send one and shows
    /// the message.
    #[error("{}", match update_app {
        true => "this account uses two-step sign-in: update YAPP to sign in",
        false => "enter the 6-digit code from your authenticator app",
    })]
    TwoFactorRequired { update_app: bool },
    /// A two-step code that's wrong, expired or used: `401` when signing in, `400` when
    /// turning it on or off.
    #[error("that code didn't work: enter the newest one from your authenticator app")]
    InvalidTwoFactor { signing_in: bool },
    /// The person named takes messages only from people they already talk to (DM
    /// safety): the name to show.
    #[error("{0} only takes messages from people they already talk to")]
    DmClosed(String),
    /// The person named takes messages only from friends and people they already talk
    /// to (Friends): `dm_closed` too, with its own sentence.
    #[error("{0} only takes messages from friends and people they already talk to")]
    DmFriendsOnly(String),
    /// No friend request went to that name: one answer for a name nobody has, a bot, a
    /// deleted account and a setting that refuses the sender (Friends).
    #[error(
        "couldn't send a request to that name: check the spelling; they may not take friend requests"
    )]
    FriendRequestRefused,
    #[error("you're friends already")]
    AlreadyFriends,
    #[error(
        "you have {} friend requests waiting: cancel some first",
        yapp_domain::MAX_OUTGOING_FRIEND_REQUESTS
    )]
    TooManyRequestsOut,
    /// You asked someone you blocked to be friends: yours to know (Friends).
    #[error("you blocked them: unblock them to send a friend request")]
    YouBlockedThem,
    /// Someone has as many friends as anyone may: the sentence says who.
    #[error("{0}")]
    FriendsFull(&'static str),
    /// A call has this many cameras on, as many as one call may (`camera.v1`).
    #[error("{0} cameras are on in this call: that's as many as a call may have")]
    CamerasFull(usize),
    /// A bot keeps as much as one installation may ([`crate::apps::storage`]).
    #[error("this bot keeps as much as it may: 500 keys, 1 MB in all. Delete some first")]
    StorageFull,
    /// A passkey or its page's hand-back that isn't accepted (`passkeys.v1`), whatever the
    /// reason: `401` when signing in, `400` when adding one.
    #[error("that passkey didn't work: start again")]
    PasskeyRefused { signing_in: bool },
    /// Someone can't be talked to aside (`voice.aside.v1`): who, if they're in the call. Why
    /// is never said, as it may be a block.
    #[error("{} can't be reached aside", .0.as_ref().map_or("They", |(_, name)| name))]
    AsideUnreachable(Option<(yapp_domain::UserId, String)>),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// What an error answer was, kept on the response for the layers around a handler (the
/// bot API's refusals go in its app's log): its code, and a detail safe to keep, never
/// the message, which may quote what was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorFacts {
    pub code: ErrorCode,
    /// The scope that was missing, or the bot limit that was hit.
    pub detail: Option<&'static str>,
}

/// What an app without `moderation.v1` is told about its message held for review.
pub const HELD_FOR_OLDER_APPS: &str = "Your message is waiting for a moderator";

impl From<PutError> for AppError {
    fn from(e: PutError) -> Self {
        match e {
            PutError::TooLarge { .. } => AppError::PayloadTooLarge,
            PutError::Idle => AppError::InvalidRequest("the upload stalled".into()),
            PutError::Body(why) => AppError::InvalidRequest(why),
            PutError::Io(e) => AppError::Internal(e.into()),
        }
    }
}

impl From<yapp_domain::EventError> for AppError {
    fn from(e: yapp_domain::EventError) -> Self {
        AppError::InvalidRequest(e.to_string())
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Internal(e.into())
    }
}

impl AppError {
    pub fn code(&self) -> ErrorCode {
        match self {
            AppError::NotFound | AppError::InvalidLinkCode => ErrorCode::NotFound,
            AppError::Unauthorized => ErrorCode::Unauthorized,
            AppError::InvalidRequest(_) => ErrorCode::InvalidRequest,
            AppError::PayloadTooLarge => ErrorCode::PayloadTooLarge,
            AppError::UnsupportedMediaType(_) => ErrorCode::InvalidRequest,
            AppError::RateLimited { .. } => ErrorCode::RateLimited,
            AppError::WrongPassword => ErrorCode::WrongPassword,
            AppError::Forbidden
            | AppError::LimitedHere(_)
            | AppError::GamesOff
            | AppError::GamePaused => ErrorCode::Forbidden,
            AppError::InvalidInvite => ErrorCode::InvalidInvite,
            AppError::InvalidRecovery => ErrorCode::InvalidRecovery,
            AppError::RecoveryCodesExpired => ErrorCode::RecoveryCodesExpired,
            AppError::SignUpOff => ErrorCode::SignUpOff,
            AppError::UsernameTaken => ErrorCode::UsernameTaken,
            AppError::NameTaken | AppError::RoleNameTaken => ErrorCode::NameTaken,
            AppError::UnknownEndpoint => ErrorCode::UnknownEndpoint,
            AppError::Unavailable(_) => ErrorCode::Unavailable,
            AppError::InvalidManifest(_) => ErrorCode::InvalidManifest,
            AppError::AppIdTaken => ErrorCode::AppIdTaken,
            AppError::ManifestChanged => ErrorCode::ManifestChanged,
            AppError::AppKilled => ErrorCode::AppKilled,
            AppError::AppPaused => ErrorCode::AppPaused,
            AppError::AppDisabled => ErrorCode::AppDisabled,
            AppError::AgentsStopped => ErrorCode::AgentsStopped,
            AppError::UninstallApp => ErrorCode::UninstallApp,
            AppError::AppInstalled(_) => ErrorCode::AppInstalled,
            AppError::MissingScope(_) => ErrorCode::MissingScope,
            AppError::BotLimited(_) => ErrorCode::RateLimited,
            AppError::InvalidPage(_) => ErrorCode::InvalidPage,
            AppError::PrivateOnly => ErrorCode::PrivateOnly,
            AppError::InteractionExpired => ErrorCode::InteractionExpired,
            AppError::PollClosed => ErrorCode::PollClosed,
            AppError::PollLocked => ErrorCode::PollLocked,
            AppError::Conflict(_) | AppError::ShutsOut(_) | AppError::ServerFull => {
                ErrorCode::Conflict
            }
            AppError::WordsChanged { .. } => ErrorCode::WordsChanged,
            AppError::TaskTaken(_) => ErrorCode::TaskTaken,
            AppError::RoomEmpty => ErrorCode::RoomEmpty,
            AppError::BotsFull => ErrorCode::BotsFull,
            AppError::TooManyRooms => ErrorCode::TooManyRooms,
            AppError::TimedOut(_) => ErrorCode::TimedOut,
            AppError::VoiceMuted(_) => ErrorCode::VoiceMuted,
            AppError::Filtered(_) | AppError::Held(_) => ErrorCode::Filtered,
            AppError::RulesNotAccepted => ErrorCode::RulesNotAccepted,
            AppError::TwoFactorRequired { .. } => ErrorCode::TwoFactorRequired,
            AppError::InvalidTwoFactor { .. } => ErrorCode::InvalidTwoFactor,
            AppError::DmClosed(_) | AppError::DmFriendsOnly(_) => ErrorCode::DmClosed,
            AppError::FriendRequestRefused => ErrorCode::FriendRequestRefused,
            AppError::AlreadyFriends => ErrorCode::AlreadyFriends,
            AppError::TooManyRequestsOut => ErrorCode::TooManyRequestsOut,
            AppError::FriendsFull(_) => ErrorCode::FriendsFull,
            AppError::CamerasFull(_) => ErrorCode::CamerasFull,
            AppError::StorageFull => ErrorCode::StorageFull,
            AppError::YouBlockedThem => ErrorCode::YouBlockedThem,
            AppError::PasskeyRefused { .. } => ErrorCode::PasskeyRefused,
            AppError::AsideUnreachable(_) => ErrorCode::AsideUnreachable,
            AppError::Internal(_) => ErrorCode::Internal,
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AppError::NotFound | AppError::FriendRequestRefused | AppError::InvalidLinkCode => {
                StatusCode::NOT_FOUND
            }
            AppError::Unauthorized => StatusCode::UNAUTHORIZED,
            AppError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            AppError::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            AppError::UnsupportedMediaType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            AppError::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            AppError::WrongPassword
            | AppError::Forbidden
            | AppError::LimitedHere(_)
            | AppError::GamesOff
            | AppError::GamePaused
            | AppError::PrivateOnly
            | AppError::YouBlockedThem
            | AppError::TimedOut(_)
            | AppError::VoiceMuted(_)
            | AppError::RulesNotAccepted
            | AppError::DmClosed(_)
            | AppError::DmFriendsOnly(_) => StatusCode::FORBIDDEN,
            AppError::InvalidInvite | AppError::Filtered(_) | AppError::Held(_) => {
                StatusCode::BAD_REQUEST
            }
            AppError::InvalidRecovery | AppError::TwoFactorRequired { .. } => {
                StatusCode::UNAUTHORIZED
            }
            AppError::InvalidTwoFactor { signing_in: true }
            | AppError::PasskeyRefused { signing_in: true } => StatusCode::UNAUTHORIZED,
            AppError::InvalidTwoFactor { signing_in: false }
            | AppError::PasskeyRefused { signing_in: false } => StatusCode::BAD_REQUEST,
            AppError::SignUpOff => StatusCode::FORBIDDEN,
            AppError::UsernameTaken
            | AppError::NameTaken
            | AppError::RoleNameTaken
            | AppError::ServerFull => StatusCode::CONFLICT,
            AppError::UnknownEndpoint => StatusCode::NOT_FOUND,
            AppError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            AppError::InvalidManifest(_) | AppError::InvalidPage(_) => StatusCode::BAD_REQUEST,
            AppError::AppIdTaken
            | AppError::ManifestChanged
            | AppError::UninstallApp
            | AppError::AppPaused
            | AppError::AppInstalled(_) => StatusCode::CONFLICT,
            AppError::AppKilled
            | AppError::AppDisabled
            | AppError::AgentsStopped
            | AppError::MissingScope(_) => StatusCode::FORBIDDEN,
            AppError::BotLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            AppError::InteractionExpired | AppError::RecoveryCodesExpired => StatusCode::GONE,
            AppError::PollClosed
            | AppError::PollLocked
            | AppError::Conflict(_)
            | AppError::WordsChanged { .. }
            | AppError::TaskTaken(_)
            | AppError::RoomEmpty
            | AppError::BotsFull
            | AppError::TooManyRooms
            | AppError::ShutsOut(_)
            | AppError::AlreadyFriends
            | AppError::TooManyRequestsOut
            | AppError::FriendsFull(_)
            | AppError::CamerasFull(_)
            | AppError::AsideUnreachable(_)
            | AppError::StorageFull => StatusCode::CONFLICT,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

fn need_a_change(things: usize) -> String {
    match things {
        1 => "1 thing on this page needs a change".to_owned(),
        n => format!("{n} things on this page need a change"),
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let message = match &self {
            AppError::Internal(e) => {
                tracing::error!(error = %e, "internal error");
                "internal error".to_owned()
            }
            // The code already says what kind of error it is: the message is the reason.
            AppError::InvalidRequest(why) | AppError::InvalidManifest(why) => why.clone(),
            other => other.to_string(),
        };
        let limit = match &self {
            AppError::RateLimited { limit, .. } => *limit,
            _ => None,
        };
        let user_id = match &self {
            AppError::AsideUnreachable(who) => who.as_ref().map(|(id, _)| *id),
            _ => None,
        };
        let problems = match &self {
            AppError::InvalidPage(problems) => problems.clone(),
            _ => Vec::new(),
        };
        let near = match &self {
            AppError::WordsChanged { near, .. } => near.clone(),
            _ => Vec::new(),
        };
        let facts = ErrorFacts {
            code: self.code(),
            detail: match &self {
                AppError::MissingScope(scope) => Some(scope.as_str()),
                AppError::BotLimited(r) => Some(r.limit),
                _ => None,
            },
        };
        let body = ErrorBody {
            error: ErrorDetail {
                code: self.code(),
                message,
                limit,
                user_id,
                problems,
                near,
            },
        };
        let mut resp = (self.status(), Json(body)).into_response();
        resp.extensions_mut().insert(facts);
        let retry_after_s = match self {
            AppError::RateLimited { retry_after_s, .. } => Some(retry_after_s),
            AppError::BotLimited(r) => Some(r.retry_after_s),
            _ => None,
        };
        if let Some(retry_after_s) = retry_after_s
            && let Ok(v) = HeaderValue::from_str(&retry_after_s.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp
    }
}
