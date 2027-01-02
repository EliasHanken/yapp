//! HTTP handlers for the v1 API (ADR-0007). Authorization happens in the repository
//! functions; handlers only authenticate, validate and translate.

use std::time::Instant;

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelName, ClientMessageId, CustomEmojiId, DisplayName, InviteId,
    Level, MAX_ATTACHMENTS_PER_MESSAGE, MessageBody, MessageId, NewPassword, PostTitle, Power,
    ProfileImageId, ReactionEmoji, Seq, SessionId, StickerId, UserId, Username, WorkspaceId,
    WorkspaceName,
};
use yapp_protocol::account::{DeleteAccountRequest, DeleteAccountResponse};
use yapp_protocol::forum::{CreatePostRequest, ForumPageResponse, ForumSort, MAX_FORUM_PAGE};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AccountDto, AttachmentDto, AuditLogResponse, BanRequest, ChangePasswordRequest,
    ConfirmRecoveryCodesRequest, CreateChannelRequest, CreateChannelResponse, CreateInviteRequest,
    CreateInviteResponse, CreateWorkspaceInviteRequest, CreateWorkspaceRequest,
    CreateWorkspaceResponse, CustomEmojiDto, CustomEmojiListResponse, EditMessageRequest,
    FilesAndLinksResponse, FollowedThreadsResponse, GifChange, GifChoice, GifPageDto,
    HistoryResponse, InviteDto, InvitePreviewRequest, InvitePreviewResponse, JoinVoiceRequest,
    JoinVoiceResponse, JoinWorkspaceRequest, JoinWorkspaceResponse, ListBansResponse,
    ListBlocksResponse, ListChannelMembersResponse, ListInvitesResponse, ListMembersResponse,
    ListPeopleResponse, ListSessionsResponse, ListWorkspacesResponse, LoginRequest, LoginResponse,
    MarkReadRequest, MarkUnreadRequest, MediaGrantDto, MessageDto, MuteRequest,
    NewRecoveryCodesRequest, OpenDirectRequest, OpenDirectResponse, PinsResponse,
    PostMessageRequest, ProfileDto, RateLimitHitDto, RateLimitHitsResponse, RateLimitKind,
    ReactionsResponse, RecoverRequest, RecoveryCodesResponse, RegisterRequest, SavedResponse,
    SearchResponse, SendGifRequest, SetActivityRequest, SetPresenceRequest, SetRoleRequest,
    StickerDto, StickerListResponse, ThreadPageResponse, UpdateProfileRequest, UpdateVoiceRequest,
};
use yapp_protocol::look::IconDto;
use yapp_protocol::ping::VoicePingRequest;
use yapp_protocol::roles::RolesWentResponse;
use yapp_protocol::share::{ShareSlot, StartShareRequest};
use yapp_protocol::voice_messages::Waveform;

use crate::account;
use crate::apps::agents::orders::Choice;
use crate::invites::{self, Registration};

use crate::app::AppState;
use crate::attachments::Upload;
use crate::auth::{self, AuthedSession};
use crate::channel_access::reach::Moved;
use crate::client_addr::{Client, ClientKey};
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::messaging::{self, Page};
use crate::presence;
use crate::profiles::{self, ProfileImage};
use crate::stickers::Collection;
use crate::voice::turn::Turn;
use crate::{
    attachments, blocks, calls, channel_members, custom_emoji, direct, moderation, reactions,
    reading, rooms, search, standing, stickers, voice, workspaces,
};

impl FromRequestParts<AppState> for AuthedSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(AppError::Unauthorized)?;
        auth::authenticate(&state.pool, token).await
    }
}

/// Map a JSON extraction failure to our error format.
pub(crate) fn json_error(r: JsonRejection) -> AppError {
    if r.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::PayloadTooLarge
    } else {
        AppError::InvalidRequest(r.body_text())
    }
}

/// Rate-limit keys for a login attempt: `[per-client key, per-(client, username) key]`.
///
/// No key depends on the username alone, so an attacker cannot lock a user out from
/// elsewhere (threat model T4). Distributed guessing against one account is bounded by
/// the per-client limits and Argon2id cost; see the threat model for the residual risk.
pub fn login_limit_keys(client: &ClientKey, username: &str) -> Vec<String> {
    vec![
        format!("ip:{client}"),
        format!("ip-user:{client}|{username}"),
    ]
}

fn parse_channel(id: &str) -> Result<ChannelId, AppError> {
    id.parse().map_err(|_| AppError::NotFound)
}

pub async fn login(
    State(state): State<AppState>,
    client: Client,
    features: ClientFeatures,
    headers: HeaderMap,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Json<LoginResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let username = Username::parse(&req.username).map_err(|_| AppError::Unauthorized)?;
    let keys = login_limit_keys(client.limit_key(), username.as_str());
    let limited = |r: auth::RetryAfter| AppError::RateLimited {
        retry_after_s: r.0,
        limit: None,
    };
    state.login_ip_limiter.check(&keys[0]).map_err(limited)?;
    state.login_limiter.check(&keys[1]).map_err(limited)?;
    let network = client.network();
    let standing = auth::login_standing(&state.pool, &username, &network).await?;
    let subject = match standing.user {
        Some(id) => auth::LoginSubject::Account(id),
        None => auth::LoginSubject::Unknown(username.as_str()),
    };
    if !standing.trusted {
        state
            .login_backoff
            .attempt(subject, Instant::now())
            .map_err(limited)?;
    }
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let label = auth::session_label(user_agent);
    let meta = auth::SessionMeta {
        label: label.as_deref(),
        client: Some(&network),
    };
    // The code is part of two_factor.v1: an app without it can't sign in to an account
    // that uses it, and is told to update.
    let code = crate::two_factor::SignInCode {
        key: &state.config.two_factor_key,
        code: req.code.as_deref().filter(|_| features.two_factor),
    };
    let (token, session, user) =
        match auth::login(&state.pool, &username, &req.password, code, meta).await {
            Ok(ok) => {
                state.login_backoff.succeeded(subject);
                ok
            }
            Err(e @ (AppError::Unauthorized | AppError::InvalidTwoFactor { .. })) => {
                state.login_backoff.failed(subject, Instant::now());
                return Err(e);
            }
            // The right password, and the code is next: no guess, so not counted.
            Err(AppError::TwoFactorRequired { .. }) => {
                if !standing.trusted {
                    state.login_backoff.take_back(subject, Instant::now());
                }
                return Err(AppError::TwoFactorRequired {
                    update_app: !features.two_factor,
                });
            }
            // Too busy to check the password: not a guess either.
            Err(e @ AppError::RateLimited { .. }) => {
                if !standing.trusted {
                    state.login_backoff.take_back(subject, Instant::now());
                }
                return Err(e);
            }
            Err(e) => return Err(e),
        };
    let cancelled = account::deletion::cancel_on_sign_in(&state.pool, user.id).await?;
    Ok(Json(LoginResponse {
        token,
        expires_at: session.expires_at,
        user,
        landing_channel_id: None,
        recovery_codes: None,
        deletion_cancelled: cancelled && features.account,
        two_factor_turned_off: false,
        passkeys_removed: false,
        bots_and_webhooks_ended: 0,
    }))
}

pub async fn logout(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<StatusCode, AppError> {
    to_the_end(async move {
        auth::revoke(&state.pool, session.session_id).await?;
        state.revoke_session(session.session_id);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn list_sessions(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<ListSessionsResponse>, AppError> {
    let sessions = auth::list_sessions(&state.pool, session.user.id, session.session_id).await?;
    Ok(Json(ListSessionsResponse { sessions }))
}

pub async fn revoke_session(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id: SessionId = id.parse().map_err(|_| AppError::NotFound)?;
    to_the_end(async move {
        auth::revoke_own(&state.pool, session.user.id, id).await?;
        state.revoke_session(id);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// Rate-limit key for password-change attempts: per user, since the caller is already
/// authenticated and a stolen session must not become an unlimited password oracle.
pub(crate) fn password_change_key(session: &AuthedSession) -> String {
    format!("password:{}", session.user.id)
}

/// Ask for this account to be deleted (beta slice 7): every session ends, this one too,
/// and the account goes after the grace period unless its owner signs in again.
pub async fn delete_account(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<DeleteAccountRequest>, JsonRejection>,
) -> Result<Json<DeleteAccountResponse>, AppError> {
    if !features.account {
        return Err(AppError::UnknownEndpoint);
    }
    let Json(req) = body.map_err(json_error)?;
    // Guessing the password here is limited like changing it, on the same key.
    state
        .login_limiter
        .check(&password_change_key(&session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    to_the_end(async move {
        let (delete_at, ended) = account::deletion::request(
            &state.pool,
            session.user.id,
            &req.password,
            &req.username,
            req.delete_messages,
            req.delete_comments,
        )
        .await?;
        for id in ended {
            state.revoke_session(SessionId::from_uuid(id));
        }
        // Their agents have no token now.
        state
            .agents_look_again(|owner, _| owner == session.user.id)
            .await;
        Ok(Json(DeleteAccountResponse { delete_at }))
    })
    .await
}

pub async fn change_password(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let new = NewPassword::parse(&req.new_password)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state
        .login_limiter
        .check(&password_change_key(&session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    to_the_end(async move {
        let changed = auth::change_password(
            &state.pool,
            session.user.id,
            session.session_id,
            &req.keep_passkeys,
            &req.current_password,
            &new,
        )
        .await?;
        for id in changed.ended {
            state.revoke_session(id);
        }
        // Their agents have no token now.
        state
            .agents_look_again(|owner, _| owner == session.user.id)
            .await;
        if changed.passkeys_removed {
            crate::passkeys::http::changed(&state, session.user.id);
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn account(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<AccountDto>, AppError> {
    let instance_admin = invites::is_instance_admin(&state.pool, session.user.id).await?;
    let recovery_codes_left = match features.onboarding {
        true => Some(crate::recovery::codes_left(&state.pool, session.user.id).await?),
        false => None,
    };
    let may_register_apps = crate::apps::developers::may_register(
        &state.pool,
        session.user.id,
        state.config.app_registration,
    )
    .await?;
    Ok(Json(AccountDto {
        user: session.user,
        instance_admin,
        recovery_codes_left,
        may_register_apps: Some(may_register_apps),
    }))
}

/// Deny-by-default gate for instance administration.
pub(crate) async fn require_instance_admin(
    state: &AppState,
    session: &AuthedSession,
) -> Result<(), AppError> {
    if invites::is_instance_admin(&state.pool, session.user.id).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

pub async fn create_invite(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<CreateInviteRequest>, JsonRejection>,
) -> Result<Json<CreateInviteResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    require_instance_admin(&state, &session).await?;
    let new = invites::NewInvite {
        workspace: req.workspace_id,
        creates_accounts: true,
        issued_as: invites::IssuedAs::Instance,
        landing: None,
        max_uses: req.max_uses,
        expires_in_hours: req.expires_in_hours,
    };
    let (code, invite) = invites::create(&state.pool, Some(session.user.id), &new).await?;
    Ok(Json(CreateInviteResponse { invite, code }))
}

/// `invite` as an app with `features` is sent it: the landing channel only to apps with
/// `onboarding.v1`.
fn invite_for(features: ClientFeatures, mut invite: InviteDto) -> InviteDto {
    if !features.onboarding {
        invite.landing_channel_id = None;
    }
    invite
}

pub async fn list_invites(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<ListInvitesResponse>, AppError> {
    require_instance_admin(&state, &session).await?;
    let invites = invites::list_usable(&state.pool).await?;
    let invites = invites
        .into_iter()
        .map(|i| invite_for(features, i))
        .collect();
    Ok(Json(ListInvitesResponse {
        invites,
        owner_makes_accounts: false,
    }))
}

pub async fn revoke_invite(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    require_instance_admin(&state, &session).await?;
    let id: InviteId = id.parse().map_err(|_| AppError::NotFound)?;
    invites::revoke(&state.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A workspace's link (owner and admins): it lets existing accounts join, or, made by the
/// owner while the operator allows it, also creates accounts (a sign-up link).
pub async fn create_workspace_invite(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    body: Result<Json<CreateWorkspaceInviteRequest>, JsonRejection>,
) -> Result<Json<CreateInviteResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit_change(session.user.id)?;
    let standing = standing::ensure_may(
        &mut *state.pool.acquire().await?,
        session.user.id,
        workspace,
        Power::ManageInvites,
    )
    .await?;
    // The new fields are heard only from apps that name them.
    let (creates_accounts, landing) = match features.onboarding {
        true => (req.creates_accounts, req.landing_channel_id),
        false => (false, None),
    };
    if creates_accounts {
        if !state.config.workspace_sign_up {
            return Err(AppError::SignUpOff);
        }
        if standing.level() != Level::Owner {
            return Err(AppError::Forbidden);
        }
        // Anyone may make a workspace and own it: an instance admin decides which may
        // make accounts. Checked again whenever a link is used.
        if !invites::sign_up_allowed(&state.pool, workspace).await? {
            return Err(AppError::SignUpOff);
        }
    }
    let new = invites::NewInvite {
        workspace: Some(workspace),
        creates_accounts,
        issued_as: invites::IssuedAs::Workspace,
        landing,
        max_uses: req.max_uses,
        expires_in_hours: req.expires_in_hours,
    };
    let (code, invite) = invites::create(&state.pool, Some(session.user.id), &new).await?;
    let invite = invite_for(features, invite);
    Ok(Json(CreateInviteResponse { invite, code }))
}

pub async fn list_workspace_invites(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
) -> Result<Json<ListInvitesResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    standing::ensure_may_view(
        &mut *state.pool.acquire().await?,
        session.user.id,
        workspace,
        Power::ManageInvites,
    )
    .await?;
    // Whether, and not who: that's among the members.
    let owner_makes_accounts =
        state.config.workspace_sign_up && invites::sign_up_allowed(&state.pool, workspace).await?;
    let invites = invites::list_for_workspace(&state.pool, workspace, session.user.id).await?;
    let invites = invites
        .into_iter()
        .map(|i| invite_for(features, i))
        .collect();
    Ok(Json(ListInvitesResponse {
        invites,
        owner_makes_accounts,
    }))
}

pub async fn revoke_workspace_invite(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<InviteId>(&id)?;
    invites::revoke_in_workspace(&state.pool, session.user.id, workspace, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What an invite is for, with or without a session, so the app can ask before joining.
/// The invite page's rule and per-address limit; never uses the invite.
async fn previewed(
    state: &AppState,
    client: &Client,
    body: Result<Json<InvitePreviewRequest>, JsonRejection>,
) -> Result<invites::Preview, AppError> {
    let Json(req) = body.map_err(json_error)?;
    state
        .login_ip_limiter
        .check(&crate::invite_page::limit_key(client))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    invites::preview(&state.pool, &req.code, state.config.workspace_sign_up)
        .await?
        .ok_or(AppError::InvalidInvite)
}

/// `POST /v1/invites/preview`.
pub async fn preview_invite(
    State(state): State<AppState>,
    client: Client,
    body: Result<Json<InvitePreviewRequest>, JsonRejection>,
) -> Result<Json<InvitePreviewResponse>, AppError> {
    let preview = previewed(&state, &client, body).await?;
    Ok(Json(InvitePreviewResponse {
        workspace_name: preview.workspace_name,
        creates_accounts: preview.creates_accounts,
        look: preview.look,
    }))
}

/// `POST /v1/invites/picture`: the picture on the icon of the workspace it joins, if it has
/// one. Nothing on the way keeps it: the link may stop working any moment.
pub async fn invite_picture(
    State(state): State<AppState>,
    client: Client,
    body: Result<Json<InvitePreviewRequest>, JsonRejection>,
) -> Result<(HeaderMap, Body), AppError> {
    let icon = (previewed(&state, &client, body).await?.look).map(|look| look.icon);
    let Some(IconDto::Picture { picture }) = icon else {
        return Err(AppError::NotFound);
    };
    let (mut headers, file) = crate::looks::send_to_invited(&state, picture).await?;
    headers.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok((headers, file))
}

/// Join an invite's workspace with the signed-in account.
pub async fn join_workspace(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<JoinWorkspaceRequest>, JsonRejection>,
) -> Result<Json<JoinWorkspaceResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let joined = invites::join(
        &state.pool,
        session.user.id,
        req.code.trim(),
        state.config.workspace_sign_up,
    )
    .await?;
    state.access_changed(&[session.user.id]).await;
    if joined.newly {
        state.members_changed(joined.workspace);
    }
    crate::peace::suggest_after_join(&state, joined.workspace).await;
    Ok(Json(JoinWorkspaceResponse {
        workspace_id: joined.workspace,
        landing_channel_id: joined.landing.filter(|_| features.onboarding),
    }))
}

/// Create an account with an invite; the answer signs it in.
pub async fn register(
    State(state): State<AppState>,
    client: Client,
    features: ClientFeatures,
    headers: HeaderMap,
    body: Result<Json<RegisterRequest>, JsonRejection>,
) -> Result<Json<LoginResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // Codes are unguessable, but attempts still cost a database lookup (and, with a
    // valid code, a password hash): limit them per address like logins.
    state
        .login_ip_limiter
        .check(&format!("register:{}", client.limit_key()))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    let invalid = |e: &dyn std::fmt::Display| AppError::InvalidRequest(e.to_string());
    let registration = Registration {
        invite: &req.invite,
        username: Username::parse(&req.username).map_err(|e| invalid(&e))?,
        display_name: DisplayName::parse(&req.display_name).map_err(|e| invalid(&e))?,
        password: NewPassword::parse(&req.password).map_err(|e| invalid(&e))?,
    };
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let label = auth::session_label(user_agent);
    let network = client.network();
    let meta = auth::SessionMeta {
        label: label.as_deref(),
        client: Some(&network),
    };
    let registered = invites::register(
        &state.pool,
        registration,
        meta,
        state.config.workspace_sign_up,
        &state.sign_up_ceilings,
        state.config.most_accounts,
        // Only for apps that show them: no codes exist that nobody saw.
        features.onboarding,
    )
    .await?;
    if let Some(workspace) = registered.workspace {
        state.members_changed(workspace);
    }
    Ok(Json(LoginResponse {
        token: registered.token,
        expires_at: registered.session.expires_at,
        user: registered.user,
        landing_channel_id: registered.landing.filter(|_| features.onboarding),
        recovery_codes: registered.recovery_codes.map(codes_response),
        deletion_cancelled: false,
        two_factor_turned_off: false,
        passkeys_removed: false,
        bots_and_webhooks_ended: 0,
    }))
}

/// Set a new password with a recovery code, with no session; signs in.
pub async fn recover(
    State(state): State<AppState>,
    client: Client,
    features: ClientFeatures,
    headers: HeaderMap,
    body: Result<Json<RecoverRequest>, JsonRejection>,
) -> Result<Json<LoginResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let limited = |r: auth::RetryAfter| AppError::RateLimited {
        retry_after_s: r.0,
        limit: None,
    };
    // Per address, and per (address, username) like signing in, with keys of their own.
    // Not per username alone: anyone could then lock someone out of recovering by
    // sending wrong codes for their name. Codes are 80 random bits, so the address's
    // limit is what bounds guessing.
    state
        .login_ip_limiter
        .check(&format!("recover:ip:{}", client.limit_key()))
        .map_err(limited)?;
    // A name no account can have never becomes a key: it may be as long as a request.
    let username = Username::parse(req.username.trim()).map_err(|_| AppError::InvalidRecovery)?;
    let keys = login_limit_keys(client.limit_key(), username.as_str());
    state
        .login_limiter
        .check(&format!("recover:{}", keys[1]))
        .map_err(limited)?;
    let new = NewPassword::parse(&req.new_password)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let label = auth::session_label(user_agent);
    to_the_end(async move {
        let network = client.network();
        let meta = auth::SessionMeta {
            label: label.as_deref(),
            client: Some(&network),
        };
        let recovered = crate::recovery::recover(
            &state.pool,
            &req.username,
            &req.recovery_code,
            &new,
            meta,
            &network,
        )
        .await?;
        for id in recovered.ended {
            state.revoke_session(id);
        }
        state
            .agents_look_again(|owner, _| owner == recovered.user.id)
            .await;
        crate::apps::tokens::ended(&state, &recovered.bots_ended).await;
        // The account's sign-in delay was for its old password.
        state
            .login_backoff
            .succeeded(auth::LoginSubject::Account(recovered.user.id));
        let cancelled =
            account::deletion::cancel_on_sign_in(&state.pool, recovered.user.id).await?;
        Ok(Json(LoginResponse {
            token: recovered.token,
            expires_at: recovered.session.expires_at,
            user: recovered.user,
            landing_channel_id: None,
            recovery_codes: None,
            deletion_cancelled: cancelled && features.account,
            two_factor_turned_off: recovered.two_factor_turned_off && features.two_factor,
            passkeys_removed: recovered.passkeys_removed && features.passkeys,
            bots_and_webhooks_ended: match features.keys {
                true => recovered.bots_ended.len() as u64 + recovered.webhooks_ended,
                false => 0,
            },
        }))
    })
    .await
}

fn codes_response(codes: crate::recovery::NewCodes) -> RecoveryCodesResponse {
    RecoveryCodesResponse {
        batch: codes.batch,
        recovery_codes: codes.shown,
    }
}

/// Ten new recovery codes for the caller, working once confirmed.
pub async fn new_recovery_codes(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<NewRecoveryCodesRequest>, JsonRejection>,
) -> Result<Json<RecoveryCodesResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // A password guess, like changing the password: the same limit.
    state
        .login_limiter
        .check(&password_change_key(&session))
        .map_err(|r| AppError::RateLimited {
            retry_after_s: r.0,
            limit: None,
        })?;
    let codes = crate::recovery::renew(&state.pool, session.user.id, &req.password).await?;
    Ok(Json(codes_response(codes)))
}

/// The caller saved their new recovery codes: they work, and the earlier ones end.
pub async fn confirm_recovery_codes(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<ConfirmRecoveryCodesRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    crate::recovery::confirm(&state.pool, session.signed(), req.batch).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_workspaces(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<ListWorkspacesResponse>, AppError> {
    let listing = messaging::Listing {
        sign_up: state.config.workspace_sign_up && features.onboarding,
        moderation: features.moderation,
        welcome: features.welcome,
        welcome_waits: features.welcome_to_do,
        voice_host: features.voice_host,
        channel_bans: features.channel_bans,
        channel_access: features.channel_access,
        roles: features.roles,
        sections: features.sections,
    };
    let workspaces = messaging::list_workspaces(&state.pool, session.user.id, listing).await?;
    let direct = direct::list(&state.pool, session.user.id).await?;
    Ok(Json(ListWorkspacesResponse { workspaces, direct }))
}

pub async fn open_direct(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<OpenDirectRequest>, JsonRejection>,
) -> Result<Json<OpenDirectResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let may_start = || state.limit(RateLimitKind::NewConversations, session.user.id);
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = std::time::Instant::now();
    let opened = direct::open(&state.pool, session.user.id, &req.user_ids, may_start).await?;
    if !opened.resync.is_empty() {
        state.access_grew(&opened.resync, &[opened.direct.id], as_of);
    }
    if opened.accepted_request {
        crate::dm_requests::requests_changed(&state, &[session.user.id]);
    }
    Ok(Json(OpenDirectResponse {
        direct: opened.direct,
    }))
}

pub async fn block_user(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(user): Path<String>,
) -> Result<StatusCode, AppError> {
    let target = parse_id::<UserId>(&user)?;
    state.limit_change(session.user.id)?;
    to_the_end(async move {
        blocks::set(&state, session.user.id, target, true).await?;
        // Nobody plays on in a conversation with a block. In a channel they do.
        crate::games::seats::recheck(&state, &[session.user.id, target]).await;
        // Their requests to you go with the block (DM safety), for good.
        if crate::dm_requests::ignore_from(&state.pool, session.user.id, target).await? {
            crate::dm_requests::requests_changed(&state, &[session.user.id]);
        }
        calls::blocked(&state, session.user.id, target).await?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn unblock_user(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(user): Path<String>,
) -> Result<StatusCode, AppError> {
    let target = parse_id::<UserId>(&user)?;
    state.limit_change(session.user.id)?;
    blocks::set(&state, session.user.id, target, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_blocks(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<ListBlocksResponse>, AppError> {
    let users = blocks::list(&state.pool, session.user.id).await?;
    Ok(Json(ListBlocksResponse { users }))
}

pub async fn rate_limit_hits(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<RateLimitHitsResponse>, AppError> {
    require_instance_admin(&state, &session).await?;
    let hits = state.rate_limit_hits.recent();
    let ids: Vec<UserId> = hits.iter().map(|h| h.user).collect();
    let users = profiles::users_by_id(&state.pool, &ids).await?;
    let hits = hits
        .into_iter()
        .filter_map(|h| {
            Some(RateLimitHitDto {
                user: users.get(&h.user)?.clone(),
                limit: h.kind,
                count: h.count,
                first_at: h.first_at,
                last_at: h.last_at,
            })
        })
        .collect();
    Ok(Json(RateLimitHitsResponse { hits }))
}

pub async fn list_people(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<ListPeopleResponse>, AppError> {
    let people = direct::people(&state.pool, session.user.id).await?;
    Ok(Json(ListPeopleResponse { people }))
}

pub async fn create_workspace(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<CreateWorkspaceRequest>, JsonRejection>,
) -> Result<Json<CreateWorkspaceResponse>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let name =
        WorkspaceName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit_change(session.user.id)?;
    let me = session.user.id;
    let template = req.template.unwrap_or_default().template();
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = std::time::Instant::now();
    let id = workspaces::create_workspace(&state.pool, me, &name, template, req.look).await?;
    // A new workspace may make no sign-up links until an instance admin allows it.
    let listed = messaging::list_workspaces(&state.pool, me, messaging::Listing::default()).await;
    let new = listed.map(|all| all.into_iter().find(|w| w.id == id));
    // Nobody and nothing is in it yet, so there's nothing to connect afresh for.
    match &new {
        Ok(Some(workspace)) => {
            let channels: Vec<ChannelId> = workspace.channels.iter().map(|c| c.id).collect();
            state.access_grew(&[me], &channels, as_of);
        }
        _ => state.access_changed(&[me]).await,
    }
    let workspace =
        new?.ok_or_else(|| AppError::Internal(anyhow::anyhow!("new workspace not listed")))?;
    Ok(Json(CreateWorkspaceResponse { workspace }))
}

pub async fn create_channel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<CreateChannelRequest>, JsonRejection>,
) -> Result<Json<CreateChannelResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    let name =
        ChannelName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit_change(session.user.id)?;
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = std::time::Instant::now();
    let (channel, can_see) = workspaces::create_channel(
        &state.pool,
        session.user.id,
        workspace,
        &name,
        req.kind,
        req.medium,
    )
    .await?;
    state.access_grew(&can_see, &[channel.id], as_of);
    Ok(Json(CreateChannelResponse { channel }))
}

/// The query of `GET /v1/workspaces/{id}/members`.
#[derive(serde::Deserialize)]
pub struct MembersQuery {
    of: Option<String>,
}

/// The people named in `of`, by id with commas between.
fn some_members(of: &str) -> Result<Vec<UserId>, AppError> {
    if of.split(',').count() > yapp_protocol::http::MAX_MEMBERS_NAMED {
        return Err(AppError::InvalidRequest(
            "that names too many people".into(),
        ));
    }
    let unread = |_| AppError::InvalidRequest("of takes people's ids".into());
    let ids = of.split(',').map(parse_id::<UserId>);
    ids.map(|id| id.map_err(unread)).collect()
}

pub async fn list_members(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(workspace): Path<String>,
    Query(which): Query<MembersQuery>,
) -> Result<Json<ListMembersResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let of = which.of.as_deref().map(some_members).transpose()?;
    let (of, me) = (of.as_deref(), session.user.id);
    let members = workspaces::members(&state.pool, me, workspace, of, features.roles).await?;
    Ok(Json(ListMembersResponse { members }))
}

pub async fn set_role(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, user)): Path<(String, String)>,
    body: Result<Json<SetRoleRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        // Taken before the change: the hub won't let it undo a loss of access after it.
        let as_of = std::time::Instant::now();
        let changed =
            workspaces::set_role(&state.pool, session.user.id, workspace, target, req.role).await?;
        let went = changed.went.clone();
        crate::roles::http::take_hold(&state, workspace, changed, as_of).await;
        // An app from before custom roles is answered as it was.
        Ok(match features.roles {
            true => {
                let still = Vec::new();
                Json(RolesWentResponse { went, still }).into_response()
            }
            false => StatusCode::NO_CONTENT.into_response(),
        })
    })
    .await
}

pub async fn remove_member(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    to_the_end(async move {
        let changed =
            workspaces::remove_member(&state.pool, session.user.id, workspace, target).await?;
        state.access_changed(&[changed]).await;
        state.members_changed(workspace);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn ban_member(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, user)): Path<(String, String)>,
    body: Result<Json<BanRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let who =
            moderation::ban(&state.pool, session.user.id, workspace, target, &req.reason).await?;
        moderation::banned(&state, workspace, &who).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn unban_member(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let target = parse_id::<UserId>(&user)?;
    moderation::unban(&state.pool, session.user.id, workspace, target).await?;
    crate::apps::speaking::changed(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_bans(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<ListBansResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let bans = moderation::bans(&state.pool, session.user.id, workspace).await?;
    Ok(Json(ListBansResponse { bans }))
}

#[derive(Deserialize)]
pub struct AuditQuery {
    before: Option<i64>,
    limit: Option<u16>,
    actor: Option<UserId>,
    /// Comma-separated action names.
    action: Option<String>,
    target: Option<UserId>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    since: Option<time::OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    until: Option<time::OffsetDateTime>,
}

pub async fn audit_log(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    query: Result<Query<AuditQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<AuditLogResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let filter = moderation::AuditFilter {
        actor: q.actor,
        target: q.target,
        before: q.before,
        ..moderation::AuditFilter::new(q.action.as_deref(), q.since, q.until)?
    };
    let (entries, has_more) = moderation::audit_log(
        &state.pool,
        session.user.id,
        workspace,
        &filter,
        q.limit.unwrap_or(50),
    )
    .await?;
    Ok(Json(AuditLogResponse { entries, has_more }))
}

pub async fn list_channel_members(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<Json<ListChannelMembersResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let members = channel_members::list(&state.pool, session.user.id, channel).await?;
    Ok(Json(ListChannelMembersResponse { members }))
}

pub async fn add_channel_member(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let target = parse_id::<UserId>(&user)?;
    rooms::limit_moving(&state, session.user.id, channel, target).await?;
    // Taken before the change: the hub won't let it undo a loss of access after it.
    let as_of = std::time::Instant::now();
    to_the_end(async move {
        let changed = channel_members::add(&state.pool, session.user.id, channel, target).await?;
        state.access_grew(&[changed], &[channel], as_of);
        let moved = Moved::in_one(channel, vec![changed], Vec::new());
        moved.for_the_others(&state).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub async fn remove_channel_member(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let target = parse_id::<UserId>(&user)?;
    rooms::limit_moving(&state, session.user.id, channel, target).await?;
    to_the_end(async move {
        let changed =
            channel_members::remove(&state.pool, session.user.id, channel, target).await?;
        state.access_changed(&[changed]).await;
        let moved = Moved::in_one(channel, Vec::new(), vec![changed]);
        moved.for_the_others(&state).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `PUT /v1/channels/{id}/read`. No rate limit: a write happens only when the position
/// moves forward, and it can't pass the newest message, so writes stay below posts.
pub async fn mark_read(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<MarkReadRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let user = session.user.id;
    if let Some(seq) = reading::mark(&state.pool, user, channel, req.seq).await? {
        state.hub.send_to_user(
            user,
            &ServerFrame::ReadUpdated {
                channel_id: channel,
                seq,
                exact: false,
            },
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/channels/{id}/unread` (`read.unread.v1`): Mark unread from a message on. No
/// rate limit, as for reading: a write happens only when the mark moves back, which
/// takes a read to undo.
pub async fn mark_unread(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<MarkUnreadRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let user = session.user.id;
    if let Some(seq) = reading::mark_unread(&state.pool, user, channel, req.from).await? {
        state.hub.send_to_user(
            user,
            &ServerFrame::ReadUpdated {
                channel_id: channel,
                seq,
                exact: true,
            },
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn save_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    crate::saved::set(&state.pool, session.user.id, channel, message, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unsave_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    crate::saved::set(&state.pool, session.user.id, channel, message, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn pin_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    state.limit_change(session.user.id)?;
    crate::pins::set(&state.pool, session.user.id, channel, message, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unpin_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    state.limit_change(session.user.id)?;
    crate::pins::set(&state.pool, session.user.id, channel, message, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_topic(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<yapp_protocol::http::SetTopicRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let can_see =
        crate::channel_settings::set_topic(&state.pool, session.user.id, channel, &req.topic)
            .await?;
    state.directory_changed(&can_see);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn rename_channel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Json<yapp_protocol::http::RenameChannelRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let name =
        ChannelName::parse(&req.name).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let can_see =
        crate::channel_settings::rename(&state.pool, session.user.id, channel, &name).await?;
    state.directory_changed(&can_see);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/channels/{id}/mute`: until unmuted, or for a while with a [`MuteRequest`]
/// (`mute.timed.v1`). An older app sends no body.
pub async fn mute_channel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    body: Result<Option<Json<MuteRequest>>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let req = body
        .map_err(json_error)?
        .map(|Json(r)| r)
        .unwrap_or_default();
    let mute = crate::mutes::Mute::on(req.for_seconds)?;
    set_muted(state, session, channel, mute).await
}

pub async fn unmute_channel(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    set_muted(state, session, channel, crate::mutes::Mute::Off).await
}

async fn set_muted(
    state: AppState,
    session: AuthedSession,
    channel: String,
    mute: crate::mutes::Mute,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let me = session.user.id;
    crate::mutes::set(&state.pool, me, channel, mute).await?;
    state.directory_changed(&[me]);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_pins(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
) -> Result<Json<PinsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let messages = crate::pins::list(&state.pool, session.user.id, channel, features).await?;
    Ok(Json(PinsResponse { messages }))
}

pub async fn list_files_and_links(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
) -> Result<Json<FilesAndLinksResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let me = session.user.id;
    let messages = crate::files_and_links::list(&state.pool, me, channel, features).await?;
    Ok(Json(FilesAndLinksResponse { messages }))
}

pub async fn list_saved(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<SavedResponse>, AppError> {
    let messages = crate::saved::list(&state.pool, session.user.id, features).await?;
    Ok(Json(SavedResponse { messages }))
}

pub async fn typing(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    crate::typing::started(&state, session.user.id, channel).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn edit_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
    body: Result<Json<EditMessageRequest>, JsonRejection>,
) -> Result<Json<MessageDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let Json(req) = body.map_err(json_error)?;
    let text = MessageBody::parse_optional(&req.body)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    if req.remove_attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(AppError::InvalidRequest("too many files to remove".into()));
    }
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let (gif, shared) = match req.gif {
        GifChange::Keep => (messaging::GifEdit::Keep, None),
        GifChange::Remove => (messaging::GifEdit::Remove, None),
        GifChange::Replace { gif_id, query } => {
            let gifs = state.gifs.as_ref().ok_or(AppError::NotFound)?;
            let found = gifs.resolve(&gif_id).await?;
            (
                messaging::GifEdit::Replace(found),
                Some((gifs, gif_id, query)),
            )
        }
    };
    let revision = messaging::Revision {
        body: text,
        remove: req.remove_attachments,
        gif,
        components: None,
        poll: None,
        notifies: true,
    };
    let edited = crate::chat::edit(&state, session.user.id, channel, message, revision).await?;
    if let Some((gifs, id, query)) = shared {
        gifs.report_sent(state.pool.clone(), session.user.id, id, query);
    }
    // Everyone got the new text without reactions (unchanged); only the editor's answer
    // says what they are, as the editor sees them.
    let mut answer = [edited];
    let mut conn = state.pool.acquire().await?;
    reactions::attach(&mut conn, session.user.id, &mut answer).await?;
    crate::polls::attach_mine(&mut conn, session.user.id, &mut answer).await?;
    crate::channel_events::attach_mine(&mut conn, session.user.id, &mut answer).await?;
    let [message] = answer;
    Ok(Json(message))
}

/// Add your reaction to a message (M1.5).
pub async fn add_reaction(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(path): Path<(String, String, String)>,
) -> Result<Json<ReactionsResponse>, AppError> {
    set_reaction(state, session, path, true).await
}

/// Remove your reaction from a message.
pub async fn remove_reaction(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(path): Path<(String, String, String)>,
) -> Result<Json<ReactionsResponse>, AppError> {
    set_reaction(state, session, path, false).await
}

async fn set_reaction(
    state: AppState,
    session: AuthedSession,
    (channel, message, emoji): (String, String, String),
    on: bool,
) -> Result<Json<ReactionsResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let emoji =
        ReactionEmoji::parse(&emoji).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    state.limit(RateLimitKind::Reactions, session.user.id)?;
    let changed = crate::chat::react(&state, session.user.id, channel, message, emoji, on).await?;
    Ok(Json(ReactionsResponse {
        reactions: changed.mine,
        rev: changed.message_rev,
    }))
}

pub async fn delete_message(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, message)): Path<(String, String)>,
) -> Result<Json<MessageDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let message = parse_id::<MessageId>(&message)?;
    let tombstone = crate::chat::delete(&state, session.user.id, channel, message).await?;
    Ok(Json(tombstone))
}

#[derive(Debug, Deserialize)]
pub struct UploadParams {
    name: String,
    /// It's a voice message, and this its waveform (`voice_messages.v1`).
    voice: Option<String>,
}

/// `POST /v1/channels/{id}/attachments?name=...`: the raw file as the body.
pub async fn upload_attachment(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
    Query(params): Query<UploadParams>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<AttachmentDto>), AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let what = match &params.voice {
        None => Upload::File(&params.name),
        Some(waveform) => {
            let waveform = waveform.parse::<Waveform>();
            Upload::Voice(waveform.map_err(|e| AppError::InvalidRequest(e.to_string()))?)
        }
    };
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > what.max_bytes(&state)) {
        return Err(AppError::PayloadTooLarge);
    }
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let file = attachments::upload(&state, session.user.id, channel, what, body).await?;
    Ok((StatusCode::CREATED, Json(file)))
}

/// `GET /v1/attachments/{id}`.
pub async fn download_attachment(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    let id = parse_id::<AttachmentId>(&id)?;
    attachments::download(&state, session.user.id, id).await
}

/// Whom a profile answer is for.
fn profile_viewer(session: &AuthedSession, features: ClientFeatures) -> profiles::Viewer {
    profiles::Viewer {
        user: session.user.id,
        extras: features.profile_extras,
    }
}

pub async fn user_profile(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(user): Path<String>,
) -> Result<Json<ProfileDto>, AppError> {
    let user = parse_id::<UserId>(&user)?;
    let viewer = profile_viewer(&session, features);
    Ok(Json(profiles::profile(&state.pool, viewer, user).await?))
}

pub async fn set_presence(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<SetPresenceRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    state.limit(RateLimitKind::Presence, session.user.id)?;
    // Stored and told, or friends would go on seeing what someone hides now.
    to_the_end(async move { presence::set(&state, session.user.id, req.presence).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_activity(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<SetActivityRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    state.limit(RateLimitKind::Presence, session.user.id)?;
    presence::set_idle(&state, session.user.id, session.session_id, req.idle).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_profile(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<UpdateProfileRequest>, JsonRejection>,
) -> Result<Json<ProfileDto>, AppError> {
    let Json(req) = body.map_err(json_error)?;
    // A new sentence goes to everyone who sees you, as a change of status does.
    if req.status_text.is_some() || req.status_clear_at.is_some() {
        state.limit(RateLimitKind::Presence, session.user.id)?;
    }
    let me = profile_viewer(&session, features);
    Ok(Json(profiles::update(&state, me, req).await?))
}

pub async fn set_avatar(
    state: State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Body,
) -> Result<Json<ProfileDto>, AppError> {
    set_profile_image(state, session, features, ProfileImage::Avatar, body).await
}

pub async fn set_banner(
    state: State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Body,
) -> Result<Json<ProfileDto>, AppError> {
    set_profile_image(state, session, features, ProfileImage::Banner, body).await
}

async fn set_profile_image(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    which: ProfileImage,
    body: Body,
) -> Result<Json<ProfileDto>, AppError> {
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let me = profile_viewer(&session, features);
    Ok(Json(profiles::set_image(&state, me, which, body).await?))
}

pub async fn remove_avatar(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<ProfileDto>, AppError> {
    let me = profile_viewer(&session, features);
    Ok(Json(
        profiles::remove_image(&state, me, ProfileImage::Avatar).await?,
    ))
}

pub async fn remove_banner(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<ProfileDto>, AppError> {
    let me = profile_viewer(&session, features);
    Ok(Json(
        profiles::remove_image(&state, me, ProfileImage::Banner).await?,
    ))
}

pub async fn download_profile_image(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    let id = parse_id::<ProfileImageId>(&id)?;
    profiles::download_image(&state, session.user.id, id).await
}

pub async fn list_custom_emoji(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<CustomEmojiListResponse>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let emoji = custom_emoji::list(&state.pool, session.user.id, workspace).await?;
    Ok(Json(CustomEmojiListResponse { emoji }))
}

pub async fn add_custom_emoji(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, name)): Path<(String, String)>,
    body: Body,
) -> Result<Json<CustomEmojiDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    Ok(Json(
        custom_emoji::add(&state, session.user.id, workspace, &name, body).await?,
    ))
}

pub async fn remove_custom_emoji(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<CustomEmojiId>(&id)?;
    custom_emoji::remove(&state, session.user.id, workspace, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn custom_emoji_image(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    let id = parse_id::<CustomEmojiId>(&id)?;
    custom_emoji::image(&state, session.user.id, id).await
}

/// `GET /v1/workspaces/{id}/stickers`.
pub async fn list_workspace_stickers(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<StickerListResponse>, AppError> {
    let ws = parse_id::<WorkspaceId>(&workspace)?;
    list_stickers(&state, &session, Collection::Workspace(ws)).await
}

/// `GET /v1/account/stickers`.
pub async fn list_my_stickers(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<StickerListResponse>, AppError> {
    list_stickers(&state, &session, Collection::Mine).await
}

async fn list_stickers(
    state: &AppState,
    session: &AuthedSession,
    collection: Collection,
) -> Result<Json<StickerListResponse>, AppError> {
    let stickers = stickers::list(state, session.user.id, collection).await?;
    Ok(Json(StickerListResponse { stickers }))
}

/// `POST /v1/workspaces/{id}/stickers?name=...`: the image as the body.
pub async fn add_workspace_sticker(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    Query(params): Query<UploadParams>,
    body: Body,
) -> Result<Json<StickerDto>, AppError> {
    let ws = parse_id::<WorkspaceId>(&workspace)?;
    add_sticker(
        &state,
        &session,
        Collection::Workspace(ws),
        &params.name,
        body,
    )
    .await
}

/// `POST /v1/account/stickers?name=...`: the image as the body.
pub async fn add_my_sticker(
    State(state): State<AppState>,
    session: AuthedSession,
    Query(params): Query<UploadParams>,
    body: Body,
) -> Result<Json<StickerDto>, AppError> {
    add_sticker(&state, &session, Collection::Mine, &params.name, body).await
}

async fn add_sticker(
    state: &AppState,
    session: &AuthedSession,
    collection: Collection,
    name: &str,
    body: Body,
) -> Result<Json<StickerDto>, AppError> {
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let sticker = stickers::add(state, session.user.id, collection, name, body).await?;
    Ok(Json(sticker))
}

/// `DELETE /v1/workspaces/{id}/stickers/{sticker_id}`.
pub async fn remove_workspace_sticker(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((workspace, id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let ws = parse_id::<WorkspaceId>(&workspace)?;
    let id = parse_id::<StickerId>(&id)?;
    stickers::remove(&state, session.user.id, Collection::Workspace(ws), id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/account/stickers/{sticker_id}`.
pub async fn remove_my_sticker(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let id = parse_id::<StickerId>(&id)?;
    stickers::remove(&state, session.user.id, Collection::Mine, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/stickers/{id}`.
pub async fn sticker_image(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
) -> Result<(HeaderMap, Body), AppError> {
    let id = parse_id::<StickerId>(&id)?;
    stickers::image(&state, session.user.id, id).await
}

/// `POST /v1/channels/{id}/stickers/{sticker_id}`: the sticker as an unsent attachment.
pub async fn attach_sticker(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, id)): Path<(String, String)>,
) -> Result<Json<AttachmentDto>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let id = parse_id::<StickerId>(&id)?;
    state.limit(RateLimitKind::Uploads, session.user.id)?;
    let file = stickers::attach(&state, session.user.id, channel, id).await?;
    Ok(Json(file))
}

/// An id from the path; a malformed one names nothing, so it is `NotFound`.
pub(crate) fn parse_id<T: std::str::FromStr>(s: &str) -> Result<T, AppError> {
    s.parse().map_err(|_| AppError::NotFound)
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    before_seq: Option<i64>,
    after_seq: Option<i64>,
    limit: Option<u16>,
}

impl HistoryQuery {
    /// How many messages it asks for, at most.
    pub(crate) fn limit(&self) -> u16 {
        self.limit.unwrap_or(50)
    }

    /// Which page it asks for (by channel seq, or in a thread by thread seq).
    pub(crate) fn page(&self) -> Result<Page, AppError> {
        let seq = |v: i64| Seq::try_from(v).map_err(|e| AppError::InvalidRequest(e.to_string()));
        match (self.before_seq, self.after_seq) {
            (None, None) => Ok(Page::Latest),
            (Some(b), None) => Ok(Page::Before(seq(b)?)),
            (None, Some(a)) => Ok(Page::After(seq(a)?)),
            (Some(_), Some(_)) => Err(AppError::InvalidRequest(
                "use before_seq or after_seq, not both".into(),
            )),
        }
    }
}

pub async fn history(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    query: Result<Query<HistoryQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<HistoryResponse>, AppError> {
    let channel = parse_channel(&id)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let page = q.page()?;
    let (mut messages, has_more) = messaging::history(
        &state.pool,
        session.user.id,
        channel,
        page,
        q.limit.unwrap_or(50),
    )
    .await?;
    crate::link_cards::attach(&state, &mut messages).await?;
    Ok(Json(HistoryResponse { messages, has_more }))
}

/// `GET /v1/channels/{id}/threads/{root}/messages`: a page of a thread (ADR-0015).
/// `PUT /v1/channels/{id}/threads/{root}/follow`: follow the thread (ADR-0015).
pub async fn follow_thread(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, root)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    set_following(&state, &session, &channel, &root, true).await
}

/// `DELETE /v1/channels/{id}/threads/{root}/follow`: stop following it, until you reply
/// in it or are mentioned there again.
pub async fn unfollow_thread(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, root)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    set_following(&state, &session, &channel, &root, false).await
}

async fn set_following(
    state: &AppState,
    session: &AuthedSession,
    channel: &str,
    root: &str,
    on: bool,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(channel)?;
    let root = parse_id::<MessageId>(root)?;
    let changed =
        crate::thread_follows::set_following(&state.pool, session.user.id, channel, root, on)
            .await?;
    crate::chat::publish_thread_states(state, changed.as_slice());
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/channels/{id}/threads/{root}/read`: you've read the thread up to `seq` (a
/// thread seq). Forward only, never past its last reply; your other devices hear of it.
pub async fn mark_thread_read(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, root)): Path<(String, String)>,
    body: Result<Json<MarkReadRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let root = parse_id::<MessageId>(&root)?;
    let Json(req) = body.map_err(json_error)?;
    let changed =
        crate::thread_follows::mark_read(&state.pool, session.user.id, channel, root, req.seq)
            .await?;
    crate::chat::publish_thread_states(&state, changed.as_slice());
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/account/threads`: the threads you follow and can read.
pub async fn followed_threads(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<FollowedThreadsResponse>, AppError> {
    let threads = crate::thread_follows::list(&state.pool, session.user.id, features.forum).await?;
    Ok(Json(FollowedThreadsResponse { threads }))
}

pub async fn thread_page(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, root)): Path<(String, String)>,
    query: Result<Query<HistoryQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<ThreadPageResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let root = parse_id::<MessageId>(&root)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let page = q.page()?;
    let (mut root, mut messages, has_more) = crate::threads::page(
        &state.pool,
        session.user.id,
        channel,
        root,
        page,
        q.limit.unwrap_or(50),
    )
    .await?;
    crate::link_cards::attach(&state, std::slice::from_mut(&mut root)).await?;
    crate::link_cards::attach(&state, &mut messages).await?;
    Ok(Json(ThreadPageResponse {
        root,
        messages,
        has_more,
    }))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    workspace: Option<String>,
    channel: Option<String>,
    author: Option<String>,
    before: Option<String>,
    limit: Option<u16>,
}

pub async fn search(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    query: Result<Query<SearchQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<SearchResponse>, AppError> {
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let scope = search::Scope {
        workspace: q.workspace.as_deref().map(parse_id).transpose()?,
        channel: q.channel.as_deref().map(parse_id).transpose()?,
        author: q.author.as_deref().map(parse_id).transpose()?,
        thread_replies: features.threads,
        forums: features.forum,
        mcp: None,
    };
    let before = q.before.as_deref().map(parse_id).transpose()?;
    state.limit(RateLimitKind::Search, session.user.id)?;
    let (messages, has_more) = search::search(
        &state.pool,
        session.user.id,
        &q.q,
        scope,
        before,
        q.limit.unwrap_or(25),
    )
    .await?;
    Ok(Json(SearchResponse { messages, has_more }))
}

#[derive(Deserialize)]
pub struct GifQuery {
    q: Option<String>,
    page: Option<u32>,
}

/// `GET /v1/gifs/search`: a page of GIFs matching `q`, from the server's provider.
pub async fn search_gifs(
    State(state): State<AppState>,
    session: AuthedSession,
    query: Result<Query<GifQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<GifPageDto>, AppError> {
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let what = crate::gifs::Browse::Search(q.q.unwrap_or_default());
    gif_page(&state, &session, &what, q.page).await
}

/// `GET /v1/gifs/trending`: a page of GIFs trending now, from the server's provider.
pub async fn trending_gifs(
    State(state): State<AppState>,
    session: AuthedSession,
    query: Result<Query<GifQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<GifPageDto>, AppError> {
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    gif_page(&state, &session, &crate::gifs::Browse::Trending, q.page).await
}

/// `POST /v1/channels/{id}/gifs`: send a GIF from the server's provider on its own, for
/// apps from before a message could carry one with its text
/// ([`PostMessageRequest::gif`]).
pub async fn send_gif(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<SendGifRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let channel = parse_channel(&id)?;
    let Json(req) = body.map_err(json_error)?;
    // No provider: no such endpoint.
    state.gifs.as_ref().ok_or(AppError::NotFound)?;
    let message = PostMessageRequest {
        client_message_id: req.client_message_id,
        body: String::new(),
        attachment_ids: Vec::new(),
        reply_to: req.reply_to,
        gif: Some(GifChoice {
            gif_id: req.gif_id,
            query: req.query,
        }),
        thread_root: None,
        also_in_channel: false,
        poll: None,
        silent: false,
        thread_read_seq: None,
        way: None,
        model: None,
        effort: None,
    };
    post(&state, &session, channel, message).await
}

/// `POST /v1/channels/{id}/forwards` (`forward.v1`): forward a message here.
pub async fn forward(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<yapp_protocol::forward::ForwardRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let channel = parse_channel(&id)?;
    let Json(req) = body.map_err(json_error)?;
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let sent = crate::forwards::forward(
        &state,
        session.user.id,
        channel,
        req.client_message_id,
        req.channel_id,
        req.message_id,
    )
    .await?;
    Ok((sent.status(), Json(sent.message)).into_response())
}

async fn gif_page(
    state: &AppState,
    session: &AuthedSession,
    what: &crate::gifs::Browse,
    page: Option<u32>,
) -> Result<Json<GifPageDto>, AppError> {
    let gifs = state.gifs.as_ref().ok_or(AppError::NotFound)?;
    state.limit(RateLimitKind::Gifs, session.user.id)?;
    let page = gifs
        .page(&state.pool, session.user.id, what, page.unwrap_or(1))
        .await?;
    Ok(Json(page))
}

pub async fn post_message(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
    body: Result<Json<PostMessageRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let channel = parse_channel(&id)?;
    let Json(req) = body.map_err(json_error)?;
    match post(&state, &session, channel, req).await {
        // Held for review by the word filter (beta slice 5b): an app that knows says so;
        // an older one is refused, so it never shows the message as sent.
        Err(AppError::Held(held)) if features.moderation => {
            Ok((StatusCode::ACCEPTED, Json(*held)).into_response())
        }
        other => other,
    }
}

/// Post `req` as the session's message in `channel`: its text and files checked first,
/// then its GIF (if any) looked up with the server's provider, then the message posted
/// and published.
async fn post(
    state: &AppState,
    session: &AuthedSession,
    channel: ChannelId,
    req: PostMessageRequest,
) -> Result<Response, AppError> {
    let content = match &req.poll {
        None => messaging::Content::new(&req.body, req.attachment_ids)?,
        Some(poll) => {
            if !req.body.trim().is_empty() || !req.attachment_ids.is_empty() || req.gif.is_some() {
                return Err(AppError::InvalidRequest(
                    "a poll's question is its text: send no body, files or GIF with it".into(),
                ));
            }
            messaging::Content::poll(crate::polls::CheckedPoll::parse(poll)?)
        }
    }
    .replying_to(req.reply_to)
    .in_thread(req.thread_root)
    .also_in_channel(req.also_in_channel)
    .silently(req.silent)
    .having_seen(
        req.thread_read_seq
            .map_or(messaging::Seen::All, messaging::Seen::UpTo),
    )
    .with_choice(Choice::of(req.way, req.model, req.effort))
    .holdable();
    send(
        state,
        session,
        channel,
        req.client_message_id,
        content,
        req.gif,
    )
    .await
}

/// Post `content` as the session's message in `channel`, with `gif` (if any) looked up
/// with the server's provider first, then publish it.
async fn send(
    state: &AppState,
    session: &AuthedSession,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: messaging::Content,
    gif: Option<GifChoice>,
) -> Result<Response, AppError> {
    state.limit(RateLimitKind::Messages, session.user.id)?;
    let (content, chosen) = match gif {
        None => (content, None),
        Some(choice) => {
            let gifs = state
                .gifs
                .as_ref()
                .ok_or_else(|| AppError::InvalidRequest("this server has no GIFs".into()))?;
            // Someone who can't post here learns nothing, and costs the provider nothing.
            let mut conn = state.pool.acquire().await?;
            crate::authz::ensure_can_post(&mut conn, session.user.id, channel).await?;
            drop(conn);
            let gif = gifs.resolve(&choice.gif_id).await?;
            (content.with_gif(gif), Some((gifs, choice)))
        }
    };
    let sent =
        crate::chat::post(state, session.user.id, channel, client_message_id, content).await?;
    if sent.created
        && let Some((gifs, choice)) = chosen
    {
        gifs.report_sent(
            state.pool.clone(),
            session.user.id,
            choice.gif_id,
            choice.query,
        );
    }
    Ok((sent.status(), Json(sent.message)).into_response())
}

/// `POST /v1/channels/{id}/posts`: a new post in a forum (`forum.v1`).
pub async fn create_post(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    body: Result<Json<CreatePostRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let channel = parse_channel(&id)?;
    let Json(req) = body.map_err(json_error)?;
    let title =
        PostTitle::parse(&req.title).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let content = messaging::Content::new(&req.body, req.attachment_ids)?
        .replying_to(req.reply_to)
        .as_post(title);
    // Checked before the post: a refused one isn't counted against Messages either.
    state.limit(RateLimitKind::ForumPosts, session.user.id)?;
    send(
        &state,
        &session,
        channel,
        req.client_message_id,
        content,
        req.gif,
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct ForumPageQuery {
    #[serde(default)]
    sort: ForumSort,
    before: Option<String>,
    limit: Option<usize>,
}

/// `GET /v1/channels/{id}/posts`: a page of a forum's posts.
pub async fn forum_page(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(id): Path<String>,
    query: Result<Query<ForumPageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<ForumPageResponse>, AppError> {
    let channel = parse_channel(&id)?;
    let Query(q) = query.map_err(|e| AppError::InvalidRequest(e.body_text()))?;
    let before = q
        .before
        .as_deref()
        .map(|c| crate::forums::Cursor::decode(c, q.sort))
        .transpose()?;
    let page = crate::forums::page(
        &state.pool,
        session.user.id,
        channel,
        q.sort,
        before,
        q.limit.unwrap_or(MAX_FORUM_PAGE),
    )
    .await?;
    Ok(Json(page))
}

/// Join a voice channel from this device (M2a), leaving any other.
pub async fn join_voice(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(channel): Path<String>,
    body: Result<Json<JoinVoiceRequest>, JsonRejection>,
) -> Result<Json<JoinVoiceResponse>, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let Json(req) = body.map_err(json_error)?;
    let (user, device) = (session.user.id, session.session_id);
    let joined = voice::join(&state, user, device, channel, req, features).await?;
    Ok(Json(joined))
}

/// Change your mute or deafen while in voice.
pub async fn update_voice(
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<UpdateVoiceRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    voice::update(&state, session.user.id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/voice/media-token`: a fresh pass into your seat's media room.
pub async fn voice_media_token(
    State(state): State<AppState>,
    session: AuthedSession,
) -> Result<Json<MediaGrantDto>, AppError> {
    Ok(Json(
        voice::media_grant(&state, session.user.id, session.session_id).await?,
    ))
}

/// `PUT /v1/voice/share`: you started sharing from this device (M2b).
pub async fn start_share(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    body: Result<Json<StartShareRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(req) = body.map_err(json_error)?;
    let (user, device) = (session.user.id, session.session_id);
    voice::start_share(&state, user, device, turn, ShareSlot::First, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/second-share`: you started a second share from this device
/// (`share.second.v1`). An app that doesn't name the feature is answered as on an unknown route.
pub async fn start_second_share(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<StartShareRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    if !features.second_share {
        return Err(AppError::UnknownEndpoint);
    }
    let Json(req) = body.map_err(json_error)?;
    let (user, device) = (session.user.id, session.session_id);
    voice::start_share(&state, user, device, turn, ShareSlot::Second, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/second-share`: that one stopped.
pub async fn stop_second_share(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    if !features.second_share {
        return Err(AppError::UnknownEndpoint);
    }
    let (user, device) = (session.user.id, session.session_id);
    voice::stop_share(&state, user, device, turn, ShareSlot::Second);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/camera`: this device's camera is on (`camera.v1`). An app that doesn't
/// name the feature is answered as on an unknown route.
pub async fn start_camera(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    if !features.camera {
        return Err(AppError::UnknownEndpoint);
    }
    voice::start_camera(&state, session.user.id, session.session_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/camera`: this device's camera is off. Fine if it wasn't on.
pub async fn stop_camera(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<StatusCode, AppError> {
    if !features.camera {
        return Err(AppError::UnknownEndpoint);
    }
    voice::stop_camera(&state, session.user.id, session.session_id);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/voice/ping`: this device's round trip in its call (fast voice slice 2a). An
/// app that doesn't name `voice.ping.v1` is answered as on an unknown route.
pub async fn report_voice_ping(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<VoicePingRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    if !features.voice_pings {
        return Err(AppError::UnknownEndpoint);
    }
    let Json(req) = body.map_err(json_error)?;
    voice::report_ping(&state, session.user.id, session.session_id, req)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/voice/share`: you stopped sharing from this device.
pub async fn stop_share(
    Turn(turn): Turn,
    State(state): State<AppState>,
    session: AuthedSession,
) -> StatusCode {
    let (user, device) = (session.user.id, session.session_id);
    voice::stop_share(&state, user, device, turn, ShareSlot::First);
    StatusCode::NO_CONTENT
}

/// `POST /v1/channels/{id}/call/decline`: stop the conversation's call ringing you, on
/// all your devices (M2a slice 8).
pub async fn decline_call(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(channel): Path<String>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    calls::decline(&state, session.user.id, channel).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/channels/{id}/call/ring/{user_id}`: ring one person of the call you're in
/// again ([`yapp_protocol::calls`]).
pub async fn ring_again(
    State(state): State<AppState>,
    session: AuthedSession,
    Path((channel, user)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let channel = parse_id::<ChannelId>(&channel)?;
    let user = parse_id::<UserId>(&user)?;
    calls::ring_again(&state, session.user.id, user, channel).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Leave voice (from any of your devices). Leaving when not in voice is fine.
pub async fn leave_voice(State(state): State<AppState>, session: AuthedSession) -> StatusCode {
    state.hub.leave_voice(session.user.id);
    StatusCode::NO_CONTENT
}
