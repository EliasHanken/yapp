//! HTTP request and response bodies.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ChannelMedium, ClientMessageId, CustomEmojiId,
    CustomEmojiName, InviteId, MessageId, PasskeyId, Presence, ProfileColour, ProfileImageId,
    ReactionEmoji, RecoveryBatchId, Role, Seq, SessionId, StickerId, StickerName, Tone, UserId,
    WorkspaceId,
};

use crate::agent_offer::AgentWay;
use crate::look::LookDto;
use crate::panels::PageProblem;
use crate::profile::StatusTextDto;

/// Writes `<redacted>` in place of a secret field in `Debug` output.
pub(crate) struct Redacted;

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    /// The 6-digit code from an authenticator app, for an account with two-step sign-in
    /// (`two_factor.v1`). Sent again with the password after the server answered
    /// [`ErrorCode::TwoFactorRequired`]; older apps never send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("username", &self.username)
            .field("password", &Redacted)
            .field("code", &self.code.as_ref().map(|_| Redacted))
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginResponse {
    pub token: String,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    pub user: UserDto,
    /// After signing up with an invite that names one: the channel to open first (a
    /// public channel of the invite's workspace). Only to apps with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_channel_id: Option<ChannelId>,
    /// After signing up: the account's ten recovery codes, said this once and never
    /// again, waiting to be confirmed like any new ones ([`ConfirmRecoveryCodesRequest`]).
    /// Made only for apps with `onboarding.v1`, which show them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_codes: Option<RecoveryCodesResponse>,
    /// Signing in cancelled the account's deletion, asked for less than 7 days ago
    /// (beta slice 7). Only to apps with `account.v1`, which say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deletion_cancelled: bool,
    /// A recovery code was used (`POST /v1/recover`), so two-step sign-in was turned off:
    /// the authenticator may be what was lost. Only to apps with `two_factor.v1`, which
    /// say so and offer to turn it on again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub two_factor_turned_off: bool,
    /// A recovery code was used, so the account's passkeys were removed: whoever took the
    /// account may have added one. Only to apps with `passkeys.v1`, which say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub passkeys_removed: bool,
    /// A recovery code was used: how many bots' tokens and webhooks' addresses this person made
    /// ended with it, without their agents. Only to apps with `keys.v1`, which say so.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bots_and_webhooks_ended: u64,
}

impl std::fmt::Debug for LoginResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginResponse")
            .field("token", &Redacted)
            .field("expires_at", &self.expires_at)
            .field("user", &self.user)
            .field("landing_channel_id", &self.landing_channel_id)
            .field("recovery_codes", &Redacted)
            .field("deletion_cancelled", &self.deletion_cancelled)
            .field("two_factor_turned_off", &self.two_factor_turned_off)
            .field("passkeys_removed", &self.passkeys_removed)
            .field("bots_and_webhooks_ended", &self.bots_and_webhooks_ended)
            .finish()
    }
}

/// `POST /v1/account/recover`, with no session: set a new password with a recovery
/// code. Answered with a [`LoginResponse`]; every other session of the account ends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverRequest {
    pub username: String,
    pub recovery_code: String,
    pub new_password: String,
}

impl std::fmt::Debug for RecoverRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoverRequest")
            .field("username", &self.username)
            .field("recovery_code", &Redacted)
            .field("new_password", &Redacted)
            .finish()
    }
}

/// `POST /v1/account/recovery-codes`: ten new recovery codes for the caller. Needs the
/// current password. They work only once confirmed, which also ends the old ones; until
/// then the old ones keep working.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRecoveryCodesRequest {
    pub password: String,
}

impl std::fmt::Debug for NewRecoveryCodesRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewRecoveryCodesRequest")
            .field("password", &Redacted)
            .finish()
    }
}

/// New recovery codes, said this once and never again: the answer to
/// [`NewRecoveryCodesRequest`], and part of a sign-up's [`LoginResponse`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryCodesResponse {
    /// Names these codes for [`ConfirmRecoveryCodesRequest`]; not a secret.
    pub batch: RecoveryBatchId,
    pub recovery_codes: Vec<String>,
}

impl std::fmt::Debug for RecoveryCodesResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryCodesResponse")
            .field("batch", &self.batch)
            .field("recovery_codes", &Redacted)
            .finish()
    }
}

/// `POST /v1/account/recovery-codes/confirm`, answered 204: the person saved these codes,
/// so they now work and the account's earlier unused ones end. Confirming them again is
/// fine. New codes wait 15 minutes, and only the latest; after that this is
/// [`ErrorCode::RecoveryCodesExpired`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRecoveryCodesRequest {
    pub batch: RecoveryBatchId,
}

/// One of the caller's own live sessions (`GET /v1/sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDto {
    pub id: SessionId,
    /// What signed in, from the client's User-Agent (e.g. "YAPP desktop (macos)").
    pub label: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// The session making this request.
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListSessionsResponse {
    pub sessions: Vec<SessionDto>,
}

/// `POST /v1/account/password`. On success every other session of the user is revoked,
/// and their unused recovery codes end: [`AccountDto::recovery_codes_left`] says 0 until
/// they save new ones. Passkeys not in `keep_passkeys` are removed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
    /// The passkeys the person looked at and keeps (`passkeys.v1`): send it only to a
    /// server that lists that. Without it, all of them are removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_passkeys: Vec<PasskeyId>,
}

impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &Redacted)
            .field("new_password", &Redacted)
            .field("keep_passkeys", &self.keep_passkeys)
            .finish()
    }
}

/// `GET /v1/account`: who the caller is, and what they may administer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountDto {
    pub user: UserDto,
    /// May create and revoke invites for this instance.
    pub instance_admin: bool,
    /// Recovery codes not yet used. Only to apps with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_codes_left: Option<u8>,
    /// May register apps (Connect slice 1): everyone, unless the server registers apps
    /// for instance admins only or barred this account from making them. Missing from
    /// older servers, where only instance admins may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_register_apps: Option<bool>,
}

/// `POST /v1/invites` (instance admins). Omitted fields take the server's defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateInviteRequest {
    /// The workspace people who use the invite join as members.
    #[serde(default)]
    pub workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub max_uses: Option<u32>,
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

/// An invite as admins see it. The code itself is shown once, at creation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteDto {
    pub id: InviteId,
    pub workspace_id: Option<WorkspaceId>,
    pub workspace_name: Option<String>,
    pub max_uses: u32,
    pub uses: u32,
    /// False for a workspace link: it only lets existing accounts join.
    #[serde(default = "yes")]
    pub creates_accounts: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// Who made it; missing for the operator's (CLI) invites, a deleted account, and one of
    /// the instance's in a workspace's list, unless you made it or administer the instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<UserDto>,
    /// The channel people who use it open first. Only to apps with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_channel_id: Option<ChannelId>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateInviteResponse {
    pub invite: InviteDto,
    /// The secret invite code (`yapp_i_…`). The server keeps only its hash.
    pub code: String,
}

impl std::fmt::Debug for CreateInviteResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateInviteResponse")
            .field("invite", &self.invite)
            .field("code", &Redacted)
            .finish()
    }
}

fn yes() -> bool {
    true
}

/// `POST /v1/workspaces/{id}/invites` (owner and admins): a link for existing accounts to
/// join the workspace. Omitted fields take the server's defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWorkspaceInviteRequest {
    #[serde(default)]
    pub max_uses: Option<u32>,
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
    /// A sign-up link: it also creates accounts. The owner only, and only where the
    /// workspace says so (`WorkspaceDto::sign_up_allowed`). Read only with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub creates_accounts: bool,
    /// The channel people who use it open first: a public channel of the workspace.
    /// Read only with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_channel_id: Option<ChannelId>,
}

/// `POST /v1/invites/join`: join the invite's workspace with your account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinWorkspaceRequest {
    pub code: String,
}

impl std::fmt::Debug for JoinWorkspaceRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinWorkspaceRequest")
            .field("code", &Redacted)
            .finish()
    }
}

/// `POST /v1/invites/preview`, with or without a session: what an invite is for, so the
/// app can ask "Join <workspace>?" before it does anything (beta slice 4). The same rule
/// and per-address limit as the invite page; it never uses the invite. Every unusable
/// code gets the same `InvalidInvite`. The code is in the body so it stays out of logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InvitePreviewRequest {
    pub code: String,
}

impl std::fmt::Debug for InvitePreviewRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InvitePreviewRequest")
            .field("code", &Redacted)
            .finish()
    }
}

/// The answer to [`InvitePreviewRequest`]: what the invite page shows, and the icon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitePreviewResponse {
    /// `None` for an invite to the server with no workspace.
    pub workspace_name: Option<String>,
    /// It makes accounts (else it's for people who have one here).
    pub creates_accounts: bool,
    /// The workspace's icon, its colour and shape made up where nobody chose them, and never
    /// its banner. A picture on it is `POST /v1/invites/picture`, with the same body and the
    /// same limit. Not on the invite page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<LookDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinWorkspaceResponse {
    pub workspace_id: WorkspaceId,
    /// The channel to open first, if the invite names one. Only to apps with
    /// `onboarding.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_channel_id: Option<ChannelId>,
}

/// `GET /v1/invites` (instance admins: invites that create accounts) and
/// `GET /v1/workspaces/{id}/invites` (owner and admins: invites into the workspace),
/// still usable, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListInvitesResponse {
    pub invites: Vec<InviteDto>,
    /// Of a workspace's: its owner may make sign-up links there, so whoever may not knows to
    /// ask them. Older servers don't say, and older apps ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_makes_accounts: bool,
}

/// `POST /v1/accounts`: create an account with an invite. Answered with a
/// [`LoginResponse`]: the new account is signed in.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRequest {
    pub invite: String,
    pub username: String,
    pub display_name: String,
    pub password: String,
}

impl std::fmt::Debug for RegisterRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterRequest")
            .field("invite", &Redacted)
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("password", &Redacted)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UserDto {
    pub id: UserId,
    pub username: String,
    pub display_name: String,
    /// Their profile picture (`GET /v1/profile-images/{id}`); none shows initials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<ProfileImageId>,
    /// An app's bot, not a person (M3, ADR-0016): shown with a Bot badge wherever it
    /// appears. Left out for people.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
}

/// A person's profile: `GET /v1/users/{id}/profile` (people who share a workspace or
/// a conversation with them), and the answer to every change of your own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDto {
    pub user: UserDto,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bio: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<ProfileImageId>,
    /// Their status sentence (`profile_extras.v1`, as are the fields below): missing
    /// when they have none, it has passed its `clear_at`, they show as invisible, or
    /// either of you blocked the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<StatusTextDto>,
    /// How far their clock is from UTC, in minutes, when they share their local time
    /// (not with someone either of them blocked); an app shows the time for them from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset_minutes: Option<i16>,
    /// The day (midnight UTC) their account was made.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub here_since: Option<OffsetDateTime>,
    /// The colour they chose; missing is none (the app picks one from their id), and
    /// `Unknown` a colour a newer server knows, drawn as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<ProfileColour>,
}

impl ProfileDto {
    /// `user`'s profile with nothing else on it: no bio, banner or extras.
    pub fn default_for(user: UserDto) -> Self {
        Self {
            user,
            bio: String::new(),
            banner: None,
            status_text: None,
            utc_offset_minutes: None,
            here_since: None,
            colour: None,
        }
    }

    /// Without the `profile_extras.v1` fields, for an app that doesn't know them.
    pub fn without_extras(self) -> Self {
        Self {
            status_text: None,
            utc_offset_minutes: None,
            here_since: None,
            colour: None,
            ..self
        }
    }
}

/// `PUT /v1/account/presence`: the status you show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPresenceRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub presence: Presence,
}

/// `PUT /v1/account/activity`: whether this device has been left alone a while. You
/// show as idle (if you chose Online) while every device you have connected is idle.
/// Only counts while the device is connected; it starts out active each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetActivityRequest {
    pub idle: bool,
}

/// `PATCH /v1/account/profile`: change what is given, keep the rest. For the fields
/// that can be cleared, `null` clears (`Some(None)` here) and missing keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateProfileRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
    /// A new status sentence (`profile_extras.v1`, as are the fields below), with
    /// `status_clear_at` beside it as its end (missing: it stays until changed); `null`
    /// clears the sentence and its end.
    #[serde(
        default,
        deserialize_with = "crate::profile::nullable::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub status_text: Option<Option<String>>,
    /// When the sentence goes, in the future; `null` keeps it until changed. Alone, it
    /// changes the current sentence's end.
    #[serde(
        default,
        with = "crate::profile::nullable::rfc3339",
        skip_serializing_if = "Option::is_none"
    )]
    pub status_clear_at: Option<Option<OffsetDateTime>>,
    /// Share your local time (`true` needs `utc_offset_minutes` with it) or stop
    /// (`false` forgets the offset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_time: Option<bool>,
    /// Your clock's offset from UTC in minutes, −720 to 840 in quarter hours: with
    /// `local_time: true`, or alone while it's on, when your clock changes (summer time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset_minutes: Option<i16>,
    /// Your colour; `null` goes back to none.
    #[serde(
        default,
        deserialize_with = "crate::profile::nullable::known",
        skip_serializing_if = "Option::is_none"
    )]
    pub colour: Option<Option<ProfileColour>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListWorkspacesResponse {
    pub workspaces: Vec<WorkspaceDto>,
    /// Your direct-message conversations (outside any workspace).
    #[serde(default)]
    pub direct: Vec<DirectDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDto {
    pub id: WorkspaceId,
    pub name: String,
    pub role: Role,
    pub channels: Vec<ChannelDto>,
    /// You may make sign-up links here: you're the owner, the operator allows them
    /// (`--workspace-sign-up`) and an instance admin allowed this workspace. Only to apps
    /// with `onboarding.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_up_allowed: bool,
    /// A lockdown going on (beta slice 5b); only to apps with `moderation.v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockdown: Option<crate::peace::LockdownDto>,
    /// You are timed out here until then (beta slice 5b): you may read but not post,
    /// react or vote. Only to apps with `moderation.v1`.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub timed_out_until: Option<OffsetDateTime>,
    /// The workspace has rules you haven't agreed to (beta slice 6): read its welcome
    /// page and agree before you post. Only to apps with `welcome.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rules_pending: bool,
    /// You're new here and haven't seen its welcome page, which has something written on it:
    /// show it once, and say so (`POST /v1/workspaces/{id}/welcome/seen`). Only to apps with
    /// `welcome.v2`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub welcome_waits: bool,
    /// Every member may move people between voice rooms here, not only moderators and
    /// up. Only to apps with `voice.host.v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everyone_moves: bool,
    /// You may make a temporary room here (`rooms.v1`), going by the workspace's choice
    /// and your role. Older apps ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_start_rooms: bool,
    /// You may make an event here (`events.v1`), in a channel you may write in: going by
    /// the workspace's choice and your role. Older apps ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_make_events: bool,
    /// Every member may make a temporary room here: an app that shows the workspace as
    /// another role would see it goes by this, not by what you may.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everyone_starts_rooms: bool,
    /// Everyone may make an event here, in a channel they may write in; for the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everyone_makes_events: bool,
    /// The workspace's owner or an admin turned link cards off (`link_cards.v1`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub link_cards_off: bool,
    /// The workspace's owner or an admin turned playing together off (`games.together.v1`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub games_off: bool,
    /// Sounds can be played in the workspace's voice rooms (`soundboard.v1`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub soundboard: bool,
    /// Where you stand here and all you may do, custom roles included. Only to apps with
    /// `roles.v1`; without it, go by `role`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<crate::roles::StandingDto>,
    /// The channels here someone keeps you out of, which `channels` leaves out; only
    /// those you could read otherwise. Only to apps with `channel.bans.v1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_out: Vec<crate::channel_bans::KeptOutDto>,
    /// How lively it is here (`tone.v1`), unless someone chose their own. Older apps
    /// ignore it.
    #[serde(default, skip_serializing_if = "Tone::is_default")]
    pub tone: Tone,
    /// Its sections of channels, in order, each with those of its channels you can see.
    /// Only to apps with `sections.v1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<crate::sections::SectionDto>,
    /// Its icon and banner (`look.v1`); left out while both are made up. Older apps ignore
    /// it.
    #[serde(default, skip_serializing_if = "crate::look::LookDto::is_made_up")]
    pub look: crate::look::LookDto,
}

/// Body of `PUT /v1/workspaces/{id}/tone` (`tone.v1`), for its owner and admins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetToneRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDto {
    pub id: ChannelId,
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub kind: ChannelKind,
    /// Text (the default, left out) or voice (M2a).
    #[serde(default, skip_serializing_if = "ChannelMedium::is_text")]
    pub medium: ChannelMedium,
    pub latest_seq: Seq,
    /// Where you have read up to (slice 6); left out while nothing is read.
    #[serde(default, skip_serializing_if = "Seq::is_zero")]
    pub last_read_seq: Seq,
    /// One line under the channel's name; left out when there is none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    /// You muted it (your own setting); left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// When your mute ends by itself (`mute.timed.v1`); left out for a mute until you
    /// unmute, and when not muted.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub muted_until: Option<OffsetDateTime>,
    /// Seconds between one person's posts here (beta slice 5b); 0, left out, is off.
    /// Only to apps with `moderation.v1`.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub slow_mode_s: u32,
    /// It's a temporary room (`rooms.v1`): it ends once empty, with its messages. Older
    /// apps ignore this and show the voice channel it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<crate::rooms::RoomDto>,
    /// Which roles see it, and what only some may do in it. Only to apps with
    /// `channel.access.v1`.
    #[serde(
        default,
        skip_serializing_if = "crate::channel_access::ChannelAccessDto::is_open"
    )]
    pub access: crate::channel_access::ChannelAccessDto,
    /// The repository on GitHub (`owner/name`) that `#123` in its messages means, if someone
    /// chose one (`channel.repository.v1`). Older apps ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// A direct-message conversation: its members (you included) name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectDto {
    pub id: ChannelId,
    pub members: Vec<UserDto>,
    pub latest_seq: Seq,
    /// Where you have read up to; left out while nothing is read.
    #[serde(default, skip_serializing_if = "Seq::is_zero")]
    pub last_read_seq: Seq,
    /// You muted it; left out when not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// When your mute ends by itself (`mute.timed.v1`), as for a channel.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub muted_until: Option<OffsetDateTime>,
}

/// `POST /v1/dms`: the conversation with exactly these people (and you), created if
/// needed. Everyone must share a workspace with you.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenDirectRequest {
    pub user_ids: Vec<UserId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenDirectResponse {
    pub direct: DirectDto,
}

/// `GET /v1/channels/{id}/members`: who can read a channel you can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListChannelMembersResponse {
    pub members: Vec<UserDto>,
}

/// `GET /v1/people`: everyone you share a workspace with (whom you can message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListPeopleResponse {
    pub people: Vec<UserDto>,
}

/// `POST /v1/workspaces`: the caller becomes its owner; it starts with `#general`, or
/// with what `template` brings (beta slice 6). Send `template` only to servers with
/// `welcome.v1`, and `look` only to those with `look.v1`: older ones refuse the field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWorkspaceRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<yapp_domain::WorkspaceTemplate>,
    /// How it looks from the start; left out, it's made up. It can't have pictures: those are
    /// sent to a workspace that exists.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::strict::some_known"
    )]
    pub look: Option<crate::look::LookDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateWorkspaceResponse {
    pub workspace: WorkspaceDto,
}

/// `POST /v1/workspaces/{id}/channels` (owners and admins). The name is normalised
/// (see `yapp_domain::ChannelName`). The creator of a private channel is its first member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateChannelRequest {
    pub name: String,
    #[serde(deserialize_with = "crate::strict::known")]
    pub kind: ChannelKind,
    /// Text (the default) or voice (M2a).
    #[serde(
        default,
        skip_serializing_if = "ChannelMedium::is_text",
        deserialize_with = "crate::strict::known"
    )]
    pub medium: ChannelMedium,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateChannelResponse {
    pub channel: ChannelDto,
}

/// A workspace member, as other members see them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberDto {
    pub user: UserDto,
    pub role: Role,
    /// The custom roles they hold. Only to apps with `roles.v1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<yapp_domain::RoleId>,
    /// How high they stand. Only to apps with `roles.v1`, and only to staff: it tells what
    /// their roles turn on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<yapp_domain::Level>,
    /// Those of `roles` that you gave them, which are yours to take back even once they're
    /// level with you. Only to those who may manage roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given_by_you: Vec<yapp_domain::RoleId>,
}

/// The most people `GET /v1/workspaces/{id}/members?of=` may name.
pub const MAX_MEMBERS_NAMED: usize = 100;

/// `GET /v1/workspaces/{id}/members` (members). With `?of=`, their ids with commas between
/// (at most [`MAX_MEMBERS_NAMED`]), only those of them who are members; a server from before
/// that answers with everyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListMembersResponse {
    pub members: Vec<MemberDto>,
}

/// `PUT /v1/workspaces/{id}/members/{user_id}/role`: a built-in role but the owner's, below
/// your own. The owner, and admins where there are custom roles (`roles.v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetRoleRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub role: Role,
}

/// Body of `POST /v1/channels/{id}/messages`. The author always comes from the session;
/// unknown fields (such as an author) are rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostMessageRequest {
    pub client_message_id: ClientMessageId,
    /// May be blank when the message carries files or a GIF.
    pub body: String,
    /// Files uploaded to this channel by you and not sent yet (at most
    /// [`yapp_domain::MAX_ATTACHMENTS_PER_MESSAGE`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_ids: Vec<AttachmentId>,
    /// The message in this channel this one answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
    /// A GIF from the server's GIF provider to go with the text and files: the server
    /// looks it up, as for [`SendGifRequest`]. A server too old to know this field
    /// refuses the whole message (unknown fields are), rather than dropping the GIF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif: Option<GifChoice>,
    /// Post it in the thread under this message (ADR-0015), which must be in this
    /// channel and not itself in a thread. Then `reply_to` must be the root or a reply in
    /// that thread. A server from before threads refuses the field (`invalid_request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    /// With `thread_root`: post it in the channel too, as one message with both a seq and
    /// a thread seq (ADR-0015). Then `reply_to` must be a message the channel shows. A
    /// server from before this refuses the field (`invalid_request`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub also_in_channel: bool,
    /// Post it as a poll (#161): then `body` must be blank (the question becomes the
    /// text), and it carries no files or GIF. A server from before polls refuses the
    /// field (`invalid_request`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<crate::polls::NewPoll>,
    /// Send it without notifying anyone (#165): apps don't ping or count it as a
    /// mention, but it's still unread. A server from before this refuses the field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    /// With `thread_root`: the last reply there you had seen when you wrote this (its
    /// thread seq, 0 for none). For one that waited in an app's queue: what came after
    /// stays unread, and in Activity unfinished. Without it, you had seen all of it. A
    /// server without `inbox.v1` refuses the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_read_seq: Option<Seq>,
    /// For an order to one agent of your own: what it does with it, of what it offers in this channel
    /// ([`AgentDto::ways`](crate::agents::AgentDto::ways)). The agent's program is told, and nobody
    /// else: it's on no message that the server sends to people, no edit changes it and no forwarded
    /// copy has it. Any other message with it is refused. A server without `agents.ways.v1` refuses
    /// the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<AgentWay>,
    /// The same for the model, by its id. Without it, the usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The same for how hard it thinks: the id of one of that model's
    /// [`efforts`](crate::agent_offer::AgentModelDto::efforts). Without it, the model's usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// A GIF picked from the server's GIF provider, to send: its id, and the search that
/// found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GifChoice {
    /// [`GifDto::id`], from a search or trending page.
    pub gif_id: String,
    /// The search that found it (none from trending), which the provider may want.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// The message another answers: where it is, not what it says, so its edits and
/// deletion show wherever it's quoted. Clients show it from what they hold, or fetch it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReplyRef {
    pub id: MessageId,
    /// Where it is in the channel; absent for a reply that is only in a thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seq>,
    /// Where it is in its thread, if it's a thread reply (ADR-0015).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_seq: Option<Seq>,
}

/// A file sent with a message. Uploaded with
/// `POST /v1/channels/{id}/attachments?name=...` (the raw bytes as the body); fetched
/// with `GET /v1/attachments/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentDto {
    pub id: AttachmentId,
    pub name: String,
    pub size: u64,
    /// Decided by the server from the bytes, never from the name:
    /// `application/octet-stream` for anything it won't preview.
    pub content_type: String,
    /// Present only for an image clients may show inline (a known format within the
    /// size limits); its pixel size lets them reserve space before it loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageInfo>,
    /// Sent as a sticker (M1.5): shown on its own, without a frame.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sticker: bool,
    /// Present only on a voice message (`voice_messages.v1`, [`crate::voice_messages`]),
    /// which the server checked: played in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<crate::voice_messages::VoiceDto>,
    /// Present only on a video that plays in the message (`videos.v1`, [`crate::videos`]),
    /// as the server read it from the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<crate::videos::VideoDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDto {
    pub id: MessageId,
    pub channel_id: ChannelId,
    /// Its place in the channel. Absent only for a reply that is only in a thread
    /// (ADR-0015), which travels only to `threads.v1` peers: an app from before threads
    /// never sees a message without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<Seq>,
    pub author: UserDto,
    pub client_message_id: ClientMessageId,
    /// Empty once deleted.
    pub body: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    // The three below are left out while at their defaults, so a message never changed
    // encodes as it did before edits existed.
    /// When the text was last edited.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub edited_at: Option<OffsetDateTime>,
    /// Deleted: the body is empty and clients don't show it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// The channel revision of the last edit or delete; 0 if never changed (ADR-0004).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentDto>,
    /// The message this one answers, in the same channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyRef>,
    /// Reactions, as the person receiving this sees them (M1.5). Left out means "this
    /// doesn't say": keep what you hold, or none for a message you didn't have. Live
    /// frames for new or edited messages leave it out; history and the edits replayed
    /// on reconnecting include it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<ReactionDto>>,
    /// A GIF from the server's GIF provider, sent as the message (M1.5). Gone once deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif: Option<GifDto>,
    /// Set on the record the server writes when a conversation's call ends (M2a slice
    /// 8, ADR-0013); its author is whoever started the call. Only the server makes
    /// these: they can't be sent, edited or deleted. `body` holds a plain-language
    /// summary for apps that don't know this field, and search skips it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<CallRecordDto>,
    /// The message whose thread this reply is in (ADR-0015).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    /// Its place in that thread, counting from 1 without gaps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_seq: Option<Seq>,
    /// On a message with a thread under it: the thread's summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadDto>,
    /// Buttons and a select, on a bot's message only (M3 slice 5): clicking one sends
    /// an interaction (`POST /v1/channels/{id}/interactions`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<crate::interactions::ComponentDto>,
    /// A poll (#161): its question is `body`. On every copy of the message, shared
    /// frames included (there without `mine`); gone once deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll: Option<crate::polls::PollDto>,
    /// The event it was posted with (`events.v1`); its text says it in one line. On every
    /// copy of the message, as a poll is, and gone once deleted. Older apps ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Box<crate::channel_events::EventDto>>,
    /// The game its author asks people to (`games.card.v1`); its text says it in one line. On
    /// every copy of the message, and gone once deleted. Older apps ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play: Option<Box<crate::play_cards::PlayCardDto>>,
    /// What its author, a bot, asks a yes for (`asks.v1`). On every copy of the message, and gone
    /// once deleted. Older apps show the text, which says to update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Box<crate::asks::AskDto>>,
    /// The cards of its links (`link_cards.v1`), in the links' order; empty: it has none.
    /// Left out means "this doesn't say", as for `reactions`: live frames for new and
    /// edited messages leave it out, and `link_card.changed` follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_cards: Option<Vec<crate::link_cards::LinkCardDto>>,
    /// Sent without notifying (#165): don't ping or count it as a mention. It's still
    /// unread.
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    /// On a forum post's root (`forum.v1`): its title and when it was last active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forum_post: Option<crate::forum::ForumPostDto>,
    /// A copy forwarded from elsewhere (`forward.v1`), and where from if that may be
    /// said. An app from before it shows the copy as its forwarder's own message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded: Option<crate::forward::ForwardedDto>,
}

/// A thread's summary (ADR-0015): what the line under its root shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadDto {
    pub root_id: MessageId,
    pub channel_id: ChannelId,
    /// The newest reply's `thread_seq`, deleted ones included: the thread's resume cursor.
    pub last_seq: Seq,
    /// Replies not deleted.
    pub reply_count: u32,
    #[serde(with = "time::serde::rfc3339")]
    pub last_reply_at: OffsetDateTime,
    /// The last three people to reply, newest first.
    pub repliers: Vec<UserDto>,
    /// The channel revision of the summary's last change: keep the newest.
    pub rev: u64,
}

/// Your state in one thread (ADR-0015, `threads.v1`): whether you follow it, and how far
/// you've read it (its `thread_seq`, 0 before any). Starting a thread, replying in it or
/// being mentioned in it follows you; `PUT`/`DELETE
/// /v1/channels/{id}/threads/{root}/follow` sets it. Sent as `thread.state` to your own
/// connections only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStateDto {
    pub channel_id: ChannelId,
    pub root_id: MessageId,
    pub following: bool,
    /// Moves forward only, never past the thread's `last_seq`: `PUT
    /// /v1/channels/{id}/threads/{root}/read` with a [`MarkReadRequest`].
    pub read_seq: Seq,
}

/// A thread you follow, in `GET /v1/account/threads`: its root (carrying the summary)
/// and how far you've read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedThreadDto {
    pub root: MessageDto,
    pub read_seq: Seq,
}

/// `GET /v1/account/threads`: the threads you follow in channels you can read, the most
/// recently active first (at most [`MAX_FOLLOWED_LISTED`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedThreadsResponse {
    pub threads: Vec<FollowedThreadDto>,
}

/// The most threads `GET /v1/account/threads` lists.
pub const MAX_FOLLOWED_LISTED: usize = 200;

/// `GET /v1/channels/{id}/threads/{root}/messages[?before_seq=|after_seq=][&limit=]`: a
/// page of a thread, ascending by `thread_seq` (at most 100). `root` carries the
/// thread's summary, if it has replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadPageResponse {
    pub root: MessageDto,
    pub messages: Vec<MessageDto>,
    pub has_more: bool,
}

/// A call in a direct or group conversation, as recorded when it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRecordDto {
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    /// When the last person left.
    #[serde(with = "time::serde::rfc3339")]
    pub ended_at: OffsetDateTime,
    /// Nobody but the person who started it joined: show "Missed call".
    #[serde(default, skip_serializing_if = "is_false")]
    pub missed: bool,
}

impl CallRecordDto {
    /// How long the call went on, from its start until the last person left.
    pub fn duration(&self) -> time::Duration {
        (self.ended_at - self.started_at).max(time::Duration::ZERO)
    }
}

/// `POST /v1/channels/{id}/gifs`: send a GIF from the server's GIF provider as a
/// message. Only its id: the server looks the GIF up with the provider itself, so a
/// message can't carry files from anywhere else. Answers like posting a message.
/// Superseded by [`PostMessageRequest::gif`], which also carries text and files; kept
/// for apps that still send GIFs this way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendGifRequest {
    pub client_message_id: ClientMessageId,
    /// [`GifDto::id`], from a search or trending page.
    pub gif_id: String,
    /// The search that found it (none from trending), which the provider may want.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<MessageId>,
}

/// One emoji's reactions on a message, in the order they were first added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionDto {
    pub emoji: ReactionEmoji,
    pub count: u32,
    /// You reacted with it. Set only in answers sent to you alone, never in a frame
    /// everyone shares.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub me: bool,
}

/// Answer to `PUT` or `DELETE /v1/channels/{id}/messages/{message_id}/reactions/{emoji}`:
/// the message's reactions after the change, as you see them, and the message's revision
/// then (so a client can tell this from older and newer news of the message).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionsResponse {
    pub reactions: Vec<ReactionDto>,
    pub rev: u64,
}

/// A workspace custom emoji (M1.5 slice 3). Its image is `GET /v1/custom-emoji/{id}`,
/// for the workspace's members. Messages and reactions use it as `:name:`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomEmojiDto {
    pub id: CustomEmojiId,
    pub workspace_id: WorkspaceId,
    pub name: CustomEmojiName,
    /// Who added it (missing once their account is gone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<UserId>,
}

/// A sticker (M1.5 slice 5): a workspace's (`workspace_id`) or your own. Its image is
/// `GET /v1/stickers/{id}`. To send one, `POST /v1/channels/{id}/stickers/{sticker_id}`
/// makes it an unsent attachment of yours there (an [`AttachmentDto`] with `sticker`),
/// to send like any file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerDto {
    pub id: StickerId,
    pub name: StickerName,
    /// The workspace it belongs to; missing for your own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub image: ImageInfo,
}

/// `GET /v1/workspaces/{id}/stickers` (members) and `GET /v1/account/stickers` (yours).
/// Add one with `POST` to the same path, the image as the body and `?name=`; remove one
/// with `DELETE …/stickers/{sticker_id}`. In a workspace that takes "Add emoji and stickers",
/// which removes your own and those of people below you; "Manage the workspace" any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerListResponse {
    pub stickers: Vec<StickerDto>,
}

/// `GET /v1/workspaces/{id}/emoji`: the workspace's custom emoji, by name.
/// `PUT /v1/workspaces/{id}/emoji/{name}` (the image as the body) answers with the
/// new one as a [`CustomEmojiDto`]; `DELETE /v1/workspaces/{id}/emoji/{emoji_id}` removes
/// one. Who may is as for stickers ([`StickerListResponse`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomEmojiListResponse {
    pub emoji: Vec<CustomEmojiDto>,
}

/// `PUT /v1/channels/{id}/read`: you have read up to `seq`. Read state only moves
/// forward and never past the newest message; your other devices hear of it live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkReadRequest {
    pub seq: Seq,
}

/// `PUT /v1/channels/{id}/unread` (`read.unread.v1`): mark the channel unread from the
/// message at `from` on. Your read mark goes to just before it, back if it was further;
/// never past the newest message. Your other devices hear of it live (`read.updated`
/// with `exact`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkUnreadRequest {
    pub from: Seq,
}

/// `PATCH /v1/channels/{id}/messages/{message_id}`: new text for your own message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditMessageRequest {
    /// May be blank while the message still carries files.
    pub body: String,
    /// The message's files to remove (deleted for good).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_attachments: Vec<AttachmentId>,
    /// What happens to the message's GIF; kept unless said.
    #[serde(default, skip_serializing_if = "GifChange::is_keep")]
    pub gif: GifChange,
}

/// What an edit does to a message's GIF.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GifChange {
    #[default]
    Keep,
    Remove,
    /// Another GIF from the server's GIF provider, by its id ([`GifDto::id`]), found by
    /// `query` (none from trending). The server looks it up, as when sending one.
    Replace {
        gif_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
}

impl GifChange {
    pub fn is_keep(&self) -> bool {
        matches!(self, GifChange::Keep)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryResponse {
    pub messages: Vec<MessageDto>,
    pub has_more: bool,
}

/// `PUT /v1/channels/{id}/mute` with `mute.timed.v1`. No body, or no `for_seconds`, mutes
/// until you unmute; muting again replaces how long.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuteRequest {
    /// How long from when the server takes it, in seconds: 1 to [`MUTE_FOR_MAX_SECONDS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_seconds: Option<u32>,
}

/// The longest a mute for a while lasts: a week. Longer is "until I turn it back on".
pub const MUTE_FOR_MAX_SECONDS: u32 = 7 * 24 * 60 * 60;

/// `PUT /v1/channels/{id}/topic` (owners and admins; '' clears it). One line, at most
/// 250 characters, trimmed. Conversations have no topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetTopicRequest {
    pub topic: String,
}

/// `PUT /v1/channels/{id}/name` (owners and admins): a valid channel name that's free in
/// the workspace (409 if taken). Conversations have no name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameChannelRequest {
    pub name: String,
}

/// `GET /v1/channels/{id}/pins`: the channel's pinned messages, newest pinned first (at
/// most 50). Pin with `PUT /v1/channels/{id}/messages/{message_id}/pin`, unpin with
/// `DELETE` there: owners and admins in a workspace's channels, anyone in a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinsResponse {
    pub messages: Vec<MessageDto>,
}

/// `GET /v1/channels/{id}/files-and-links` (`files_and_links.v1`): the messages in the
/// channel itself, not in its threads, that bring a file or a web address, newest first:
/// at most 30, of its last 2000. A sticker isn't a file. Which of a message's words are
/// links is for the app to say, as when it draws the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesAndLinksResponse {
    pub messages: Vec<MessageDto>,
}

/// `GET /v1/account/saved`: your saved messages you can still read, newest saved first
/// (at most 200). Save with `PUT /v1/channels/{id}/messages/{message_id}/saved`, unsave
/// with `DELETE` there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedResponse {
    pub messages: Vec<MessageDto>,
}

/// `GET /v1/search?q=…[&workspace=…][&channel=…][&before=<message id>][&limit=…]`:
/// messages matching every word of `q` (each as a word or the start of one), newest
/// first, from channels you can read. `before` pages back from a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub messages: Vec<MessageDto>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub code: ErrorCode,
    pub message: String,
    /// With `rate_limited`: which limit was reached, so the client can say what to wait
    /// for. Absent for limits that aren't per person (signing in) and from older servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<RateLimitKind>,
    /// With `aside_unreachable`: whom to leave out, if they're in the call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    /// With `invalid_page`: all that's wrong with it, 20 at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<PageProblem>,
    /// With `words_changed`: the lines of the page that come nearest to the words, 3 at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    NotFound,
    InvalidRequest,
    PayloadTooLarge,
    RateLimited,
    Internal,
    /// A password change gave the wrong current password (the session itself is fine).
    WrongPassword,
    /// The caller is signed in but may not do this.
    Forbidden,
    /// The invite code is unknown, revoked, used up or expired (one answer for all).
    InvalidInvite,
    /// Links that create accounts aren't allowed here: the server is off for them, or no
    /// instance admin allowed this workspace.
    SignUpOff,
    /// A recovery didn't work: the same for an unknown user, a wrong code or a used one.
    InvalidRecovery,
    /// New recovery codes weren't confirmed in time, or newer ones replaced them: the
    /// account's earlier codes still work, and the app makes new ones.
    RecoveryCodesExpired,
    UsernameTaken,
    /// A workspace already has a channel with that name.
    NameTaken,
    /// The server has no such endpoint: it is probably older than the client.
    UnknownEndpoint,
    /// A service the server relies on (such as GIF search) isn't answering; try later.
    Unavailable,
    /// An app's manifest has problems; the message names each field, one per line.
    InvalidManifest,
    /// Another app already registered that manifest id.
    AppIdTaken,
    /// The approval doesn't name the app's current version and scopes: look again.
    ManifestChanged,
    /// An instance admin switched this app off everywhere.
    AppKilled,
    /// Its developer paused this app: it can't be installed until they resume it.
    AppPaused,
    /// The bot's installation is disabled, or its app switched off or paused (a bot
    /// token).
    AppDisabled,
    /// That's a bot: uninstall its app instead.
    UninstallApp,
    /// The app is already installed there, or still installed somewhere (to delete it).
    AppInstalled,
    /// A bot asked for something its approved scopes don't allow; the message names the
    /// scope.
    MissingScope,
    /// The interaction was answered already, or its time to answer ran out (M3).
    InteractionExpired,
    /// The poll has ended: it takes no more votes (#161).
    PollClosed,
    /// Someone has voted, so the poll's options can't change any more; its question can.
    PollLocked,
    /// It was done already: the report was closed (beta slice 5a), the lockdown started
    /// or lifted (5b).
    Conflict,
    /// You are timed out in this workspace (beta slice 5b): you may read, not act. The
    /// workspace's `timed_out_until` says until when.
    TimedOut,
    /// The workspace's word filter refused the message (beta slice 5b); the message is
    /// the workspace's note, for the sender. Not worth sending again unchanged.
    Filtered,

    /// This workspace has rules you haven't agreed to (beta slice 6): read its welcome
    /// page and agree first.
    RulesNotAccepted,
    /// The password was right, and the account uses two-step sign-in: send it again with
    /// [`LoginRequest::code`] (`two_factor.v1`). `401`; the message tells an app without
    /// the feature to update.
    TwoFactorRequired,
    /// The two-step code was wrong, expired or already used. `401` at sign-in, `400`
    /// when turning two-step sign-in on or off.
    InvalidTwoFactor,
    /// The person you named takes messages only from people they already talk to (DM
    /// safety, `dm_requests.v1`): the conversation wasn't started. `403`; the message
    /// names them.
    DmClosed,
    /// No friend request went to that name (`friends.v1`): nobody has it, it's a bot or
    /// a deleted account, or they don't take requests from you. One answer for all.
    /// `404`.
    FriendRequestRefused,
    /// You're friends already (`friends.v1`). `409`.
    AlreadyFriends,
    /// You have as many requests waiting on others as you may (`friends.v1`): cancel
    /// some first. `409`.
    TooManyRequestsOut,
    /// You, or they, have as many friends as anyone may (`friends.v1`); the message says
    /// which. `409`.
    FriendsFull,
    /// You blocked the person you asked to be friends with (`friends.v1`): unblock them
    /// first. Only your own block: one against you is never told. `403`.
    YouBlockedThem,
    /// The call has as many cameras on as one call may (`camera.v1`): someone must turn
    /// theirs off first. `409`; the message says how many.
    CamerasFull,
    /// Unmuting while a moderator's mute holds (`voice.host.v1`); the message says until
    /// when.
    VoiceMuted,
    /// A bot keeps as many keys, or as much, as one installation may
    /// ([`crate::bot_storage`]): it must delete some first. `409`.
    StorageFull,
    /// A passkey, or the page's hand-back, wasn't accepted (`passkeys.v1`): one answer
    /// for every reason, an unknown passkey too. `401` when signing in, `400` when adding
    /// one. Start again.
    PasskeyRefused,
    /// Someone can't be talked to aside (`voice.aside.v1`); the message and `user_id` name
    /// them if they're in the call. One answer for every reason, a block too. `409`.
    AsideUnreachable,
    /// A bot's page for its panel can't be shown (`panels.v1`): `problems` says where, what
    /// and what to change. `400`.
    InvalidPage,
    /// A bot's answer for the channel to someone who may not start things there: a press on
    /// its widget or panel by someone who may look but not use commands, or whoever used it
    /// was timed out or left since. Answer them alone (`ephemeral`). `403`.
    PrivateOnly,
    /// An agent named words of a page that don't stand there, or more than once: `near` says what
    /// comes nearest. Read it again. `409`.
    WordsChanged,
    /// Agents are stopped ([`crate::agent_stops`]), all in the workspace or this one until its program
    /// is started anew (a bot token). `403`.
    AgentsStopped,
    /// An agent wants a task of a page that somebody else has: the message says who. `409`.
    TaskTaken,
    /// A bot can't play in this voice room now ([`crate::bot_voice`]): nobody is there. `409`.
    RoomEmpty,
    /// The same: as many bots play there as may. `409`.
    BotsFull,
    /// The same: the bot plays in as many rooms as it may. `409`.
    TooManyRooms,
    /// Forward compatibility: codes added by newer servers.
    #[serde(other)]
    Unknown,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What a workspace's audit log records (M1 slice 9). Moderators' actions only: someone
/// leaving, or deleting their own message, isn't moderation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    MemberRemoved,
    MemberBanned,
    MemberUnbanned,
    /// `detail` is the new role.
    RoleChanged,
    /// Someone else's message; `detail` is where (`#channel`). The text is never kept.
    MessageDeleted,
    InviteCreated,
    InviteRevoked,
    /// `detail` is the emoji's `:name:`.
    EmojiAdded,
    /// `detail` is the emoji's `:name:`.
    EmojiRemoved,
    /// `detail` is the sticker's name.
    StickerAdded,
    /// `detail` is the sticker's name.
    StickerRemoved,
    /// An app was installed; `target` is its bot, `detail` the app, version and scopes.
    AppInstalled,
    /// An app moved to a new version that asks for nothing new (no actor).
    AppUpgraded,
    /// A new version asks for more scopes and waits for approval (no actor).
    AppUpgradeRequested,
    AppUpgradeApproved,
    AppDisabled,
    AppEnabled,
    /// The bot's token was replaced. The token itself is never recorded.
    AppTokenRotated,
    /// The bot's token was ended by whoever made it, and it's silent until it has a new one.
    AppTokenEnded,
    /// The bot's maker linked a computer to it, which has a new token ([`crate::making`]).
    AppLinked,
    AppUninstalled,
    /// An instance admin switched the app off everywhere.
    AppKilled,
    AppUnkilled,
    /// The app's developer paused it, or resumed it (Connect slice 1). No actor: the
    /// developer needn't be a member; `detail` is the app's manifest id.
    AppPaused,
    AppResumed,
    /// A report was closed; `detail` is what was done (`dismissed`, `message_deleted`,
    /// `removed` or `banned`), `target` whom it was about (beta slice 5a).
    ReportResolved,
    /// Beta slice 5b: someone was timed out (the detail says how long, and why), or
    /// their time-out lifted early.
    TimedOut,
    TimeoutLifted,
    /// A channel's slow mode changed; the detail says to what.
    SlowModeChanged,
    LockdownStarted,
    LockdownLifted,
    /// The word filter gained or lost an entry, or its note changed (the detail says).
    WordFilterChanged,
    /// The word filter held someone's message for review (the actor is its author), or
    /// a moderator released one.
    MessageHeld,
    MessageReleased,

    /// The welcome page changed (beta slice 6); the detail says whether the rules did,
    /// and their new version.
    WelcomeChanged,
    /// An incoming webhook was made, given a new URL, or deleted; `target` is its bot,
    /// `detail` its name and channel. Never its URL or secret.
    WebhookCreated,
    WebhookRegenerated,
    WebhookDeleted,
    /// A webhook's address was ended by whoever has it: it posts nothing until it has a new one.
    /// The same `target` and `detail`.
    WebhookEnded,
    /// A workspace's AI tools were turned on or off (ADR-0020). Turning them off revoked
    /// every member's AI token for it.
    AiToolsEnabled,
    AiToolsDisabled,
    /// A personal AI token was made or revoked; `target` is its owner, `detail` its
    /// name. Never the token, and never what it was used for.
    AiTokenCreated,
    AiTokenRevoked,
    /// Someone was moved between voice rooms, or disconnected from one
    /// (`voice.host.v1`). Only those who can read the room see it; a move ("from lounge
    /// to studio"), only those who can read both.
    VoiceMoved,
    VoiceDisconnected,
    /// Someone was muted for everyone in voice (the detail says how long), or their mute
    /// lifted early.
    VoiceMuted,
    VoiceUnmuted,
    /// Who may move people changed; the detail says to whom.
    VoiceSettingsChanged,
    /// Who may make temporary rooms, or how many may be open, changed; the detail says
    /// to what (`rooms.v1`).
    RoomSettingsChanged,
    /// Someone else's temporary room was ended; `target` made it, `detail` is its name, or
    /// [`crate::rooms::A_PRIVATE_ROOM`].
    RoomEnded,
    /// Who may make events changed; the detail says to whom (`events.v1`).
    EventSettingsChanged,
    /// Someone else's event was changed or cancelled; `target` made it, `detail` is its
    /// channel, never what the event says.
    EventChanged,
    EventCancelled,
    /// A workspace's link cards were turned on or off (`link_cards.v1`).
    LinkCardsEnabled,
    LinkCardsDisabled,
    /// A moderator left only the links on someone's message; `target` is its author,
    /// `detail` the channel.
    LinkCardsHidden,
    /// A channel's repository on GitHub was chosen, changed or taken away
    /// (`channel.repository.v1`); `detail` is its name, or empty. Only those who can read the
    /// channel see it.
    ChannelRepositoryChanged,
    /// Kept `target` out of a channel: which, for how long and why.
    ChannelBanAdded,
    /// Let `target` back into a channel.
    ChannelBanLifted,
    /// A sound was added to the workspace's soundboard, renamed ("Horn to Airhorn"), or
    /// removed; `detail` is its name (`soundboard.v1`). Who plays them is never recorded.
    SoundAdded,
    SoundRenamed,
    SoundRemoved,
    /// The soundboard was turned `on` or `off`, as the detail says.
    SoundboardChanged,
    /// A custom role was made, changed or deleted, or a built-in one changed
    /// (`roles.v1`); `detail` is its name, and what changed.
    RoleCreated,
    RoleEdited,
    RoleDeleted,
    /// Someone was given a custom role, or it was taken from them; `detail` is its name.
    RoleGiven,
    RoleTaken,
    /// A section of channels was made, renamed ("Work to Projects") or deleted; `detail` is
    /// its name (`sections.v1`). Only those who manage channels see these: a section can
    /// hold nothing but channels the reader can't see.
    SectionCreated,
    SectionRenamed,
    SectionDeleted,
    /// How the workspace looks was changed, or the look before it put back (`look.v1`); the
    /// detail says which parts.
    LookChanged,
    /// The server's admins took its look away, or allow one again. No actor: they needn't
    /// be members.
    LookRemoved,
    LookAllowed,
    /// The workspace got a new name; `detail` is both ("Work to Projects").
    WorkspaceRenamed,
    /// The server's admins gave it another name, which is `detail`. No actor either.
    NameRemoved,
    /// A channel was moved to another section, or out of one ("#design to Work"). Only
    /// those who can read it see it.
    ChannelMoved,
    /// Who can see a channel, or use it, changed (`channel.access.v1`); `detail` is its name
    /// and what holds now. Only those who can read it see it.
    ChannelAccessChanged,
    /// The same for a change that closed a channel everyone saw. The owner and admins see
    /// it too, if they knew the channel until then.
    ChannelClosed,
    /// An app's panel was put in a channel, shown there after someone tried it, or taken out
    /// (`panels.v1`); `target` is its bot, `detail` the panel and the channel. Admins see
    /// it, and those who can read the channel.
    PanelAdded,
    PanelShown,
    PanelRemoved,
    /// A panel's live lines were opened to everyone who reads the channel, or closed to those who
    /// may manage channels (`lines.live.v1`), with the same `target` and `detail`.
    PanelLinesOpened,
    PanelLinesClosed,
    /// Playing together in the workspace's channels was turned on, or off
    /// (`games.together.v1`).
    GamesEnabled,
    GamesDisabled,
    /// A doc was made, changed or deleted (`docs.v1`); `detail` is its title, or both after a
    /// new one ("Rules to House rules"). Never its text.
    DocAdded,
    DocChanged,
    DocDeleted,
    /// A doc was put into another, or to the top (`docs.tree.v1`); `detail` is its title. Not
    /// from where to where: those may be closed to whoever reads the log.
    DocMoved,
    /// Who sees or changes a doc was set (`docs.access.v1`); `detail` says the doc and what holds
    /// now ("Plans: seen by Raiders; changed by everyone who sees it").
    DocAccessChanged,
    /// A deleted doc was restored, with what was deleted with it (`docs.v1`); `detail` is its
    /// title.
    DocRestored,
    /// Someone brought an agent (`agents.v1`); the target is it, `detail` its name, version and
    /// scopes.
    AgentAdded,
    /// An agent was let into a page: `detail` is the agent's name and the page's title. Only those
    /// who see the page see this.
    AgentLetIn,
    /// An agent was taken out of a page: the same.
    AgentTakenOut,
    /// Somebody stopped all agents (`agents.stop.v1`), or turned them on again.
    AgentsStopped,
    AgentsTurnedOn,
    /// Somebody else's comment on a doc was deleted (`docs.comments.v1`), by itself or with the one
    /// it answered; the target wrote it, and `detail` is the doc's title. Never what it said.
    DocCommentDeleted,
    /// An app's bot was allowed to play sound in a voice room (`bots.voice.v1`), or is no longer;
    /// `target` is the bot, `detail` the room. Only those who can read the room see it.
    AppVoiceAllowed,
    AppVoiceStopped,
    /// Somebody answered an app's bot that asked for a yes (`asks.v1`); `target` is the bot, and
    /// `detail` the answer, the action's title and the card's fingerprint. Only those who can read
    /// the channel see it.
    AskAnswered,
    /// Recorded by a newer server.
    #[serde(other)]
    Unknown,
}

/// One entry of a workspace's audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntryDto {
    pub id: i64,
    pub action: AuditAction,
    /// Who did it; missing if their account is gone.
    pub actor: Option<UserDto>,
    /// Who it was done to, if anyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<UserDto>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// `GET /v1/workspaces/{id}/audit[?before=<entry id>]`: newest first, owner, admins and
/// moderators. With `moderation.v1` it also takes `actor=<user>`, `action=<a>,<b>`,
/// `target=<user>`, `since=` and `until=` (RFC 3339), all of which must hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditLogResponse {
    pub entries: Vec<AuditEntryDto>,
    pub has_more: bool,
}

/// `PUT /v1/workspaces/{id}/bans/{user}`: remove someone and keep them out, even with a
/// join link, until unbanned (`DELETE` the same path, admins and the owner only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanRequest {
    /// Shown to moderators, at most 200 characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanDto {
    pub user: UserDto,
    pub banned_by: Option<UserDto>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// `GET /v1/workspaces/{id}/bans`: owner, admins and moderators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListBansResponse {
    pub bans: Vec<BanDto>,
}

/// `GET /v1/account/blocks`: the people you blocked (`PUT`/`DELETE
/// /v1/account/blocks/{user}` to change). Only you see your blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListBlocksResponse {
    pub users: Vec<UserDto>,
}

/// Which per-user limit was hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateLimitKind {
    Messages,
    Uploads,
    Presence,
    Search,
    NewConversations,
    /// Adding or removing reactions (M1.5).
    Reactions,
    /// Searching for GIFs or browsing trending ones (M1.5).
    Gifs,
    /// Starting calls in conversations (M2a slice 8); joining one going on is free.
    Calls,
    /// Showing yourself louder in voice (M2b): unmuting, undeafening, starting or
    /// switching a share.
    Voice,
    /// Reporting your round trip in a call (`voice.ping.v1`) more often than about
    /// every 5 s.
    VoicePings,
    /// Signalling for a direct call (`calls.direct.v1`), rejoining it included: more
    /// than a call's offer, answer and a few retries need.
    CallSignals,
    /// Using apps' commands and buttons (M3).
    Interactions,
    /// Voting in polls, and taking votes back (#161).
    Votes,
    /// Starting forum posts (forums slice 1), on top of `Messages`.
    ForumPosts,
    /// Reporting messages and people to moderators (beta slice 5a).
    Reports,
    /// A channel's slow mode (beta slice 5b): wait `Retry-After` before posting there.
    SlowMode,
    /// Sending crash reports (beta slice 8): per account, and for the whole server.
    CrashReports,
    /// Saying how a call was (`call_answers.v1`).
    CallAnswers,

    /// Asking for an export of your data (beta slice 7): one a day.
    Export,
    /// Posts through an incoming webhook: per webhook, and per workspace across them.
    Webhooks,
    /// Registering apps and uploading their versions (a day's worth, for developers who
    /// aren't instance admins), or pausing and resuming one (Connect slice 1).
    Apps,
    /// Sending friend requests (`friends.v1`), counted before the name is looked up.
    FriendRequests,
    /// Hosting voice (`voice.host.v1`): moving, disconnecting and muting people, all
    /// together.
    VoiceHost,
    /// Making and renaming temporary rooms (`rooms.v1`).
    Rooms,
    /// Waving at a friend who hasn't answered your last wave yet (`waves.v1`).
    Waves,
    /// Playing sounds in a call (`soundboard.v1`): your own, and everyone's in the room
    /// together, one at a time.
    Sounds,
    /// Changing roles, and giving and taking them (`roles.v1`), all together.
    Roles,
    /// Choosing people to talk aside to in a call, and beginning to (`voice.aside.v1`),
    /// together. Stopping is never limited.
    Asides,
    /// Sitting down at a game in a channel (`games.together.v1`). Getting up is never
    /// limited.
    Games,
    /// Ringing someone again whom the call rang a moment ago, or who declined it
    /// (`calls.again.v1`): it's how they are left in peace, whoever asks.
    Rings,
    /// Throwing reactions in a call (`voice.react.v1`).
    CallReactions,
    /// Not a limit of theirs: the server has as much to do at once as it takes on.
    ServerBusy,
    /// A kind a newer server knows.
    #[serde(other)]
    Unknown,
}

/// Someone hitting a limit; repeats within a minute of each other are one entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitHitDto {
    pub user: UserDto,
    pub limit: RateLimitKind,
    pub count: u32,
    #[serde(with = "time::serde::rfc3339")]
    pub first_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_at: OffsetDateTime,
}

/// `GET /v1/admin/rate-limits`: recent hits since the server started, newest first.
/// Instance admins only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitHitsResponse {
    pub hits: Vec<RateLimitHitDto>,
}

/// Someone in a voice channel (M2a): who, where, and whether they muted or deafened
/// themselves (deafened implies muted). Both flags are left out when off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStateDto {
    pub user_id: UserId,
    pub channel_id: ChannelId,
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_deaf: bool,
    /// What they're sharing (M2b, `share.v1`); left out when nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<crate::share::ShareDto>,
    /// Their camera is on (`camera.v1`), as their app said; left out when off. Ends
    /// with the seat: a rejoin starts with it off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub camera: bool,
    /// Muted for everyone by a moderator (`voice.host.v1`), so `self_mute` stays on
    /// whatever they do; left out when not. Older apps show them as muted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub muted_by_staff: bool,
    /// They share a terminal (`terminal.v1`, see [`crate::terminal`]), beside or without
    /// `sharing`; left out when not. Ends with the seat, like the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<crate::terminal::TerminalShareDto>,
    /// Whom they talk aside to in the call (`voice.aside.v1`, see [`crate::aside`]); left
    /// out when they have chosen nobody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<crate::aside::AsideDto>,
    /// The second window or screen they share (`share.second.v1`), with or without
    /// `sharing`; left out when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_share: Option<crate::share::ShareDto>,
    /// The bot they speak to right now, so the call doesn't hear them (`voice.ask.v1`, see
    /// [`crate::ask`]); left out when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asking: Option<UserId>,
}

impl VoiceStateDto {
    /// What they share in `slot`, if anything.
    pub fn share(&self, slot: crate::share::ShareSlot) -> Option<crate::share::ShareDto> {
        match slot {
            crate::share::ShareSlot::First => self.sharing,
            crate::share::ShareSlot::Second => self.second_share,
        }
    }

    /// They share a window or a screen, or two.
    pub fn shares_a_screen(&self) -> bool {
        self.sharing.is_some() || self.second_share.is_some()
    }
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// `PUT /v1/channels/{id}/voice`: join a voice channel from this device (leaving any
/// other). The device must be connected to the gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct JoinVoiceRequest {
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_deaf: bool,
}

/// `PUT /v1/channels/{id}/voice/reclaim`: take back the seat this device held when the
/// server restarted ([`crate::version::VOICE_RECLAIM`]), as muted and deafened as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReclaimVoiceRequest {
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_mute: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub self_deaf: bool,
    /// The share that went on meanwhile, with the time it started as the server said it
    /// before: those watching it know it by that. A share begun since is told as any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<crate::share::ShareDto>,
    /// Likewise your second share (`share.second.v1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_share: Option<crate::share::ShareDto>,
    /// The sound you share without a picture, if that went on (`voice.listen.v1`, see
    /// [`crate::company`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_sound: Option<crate::company::OnlySoundGoingOn>,
}

/// Everyone in the voice channel just joined, you included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinVoiceResponse {
    pub states: Vec<VoiceStateDto>,
    /// How to connect to the room's audio (M2a slice 2); missing when the server has
    /// no media service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaGrantDto>,
    /// Whether this call may go direct (`calls.direct.v1`, see [`crate::direct_calls`]):
    /// said only in a one-to-one call, once both of you are in it. Missing means it
    /// stays on the relay, and never says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<crate::direct_calls::DirectOffer>,
}

/// A short-lived pass into one voice channel's media room, for the person and device
/// that hold the seat. Also from `POST /v1/voice/media-token` (a fresh one for the room
/// you're in, to reconnect). Only for connecting: leaving the seat, or losing access,
/// removes you from the room whatever the pass says.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaGrantDto {
    /// Which kind of media server this is, so the app connects with the matching engine.
    pub engine: MediaEngine,
    /// The media server to connect to.
    pub url: String,
    pub room: String,
    /// A credential: never logged or shown.
    pub token: String,
    /// Connecting with it fails after this.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// What it lets you send (`share.v1`); the media server refuses the rest. Passes
    /// from older servers don't say, and are the microphone's.
    #[serde(default = "crate::share::sources_before_sharing")]
    pub sources: Vec<crate::share::MediaSource>,
    /// The most each screen you share may use, in kilobits a second, as whoever runs the
    /// server set it. Your app keeps to it: the media server doesn't know of it. Missing from
    /// an older server, which has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_max_kbps: Option<u32>,
}

impl std::fmt::Debug for MediaGrantDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaGrantDto")
            .field("engine", &self.engine)
            .field("url", &self.url)
            .field("room", &self.room)
            .field("token", &Redacted)
            .field("expires_at", &self.expires_at)
            .field("sources", &self.sources)
            .field("share_max_kbps", &self.share_max_kbps)
            .finish()
    }
}

/// `GET /v1/gifs/search?q=…&page=…` and `GET /v1/gifs/trending?page=…` (M1.5 slice 6):
/// one page of GIFs from the server's GIF provider. The server asks the provider on your
/// behalf, so the provider never sees who you are. Not found when the server has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifPageDto {
    /// The provider's name, which its terms ask apps to show: "Search {provider}" in
    /// the search box.
    pub provider: String,
    pub gifs: Vec<GifDto>,
    /// The page to ask for next; none after the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

/// A GIF from the server's GIF provider, in the sizes the app shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifDto {
    /// The provider's id for it, for sending it.
    pub id: String,
    pub title: String,
    /// Small and animated, for the picker.
    pub preview: GifFileDto,
    /// Animated, for a message.
    pub full: GifFileDto,
    /// A still frame, for people who prefer reduced motion.
    pub still: GifFileDto,
}

/// One file of a [`GifDto`], loaded from the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GifFileDto {
    pub url: String,
    pub width: u32,
    pub height: u32,
    /// In bytes.
    pub size: u64,
}

/// The kinds of media server a voice pass can be for. An app that doesn't know a
/// server's kind reads it as `Unsupported` and says it needs updating, rather than
/// failing to read the pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaEngine {
    /// A LiveKit server (ADR-0009).
    LiveKit,
    #[serde(other)]
    Unsupported,
}

/// `PATCH /v1/voice`: change your mute or deafen while in voice; missing fields stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateVoiceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_mute: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_deaf: Option<bool>,
}
