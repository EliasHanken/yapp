//! `/v1/passkeys` (signing in), `/v1/account/passkeys` (your own) and `/passkeys/{page}`
//! (what the browser opens). See [`yapp_protocol::passkeys`]. Without a domain for them,
//! or for an app without `passkeys.v1`, the `/v1` routes are answered as unknown ones.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;
use yapp_domain::{PasskeyId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::LoginResponse;
use yapp_protocol::passkeys::{
    AddPasskeyRequest, FinishPasskeyRequest, HandBack as HandBackRequest, PasskeyDto,
    PasskeyPageResponse, PasskeysResponse, RemovePasskeyRequest, RenamePasskeyRequest,
    SignInOptions,
};

use super::pages::{Adding, Answer, HandBack, Page, Purpose};
use super::{REFUSED_ADDING, REFUSED_SIGN_IN, Site, page};
use crate::account::deletion;
use crate::app::AppState;
use crate::auth::{self, AuthedSession, RetryAfter};
use crate::client_addr::Client;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id, password_change_key};
use crate::hub::Audience;
use crate::two_factor::SignInCode;

fn site(state: &AppState, features: ClientFeatures) -> Result<&Site, AppError> {
    match &state.config.passkeys {
        Some(site) if features.passkeys => Ok(site),
        _ => Err(AppError::UnknownEndpoint),
    }
}

fn limited(wait: RetryAfter) -> AppError {
    AppError::RateLimited {
        retry_after_s: wait.0,
        limit: None,
    }
}

/// A password guess, limited like changing the password, on the same key.
fn limit_password(state: &AppState, session: &AuthedSession) -> Result<(), AppError> {
    state
        .login_limiter
        .check(&password_change_key(session))
        .map_err(limited)
}

/// Pages looked at and codes tried from one address.
fn limit_address(state: &AppState, client: &Client) -> Result<(), RetryAfter> {
    let key = format!("passkeys:{}", client.limit_key());
    state.login_ip_limiter.check(&key)
}

/// Tell `user`'s devices that their passkeys changed.
pub(crate) fn changed(state: &AppState, user: UserId) {
    state
        .hub
        .send_to_user_as(user, &ServerFrame::PasskeysChanged, Audience::Passkeys);
}

/// Start a page for `purpose` that asks for `options`: where to open it.
fn start(
    state: &AppState,
    site: &Site,
    purpose: Purpose,
    hand_back: HandBack,
    options: &impl Serialize,
) -> Result<Json<PasskeyPageResponse>, AppError> {
    let options = serde_json::to_string(options)
        .map_err(|e| anyhow::anyhow!("writing a passkey request: {e}"))?;
    let name = state.passkey_pages.start(purpose, hand_back, options)?;
    Ok(Json(PasskeyPageResponse {
        url: format!("{}/passkeys/{name}", site.origin()),
        expires_in_s: state.passkey_pages.life().as_secs(),
    }))
}

/// `GET /v1/sign-in`: for an app that isn't signed in, so with no features asked.
pub async fn options(State(state): State<AppState>) -> Json<SignInOptions> {
    Json(SignInOptions {
        passkeys: state.config.passkeys.is_some(),
    })
}

/// `POST /v1/passkeys/pages`: a page to sign in on. Takes no username, so it says nothing
/// of who has an account or a passkey.
pub async fn start_sign_in(
    State(state): State<AppState>,
    client: Client,
    features: ClientFeatures,
    body: Result<Json<HandBackRequest>, JsonRejection>,
) -> Result<Json<PasskeyPageResponse>, AppError> {
    let site = site(&state, features)?;
    let Json(req) = body.map_err(json_error)?;
    let hand_back = HandBack::check(&req)?;
    // One count with password sign-ins from the address: a page has one answer.
    let address = client.limit_key().to_string();
    state
        .login_ip_limiter
        .check(&format!("ip:{address}"))
        .map_err(limited)?;
    let (asked, pending) = super::start_signing_in(site)?;
    let purpose = Purpose::SignIn {
        state: pending,
        address,
    };
    start(&state, site, purpose, hand_back, &asked.public_key)
}

/// `POST /v1/passkeys/finish`: signs in the app that started the page.
pub async fn finish_sign_in(
    State(state): State<AppState>,
    client: Client,
    features: ClientFeatures,
    headers: HeaderMap,
    body: Result<Json<FinishPasskeyRequest>, JsonRejection>,
) -> Result<Json<LoginResponse>, AppError> {
    site(&state, features)?;
    let Json(req) = body.map_err(json_error)?;
    limit_address(&state, &client).map_err(limited)?;
    let Some(Answer::SignIn(who)) = state.passkey_pages.finish(&req.code, &req.secret) else {
        return Err(REFUSED_SIGN_IN);
    };
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let label = auth::session_label(agent);
    to_the_end(async move {
        let network = client.network();
        let meta = auth::SessionMeta {
            label: label.as_deref(),
            client: Some(&network),
        };
        let (token, session, user) = super::sign_in(&state.pool, &who, meta).await?;
        let cancelled = deletion::cancel_on_sign_in(&state.pool, user.id).await?;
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
    })
    .await
}

/// `GET /v1/account/passkeys`.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<PasskeysResponse>, AppError> {
    let site = site(&state, features)?;
    let passkeys = super::list(&state.pool, site, session.user.id).await?;
    Ok(Json(PasskeysResponse { passkeys }))
}

/// `POST /v1/account/passkeys/pages`: a page to add a passkey on.
pub async fn start_adding(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<AddPasskeyRequest>, JsonRejection>,
) -> Result<Json<PasskeyPageResponse>, AppError> {
    let site = site(&state, features)?;
    let Json(req) = body.map_err(json_error)?;
    let hand_back = HandBack::check(&req.hand_back)?;
    limit_password(&state, &session)?;
    let code = SignInCode {
        key: &state.config.two_factor_key,
        code: req.code.as_deref(),
    };
    let (asked, pending, proven) =
        super::start_adding(&state.pool, site, &session.user, &req.password, code).await?;
    let purpose = Purpose::Add {
        state: pending,
        by: Adding {
            user: session.user.id,
            session: session.session_id,
            username: session.user.username,
            proven,
        },
    };
    start(&state, site, purpose, hand_back, &asked.public_key)
}

/// `POST /v1/account/passkeys/finish`: saves the new passkey, for the session that
/// started the page.
pub async fn finish_adding(
    State(state): State<AppState>,
    client: Client,
    session: AuthedSession,
    features: ClientFeatures,
    body: Result<Json<FinishPasskeyRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<PasskeyDto>), AppError> {
    let site = site(&state, features)?.clone();
    let Json(req) = body.map_err(json_error)?;
    limit_address(&state, &client).map_err(limited)?;
    let (user, session) = (session.user.id, session.session_id);
    let (passkey, by) = match state.passkey_pages.finish(&req.code, &req.secret) {
        Some(Answer::Add { passkey, by }) if by.user == user && by.session == session => {
            (passkey, by)
        }
        _ => return Err(REFUSED_ADDING),
    };
    to_the_end(async move {
        let made = super::add(&state.pool, &site, &by, &passkey).await?;
        changed(&state, user);
        Ok((StatusCode::CREATED, Json(made)))
    })
    .await
}

/// `PATCH /v1/account/passkeys/{id}`.
pub async fn rename(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
    body: Result<Json<RenamePasskeyRequest>, JsonRejection>,
) -> Result<Json<PasskeyDto>, AppError> {
    let site = site(&state, features)?;
    let id = parse_id::<PasskeyId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    let renamed = super::rename(&state.pool, site, session.user.id, id, &req.name).await?;
    changed(&state, session.user.id);
    Ok(Json(renamed))
}

/// `POST /v1/account/passkeys/{id}/remove`.
pub async fn remove(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path(id): Path<String>,
    body: Result<Json<RemovePasskeyRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    site(&state, features)?;
    let id = parse_id::<PasskeyId>(&id)?;
    let Json(req) = body.map_err(json_error)?;
    limit_password(&state, &session)?;
    to_the_end(async move {
        super::remove(&state.pool, session.user.id, id, &req.password).await?;
        changed(&state, session.user.id);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `GET /passkeys/{page}`: the page itself, in the browser.
pub async fn show(
    State(state): State<AppState>,
    client: Client,
    Path(name): Path<String>,
) -> Response {
    if let Err(wait) = limit_address(&state, &client) {
        return page::too_many(wait.0);
    }
    let site = state.config.passkeys.as_ref();
    match site.zip(state.passkey_pages.view(&name)) {
        Some((site, view)) => page::show(&view, site),
        None => page::gone(),
    }
}

/// What the page hands to the app.
#[derive(Serialize)]
pub struct Code {
    code: String,
}

/// `POST /passkeys/{page}/answer`: what the authenticator signed. The page's one answer,
/// right or wrong: its challenge is used up.
pub async fn answer(
    State(state): State<AppState>,
    client: Client,
    Path(name): Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Code>, AppError> {
    let site = state
        .config
        .passkeys
        .as_ref()
        .ok_or(AppError::UnknownEndpoint)?;
    limit_address(&state, &client).map_err(limited)?;
    let Json(body) = body.map_err(json_error)?;
    let Page {
        purpose, hand_back, ..
    } = state.passkey_pages.take(&name).ok_or(REFUSED_SIGN_IN)?;
    let answer = match purpose {
        Purpose::SignIn { state: pending, .. } => {
            let body = serde_json::from_value(body).map_err(|_| REFUSED_SIGN_IN)?;
            Answer::SignIn(super::recognize(&state.pool, site, pending, &body).await?)
        }
        Purpose::Add { state: pending, by } => {
            let body = serde_json::from_value(body).map_err(|_| REFUSED_SIGN_IN)?;
            let passkey = site
                .webauthn
                .finish_passkey_registration(&body, &pending)
                .map_err(|e| {
                    tracing::info!(user = %by.user, reason = ?e, "new passkey refused");
                    REFUSED_SIGN_IN
                })?;
            Answer::Add {
                passkey: Box::new(passkey),
                by,
            }
        }
    };
    let code = state.passkey_pages.answered(answer, hand_back)?;
    Ok(Json(Code { code }))
}
