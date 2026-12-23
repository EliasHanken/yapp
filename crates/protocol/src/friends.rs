//! Friends (`friends.v1`, docs/plans/2026-12-20-friends.md): friend requests by exact
//! username, and your friends list. Every route acts on the session's own person, and
//! answers an app without the feature as an unknown route.
//!
//! - `POST /v1/friends/requests` ([`SendFriendRequest`]): ask someone by their exact
//!   username (case doesn't matter), or by id if you can already see them. Answered with
//!   [`SendFriendRequestResponse`]: `sent`, or `friends` when they had asked you (sending
//!   accepts theirs). Every send counts against the `friend_requests` limit (10 an hour)
//!   before anything is looked up. One answer, `404 friend_request_refused`, for a name
//!   nobody has, a bot, a deleted account, and someone whose setting doesn't take
//!   requests from you; `409 already_friends`; `409 too_many_requests_out` past 100
//!   waiting; `409 friends_full` at 1,000 friends; `403 you_blocked_them` for someone you
//!   blocked; `400` for yourself. Anything else is "sent", even when the request will
//!   never reach them (they blocked you, declined you lately, or have too many waiting).
//! - `GET /v1/friends` ([`FriendsResponse`]): your friends, the requests waiting on you
//!   and the ones you sent. A request you sent shows only as sent, never whether it was
//!   seen, declined or held back; it goes from both lists after 30 days.
//! - `POST /v1/friends/requests/{user_id}/accept` and `/decline`: `404` for anything that
//!   isn't a request waiting on you. Whoever asked is never told of a decline.
//!   `409 friends_full` when either of you has 1,000 friends.
//! - `DELETE /v1/friends/requests/{id}`: cancel your own request, by the request's own `id`
//!   ([`OutgoingFriendRequestDto::id`]): you may not know the recipient's.
//! - `DELETE /v1/friends/{user_id}`: end a friendship, either side.
//! - `GET`/`PUT /v1/account/friend-settings` ([`FriendSettingsDto`]): who can send you
//!   requests. Requests already waiting stay.
//! - `POST /v1/friends/{user_id}/wave` (`waves.v1`): a silent hello to a friend, whose
//!   devices hear `friend.waved`. `404` for anyone else. One at a time: `429` with
//!   the limit `waves` until they wave back or [`WAVE_WAITS_MINUTES`] pass. Always `204` otherwise, also when it's not
//!   passed on because they set Do Not Disturb or show as offline. Nothing is stored.
//! - Your devices hear of every change to your lists they can see as `friends.changed`,
//!   a bare signal: read the list again.
//! - Blocking someone ends your friendship and any request between you; a pending
//!   request can be reported to the server's admins (`POST /v1/reports` with
//!   `friend_request`), which also declines it.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{FriendRequestId, FriendRequestsFrom, UserId};

use crate::http::UserDto;

/// How long a wave waits for its answer, in minutes: it's shown to your friend for as long,
/// and keeps you from waving at them again.
pub const WAVE_WAITS_MINUTES: u32 = 60;

/// Body of `POST /v1/friends/requests`: whom to ask, by `username` or `user_id` (exactly
/// one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendFriendRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Only someone you can already see (you share a workspace or a conversation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
}

/// What sending a request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FriendRequestOutcome {
    /// Sent: it waits for them.
    Sent,
    /// They had asked you, so you're friends now.
    Friends,
    /// An outcome a newer server knows.
    #[serde(other)]
    Unknown,
}

/// The answer to `POST /v1/friends/requests`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendFriendRequestResponse {
    pub outcome: FriendRequestOutcome,
}

/// One of your friends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendDto {
    pub user: UserDto,
    /// When you became friends.
    #[serde(with = "time::serde::rfc3339")]
    pub since: OffsetDateTime,
}

/// A request waiting on you.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingFriendRequestDto {
    pub user: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
}

/// A request you sent: only that it was sent, never whether they saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingFriendRequestDto {
    /// What to cancel it by.
    pub id: FriendRequestId,
    /// The name you asked for, as you typed it; if they rename, it stays.
    pub username: String,
    /// Who they are, only when you could see them anyway (you share a workspace or a
    /// conversation): a request doesn't show you a stranger's id, picture or display
    /// name, or follow them to a new name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserDto>,
    #[serde(with = "time::serde::rfc3339")]
    pub sent_at: OffsetDateTime,
}

/// `GET /v1/friends`: friends by username; requests newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendsResponse {
    pub friends: Vec<FriendDto>,
    pub incoming: Vec<IncomingFriendRequestDto>,
    pub outgoing: Vec<OutgoingFriendRequestDto>,
}

/// `GET /v1/account/friend-settings`: who can send you friend requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendSettingsDto {
    pub requests_from: FriendRequestsFrom,
}

/// Body of `PUT /v1/account/friend-settings`; answered with [`FriendSettingsDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateFriendSettingsRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub requests_from: FriendRequestsFrom,
}
