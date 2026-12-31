//! Typed HTTP calls to a YAPP server.

use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use crate::error::{ClientError, UploadKind};
use crate::games::sent::{SentPackage, Way};
use crate::search::SearchScope;
use crate::trying_out::{self, TryingOut};
use bytes::Bytes;
use reqwest::header::ACCEPT_ENCODING;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ChannelMedium, CustomEmojiId, CustomEmojiName, DocId,
    InviteId, MessageId, ProfileImageId, ReactionEmoji, RecoveryBatchId, Role, RoleId, Seq,
    SessionId, SoundId, StickerId, StickerName, UserId, WorkspaceId,
};
use yapp_protocol::aside::{
    AsideRequest, AsideSettingsDto, AsideTalkingRequest, UpdateAsideSettingsRequest,
};
use yapp_protocol::company::{ListenRequest, OnlySoundRequest, StopRequest, WatchRequest};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::game_program::{GamePlayersResponse, KnownToDto};
use yapp_protocol::games::{GameDto, GameListResponse};
use yapp_protocol::http::{
    AccountDto, AttachmentDto, AuditAction, AuditLogResponse, BanDto, BanRequest,
    ChangePasswordRequest, ConfirmRecoveryCodesRequest, CreateChannelRequest,
    CreateChannelResponse, CreateInviteRequest, CreateInviteResponse, CreateWorkspaceInviteRequest,
    CreateWorkspaceRequest, CreateWorkspaceResponse, CustomEmojiDto, CustomEmojiListResponse,
    EditMessageRequest, ErrorBody, ErrorCode, GifChange, GifPageDto, HistoryResponse, InviteDto,
    InvitePreviewRequest, InvitePreviewResponse, JoinVoiceRequest, JoinVoiceResponse,
    JoinWorkspaceRequest, JoinWorkspaceResponse, ListBansResponse, ListBlocksResponse,
    ListChannelMembersResponse, ListInvitesResponse, ListMembersResponse, ListPeopleResponse,
    ListSessionsResponse, ListWorkspacesResponse, LoginRequest, LoginResponse, MarkReadRequest,
    MediaGrantDto, MemberDto, MessageDto, NewRecoveryCodesRequest, OpenDirectRequest,
    OpenDirectResponse, PostMessageRequest, ProfileDto, RateLimitHitDto, RateLimitHitsResponse,
    RateLimitKind, ReactionsResponse, ReclaimVoiceRequest, RecoverRequest, RecoveryCodesResponse,
    RegisterRequest, SearchResponse, SessionDto, SetActivityRequest, SetPresenceRequest,
    SetRoleRequest, StickerDto, StickerListResponse, ThreadPageResponse, UpdateProfileRequest,
    UpdateVoiceRequest, UserDto, WorkspaceDto,
};
use yapp_protocol::roles::RolesWentResponse;
use yapp_protocol::share::{ShareSlot, StartShareRequest};
use yapp_protocol::soundboard::{
    EditSoundRequest, PlaySoundRequest, SetSoundboardRequest, SoundDto, SoundListResponse,
};
use yapp_protocol::terminal::WatchTerminalRequest;
use yapp_protocol::version::FEATURES_HEADER;
use yapp_protocol::voice_messages::{self, Waveform};

/// What a message's file is uploaded as.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Upload<'a> {
    /// A file called this.
    File(&'a str),
    /// A voice message, drawn like this.
    Voice(Waveform),
}

impl Upload<'_> {
    pub(crate) fn kind(&self) -> UploadKind {
        match self {
            Upload::File(_) => UploadKind::File,
            Upload::Voice(_) => UploadKind::VoiceMessage,
        }
    }
}

/// A session token. Its `Debug` output is redacted so it cannot leak into logs.
#[derive(Clone)]
pub(crate) struct Token(String);

impl Token {
    pub(crate) fn new(s: String) -> Self {
        Self(s)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

/// What posting a message came to.
#[derive(Debug)]
pub(crate) enum Sent {
    Message(Box<MessageDto>),
    /// Held for a moderator by the word filter: it reached no one yet. The message's
    /// own key finds it again when it's released.
    Held,
}

#[derive(Debug)]
pub(crate) enum ApiError {
    /// You're trying out a role, so it wasn't asked.
    TryingOut,
    /// Connection failure or timeout: the request may or may not have reached the server.
    Transport(String),
    Status {
        status: u16,
        code: ErrorCode,
        message: String,
        retry_after_s: Option<u64>,
        /// With `RateLimited`: which limit, when the server says.
        limit: Option<RateLimitKind>,
        /// With `AsideUnreachable`: who, if they're in the call.
        user_id: Option<UserId>,
    },
}

impl ApiError {
    /// The server said no. Anything else leaves open what became of the request.
    pub(crate) fn is_refusal(&self) -> bool {
        matches!(self, ApiError::Status { status, .. } if (400..500).contains(status))
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::TryingOut => f.write_str("not while trying out a role"),
            ApiError::Transport(e) => write!(f, "network error: {e}"),
            ApiError::Status {
                status,
                code,
                message,
                ..
            } => {
                write!(f, "{}: {message} (HTTP {status})", code_name(*code))
            }
        }
    }
}

/// The wire name of an error code, e.g. `invalid_request`.
pub(crate) fn code_name(code: ErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

pub(crate) fn transport(e: reqwest::Error) -> ApiError {
    // reqwest errors carry the URL but never headers, so the token cannot appear here;
    // the causes below are connection and protocol errors, which carry neither.
    let e = e.without_url();
    let mut why = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        why.push_str(": ");
        why.push_str(&c.to_string());
        cause = c.source();
    }
    ApiError::Transport(why)
}

pub(crate) enum Page {
    Latest,
    Before(Seq),
    After(Seq),
}

pub(crate) const PAGE_LIMIT: u32 = 100;

/// `url` asking for `page` (by seq, or in a thread by thread seq).
fn paged(mut url: Url, page: Page) -> Url {
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("limit", &PAGE_LIMIT.to_string());
        match page {
            Page::Latest => {}
            Page::Before(s) => {
                q.append_pair("before_seq", &s.get().to_string());
            }
            Page::After(s) => {
                q.append_pair("after_seq", &s.get().to_string());
            }
        }
    }
    url
}

/// The User-Agent the server labels this client's sessions with, e.g.
/// `YAPP desktop (macos)`.
pub(crate) fn user_agent(client_name: &str) -> String {
    format!("{client_name} ({})", std::env::consts::OS)
}

/// HTTP to the server, and the TLS configuration it uses (the gateway uses it too).
#[derive(Clone)]
pub(crate) struct Http {
    pub(crate) client: reqwest::Client,
    pub(crate) tls: Arc<rustls::ClientConfig>,
    /// What this app tells the server it speaks.
    features: Arc<[&'static str]>,
    settings: Settings,
}

/// What every client of ours is made with.
#[derive(Clone)]
struct Settings {
    timeout: Duration,
    user_agent: String,
    headers: reqwest::header::HeaderMap,
    tls: Arc<rustls::ClientConfig>,
}

impl Settings {
    fn client(&self) -> Result<reqwest::Client, ClientError> {
        reqwest::Client::builder()
            .tls_backend_preconfigured(rustls::ClientConfig::clone(&self.tls))
            .user_agent(self.user_agent.as_str())
            .default_headers(self.headers.clone())
            .timeout(self.timeout)
            .connect_timeout(self.timeout)
            // Never route bearer tokens through an environment proxy or follow redirects.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            // Never fall back to a default client: it would drop the TLS configuration and
            // the no-proxy and no-redirect guarantees above.
            .map_err(|e| ClientError::Tls(e.to_string()))
    }
}

pub(crate) fn http_client(
    timeout: Duration,
    user_agent: &str,
    extra_roots: &[Vec<u8>],
    features: &[&'static str],
) -> Result<Http, ClientError> {
    let tls = crate::tls::client_config(extra_roots)?;
    // HTTP has no `hello`: every request says what this app speaks, so the server may
    // answer with what older apps can't read (replies only in a thread, ADR-0015).
    let mut headers = reqwest::header::HeaderMap::new();
    // Feature names are ASCII tokens, always a valid header value.
    if let Ok(named) = reqwest::header::HeaderValue::from_str(&features.join(", ")) {
        headers.insert(FEATURES_HEADER, named);
    }
    let settings = Settings {
        timeout,
        user_agent: user_agent.to_owned(),
        headers,
        tls: tls.clone(),
    };
    Ok(Http {
        client: settings.client()?,
        tls,
        features: features.into(),
        settings,
    })
}

/// Uploads and downloads move up to the server's file limit, so they may take longer
/// than an ordinary request.
const TRANSFER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
/// An export can hold gigabytes: downloading it may take a while on a slow line.
const EXPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3 * 3600);

/// Which roles went with a change to someone's: an older server answers without saying,
/// and nothing goes there.
async fn roles_that_went(answer: Response) -> Result<RolesWentResponse, ApiError> {
    if answer.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(RolesWentResponse::default());
    }
    answer.json().await.map_err(transport)
}

async fn check(resp: Response) -> Result<Response, ApiError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let retry_after_s = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let (code, message, limit, user_id) = match resp.json::<ErrorBody>().await {
        Ok(ErrorBody { error }) => (error.code, error.message, error.limit, error.user_id),
        Err(_) => (
            ErrorCode::Unknown,
            status.canonical_reason().unwrap_or("error").to_owned(),
            None,
            None,
        ),
    };
    Err(ApiError::Status {
        status: status.as_u16(),
        code,
        message,
        retry_after_s,
        limit,
        user_id,
    })
}

pub(crate) async fn login(
    http: &reqwest::Client,
    base: &Url,
    username: &str,
    password: &str,
    code: Option<String>,
) -> Result<LoginResponse, ApiError> {
    let resp = http
        .post(join(base, "/v1/sessions"))
        .json(&LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            code,
        })
        .send()
        .await
        .map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

pub(crate) async fn register(
    http: &reqwest::Client,
    base: &Url,
    req: &RegisterRequest,
) -> Result<LoginResponse, ApiError> {
    let resp = http
        .post(join(base, "/v1/accounts"))
        .json(req)
        .send()
        .await
        .map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

/// `GET path`, with no session.
pub(crate) async fn get<T: DeserializeOwned>(
    http: &reqwest::Client,
    base: &Url,
    path: &str,
) -> Result<T, ApiError> {
    let resp = http.get(join(base, path)).send().await.map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

/// `POST path` with `req`, with no session.
pub(crate) async fn post<T: DeserializeOwned>(
    http: &reqwest::Client,
    base: &Url,
    path: &str,
    req: &impl Serialize,
) -> Result<T, ApiError> {
    let resp = http
        .post(join(base, path))
        .json(req)
        .send()
        .await
        .map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

/// `POST /v1/invites/preview`, with no session.
pub(crate) async fn preview_invite(
    http: &reqwest::Client,
    base: &Url,
    req: &InvitePreviewRequest,
) -> Result<InvitePreviewResponse, ApiError> {
    let resp = http
        .post(join(base, "/v1/invites/preview"))
        .json(req)
        .send()
        .await
        .map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

/// `POST /v1/invites/picture`, with no session: at most `most` bytes, however many the
/// server sends.
pub(crate) async fn invite_picture(
    http: &reqwest::Client,
    base: &Url,
    req: &InvitePreviewRequest,
    most: u64,
) -> Result<Vec<u8>, ApiError> {
    let sent = http
        .post(join(base, "/v1/invites/picture"))
        .json(req)
        .send();
    let mut resp = check(sent.await.map_err(transport)?).await?;
    let mut picture = Vec::new();
    while let Some(part) = resp.chunk().await.map_err(transport)? {
        picture.extend_from_slice(&part);
        if picture.len() as u64 > most {
            return Err(ApiError::Transport("the picture is too large".into()));
        }
    }
    Ok(picture)
}

/// `POST /v1/account/recover`, with no session.
pub(crate) async fn recover(
    http: &reqwest::Client,
    base: &Url,
    req: &RecoverRequest,
) -> Result<LoginResponse, ApiError> {
    let resp = http
        .post(join(base, "/v1/account/recover"))
        .json(req)
        .send()
        .await
        .map_err(transport)?;
    check(resp).await?.json().await.map_err(transport)
}

/// The name `value` has on the wire, for a query (`None` if it isn't a plain string).
fn wire_name<T: Serialize>(value: &T) -> Option<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Some(name),
        _ => None,
    }
}

/// Where a live sheet is. Its id is the bot's own word and may hold anything that can be seen,
/// so each byte is encoded. `.` and `..` can't be: an address takes them for a step up, encoded
/// too, and leaving a sheet would ask to take out its panel.
fn lines_path(at: &crate::live_lines::LinesPlace) -> Result<String, ApiError> {
    if matches!(at.sheet.as_str(), "" | "." | "..") {
        return Err(ApiError::Status {
            status: 404,
            code: ErrorCode::NotFound,
            message: "no such sheet".into(),
            retry_after_s: None,
            limit: None,
            user_id: None,
        });
    }
    let sheet: String = at.sheet.bytes().map(|b| format!("%{b:02X}")).collect();
    let (channel, installation, panel) = (at.channel, at.panel.installation, &at.panel.panel);
    Ok(format!(
        "/v1/channels/{channel}/panels/{installation}/{panel}/lines/{sheet}"
    ))
}

/// Where the server hears of your share in `slot`.
fn share_path(slot: ShareSlot) -> &'static str {
    match slot {
        ShareSlot::First => "/v1/voice/share",
        ShareSlot::Second => "/v1/voice/second-share",
    }
}

fn join(base: &Url, path: &str) -> Url {
    let mut u = base.clone();
    u.set_path(path);
    u.set_query(None);
    u
}

/// Where requests go out: reading has its own way, and everything else goes through
/// [`Door::change`], which is shut while someone tries out a role
/// ([`crate::trying_out`]). So a request added later can't get past it.
struct Door {
    client: RwLock<reqwest::Client>,
    settings: Settings,
    trying_out: Arc<TryingOut>,
}

impl Door {
    fn client(&self) -> reqwest::Client {
        self.client
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Requests from here on open connections of their own. Those under way go on over
    /// theirs, which close once they're done.
    fn leave_the_kept(&self) {
        match self.settings.client() {
            Ok(client) => {
                *self.client.write().unwrap_or_else(PoisonError::into_inner) = client;
            }
            Err(e) => tracing::warn!(error = %e, "going on with the connections there are"),
        }
    }

    fn get(&self, url: Url) -> RequestBuilder {
        self.client().get(url)
    }

    fn change(&self, method: Method, url: Url) -> Result<RequestBuilder, ApiError> {
        if self.trying_out.is_on() && !trying_out::goes_anyway(&method, url.path()) {
            return Err(ApiError::TryingOut);
        }
        Ok(self.client().request(method, url))
    }

    /// Say that something of yours in a call goes on. It's captured and sent already, and
    /// was asked for before, so this goes out while trying out a role too: unsaid, others
    /// wouldn't see that it's on, and the server takes out whoever sends a camera it
    /// doesn't know of.
    fn say_on(&self, url: Url) -> RequestBuilder {
        self.client().put(url)
    }
}

/// An authenticated API client.
pub(crate) struct Api {
    http: Door,
    tls: Arc<rustls::ClientConfig>,
    features: Arc<[&'static str]>,
    base: Url,
    token: Token,
}

impl Api {
    pub(crate) fn new(http: Http, base: Url, token: Token) -> Self {
        Self {
            http: Door {
                client: RwLock::new(http.client),
                settings: http.settings,
                trying_out: Arc::default(),
            },
            tls: http.tls,
            features: http.features,
            base,
            token,
        }
    }

    /// What this app speaks, as each request and the gateway's `hello` say.
    pub(crate) fn features(&self) -> &[&'static str] {
        &self.features
    }

    pub(crate) fn speaks(&self, feature: &str) -> bool {
        self.features.contains(&feature)
    }

    /// The role you're trying out, if you are.
    pub(crate) fn trying_out(&self) -> &TryingOut {
        &self.http.trying_out
    }

    /// The way to the server was lost, and the connections kept for requests may have gone the
    /// same way without a word: each would hold up a request until its time is up.
    pub(crate) fn way_was_lost(&self) {
        self.http.leave_the_kept();
    }

    /// For the gateway's WebSocket: the same trust as requests.
    pub(crate) fn tls(&self) -> Arc<rustls::ClientConfig> {
        self.tls.clone()
    }

    pub(crate) fn token(&self) -> &Token {
        &self.token
    }

    pub(crate) fn gateway_url(&self) -> Url {
        self.socket_url("/v1/gateway")
    }

    /// Where a game's page talks to the others at its table.
    pub(crate) fn table_url(&self) -> Url {
        self.socket_url("/v1/games/table")
    }

    fn socket_url(&self, path: &str) -> Url {
        let mut u = join(&self.base, path);
        // http → ws and https → wss are permitted special-scheme changes.
        let scheme = if self.base.scheme() == "https" {
            "wss"
        } else {
            "ws"
        };
        let _ = u.set_scheme(scheme);
        u
    }

    /// Your workspaces (with the channels you can read) and direct-message conversations.
    pub(crate) async fn workspaces(&self) -> Result<ListWorkspacesResponse, ApiError> {
        self.get_json("/v1/workspaces").await
    }

    pub(crate) async fn open_direct(&self, users: &[UserId]) -> Result<ChannelId, ApiError> {
        let req = OpenDirectRequest {
            user_ids: users.to_vec(),
        };
        let resp = self.send_json(Method::POST, "/v1/dms", &req).await?;
        let body: OpenDirectResponse = resp.json().await.map_err(transport)?;
        Ok(body.direct.id)
    }

    pub(crate) async fn people(&self) -> Result<Vec<UserDto>, ApiError> {
        let body: ListPeopleResponse = self.get_json("/v1/people").await?;
        Ok(body.people)
    }

    pub(crate) async fn search(
        &self,
        query: &str,
        scope: SearchScope,
        before: Option<MessageId>,
    ) -> Result<SearchResponse, ApiError> {
        let mut url = join(&self.base, "/v1/search");
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("q", query);
            if let Some(w) = scope.workspace {
                q.append_pair("workspace", &w.to_string());
            }
            if let Some(c) = scope.channel {
                q.append_pair("channel", &c.to_string());
            }
            if let Some(a) = scope.author {
                q.append_pair("author", &a.to_string());
            }
            if let Some(b) = before {
                q.append_pair("before", &b.to_string());
            }
        }
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        let resp = check(resp).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn history(
        &self,
        channel: ChannelId,
        page: Page,
    ) -> Result<HistoryResponse, ApiError> {
        let url = paged(
            join(&self.base, &format!("/v1/channels/{channel}/messages")),
            page,
        );
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// A page of the thread under `root`, by thread seq.
    pub(crate) async fn thread_page(
        &self,
        channel: ChannelId,
        root: MessageId,
        page: Page,
    ) -> Result<ThreadPageResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/threads/{root}/messages");
        let url = paged(join(&self.base, &path), page);
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// Post a message: posted, or held for a moderator by the word filter (`202`,
    /// beta slice 5b).
    pub(crate) async fn send_message(
        &self,
        channel: ChannelId,
        req: &PostMessageRequest,
    ) -> Result<Sent, ApiError> {
        let path = format!("/v1/channels/{channel}/messages");
        let resp = self.send_json(Method::POST, &path, req).await?;
        if resp.status() == reqwest::StatusCode::ACCEPTED {
            return Ok(Sent::Held);
        }
        resp.json()
            .await
            .map(|m| Sent::Message(Box::new(m)))
            .map_err(transport)
    }

    /// [`Self::send_message`] for what is sent at once (a GIF, a poll), which the
    /// filter never holds, only blocks: a hold reads as a refusal.
    pub(crate) async fn post_message(
        &self,
        channel: ChannelId,
        req: &PostMessageRequest,
    ) -> Result<MessageDto, ApiError> {
        match self.send_message(channel, req).await? {
            Sent::Message(message) => Ok(*message),
            Sent::Held => Err(ApiError::Status {
                status: 400,
                code: ErrorCode::Filtered,
                message: "Your message is waiting for a moderator".into(),
                retry_after_s: None,
                limit: None,
                user_id: None,
            }),
        }
    }

    /// A new post in a forum (`forum.v1`).
    pub(crate) async fn create_post(
        &self,
        channel: ChannelId,
        req: &yapp_protocol::forum::CreatePostRequest,
    ) -> Result<MessageDto, ApiError> {
        let path = format!("/v1/channels/{channel}/posts");
        let resp = self.send_json(Method::POST, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    /// A page of a forum's posts, by `sort`, from `before` (the last page's cursor).
    pub(crate) async fn forum_page(
        &self,
        channel: ChannelId,
        sort: yapp_protocol::forum::ForumSort,
        before: Option<&str>,
    ) -> Result<yapp_protocol::forum::ForumPageResponse, ApiError> {
        use yapp_protocol::forum::ForumSort;
        let mut url = join(&self.base, &format!("/v1/channels/{channel}/posts"));
        {
            let mut q = url.query_pairs_mut();
            q.append_pair(
                "sort",
                match sort {
                    ForumSort::Activity => "activity",
                    ForumSort::New => "new",
                },
            );
            if let Some(before) = before {
                q.append_pair("before", before);
            }
        }
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn account(&self) -> Result<AccountDto, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, "/v1/account"))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn create_invite(
        &self,
        req: &CreateInviteRequest,
    ) -> Result<CreateInviteResponse, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/invites"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn invites(&self) -> Result<Vec<InviteDto>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, "/v1/invites"))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        let body: ListInvitesResponse = check(resp).await?.json().await.map_err(transport)?;
        Ok(body.invites)
    }

    pub(crate) async fn revoke_invite(&self, id: InviteId) -> Result<(), ApiError> {
        self.send(Method::DELETE, &format!("/v1/invites/{id}"))
            .await
    }

    /// A request with no body whose answer has none either.
    /// What's on the live sheet `at` after line `has`, a run and a number; and this device
    /// looks at it from now on.
    pub(crate) async fn live_lines(
        &self,
        at: &crate::live_lines::LinesPlace,
        has: Option<(u64, u64)>,
    ) -> Result<yapp_protocol::live_lines::LinesAnswer, ApiError> {
        let has = has.map_or_else(Vec::new, |(run, after)| {
            vec![("run", run.to_string()), ("after", after.to_string())]
        });
        self.get_json_query(&lines_path(at)?, &has).await
    }

    pub(crate) async fn leave_lines(
        &self,
        at: &crate::live_lines::LinesPlace,
    ) -> Result<(), ApiError> {
        self.send(Method::DELETE, &lines_path(at)?).await
    }

    pub(crate) async fn open_lines(
        &self,
        at: &crate::live_lines::LinesPlace,
        everyone: bool,
    ) -> Result<yapp_protocol::panels::PanelDto, ApiError> {
        let req = yapp_protocol::live_lines::OpenLinesRequest { everyone };
        self.ask_json(Method::PUT, &lines_path(at)?, &req).await
    }

    pub(crate) async fn send(&self, method: Method, path: &str) -> Result<(), ApiError> {
        self.request(method, path).await.map(drop)
    }

    /// [`Api::send`], with the answer.
    pub(crate) async fn request(&self, method: Method, path: &str) -> Result<Response, ApiError> {
        let resp = self
            .http
            .change(method, join(&self.base, path))?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await
    }

    /// Authenticated GET of `path`, decoding the JSON reply.
    pub(crate) async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        self.get_json_query(path, &[]).await
    }

    /// [`Api::get_json`] with `query`'s pairs after `path` (escaped: a `?` in `path`
    /// itself would be taken as part of the path).
    pub(crate) async fn get_json_query<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, ApiError> {
        let mut url = join(&self.base, path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// [`Api::send`] with `query`'s pairs after `path` ([`Api::get_json_query`]).
    pub(crate) async fn send_query(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<(), ApiError> {
        let mut url = join(&self.base, path);
        url.query_pairs_mut().extend_pairs(query);
        let sent = self.http.change(method, url)?;
        let resp = sent.bearer_auth(self.token.expose()).send().await;
        check(resp.map_err(transport)?).await.map(drop)
    }

    /// Authenticated POST of JSON already encoded, sent byte for byte; no answer body.
    pub(crate) async fn post_json_bytes(&self, path: &str, body: Vec<u8>) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, path))?
            .bearer_auth(self.token.expose())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await.map(drop)
    }

    /// [`Self::send_json`], decoding the JSON reply.
    pub(crate) async fn ask_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, ApiError> {
        let resp = self.send_json(method, path, body).await?;
        resp.json().await.map_err(transport)
    }

    /// Authenticated request with a JSON body.
    pub(crate) async fn send_json(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
    ) -> Result<Response, ApiError> {
        let resp = self
            .http
            .change(method, join(&self.base, path))?
            .bearer_auth(self.token.expose())
            .json(body)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await
    }

    pub(crate) async fn ban(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        reason: &str,
    ) -> Result<(), ApiError> {
        let req = BanRequest {
            reason: reason.into(),
        };
        let path = format!("/v1/workspaces/{workspace}/bans/{user}");
        self.send_json(Method::PUT, &path, &req).await?;
        Ok(())
    }

    pub(crate) async fn unban(&self, workspace: WorkspaceId, user: UserId) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/bans/{user}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn bans(&self, workspace: WorkspaceId) -> Result<Vec<BanDto>, ApiError> {
        let r: ListBansResponse = self
            .get_json(&format!("/v1/workspaces/{workspace}/bans"))
            .await?;
        Ok(r.bans)
    }

    /// `kinds`: only these actions (`moderation.v1` servers), or every one if empty.
    pub(crate) async fn audit_log(
        &self,
        workspace: WorkspaceId,
        before: Option<i64>,
        kinds: &[AuditAction],
    ) -> Result<AuditLogResponse, ApiError> {
        let mut query = Vec::new();
        if let Some(b) = before {
            query.push(("before", b.to_string()));
        }
        let names: Vec<String> = kinds.iter().filter_map(wire_name).collect();
        if !names.is_empty() {
            query.push(("action", names.join(",")));
        }
        self.get_json_query(&format!("/v1/workspaces/{workspace}/audit"), &query)
            .await
    }

    pub(crate) async fn set_block(&self, user: UserId, on: bool) -> Result<(), ApiError> {
        let method = if on { Method::PUT } else { Method::DELETE };
        self.send(method, &format!("/v1/account/blocks/{user}"))
            .await
    }

    pub(crate) async fn blocks(&self) -> Result<Vec<UserDto>, ApiError> {
        let r: ListBlocksResponse = self.get_json("/v1/account/blocks").await?;
        Ok(r.users)
    }

    pub(crate) async fn react(
        &self,
        channel: ChannelId,
        message: MessageId,
        emoji: &ReactionEmoji,
        on: bool,
    ) -> Result<ReactionsResponse, ApiError> {
        // Every byte percent-encoded: an emoji is several, none of them path-safe.
        let encoded: String = emoji
            .as_str()
            .bytes()
            .map(|b| format!("%{b:02X}"))
            .collect();
        let path = format!("/v1/channels/{channel}/messages/{message}/reactions/{encoded}");
        let method = if on { Method::PUT } else { Method::DELETE };
        let resp = self
            .http
            .change(method, join(&self.base, &path))?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// Join `channel`'s voice room; returns everyone in it.
    pub(crate) async fn join_voice(
        &self,
        channel: ChannelId,
        req: &JoinVoiceRequest,
    ) -> Result<JoinVoiceResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/voice");
        let resp = self.send_json(Method::PUT, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    /// Take back the seat in `channel`'s room that the server forgot as it restarted.
    pub(crate) async fn reclaim_voice(
        &self,
        channel: ChannelId,
        req: &ReclaimVoiceRequest,
    ) -> Result<JoinVoiceResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/voice/reclaim");
        let resp = self.send_json(reqwest::Method::PUT, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    /// A fresh pass into the media room of this device's voice seat.
    /// A page from `GET /v1/gifs/{what}`; `None` if the server has no GIF search.
    pub(crate) async fn gifs(
        &self,
        what: &str,
        query: Option<&str>,
        page: u32,
    ) -> Result<Option<GifPageDto>, ApiError> {
        let mut url = join(&self.base, &format!("/v1/gifs/{what}"));
        {
            let mut q = url.query_pairs_mut();
            if let Some(query) = query {
                q.append_pair("q", query);
            }
            q.append_pair("page", &page.to_string());
        }
        let resp = self
            .http
            .get(url)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        check(resp).await?.json().await.map(Some).map_err(transport)
    }

    pub(crate) async fn voice_media_token(&self) -> Result<MediaGrantDto, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/voice/media-token"))?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn update_voice(&self, req: &UpdateVoiceRequest) -> Result<(), ApiError> {
        self.send_json(Method::PATCH, "/v1/voice", req)
            .await
            .map(drop)
    }

    pub(crate) async fn leave_voice(&self) -> Result<(), ApiError> {
        self.send(Method::DELETE, "/v1/voice").await
    }

    pub(crate) async fn start_share(&self, req: &StartShareRequest) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/share", req)
            .await
            .map(drop)
    }

    /// [`Api::start_share`], for the one in `slot` that is on in the call already.
    pub(crate) async fn share_is_on(
        &self,
        slot: ShareSlot,
        req: &StartShareRequest,
    ) -> Result<(), ApiError> {
        let on = self.http.say_on(join(&self.base, share_path(slot)));
        self.said(on.json(req)).await
    }

    /// [`Api::start_camera`], for one that is on in the call already.
    pub(crate) async fn camera_is_on(&self) -> Result<(), ApiError> {
        let on = self.http.say_on(join(&self.base, "/v1/voice/camera"));
        self.said(on).await
    }

    async fn said(&self, req: RequestBuilder) -> Result<(), ApiError> {
        let resp = req.bearer_auth(self.token.expose()).send().await;
        check(resp.map_err(transport)?).await.map(drop)
    }

    /// Your round trip in your call, from the device holding the seat.
    pub(crate) async fn voice_ping(
        &self,
        req: &yapp_protocol::ping::VoicePingRequest,
    ) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/ping", req)
            .await
            .map(drop)
    }

    pub(crate) async fn stop_share(&self, slot: ShareSlot) -> Result<(), ApiError> {
        self.send(Method::DELETE, share_path(slot)).await
    }

    /// You speak to the bot `to` in the call this device holds (`voice.ask.v1`).
    pub(crate) async fn ask_aloud(&self, to: UserId) -> Result<(), ApiError> {
        let req = yapp_protocol::ask::AskRequest { to };
        self.send_json(Method::PUT, "/v1/voice/ask", &req)
            .await
            .map(drop)
    }

    /// You don't any more. Fine if you didn't.
    pub(crate) async fn end_asking(&self) -> Result<(), ApiError> {
        self.send(Method::DELETE, "/v1/voice/ask").await
    }

    /// From now on you talk aside to `to` in the call this device holds (`voice.aside.v1`).
    pub(crate) async fn choose_aside(&self, to: Vec<UserId>) -> Result<(), ApiError> {
        let req = AsideRequest { to };
        self.send_json(Method::PUT, "/v1/voice/aside", &req)
            .await
            .map(drop)
    }

    pub(crate) async fn end_aside(&self) -> Result<(), ApiError> {
        self.send(Method::DELETE, "/v1/voice/aside").await
    }

    /// You began or stopped talking to them.
    pub(crate) async fn talk_aside(&self, on: bool) -> Result<(), ApiError> {
        let req = AsideTalkingRequest { on };
        self.send_json(Method::PUT, "/v1/voice/aside/talking", &req)
            .await
            .map(drop)
    }

    pub(crate) async fn aside_settings(&self) -> Result<AsideSettingsDto, ApiError> {
        self.get_json("/v1/account/aside-settings").await
    }

    pub(crate) async fn set_aside_settings(&self, reachable: bool) -> Result<(), ApiError> {
        let req = UpdateAsideSettingsRequest { reachable };
        self.send_json(Method::PUT, "/v1/account/aside-settings", &req)
            .await
            .map(drop)
    }

    /// You share a terminal in the call this device holds (`terminal.v1`).
    pub(crate) async fn share_terminal(
        &self,
    ) -> Result<yapp_protocol::terminal::TerminalShareDto, ApiError> {
        let resp = self.request(Method::PUT, "/v1/voice/terminal").await?;
        resp.json().await.map_err(transport)
    }

    /// You go on with your share `id`, on a new connection to the call. Never begins one.
    pub(crate) async fn go_on_with_terminal(
        &self,
        id: yapp_domain::TerminalId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/voice/terminal/shares/{id}");
        self.send(Method::PUT, &path).await
    }

    pub(crate) async fn stop_terminal(&self) -> Result<(), ApiError> {
        self.send(Method::DELETE, "/v1/voice/terminal").await
    }

    /// You watch the terminal that `req` names, or need a fresh screen of it
    /// (`terminal.watching.v1`).
    pub(crate) async fn watch_terminal(&self, req: &WatchTerminalRequest) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/terminal/watching", req)
            .await
            .map(drop)
    }

    pub(crate) async fn unwatch_terminal(
        &self,
        req: &WatchTerminalRequest,
    ) -> Result<(), ApiError> {
        self.send_json(Method::DELETE, "/v1/voice/terminal/watching", req)
            .await
            .map(drop)
    }

    /// [`Api::watch_terminal`] on a server from before `terminal.watching.v1`.
    pub(crate) async fn watch_terminal_by_address(&self, user: UserId) -> Result<(), ApiError> {
        let path = format!("/v1/voice/terminal/{user}/watch");
        self.send(Method::PUT, &path).await
    }

    pub(crate) async fn unwatch_terminal_by_address(&self, user: UserId) -> Result<(), ApiError> {
        let path = format!("/v1/voice/terminal/{user}/watch");
        self.send(Method::DELETE, &path).await
    }

    /// You watch the screen that `req` names (`voice.company.v1`).
    pub(crate) async fn watch_share(&self, req: &WatchRequest) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/watching", req)
            .await
            .map(drop)
    }

    pub(crate) async fn unwatch_share(&self, req: &WatchRequest) -> Result<(), ApiError> {
        self.send_json(Method::DELETE, "/v1/voice/watching", req)
            .await
            .map(drop)
    }

    /// You share the sound of a program without a picture (`voice.listen.v1`).
    pub(crate) async fn share_only_sound(&self, req: &OnlySoundRequest) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/only-sound", req)
            .await
            .map(drop)
    }

    /// [`Api::share_only_sound`], for one that is on in the call already.
    pub(crate) async fn only_sound_is_on(&self, req: &OnlySoundRequest) -> Result<(), ApiError> {
        let on = self.http.say_on(join(&self.base, "/v1/voice/only-sound"));
        self.said(on.json(req)).await
    }

    pub(crate) async fn stop_only_sound(&self, channel_id: ChannelId) -> Result<(), ApiError> {
        let req = StopRequest { channel_id };
        self.send_json(Method::DELETE, "/v1/voice/only-sound", &req)
            .await
            .map(drop)
    }

    /// You listen to the sound that `req` names, and to no other (`voice.listen.v1`).
    pub(crate) async fn listen(&self, req: &ListenRequest) -> Result<(), ApiError> {
        self.send_json(Method::PUT, "/v1/voice/listening", req)
            .await
            .map(drop)
    }

    pub(crate) async fn stop_listening(&self, channel_id: ChannelId) -> Result<(), ApiError> {
        let req = StopRequest { channel_id };
        self.send_json(Method::DELETE, "/v1/voice/listening", &req)
            .await
            .map(drop)
    }

    /// Your camera is on, in the call this device holds (`camera.v1`).
    pub(crate) async fn start_camera(&self) -> Result<(), ApiError> {
        self.send(Method::PUT, "/v1/voice/camera").await
    }

    pub(crate) async fn stop_camera(&self) -> Result<(), ApiError> {
        self.send(Method::DELETE, "/v1/voice/camera").await
    }

    /// Stop the conversation's call ringing you, on all your devices.
    pub(crate) async fn decline_call(&self, channel: ChannelId) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/call/decline");
        self.send(Method::POST, &path).await
    }

    /// Ring `user` again in the conversation's call that you're in.
    pub(crate) async fn ring_again(
        &self,
        channel: ChannelId,
        user: UserId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/call/ring/{user}");
        self.send(Method::POST, &path).await
    }

    pub(crate) async fn rate_limit_hits(&self) -> Result<Vec<RateLimitHitDto>, ApiError> {
        let r: RateLimitHitsResponse = self.get_json("/v1/admin/rate-limits").await?;
        Ok(r.hits)
    }

    pub(crate) async fn create_workspace(&self, name: &str) -> Result<WorkspaceDto, ApiError> {
        let req = CreateWorkspaceRequest {
            name: name.into(),
            template: None,
            look: None,
        };
        let resp = self.send_json(Method::POST, "/v1/workspaces", &req).await?;
        let body: CreateWorkspaceResponse = resp.json().await.map_err(transport)?;
        Ok(body.workspace)
    }

    pub(crate) async fn create_channel(
        &self,
        workspace: WorkspaceId,
        name: &str,
        kind: ChannelKind,
        medium: ChannelMedium,
    ) -> Result<ChannelId, ApiError> {
        let req = CreateChannelRequest {
            name: name.into(),
            kind,
            medium,
        };
        let path = format!("/v1/workspaces/{workspace}/channels");
        let resp = self.send_json(Method::POST, &path, &req).await?;
        let body: CreateChannelResponse = resp.json().await.map_err(transport)?;
        Ok(body.channel.id)
    }

    pub(crate) async fn members(&self, workspace: WorkspaceId) -> Result<Vec<MemberDto>, ApiError> {
        let body: ListMembersResponse = self
            .get_json(&format!("/v1/workspaces/{workspace}/members"))
            .await?;
        Ok(body.members)
    }

    /// Those of `people` who are members of `workspace`: few enough for one request
    /// ([`yapp_protocol::http::MAX_MEMBERS_NAMED`]). An older server answers with everyone.
    pub(crate) async fn members_among(
        &self,
        workspace: WorkspaceId,
        people: &[UserId],
    ) -> Result<Vec<MemberDto>, ApiError> {
        let ids: Vec<String> = people.iter().map(UserId::to_string).collect();
        let path = format!("/v1/workspaces/{workspace}/members");
        let body: ListMembersResponse =
            self.get_json_query(&path, &[("of", ids.join(","))]).await?;
        Ok(body.members)
    }

    pub(crate) async fn set_role(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        role: Role,
    ) -> Result<RolesWentResponse, ApiError> {
        let path = format!("/v1/workspaces/{workspace}/members/{user}/role");
        let answer = self
            .send_json(Method::PUT, &path, &SetRoleRequest { role })
            .await?;
        roles_that_went(answer).await
    }

    /// Give `user` the custom role `role` (`held`), or take it: what else that did.
    pub(crate) async fn set_role_held(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        role: RoleId,
        held: bool,
    ) -> Result<RolesWentResponse, ApiError> {
        let path = format!("/v1/workspaces/{workspace}/members/{user}/roles/{role}");
        let method = match held {
            true => Method::PUT,
            false => Method::DELETE,
        };
        roles_that_went(self.request(method, &path).await?).await
    }

    pub(crate) async fn remove_member(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/members/{user}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn commands(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<yapp_protocol::interactions::CommandDto>, ApiError> {
        let body: yapp_protocol::interactions::CommandsResponse = self
            .get_json(&format!("/v1/channels/{channel}/commands"))
            .await?;
        Ok(body.commands)
    }

    pub(crate) async fn widgets(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<yapp_protocol::widgets::WidgetDto>, ApiError> {
        let body: yapp_protocol::widgets::WidgetsResponse = self
            .get_json(&format!("/v1/channels/{channel}/widgets"))
            .await?;
        Ok(body.widgets)
    }

    pub(crate) async fn panels(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<yapp_protocol::panels::PanelDto>, ApiError> {
        let body: yapp_protocol::panels::PanelsResponse = self
            .get_json(&format!("/v1/channels/{channel}/panels"))
            .await?;
        Ok(body.panels)
    }

    pub(crate) async fn panel(
        &self,
        channel: ChannelId,
        key: &crate::panels::PanelKey,
        rev: Option<u64>,
    ) -> Result<yapp_protocol::panels::PanelAnswer, ApiError> {
        let (installation, panel) = (key.installation, &key.panel);
        let path = format!("/v1/channels/{channel}/panels/{installation}/{panel}");
        let rev: Vec<_> = rev
            .map(|rev| ("rev", rev.to_string()))
            .into_iter()
            .collect();
        self.get_json_query(&path, &rev).await
    }

    pub(crate) async fn available_panels(
        &self,
        channel: ChannelId,
    ) -> Result<yapp_protocol::panels::AvailablePanelsResponse, ApiError> {
        self.get_json(&format!("/v1/channels/{channel}/panels/available"))
            .await
    }

    pub(crate) async fn add_panel(
        &self,
        channel: ChannelId,
        req: &yapp_protocol::panels::AddPanelRequest,
    ) -> Result<yapp_protocol::panels::PanelDto, ApiError> {
        let path = format!("/v1/channels/{channel}/panels");
        self.ask_json(Method::POST, &path, req).await
    }

    pub(crate) async fn change_panel(
        &self,
        channel: ChannelId,
        key: &crate::panels::PanelKey,
        req: &yapp_protocol::panels::ChangePanelRequest,
    ) -> Result<yapp_protocol::panels::PanelDto, ApiError> {
        let (installation, panel) = (key.installation, &key.panel);
        let path = format!("/v1/channels/{channel}/panels/{installation}/{panel}");
        self.ask_json(Method::PATCH, &path, req).await
    }

    pub(crate) async fn remove_panel(
        &self,
        channel: ChannelId,
        key: &crate::panels::PanelKey,
    ) -> Result<(), ApiError> {
        let (installation, panel) = (key.installation, &key.panel);
        let path = format!("/v1/channels/{channel}/panels/{installation}/{panel}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn interact(
        &self,
        channel: ChannelId,
        req: &yapp_protocol::interactions::InteractRequest,
    ) -> Result<yapp_protocol::interactions::InteractResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/interactions");
        self.send_json(Method::POST, &path, req)
            .await?
            .json()
            .await
            .map_err(transport)
    }

    pub(crate) async fn interaction_outcome(
        &self,
        channel: ChannelId,
        id: yapp_domain::InteractionId,
    ) -> Result<yapp_protocol::interactions::InteractionOutcome, ApiError> {
        self.get_json(&format!("/v1/channels/{channel}/interactions/{id}"))
            .await
    }

    pub(crate) async fn channel_members(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<UserDto>, ApiError> {
        let body: ListChannelMembersResponse = self
            .get_json(&format!("/v1/channels/{channel}/members"))
            .await?;
        Ok(body.members)
    }

    pub(crate) async fn set_channel_member(
        &self,
        channel: ChannelId,
        user: UserId,
        member: bool,
    ) -> Result<(), ApiError> {
        let method = if member { Method::PUT } else { Method::DELETE };
        self.send(method, &format!("/v1/channels/{channel}/members/{user}"))
            .await
    }

    pub(crate) async fn create_workspace_invite(
        &self,
        workspace: WorkspaceId,
        req: &CreateWorkspaceInviteRequest,
    ) -> Result<CreateInviteResponse, ApiError> {
        let path = format!("/v1/workspaces/{workspace}/invites");
        let resp = self.send_json(Method::POST, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn workspace_invites(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<InviteDto>, ApiError> {
        let body: ListInvitesResponse = self
            .get_json(&format!("/v1/workspaces/{workspace}/invites"))
            .await?;
        Ok(body.invites)
    }

    pub(crate) async fn revoke_workspace_invite(
        &self,
        workspace: WorkspaceId,
        id: InviteId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/invites/{id}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn join_workspace(
        &self,
        code: &str,
    ) -> Result<JoinWorkspaceResponse, ApiError> {
        let req = JoinWorkspaceRequest { code: code.into() };
        let resp = self
            .send_json(Method::POST, "/v1/invites/join", &req)
            .await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn upload_attachment(
        &self,
        channel: ChannelId,
        what: Upload<'_>,
        bytes: Bytes,
    ) -> Result<AttachmentDto, ApiError> {
        let query = match what {
            Upload::File(name) => vec![("name", name.to_owned())],
            // The server gives it this name anyway.
            Upload::Voice(waveform) => vec![
                ("name", voice_messages::FILE_NAME.to_owned()),
                ("voice", waveform.to_string()),
            ],
        };
        let resp = self
            .http
            .change(
                Method::POST,
                join(&self.base, &format!("/v1/channels/{channel}/attachments")),
            )?
            .query(&query)
            .bearer_auth(self.token.expose())
            .timeout(TRANSFER_TIMEOUT)
            .body(bytes)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// File `id`, or `None` if it's longer than `at_most` bytes.
    pub(crate) async fn download_attachment(
        &self,
        id: AttachmentId,
        at_most: Option<u64>,
    ) -> Result<Option<Vec<u8>>, ApiError> {
        self.download(&format!("/v1/attachments/{id}"), at_most)
            .await
    }

    /// What's at `path`, or `None` if it's longer than `at_most` bytes: no more than that
    /// is taken, whatever the server says or sends.
    async fn download(
        &self,
        path: &str,
        at_most: Option<u64>,
    ) -> Result<Option<Vec<u8>>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, path))
            .bearer_auth(self.token.expose())
            .timeout(TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        read(check(resp).await?, at_most).await
    }

    pub(crate) async fn save_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
    ) -> Result<(), ApiError> {
        let method = if on { Method::PUT } else { Method::DELETE };
        self.send(
            method,
            &format!("/v1/channels/{channel}/messages/{message}/saved"),
        )
        .await
    }

    pub(crate) async fn set_muted(&self, channel: ChannelId, on: bool) -> Result<(), ApiError> {
        let method = if on { Method::PUT } else { Method::DELETE };
        self.send(method, &format!("/v1/channels/{channel}/mute"))
            .await
    }

    /// Mute `channel` for `seconds` (`mute.timed.v1`).
    pub(crate) async fn mute_for(&self, channel: ChannelId, seconds: u32) -> Result<(), ApiError> {
        let body = yapp_protocol::http::MuteRequest {
            for_seconds: Some(seconds),
        };
        let path = format!("/v1/channels/{channel}/mute");
        self.send_json(Method::PUT, &path, &body).await?;
        Ok(())
    }

    pub(crate) async fn rename_channel(
        &self,
        channel: ChannelId,
        name: &str,
    ) -> Result<(), ApiError> {
        let body = yapp_protocol::http::RenameChannelRequest {
            name: name.to_owned(),
        };
        let path = format!("/v1/channels/{channel}/name");
        self.send_json(Method::PUT, &path, &body).await?;
        Ok(())
    }

    pub(crate) async fn set_topic(&self, channel: ChannelId, topic: &str) -> Result<(), ApiError> {
        let body = yapp_protocol::http::SetTopicRequest {
            topic: topic.to_owned(),
        };
        let path = format!("/v1/channels/{channel}/topic");
        self.send_json(Method::PUT, &path, &body).await?;
        Ok(())
    }

    pub(crate) async fn pin_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
    ) -> Result<(), ApiError> {
        let method = if on { Method::PUT } else { Method::DELETE };
        self.send(
            method,
            &format!("/v1/channels/{channel}/messages/{message}/pin"),
        )
        .await
    }

    pub(crate) async fn pins(&self, channel: ChannelId) -> Result<Vec<MessageDto>, ApiError> {
        let path = format!("/v1/channels/{channel}/pins");
        let r: yapp_protocol::http::PinsResponse = self.get_json(&path).await?;
        Ok(r.messages)
    }

    pub(crate) async fn files_and_links(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<MessageDto>, ApiError> {
        let path = format!("/v1/channels/{channel}/files-and-links");
        let r: yapp_protocol::http::FilesAndLinksResponse = self.get_json(&path).await?;
        Ok(r.messages)
    }

    pub(crate) async fn saved(&self) -> Result<Vec<MessageDto>, ApiError> {
        let r: yapp_protocol::http::SavedResponse = self.get_json("/v1/account/saved").await?;
        Ok(r.messages)
    }

    pub(crate) async fn typing(&self, channel: ChannelId) -> Result<(), ApiError> {
        self.send(Method::POST, &format!("/v1/channels/{channel}/typing"))
            .await
    }

    /// Follow (`on`) or unfollow the thread under `root`.
    pub(crate) async fn follow_thread(
        &self,
        channel: ChannelId,
        root: MessageId,
        on: bool,
    ) -> Result<(), ApiError> {
        let method = if on { Method::PUT } else { Method::DELETE };
        self.send(
            method,
            &format!("/v1/channels/{channel}/threads/{root}/follow"),
        )
        .await
    }

    pub(crate) async fn mark_thread_read(
        &self,
        channel: ChannelId,
        root: MessageId,
        seq: Seq,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/threads/{root}/read");
        self.send_json(Method::PUT, &path, &MarkReadRequest { seq })
            .await
            .map(drop)
    }

    pub(crate) async fn followed_threads(
        &self,
    ) -> Result<Vec<yapp_protocol::http::FollowedThreadDto>, ApiError> {
        let r: yapp_protocol::http::FollowedThreadsResponse =
            self.get_json("/v1/account/threads").await?;
        Ok(r.threads)
    }

    pub(crate) async fn mark_read(&self, channel: ChannelId, seq: Seq) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/read");
        self.send_json(Method::PUT, &path, &MarkReadRequest { seq })
            .await
            .map(drop)
    }

    pub(crate) async fn mark_unread(&self, channel: ChannelId, from: Seq) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/unread");
        let body = yapp_protocol::http::MarkUnreadRequest { from };
        self.send_json(Method::PUT, &path, &body).await.map(drop)
    }

    pub(crate) async fn edit_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        body: &str,
        remove_attachments: &[AttachmentId],
        gif: GifChange,
    ) -> Result<MessageDto, ApiError> {
        let req = EditMessageRequest {
            body: body.into(),
            remove_attachments: remove_attachments.to_vec(),
            gif,
        };
        let path = format!("/v1/channels/{channel}/messages/{message}");
        let resp = self.send_json(Method::PATCH, &path, &req).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn delete_message(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<MessageDto, ApiError> {
        let resp = self
            .http
            .change(
                Method::DELETE,
                join(
                    &self.base,
                    &format!("/v1/channels/{channel}/messages/{message}"),
                ),
            )?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) fn base(&self) -> &Url {
        &self.base
    }

    pub(crate) async fn sessions(&self) -> Result<Vec<SessionDto>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, "/v1/sessions"))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        let body: ListSessionsResponse = check(resp).await?.json().await.map_err(transport)?;
        Ok(body.sessions)
    }

    pub(crate) async fn revoke_session(&self, id: SessionId) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(
                Method::DELETE,
                join(&self.base, &format!("/v1/sessions/{id}")),
            )?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await.map(drop)
    }

    pub(crate) async fn new_recovery_codes(
        &self,
        password: &str,
    ) -> Result<RecoveryCodesResponse, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/account/recovery-codes"))?
            .bearer_auth(self.token.expose())
            .json(&NewRecoveryCodesRequest {
                password: password.to_owned(),
            })
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn confirm_recovery_codes(
        &self,
        batch: RecoveryBatchId,
    ) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(
                Method::POST,
                join(&self.base, "/v1/account/recovery-codes/confirm"),
            )?
            .bearer_auth(self.token.expose())
            .json(&ConfirmRecoveryCodesRequest { batch })
            .send()
            .await
            .map_err(transport)?;
        check(resp).await.map(drop)
    }

    pub(crate) async fn delete_account(
        &self,
        req: &yapp_protocol::account::DeleteAccountRequest,
    ) -> Result<yapp_protocol::account::DeleteAccountResponse, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/account/delete"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn request_export(
        &self,
        req: &yapp_protocol::account::ExportRequest,
    ) -> Result<yapp_protocol::account::AccountExportResponse, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/account/export"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn export_state(
        &self,
    ) -> Result<yapp_protocol::account::AccountExportResponse, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, "/v1/account/export"))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// `GET /v1/account/two-factor`.
    pub(crate) async fn two_factor_status(
        &self,
    ) -> Result<yapp_protocol::two_factor::TwoFactorStatus, ApiError> {
        self.get_json("/v1/account/two-factor").await
    }

    /// `POST /v1/account/two-factor/setup`: a new secret, said once.
    pub(crate) async fn two_factor_setup(
        &self,
        req: &yapp_protocol::two_factor::TwoFactorSetupRequest,
    ) -> Result<yapp_protocol::two_factor::TwoFactorSetup, ApiError> {
        let path = "/v1/account/two-factor/setup";
        let resp = self.send_json(Method::POST, path, req).await?;
        resp.json().await.map_err(transport)
    }

    /// `POST /v1/account/two-factor/enable`; what it answers isn't needed.
    pub(crate) async fn two_factor_enable(
        &self,
        req: &yapp_protocol::two_factor::TwoFactorEnableRequest,
    ) -> Result<(), ApiError> {
        let path = "/v1/account/two-factor/enable";
        self.send_json(Method::POST, path, req).await.map(drop)
    }

    /// `POST /v1/account/two-factor/disable`; what it answers isn't needed.
    pub(crate) async fn two_factor_disable(
        &self,
        req: &yapp_protocol::two_factor::TwoFactorDisableRequest,
    ) -> Result<(), ApiError> {
        let path = "/v1/account/two-factor/disable";
        self.send_json(Method::POST, path, req).await.map(drop)
    }

    /// The export's zip, streamed into `out` as it comes (it can be large).
    pub(crate) async fn download_export(
        &self,
        out: &mut tokio::fs::File,
    ) -> Result<(), crate::error::ClientError> {
        use tokio::io::AsyncWriteExt as _;
        let resp = self
            .http
            .get(join(&self.base, "/v1/account/export/download"))
            .bearer_auth(self.token.expose())
            .timeout(EXPORT_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        let mut resp = check(resp).await?;
        while let Some(chunk) = resp.chunk().await.map_err(transport)? {
            out.write_all(&chunk).await?;
        }
        out.flush().await?;
        Ok(())
    }

    pub(crate) async fn change_password(
        &self,
        current: &str,
        new: &str,
        keep_passkeys: Vec<yapp_domain::PasskeyId>,
    ) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, "/v1/account/password"))?
            .bearer_auth(self.token.expose())
            .json(&ChangePasswordRequest {
                current_password: current.to_owned(),
                new_password: new.to_owned(),
                keep_passkeys,
            })
            .send()
            .await
            .map_err(transport)?;
        check(resp).await.map(drop)
    }

    pub(crate) async fn profile(&self, user: UserId) -> Result<ProfileDto, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, &format!("/v1/users/{user}/profile")))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn set_activity(&self, req: &SetActivityRequest) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(Method::PUT, join(&self.base, "/v1/account/activity"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?;
        Ok(())
    }

    pub(crate) async fn set_presence(&self, req: &SetPresenceRequest) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(Method::PUT, join(&self.base, "/v1/account/presence"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?;
        Ok(())
    }

    pub(crate) async fn update_profile(
        &self,
        req: &UpdateProfileRequest,
    ) -> Result<ProfileDto, ApiError> {
        let resp = self
            .http
            .change(Method::PATCH, join(&self.base, "/v1/account/profile"))?
            .bearer_auth(self.token.expose())
            .json(req)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// `kind` is `avatar` or `banner`; `bytes` of `None` removes it.
    pub(crate) async fn set_profile_image(
        &self,
        kind: &str,
        bytes: Option<Vec<u8>>,
    ) -> Result<ProfileDto, ApiError> {
        let url = join(&self.base, &format!("/v1/account/{kind}"));
        let req = match bytes {
            Some(bytes) => self
                .http
                .change(Method::PUT, url)?
                .body(bytes)
                .timeout(TRANSFER_TIMEOUT),
            None => self.http.change(Method::DELETE, url)?,
        };
        let resp = req
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// Send `picture` to `path`, which answers with what became of it.
    pub(crate) async fn send_picture<T: DeserializeOwned>(
        &self,
        path: &str,
        picture: Vec<u8>,
    ) -> Result<T, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, path))?
            .body(picture)
            .timeout(TRANSFER_TIMEOUT)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn custom_emoji(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<CustomEmojiDto>, ApiError> {
        let r: CustomEmojiListResponse = self
            .get_json(&format!("/v1/workspaces/{workspace}/emoji"))
            .await?;
        Ok(r.emoji)
    }

    pub(crate) async fn add_custom_emoji(
        &self,
        workspace: WorkspaceId,
        name: &CustomEmojiName,
        image: Vec<u8>,
    ) -> Result<CustomEmojiDto, ApiError> {
        let url = join(
            &self.base,
            &format!("/v1/workspaces/{workspace}/emoji/{name}"),
        );
        let resp = self
            .http
            .change(Method::PUT, url)?
            .body(image)
            .timeout(TRANSFER_TIMEOUT)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn remove_custom_emoji(
        &self,
        workspace: WorkspaceId,
        id: CustomEmojiId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/emoji/{id}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn custom_emoji_image(&self, id: CustomEmojiId) -> Result<Vec<u8>, ApiError> {
        self.get_bytes(&format!("/v1/custom-emoji/{id}")).await
    }

    pub(crate) async fn sounds(&self, workspace: WorkspaceId) -> Result<Vec<SoundDto>, ApiError> {
        let r: SoundListResponse = self
            .get_json(&format!("/v1/workspaces/{workspace}/sounds"))
            .await?;
        Ok(r.sounds)
    }

    /// Sound `id`'s file, or `None` if it's longer than `at_most` bytes.
    pub(crate) async fn sound_file(
        &self,
        id: SoundId,
        at_most: u64,
    ) -> Result<Option<Vec<u8>>, ApiError> {
        self.download(&format!("/v1/sounds/{id}"), Some(at_most))
            .await
    }

    pub(crate) async fn games(&self) -> Result<Vec<GameDto>, ApiError> {
        let r: GameListResponse = self.get_json("/v1/games").await?;
        Ok(r.games)
    }

    /// The apps whose games' programs know this account by a number.
    pub(crate) async fn known_to(&self) -> Result<Vec<KnownToDto>, ApiError> {
        let r: GamePlayersResponse = self.get_json("/v1/games/players").await?;
        Ok(r.known_to)
    }

    /// `game`'s package as it's sent, packed or not. `None` if that's longer than `at_most`
    /// bytes, or in a way we didn't ask for.
    pub(crate) async fn game_package(
        &self,
        game: &GameDto,
        at_most: u64,
    ) -> Result<Option<SentPackage>, ApiError> {
        let path = format!("/v1/games/{}/packages/{}", game.id, game.digest);
        self.download_sent(&path, at_most).await
    }

    async fn download_sent(
        &self,
        path: &str,
        at_most: u64,
    ) -> Result<Option<SentPackage>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, path))
            .bearer_auth(self.token.expose())
            .header(ACCEPT_ENCODING, "gzip")
            .timeout(TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        let resp = check(resp).await?;
        let Some(way) = Way::of(resp.headers()) else {
            return Ok(None);
        };
        let bytes = read(resp, Some(at_most)).await?;
        Ok(bytes.map(|bytes| SentPackage { way, bytes }))
    }

    /// Add `file` to `workspace`'s sounds, called and marked as `label` says.
    pub(crate) async fn add_sound(
        &self,
        workspace: WorkspaceId,
        label: &EditSoundRequest,
        file: Vec<u8>,
    ) -> Result<SoundDto, ApiError> {
        let mut url = join(&self.base, &format!("/v1/workspaces/{workspace}/sounds"));
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("name", label.name.as_str());
            if let Some(emoji) = &label.emoji {
                q.append_pair("emoji", emoji.as_str());
            }
        }
        let resp = self
            .http
            .change(Method::POST, url)?
            .body(file)
            .timeout(TRANSFER_TIMEOUT)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn edit_sound(
        &self,
        workspace: WorkspaceId,
        id: SoundId,
        label: &EditSoundRequest,
    ) -> Result<SoundDto, ApiError> {
        let path = format!("/v1/workspaces/{workspace}/sounds/{id}");
        let resp = self.send_json(Method::PATCH, &path, label).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn remove_sound(
        &self,
        workspace: WorkspaceId,
        id: SoundId,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/sounds/{id}");
        self.send(Method::DELETE, &path).await
    }

    pub(crate) async fn set_soundboard(
        &self,
        workspace: WorkspaceId,
        req: SetSoundboardRequest,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/workspaces/{workspace}/soundboard");
        self.send_json(Method::PUT, &path, &req).await.map(drop)
    }

    pub(crate) async fn throw_reaction(
        &self,
        req: &yapp_protocol::thrown::ThrowReactionRequest,
    ) -> Result<(), ApiError> {
        self.send_json(reqwest::Method::POST, "/v1/voice/reaction", req)
            .await
            .map(drop)
    }

    pub(crate) async fn play_sound(&self, req: &PlaySoundRequest) -> Result<(), ApiError> {
        self.send_json(reqwest::Method::POST, "/v1/voice/sound", req)
            .await
            .map(drop)
    }

    /// A sticker collection's stickers; `path` is the collection's.
    pub(crate) async fn stickers(&self, path: &str) -> Result<Vec<StickerDto>, ApiError> {
        let r: StickerListResponse = self.get_json(path).await?;
        Ok(r.stickers)
    }

    pub(crate) async fn add_sticker(
        &self,
        path: &str,
        name: &StickerName,
        image: Vec<u8>,
    ) -> Result<StickerDto, ApiError> {
        let resp = self
            .http
            .change(Method::POST, join(&self.base, path))?
            .query(&[("name", name.as_str())])
            .body(image)
            .timeout(TRANSFER_TIMEOUT)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn remove_sticker(&self, path: &str, id: StickerId) -> Result<(), ApiError> {
        self.send(Method::DELETE, &format!("{path}/{id}")).await
    }

    pub(crate) async fn sticker_image(&self, id: StickerId) -> Result<Vec<u8>, ApiError> {
        self.get_bytes(&format!("/v1/stickers/{id}")).await
    }

    /// The sticker as an unsent attachment of yours in `channel`.
    pub(crate) async fn attach_sticker(
        &self,
        channel: ChannelId,
        id: StickerId,
    ) -> Result<AttachmentDto, ApiError> {
        let resp = self
            .http
            .change(
                Method::POST,
                join(&self.base, &format!("/v1/channels/{channel}/stickers/{id}")),
            )?
            .timeout(TRANSFER_TIMEOUT)
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    pub(crate) async fn add_doc_picture(
        &self,
        doc: DocId,
        bytes: Vec<u8>,
    ) -> Result<DocPictureDto, ApiError> {
        let resp = self
            .http
            .change(
                Method::POST,
                join(&self.base, &format!("/v1/docs/{doc}/pictures")),
            )?
            .bearer_auth(self.token.expose())
            .timeout(TRANSFER_TIMEOUT)
            .body(bytes)
            .send()
            .await
            .map_err(transport)?;
        check(resp).await?.json().await.map_err(transport)
    }

    /// A file's bytes, such as an image.
    pub(crate) async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, path))
            .bearer_auth(self.token.expose())
            .timeout(TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        Ok(check(resp)
            .await?
            .bytes()
            .await
            .map_err(transport)?
            .to_vec())
    }

    pub(crate) async fn download_profile_image(
        &self,
        id: ProfileImageId,
    ) -> Result<Vec<u8>, ApiError> {
        let resp = self
            .http
            .get(join(&self.base, &format!("/v1/profile-images/{id}")))
            .bearer_auth(self.token.expose())
            .timeout(TRANSFER_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        Ok(check(resp)
            .await?
            .bytes()
            .await
            .map_err(transport)?
            .to_vec())
    }

    pub(crate) async fn logout(&self) -> Result<(), ApiError> {
        let resp = self
            .http
            .change(Method::DELETE, join(&self.base, "/v1/sessions/current"))?
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)?;
        match check(resp).await {
            Ok(_) => Ok(()),
            // Already invalid: the goal of logging out is met.
            Err(ApiError::Status { status, .. }) if status == StatusCode::UNAUTHORIZED.as_u16() => {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// The answer's bytes, or `None` if they are more than `at_most`: no more than that is taken.
async fn read(mut resp: Response, at_most: Option<u64>) -> Result<Option<Vec<u8>>, ApiError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(transport)? {
        let length = (bytes.len() + chunk.len()) as u64;
        if at_most.is_some_and(|most| length > most) {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// A bot may name a sheet anything that can be seen; it stays one step of the address.
    #[test]
    fn a_live_sheets_name_stays_one_step_of_the_address() {
        use crate::live_lines::LinesPlace;
        let base = Url::parse("https://yapp.example/").unwrap();
        let at = |sheet: &str| {
            let (channel, bot) = (ChannelId::new(), yapp_domain::InstallationId::new());
            LinesPlace::of(channel, bot, "server".into(), sheet.into())
        };
        for sheet in [
            "log", "a/b", "a/../..", "?run=1", "#x", "%2e%2e", "\\..\\", "ø 雪", "...",
        ] {
            let at = at(sheet);
            let url = join(&base, &lines_path(&at).unwrap());
            let steps: Vec<&str> = url.path_segments().unwrap().collect();
            assert_eq!((steps.len(), steps[6]), (8, "lines"), "{url}");
            let hex = |byte: &str| u8::from_str_radix(byte, 16).unwrap();
            let last: Vec<u8> = steps[7].split('%').skip(1).map(hex).collect();
            assert_eq!(last, sheet.as_bytes());
            assert_eq!((url.query(), url.fragment()), (None, None));
        }
        for sheet in ["", ".", ".."] {
            assert!(lines_path(&at(sheet)).unwrap_err().is_refusal());
        }
    }

    #[tokio::test]
    async fn a_failed_connection_says_why() {
        // Nothing listens on port 1 of the loopback address.
        let http = http_client(Duration::from_secs(5), "YAPP test", &[], &[])
            .unwrap()
            .client;
        let e = http.get("http://127.0.0.1:1/").send().await.unwrap_err();
        let ApiError::Transport(why) = transport(e) else {
            panic!("not a transport error")
        };
        assert!(why.contains("refused"), "{why}");
    }

    /// Answers each request with the number of its connection, those that ask for `/slow` once
    /// `slow` is said.
    async fn numbered(slow: Arc<tokio::sync::Notify>) -> Url {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut number = 0;
            loop {
                number += 1;
                let (mut connection, _) = listener.accept().await.unwrap();
                let slow = slow.clone();
                tokio::spawn(async move {
                    let mut asked = [0; 4096];
                    while let Ok(1..) = connection.read(&mut asked).await {
                        if asked.starts_with(b"POST /slow") {
                            slow.notified().await;
                        }
                        let answer =
                            format!("HTTP/1.1 200 OK\r\ncontent-length: 1\r\n\r\n{number}");
                        connection.write_all(answer.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        Url::parse(&url).unwrap()
    }

    /// What the app makes of a game's package that comes with these headers and this body, if it
    /// takes 10 bytes at most.
    async fn sent(headers: &'static str, body: &'static [u8]) -> Option<SentPackage> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                asked.push(connection.read_u8().await.unwrap());
            }
            let head = format!("HTTP/1.1 200 OK\r\nconnection: close\r\n{headers}\r\n");
            let _ = connection.write_all(head.as_bytes()).await;
            let _ = connection.write_all(body).await;
            String::from_utf8(asked).unwrap().to_lowercase()
        });
        let http = http_client(Duration::from_secs(5), "YAPP test", &[], &[]).unwrap();
        let api = Api::new(http, Url::parse(&url).unwrap(), Token::new("token".into()));
        let sent = api.download_sent("/package", 10).await.unwrap();
        let asked = server.await.unwrap();
        assert!(asked.contains("\r\naccept-encoding: gzip\r\n"), "{asked}");
        sent
    }

    #[tokio::test]
    async fn a_package_is_read_to_the_limit_and_only_in_a_way_we_asked_for() {
        let is = |way, bytes: &[u8]| {
            let bytes = bytes.to_vec();
            Some(SentPackage { way, bytes })
        };
        assert_eq!(
            sent("", b"0123456789").await,
            is(Way::AsItIs, b"0123456789")
        );
        let gzip = "content-encoding: gzip\r\n";
        assert_eq!(
            sent(gzip, b"0123456789").await,
            is(Way::Gzip, b"0123456789")
        );
        // No length is said, so only counting can tell.
        assert_eq!(sent("", b"0123456789x").await, None);
        assert_eq!(sent(gzip, b"0123456789x").await, None);
        for odd in [
            "content-encoding: br\r\n",
            "content-encoding: gzip, br\r\n",
            "content-encoding: gzip\r\ncontent-encoding: gzip\r\n",
        ] {
            assert_eq!(sent(odd, b"x").await, None, "{odd}");
        }
    }

    #[tokio::test]
    async fn once_the_way_was_lost_requests_go_anew_and_one_under_way_goes_on() {
        let slow = Arc::new(tokio::sync::Notify::new());
        let server = numbered(slow.clone()).await;
        let http = http_client(Duration::from_secs(5), "YAPP test", &[], &[]).unwrap();
        let api = Api::new(http, server.clone(), Token::new("token".into()));
        let get = async || {
            let answer = api.http.get(join(&server, "/")).send().await.unwrap();
            answer.text().await.unwrap()
        };
        assert_eq!([get().await, get().await], ["1", "1"], "kept for the next");

        let upload = api.http.change(Method::POST, join(&server, "/slow"));
        let upload = tokio::spawn(upload.unwrap().body("a file").send());
        tokio::time::sleep(Duration::from_millis(100)).await;
        api.way_was_lost();
        assert_eq!(
            [get().await, get().await],
            ["2", "2"],
            "a new one, and kept"
        );
        slow.notify_one();
        let answer = upload.await.unwrap().unwrap().text().await.unwrap();
        assert_eq!(answer, "1", "sent once, where it began");
    }
}
