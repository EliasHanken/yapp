//! The bot API (`/v1/bot/…`, ADR-0016 sections 3, 7 and 8): what a bot does with its
//! token. Each call needs its scope **and** the bot's ordinary read or post rule; a
//! refusal comes back as [`Error::Api`] with the server's code (`missing_scope`,
//! `rate_limited` with how long to wait, `not_found` for a channel it can't see).
//!
//! The token goes in one header of each request and nowhere else: not in a URL, not in
//! an error, not in a log line.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, RequestBuilder, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use url::Url;
use yapp_domain::{
    AgentStopId, ChannelId, ClientMessageId, DocId, InteractionId, MessageId, Seq, UserId,
};
use yapp_protocol::agent_doing::SayAgentDoingRequest;
use yapp_protocol::agent_offer::SayAgentOfferRequest;
use yapp_protocol::agent_stops::SayAgentStopRequest;
use yapp_protocol::agent_tabs::{EndTabRequest, JobHow, JobPage, MakeTabRequest};
use yapp_protocol::agents::{
    AgentDocDto, AgentDocResponse, AgentDocsResponse, AgentReadersDto, ChangeDocRequest,
    ChangedDocResponse, MakePageRequest,
};
use yapp_protocol::apps::BotSelfDto;
use yapp_protocol::bot::{
    BotEditRequest, BotHistoryResponse, BotMemberDto, BotMembersResponse, BotMessageDto,
    BotPostRequest, BotReadersRequest, BotReadersResponse,
};
use yapp_protocol::bot_storage::{PutStorageRequest, StoredValueDto, is_storage_key};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::http::{ErrorBody, ErrorCode};
use yapp_protocol::interactions::{BotAnswerRequest, BotAnswerResponse};
use yapp_protocol::live_lines::SendLinesRequest;
use yapp_protocol::panels::{BotPanelDto, BotPanelsResponse, ClearPanelResponse, SetPanelResponse};
use yapp_protocol::version::FEATURES_HEADER;
use yapp_protocol::widgets::{SetWidgetRequest, WidgetDto, WidgetNode};

use crate::error::{Error, Result};
use crate::message::Message;
use crate::panel::PanelPage;
use crate::secret::{BotToken, TOKEN_ENV};

/// The environment variable naming the server, and its default: a server on this
/// machine.
pub const SERVER_ENV: &str = "YAPP_SERVER";
pub const DEFAULT_SERVER: &str = "http://127.0.0.1:7171";
/// The environment variable naming a file that holds the token (mode `0600`), read when
/// [`TOKEN_ENV`] isn't set.
pub const TOKEN_FILE_ENV: &str = "YAPP_BOT_TOKEN_FILE";

/// How long one request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The same for one with a file in it.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// The most an answer may be. The members of a large workspace come in one, and so do a hundred
/// long messages.
const ANSWER_BYTES: usize = 8 * 1024 * 1024;
const OLD_SERVER: &str = "This YAPP server is too old for some of what's on this bot's panel. \
    It's left out, and the rest is shown. It comes once the server is updated and the page \
    changes, or the bot is started again.";

/// A client for the bot API, cheap to clone and share between handlers.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

/// The server and a redacted token; nothing else is worth printing.
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("server", &self.inner.base.as_str())
            .field("token", &self.inner.token)
            .finish_non_exhaustive()
    }
}

struct Inner {
    http: reqwest::Client,
    base: Url,
    token: BotToken,
    tls: Arc<rustls::ClientConfig>,
    /// What the server can do, as it said last. It may do more by now.
    features: Mutex<Vec<String>>,
    /// The log says already that it's too old for some of a page.
    said_old: AtomicBool,
    /// One for each key [`Client::update`] is changing.
    changing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// Which page of a channel's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The newest messages.
    Latest,
    /// Messages before this seq.
    Before(Seq),
    /// Messages after this seq.
    After(Seq),
}

impl Client {
    /// A client for the server at `server` (`http://127.0.0.1:7171`,
    /// `https://chat.example.org`), with `token`.
    pub fn new(server: &str, token: BotToken) -> Result<Client> {
        Client::knowing(server, token, &[])
    }

    /// [`Client::new`] for a program that knows these `features` too, by their names in
    /// [`yapp_protocol::version`]. It says so with each request: some things the server only sends
    /// to a program that will go by them.
    pub fn knowing(server: &str, token: BotToken, features: &[&str]) -> Result<Client> {
        let base = Url::parse(server)
            .map_err(|e| Error::Config(format!("bad server address {server:?}: {e}")))?;
        if !matches!(base.scheme(), "http" | "https") || base.host().is_none() {
            return Err(Error::Config(format!(
                "the server address should be http:// or https://, got {server:?}"
            )));
        }
        let tls = crate::tls::client_config()?;
        let mut http = reqwest::Client::builder()
            .tls_backend_preconfigured(rustls::ClientConfig::clone(&tls))
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("yapp-bot/", env!("CARGO_PKG_VERSION")));
        if !features.is_empty() {
            let names = HeaderValue::from_str(&features.join(","))
                .map_err(|e| Error::Config(format!("bad names of features: {e}")))?;
            http = http.default_headers(HeaderMap::from_iter([(
                HeaderName::from_static(FEATURES_HEADER),
                names,
            )]));
        }
        // Plain HTTP to this machine never goes through a proxy, which would see the token.
        if yapp_protocol::invite::is_loopback(server) {
            http = http.no_proxy();
        }
        let http = http
            .build()
            .map_err(|e| Error::Config(format!("HTTP client: {e}")))?;
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                base,
                token,
                tls,
                features: Mutex::default(),
                said_old: AtomicBool::new(false),
                changing: Mutex::default(),
            }),
        })
    }

    /// A client for the same server with another `token`, sharing this one's connections:
    /// for a process that runs one app's bot in many workspaces.
    pub fn with_token(&self, token: BotToken) -> Client {
        Client {
            inner: Arc::new(Inner {
                http: self.inner.http.clone(),
                base: self.inner.base.clone(),
                token,
                tls: Arc::clone(&self.inner.tls),
                // The same server, so it takes what it took.
                features: Mutex::new(self.features().clone()),
                said_old: AtomicBool::new(false),
                // Another bot, with storage of its own.
                changing: Mutex::default(),
            }),
        }
    }

    /// A client from the environment: the server in [`SERVER_ENV`] (default
    /// [`DEFAULT_SERVER`]), the token in [`TOKEN_ENV`] or else in the file
    /// [`TOKEN_FILE_ENV`] names. This is how `yapp-cli app dev` hands them over.
    pub fn from_env() -> Result<Client> {
        let server = std::env::var(SERVER_ENV).unwrap_or_else(|_| DEFAULT_SERVER.to_owned());
        let token = match (
            std::env::var_os(TOKEN_ENV),
            std::env::var_os(TOKEN_FILE_ENV),
        ) {
            (Some(_), _) => BotToken::from_env()?,
            (None, Some(path)) => BotToken::from_file(std::path::Path::new(&path))?,
            (None, None) => {
                return Err(Error::Config(format!(
                    "no bot token: set {TOKEN_ENV}, or {TOKEN_FILE_ENV} to a file only you \
                     can read"
                )));
            }
        };
        Client::new(&server, token)
    }

    /// Who the bot is, and the version and scopes its installation approved.
    pub async fn me(&self) -> Result<BotSelfDto> {
        self.get(&["me"]).await
    }

    /// End the token this client has: for a computer whose person said no to the bot after all.
    /// From then on the bot is silent, here too, until somebody makes it a new one. A server from
    /// before this was there doesn't know it, and the token stays.
    pub async fn give_up_token(&self) -> Result<()> {
        let url = self.url(&["token"]);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// The workspace's members (`members:read`).
    pub async fn members(&self) -> Result<Vec<BotMemberDto>> {
        let r: BotMembersResponse = self.get(&["members"]).await?;
        Ok(r.members)
    }

    /// A page of a channel's history, oldest first (`messages:read`).
    pub async fn history(
        &self,
        channel: ChannelId,
        page: Page,
        limit: u16,
    ) -> Result<BotHistoryResponse> {
        let mut url = self.url(&["channels", &channel.to_string(), "messages"]);
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("limit", &limit.to_string());
            match page {
                Page::Latest => {}
                Page::Before(seq) => {
                    q.append_pair("before_seq", &seq.get().to_string());
                }
                Page::After(seq) => {
                    q.append_pair("after_seq", &seq.get().to_string());
                }
            }
        }
        decode(self.send(Method::GET, url, None::<&()>).await?).await
    }

    /// Which of `people` can read `channel` now, at most 100 at a time (`commands`). A bot
    /// isn't told when someone leaves the workspace or loses the channel: one that keeps
    /// who answered it asks before it counts or mentions them.
    pub async fn readers(&self, channel: ChannelId, people: &[UserId]) -> Result<Vec<UserId>> {
        let req = BotReadersRequest {
            ids: people.to_vec(),
        };
        let url = self.url(&["channels", &channel.to_string(), "readers"]);
        let there = decode(self.send(Method::POST, url, Some(&req)).await?).await;
        there.map(|r: BotReadersResponse| r.ids)
    }

    /// Post `message` in `channel` (`messages:write`; buttons also need `commands`).
    pub async fn post(
        &self,
        channel: ChannelId,
        message: impl Into<Message>,
    ) -> Result<BotMessageDto> {
        self.post_once(channel, ClientMessageId::new(), message)
            .await
    }

    /// [`Self::post`], once however often it's tried: posted again with the same `id`, it
    /// comes back as it was posted. Keep the id before the first try, and a message sent
    /// just before a restart isn't sent twice.
    pub async fn post_once(
        &self,
        channel: ChannelId,
        id: ClientMessageId,
        message: impl Into<Message>,
    ) -> Result<BotMessageDto> {
        let message = self.fitted(message.into()).await;
        let req = BotPostRequest {
            client_message_id: id,
            body: message.body,
            reply_to: message.reply_to,
            thread_root: None,
            components: message.components,
        };
        let url = self.url(&["channels", &channel.to_string(), "messages"]);
        decode(self.send(Method::POST, url, Some(&req)).await?).await
    }

    /// Replace one of its own messages' text and components (`messages:write`).
    pub async fn edit(
        &self,
        channel: ChannelId,
        message: MessageId,
        new: impl Into<Message>,
    ) -> Result<BotMessageDto> {
        let new = self.fitted(new.into()).await;
        let req = BotEditRequest {
            body: new.body,
            components: Some(new.components),
        };
        let url = self.message_url(channel, message, &[]);
        decode(self.send(Method::PATCH, url, Some(&req)).await?).await
    }

    /// Show itself as typing for a few seconds (`messages:write`). For agents alone.
    pub async fn typing(&self, channel: ChannelId) -> Result<()> {
        let url = self.url(&["channels", &channel.to_string(), "typing"]);
        self.send(Method::POST, url, None::<&()>).await.map(drop)
    }

    /// Delete one of its own messages (`messages:write`).
    pub async fn delete(&self, channel: ChannelId, message: MessageId) -> Result<()> {
        let url = self.message_url(channel, message, &[]);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// React to a message with `emoji` (a standard emoji, or `:name:` for the
    /// workspace's own) (`reactions:write`).
    pub async fn react(&self, channel: ChannelId, message: MessageId, emoji: &str) -> Result<()> {
        let url = self.message_url(channel, message, &["reactions", emoji]);
        self.send(Method::PUT, url, None::<&()>).await.map(drop)
    }

    /// Take its reaction back.
    pub async fn unreact(&self, channel: ChannelId, message: MessageId, emoji: &str) -> Result<()> {
        let url = self.message_url(channel, message, &["reactions", emoji]);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// For an agent (`docs:read`): the pages its owner let it into, by title. A server without
    /// agents answers `not_found`.
    pub async fn docs(&self) -> Result<Vec<AgentDocDto>> {
        let r: AgentDocsResponse = self.get(&["docs"]).await?;
        Ok(r.docs)
    }

    /// For an agent: one of those pages as it is now. `not_found` for one it doesn't see, as for
    /// one that isn't there.
    pub async fn doc(&self, doc: DocId) -> Result<AgentDocResponse> {
        self.get(&["docs", &doc.to_string()]).await
    }

    /// For an agent (`docs:write`): change what a page says, all of it or nothing. Sent again with
    /// the same `request_id`, it's done once. [`Error::WordsChanged`] if the words it names
    /// don't stand there any more.
    pub async fn change_doc(&self, doc: DocId, change: &ChangeDocRequest) -> Result<()> {
        let url = self.url(&["docs", &doc.to_string(), "edits"]);
        let done = decode(self.send(Method::POST, url, Some(change)).await?).await;
        done.map(|_: ChangedDocResponse| ())
    }

    /// For an agent (`docs:write`): make a page inside one it may change. Sent again with the same
    /// `request_id`, it's the page that was made. A server knows this if it names
    /// [`AGENTS_PAGES`](yapp_protocol::version::AGENTS_PAGES) among its features.
    pub async fn make_page(&self, page: &MakePageRequest) -> Result<AgentDocDto> {
        let url = self.url(&["docs"]);
        decode(self.send(Method::POST, url, Some(page)).await?).await
    }

    /// For an agent (`docs:write`): add the PNG, JPEG, GIF or WebP file `picture` to a page it may
    /// change, as with [`Self::make_page`]. It shows once the page's text names it, by its
    /// [`picture_address`](yapp_protocol::docs::picture_address), and goes after a day if none does.
    pub async fn add_picture(&self, doc: DocId, picture: Vec<u8>) -> Result<DocPictureDto> {
        let url = self.url(&["docs", &doc.to_string(), "pictures"]);
        let request = self.request(Method::POST, url).timeout(UPLOAD_TIMEOUT);
        let sent = request.body(picture).send().await.map_err(network)?;
        decode(check(sent).await?).await
    }

    /// For an agent (`docs:read`): how many people see one of those pages. A server knows this and
    /// [`Self::channel_readers`] if it names
    /// [`AGENTS_READERS`](yapp_protocol::version::AGENTS_READERS) among its features.
    pub async fn doc_readers(&self, doc: DocId) -> Result<AgentReadersDto> {
        self.get(&["docs", &doc.to_string(), "readers"]).await
    }

    /// For an agent (`messages:read`): how many people read `channel`.
    pub async fn channel_readers(&self, channel: ChannelId) -> Result<AgentReadersDto> {
        let channel = channel.to_string();
        self.get(&["channels", &channel, "readers"]).await
    }

    /// Set what widget `widget_id` (from the manifest) shows in `channel` (`widgets`).
    pub async fn set_widget(
        &self,
        channel: ChannelId,
        widget_id: &str,
        content: Vec<WidgetNode>,
    ) -> Result<WidgetDto> {
        let url = self.url(&["channels", &channel.to_string(), "widgets", widget_id]);
        let req = SetWidgetRequest { content };
        decode(self.send(Method::PUT, url, Some(&req)).await?).await
    }

    /// Clear widget `widget_id` in `channel`.
    pub async fn clear_widget(&self, channel: ChannelId, widget_id: &str) -> Result<()> {
        let url = self.url(&["channels", &channel.to_string(), "widgets", widget_id]);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// Where people added the bot's panels (`widgets`). A [`crate::Panel`] asks by itself.
    pub async fn panels(&self) -> Result<Vec<BotPanelDto>> {
        let r: BotPanelsResponse = self.get(&["panels"]).await?;
        Ok(r.panels)
    }

    /// Set the page of panel `panel_id` in `channel` (`widgets`), as [`crate::Panel`] does
    /// for you. A page that can't be shown is [`Error::Page`], and isn't sent. A server from
    /// before one of its blocks gets the page without that block, and the log says so.
    pub async fn set_panel(
        &self,
        channel: ChannelId,
        panel_id: &str,
        page: PanelPage,
    ) -> Result<SetPanelResponse> {
        let problems = page.problems();
        if !problems.is_empty() {
            return Err(Error::Page(problems));
        }
        let url = self.panel_url(channel, panel_id);
        let page = self.fitted_page(page).await.into_request();
        decode(self.send(Method::PUT, url, Some(&page)).await?).await
    }

    /// Take the page of panel `panel_id` in `channel` back, and answer its new `rev`. The
    /// panel stays: "hasn't put anything here yet".
    pub async fn clear_panel(&self, channel: ChannelId, panel_id: &str) -> Result<u64> {
        let url = self.panel_url(channel, panel_id);
        let cleared = self.send(Method::DELETE, url, None::<&()>).await?;
        let cleared: ClearPanelResponse = decode(cleared).await?;
        Ok(cleared.rev)
    }

    /// Send lines to those who look at a live sheet, as [`crate::LiveLines`] does. `409` says
    /// that nobody does.
    pub(crate) async fn send_lines(
        &self,
        channel: ChannelId,
        panel_id: &str,
        sheet: &str,
        lines: &SendLinesRequest,
    ) -> Result<()> {
        let channel = channel.to_string();
        let url = self.url(&["channels", &channel, "panels", panel_id, "lines", sheet]);
        self.send(Method::POST, url, Some(lines)).await.map(drop)
    }

    /// For an agent (`messages:write`): make its tab for the job that its owner's message `order`
    /// began, in that message's channel. Asked again, it's the same tab. `forbidden` where nobody
    /// who manages the channel said yes to that. A server knows this if it names
    /// [`AGENTS_TAB`](yapp_protocol::version::AGENTS_TAB) among the agent's features.
    pub async fn make_tab(
        &self,
        channel: ChannelId,
        tab: &MakeTabRequest,
    ) -> Result<SetPanelResponse> {
        let url = self.url(&["channels", &channel.to_string(), "tabs"]);
        decode(self.send(Method::POST, url, Some(tab)).await?).await
    }

    /// For an agent: say how the job of its tab stands. `conflict` once it's over, `not_found` if
    /// somebody took the tab out. Only a server that names
    /// [`AGENTS_TAB_2`](yapp_protocol::version::AGENTS_TAB_2) takes [`JobPage::made`],
    /// [`JobStep::by`](crate::types::JobStep::by), [`JobStep::count`](crate::types::JobStep::count) and
    /// [`JobStep::failed`](crate::types::JobStep::failed). A page there that the agent can't read is
    /// `invalid_request`: leave it out then.
    pub async fn set_tab(
        &self,
        channel: ChannelId,
        order: MessageId,
        page: &JobPage,
    ) -> Result<SetPanelResponse> {
        let url = self.tab_url(channel, order, &[]);
        decode(self.send(Method::PUT, url, Some(page)).await?).await
    }

    /// For an agent: its job ended without a word on what else is on the tab.
    pub async fn end_tab(&self, channel: ChannelId, order: MessageId, how: JobHow) -> Result<()> {
        let url = self.tab_url(channel, order, &["end"]);
        let how = EndTabRequest { how };
        self.send(Method::POST, url, Some(&how)).await.map(drop)
    }

    fn tab_url(&self, channel: ChannelId, order: MessageId, more: &[&str]) -> Url {
        let (channel, order) = (channel.to_string(), order.to_string());
        self.url(&[&["channels", &channel, "tabs", &order], more].concat())
    }

    /// For an agent (`messages:write`): what kind of work it does now for the job that its owner's
    /// message `order` began, in that message's channel. It holds for
    /// [`HOLDS_FOR_S`](yapp_protocol::agent_doing::HOLDS_FOR_S), so say it again before that. `conflict`
    /// once the job is over, and with too many under way. A server knows this if it names
    /// [`AGENTS_DOING`](yapp_protocol::version::AGENTS_DOING) among the agent's features.
    pub async fn say_agent_doing(
        &self,
        channel: ChannelId,
        order: MessageId,
        doing: &SayAgentDoingRequest,
    ) -> Result<()> {
        let url = self.doing_url(channel, order);
        self.send(Method::PUT, url, Some(doing)).await.map(drop)
    }

    /// For an agent (`messages:read`): what its owner may choose from with an order, all of it each
    /// time. It counts while this token does, and until a program reads a channel with it that doesn't
    /// name [`AGENTS_WAYS`](yapp_protocol::version::AGENTS_WAYS) ([`Client::knowing`]).
    pub async fn offers(&self, offer: &SayAgentOfferRequest) -> Result<()> {
        let url = self.url(&["offer"]);
        self.send(Method::PUT, url, Some(offer)).await.map(drop)
    }

    /// For an agent: that job is over, so it does nothing for it any more.
    pub async fn end_agent_doing(&self, channel: ChannelId, order: MessageId) -> Result<()> {
        let url = self.doing_url(channel, order);
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// For an agent: its program heard `stop`, and if it's `over`, everything of it ended, as far as it can
    /// tell. Until then it's to be said every few seconds. The stop
    /// comes with [`Client::history`], to a program that names
    /// [`AGENTS_STOP`](yapp_protocol::version::AGENTS_STOP) ([`Client::knowing`]), and its people read
    /// this as the program's own word. So it's over only once nothing runs or waits any more.
    pub async fn says_stop(&self, stop: AgentStopId, over: bool) -> Result<()> {
        let url = self.url(&["stops", &stop.to_string()]);
        let said = SayAgentStopRequest { over };
        self.send(Method::POST, url, Some(&said)).await.map(drop)
    }

    fn doing_url(&self, channel: ChannelId, order: MessageId) -> Url {
        let (channel, order) = (channel.to_string(), order.to_string());
        self.url(&["channels", &channel, "doing", &order])
    }

    /// What the bot keeps under `key`, or `None` if nothing. Storage is this
    /// installation's own and needs no scope: up to 500 keys, 16 KB a value and 1 MB in
    /// all, deleted when the app is uninstalled.
    pub async fn stored<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let kept = self.send(Method::GET, self.storage_url(key)?, None::<&()>);
        let kept: StoredValueDto = match kept.await {
            Ok(resp) => decode(resp).await?,
            Err(e) if e.is(ErrorCode::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        serde_json::from_value(kept.value)
            .map(Some)
            .map_err(|e| Error::Decode(e.to_string()))
    }

    /// Keep `value` under `key` (1 to 100 letters, digits, `.`, `_`, `:` and `-`), in
    /// place of what was there. Full is [`ErrorCode::StorageFull`]. There is no way to
    /// list keys: keep a list under a key of its own if you need one.
    pub async fn store(&self, key: &str, value: &(impl Serialize + ?Sized)) -> Result<()> {
        let req = PutStorageRequest {
            value: serde_json::to_value(value)
                .map_err(|e| Error::Config(format!("a value that isn't JSON: {e}")))?,
        };
        let url = self.storage_url(key)?;
        self.send(Method::PUT, url, Some(&req)).await.map(drop)
    }

    /// Change what's kept under `key`: `change` gets it as it is (`T::default()` if there's
    /// nothing yet), and what it leaves is kept. Answers what `change` returns.
    ///
    /// Two at once, from handlers of two people who pressed in the same moment, go one after
    /// the other, so neither is lost, as it could be with [`Self::stored`] and
    /// [`Self::store`]. That holds for this client and its clones, in one running program:
    /// if you run the bot twice, or write with [`Self::store`] meanwhile, the last one wins.
    ///
    /// ```no_run
    /// # async fn run(client: yapp_bot::Client) -> yapp_bot::Result<()> {
    /// let wins = client.update("wins", |wins: &mut u32| { *wins += 1; *wins }).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn update<T, R>(&self, key: &str, change: impl FnOnce(&mut T) -> R) -> Result<R>
    where
        T: Serialize + DeserializeOwned + Default,
    {
        let turn = self.turn(key);
        let _turn = turn.lock().await;
        let mut value: T = self.stored(key).await?.unwrap_or_default();
        let answer = change(&mut value);
        self.store(key, &value).await?;
        Ok(answer)
    }

    /// What whoever changes `key` holds meanwhile.
    fn turn(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let changing = self.inner.changing.lock();
        let mut changing = changing.unwrap_or_else(PoisonError::into_inner);
        // Those nobody holds or waits for.
        changing.retain(|_, turn| Arc::strong_count(turn) > 1);
        Arc::clone(changing.entry(key.to_owned()).or_default())
    }

    /// Keep nothing under `key` any more (fine if nothing was there).
    pub async fn forget(&self, key: &str) -> Result<()> {
        let url = self.storage_url(key)?;
        self.send(Method::DELETE, url, None::<&()>).await.map(drop)
    }

    /// Answer interaction `id` before `expires_at`. Past it, or if the request can't
    /// finish by then, this is [`Error::Expired`] and nothing more is sent: a late answer
    /// would only be refused. Over a rate limit (one post a second in a channel, say), it
    /// waits as the server asks and tries again, if that still fits before `expires_at`:
    /// an answer that didn't post gives its claim back. [`crate::Interaction`] calls this
    /// for you.
    pub async fn answer(
        &self,
        id: InteractionId,
        expires_at: OffsetDateTime,
        answer: &BotAnswerRequest,
    ) -> Result<BotAnswerResponse> {
        let url = self.url(&["interactions", &id.to_string(), "answer"]);
        loop {
            let left = time_left(expires_at).ok_or(Error::Expired)?;
            let sent = tokio::time::timeout(left, async {
                decode(self.send(Method::POST, url.clone(), Some(answer)).await?).await
            })
            .await
            .map_err(|_| Error::Expired)?;
            match sent {
                Err(e) if e.is(ErrorCode::InteractionExpired) => return Err(Error::Expired),
                Err(Error::Api {
                    code: ErrorCode::RateLimited,
                    retry_after,
                    ..
                }) if retry_after.is_some_and(|wait| Some(wait) < time_left(expires_at)) => {
                    tokio::time::sleep(retry_after.unwrap_or_default()).await;
                }
                other => return other,
            }
        }
    }

    /// Say that the answer to interaction `id` takes longer than three seconds, before they're
    /// over: when it's due then, two minutes after the use. Said again, it's the same time.
    /// A server without `answer.later.v1` refuses this, and the interaction stays as it was.
    /// [`crate::Bot`] does this for you.
    pub async fn later(&self, id: InteractionId) -> Result<OffsetDateTime> {
        let url = self.url(&["interactions", &id.to_string(), "answer"]);
        let later = BotAnswerRequest {
            later: true,
            ..BotAnswerRequest::default()
        };
        let sent = self.send(Method::POST, url, Some(&later)).await?;
        let answer: BotAnswerResponse = decode(sent).await?;
        (answer.expires_at).ok_or_else(|| Error::Decode("no time to answer by".into()))
    }

    /// `message` as this server takes it: one from before cards, or charts in them, refuses it
    /// with one, so it gets the rest. If it can't be asked right now, the message goes as it is.
    pub(crate) async fn fitted(&self, message: Message) -> Message {
        match self.lacks(message.needs()).await {
            Some(features) => message.for_a_server_with(&features),
            None => message,
        }
    }

    /// `page` as this server takes it: one from before a block refuses the whole page, so it
    /// gets the rest. If it can't be asked right now, the page goes as it is.
    async fn fitted_page(&self, page: PanelPage) -> PanelPage {
        let Some(features) = self.lacks(page.needs()).await else {
            return page;
        };
        if !self.inner.said_old.swap(true, Ordering::Relaxed) {
            tracing::warn!("{OLD_SERVER}");
        }
        page.for_a_server_with(&features)
    }

    /// What the server can do, if that isn't all of `needs`. It's asked only while it hasn't said
    /// that it can: it may be updated.
    async fn lacks(&self, needs: impl Iterator<Item = &'static str>) -> Option<Vec<String>> {
        let needs: Vec<&str> = needs.collect();
        let known =
            |features: &[String]| (needs.iter()).all(|need| features.iter().any(|f| f == need));
        if known(&self.features()) {
            return None;
        }
        let features = match self.me().await {
            Ok(me) => me.features,
            Err(e) => {
                tracing::warn!(error = %e, "can't ask the server what it can show");
                return None;
            }
        };
        self.features().clone_from(&features);
        (!known(&features)).then_some(features)
    }

    fn features(&self) -> MutexGuard<'_, Vec<String>> {
        (self.inner.features.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// The bot gateway's address: this server's, over `ws` or `wss`.
    pub(crate) fn gateway_url(&self) -> Url {
        self.ws_url("gateway")
    }

    /// Where a game's program connects ([`crate::games`]).
    pub(crate) fn games_url(&self) -> Url {
        self.ws_url("games")
    }

    fn ws_url(&self, of: &str) -> Url {
        let mut url = self.url(&[of]);
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme)
            .unwrap_or_else(|()| unreachable!("http(s) becomes ws(s)"));
        url
    }

    pub(crate) fn token(&self) -> &BotToken {
        &self.inner.token
    }

    pub(crate) fn tls(&self) -> Arc<rustls::ClientConfig> {
        Arc::clone(&self.inner.tls)
    }

    /// `/v1/bot/` and `segments`, each percent-encoded.
    pub(crate) fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.inner.base.clone();
        url.set_query(None);
        url.path_segments_mut()
            .unwrap_or_else(|()| unreachable!("http(s) URLs have paths"))
            .pop_if_empty()
            .extend(["v1", "bot"])
            .extend(segments);
        url
    }

    fn storage_url(&self, key: &str) -> Result<Url> {
        if !is_storage_key(key) {
            return Err(Error::Config(format!("{key:?} can't be a storage key")));
        }
        Ok(self.url(&["storage", key]))
    }

    fn panel_url(&self, channel: ChannelId, panel: &str) -> Url {
        self.url(&["channels", &channel.to_string(), "panels", panel])
    }

    fn message_url(&self, channel: ChannelId, message: MessageId, rest: &[&str]) -> Url {
        let (channel, message) = (channel.to_string(), message.to_string());
        let mut segments = vec!["channels", &channel, "messages", &message];
        segments.extend_from_slice(rest);
        self.url(&segments)
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, segments: &[&str]) -> Result<T> {
        decode(
            self.send(Method::GET, self.url(segments), None::<&()>)
                .await?,
        )
        .await
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let request = self.inner.http.request(method, url);
        request.bearer_auth(self.inner.token.expose())
    }

    pub(crate) async fn send(
        &self,
        method: Method,
        url: Url,
        body: Option<&(impl Serialize + ?Sized)>,
    ) -> Result<Response> {
        let mut req = self.request(method, url);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.map_err(network)?;
        check(resp).await
    }
}

/// How long until `deadline`, if it's still ahead.
fn time_left(deadline: OffsetDateTime) -> Option<Duration> {
    Duration::try_from(deadline - OffsetDateTime::now_utc())
        .ok()
        .filter(|left| !left.is_zero())
}

/// The response if it's a success; the server's error otherwise.
async fn check(resp: Response) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .map(Duration::from_secs);
    let said = body(resp).await.ok();
    let said = said.and_then(|said| serde_json::from_slice::<ErrorBody>(&said).ok());
    let (code, message) = match said {
        Some(body) if !body.error.problems.is_empty() => {
            return Err(Error::Page(body.error.problems));
        }
        Some(body) if body.error.code == ErrorCode::WordsChanged => {
            return Err(Error::WordsChanged {
                message: body.error.message,
                near: body.error.near,
            });
        }
        Some(body) => (body.error.code, body.error.message),
        None => (
            ErrorCode::Unknown,
            status.canonical_reason().unwrap_or("error").to_owned(),
        ),
    };
    Err(Error::Api {
        status: status.as_u16(),
        code,
        message,
        retry_after,
    })
}

pub(crate) async fn decode<T: DeserializeOwned>(resp: Response) -> Result<T> {
    serde_json::from_slice(&body(resp).await?).map_err(|e| Error::Decode(e.to_string()))
}

/// All of an answer, up to [`ANSWER_BYTES`]: a bot doesn't run out of memory over a server that
/// never stops.
async fn body(mut resp: Response) -> Result<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(part) = resp.chunk().await.map_err(network)? {
        if all.len() + part.len() > ANSWER_BYTES {
            return Err(Error::Decode("an answer without an end".into()));
        }
        all.extend_from_slice(&part);
    }
    Ok(all)
}

/// A transport error, without the URL (it holds ids, not secrets, but stays short).
fn network(e: reqwest::Error) -> Error {
    Error::Network(e.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(server: &str) -> Client {
        Client::new(server, BotToken::new("yapp_b_test-token").unwrap()).unwrap()
    }

    #[test]
    fn urls_are_under_the_bot_api_and_encoded() {
        let c = client("http://127.0.0.1:7171");
        assert_eq!(c.url(&["me"]).as_str(), "http://127.0.0.1:7171/v1/bot/me");
        let ch = ChannelId::new();
        let m = MessageId::new();
        let url = c.message_url(ch, m, &["reactions", "👍"]);
        assert!(url.as_str().ends_with("/reactions/%F0%9F%91%8D"), "{url}");
        assert!(
            c.url(&["channels", "x", "widgets", "a/b"])
                .as_str()
                .ends_with("/widgets/a%2Fb")
        );
    }

    #[test]
    fn the_gateway_follows_the_scheme() {
        assert_eq!(
            client("http://127.0.0.1:7171").gateway_url().as_str(),
            "ws://127.0.0.1:7171/v1/bot/gateway"
        );
        assert_eq!(
            client("https://chat.example.org/").gateway_url().as_str(),
            "wss://chat.example.org/v1/bot/gateway"
        );
    }

    #[test]
    fn only_http_servers() {
        let token = || BotToken::new("yapp_b_test-token").unwrap();
        assert!(Client::new("ftp://example.org", token()).is_err());
        assert!(Client::new("not a url", token()).is_err());
    }

    #[test]
    fn a_client_never_prints_its_token() {
        let c = client("http://127.0.0.1:7171");
        let shown = format!("{c:?}");
        assert!(!shown.contains("test-token"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }

    #[tokio::test]
    async fn an_expired_interaction_is_not_sent() {
        // Nothing listens on port 9: a request would fail as a network error.
        let c = client("http://127.0.0.1:9");
        let past = OffsetDateTime::now_utc() - time::Duration::seconds(1);
        let r = c
            .answer(InteractionId::new(), past, &BotAnswerRequest::default())
            .await;
        assert!(matches!(r, Err(Error::Expired)), "{r:?}");
    }

    /// A server that answers one request with this many bytes of JSON.
    async fn answers(status: &'static str, bytes: usize) -> Client {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut to, _) = listener.accept().await.unwrap();
            let _ = to.read(&mut [0; 4096]).await;
            let head = format!("HTTP/1.1 {status}\r\nconnection: close\r\n\r\n");
            let _ = to.write_all(head.as_bytes()).await;
            let json = format!("{{\"members\": []{}}}", " ".repeat(bytes));
            let _ = to.write_all(json.as_bytes()).await;
        });
        client(&server)
    }

    #[tokio::test]
    async fn an_answer_without_an_end_isnt_kept() {
        let members = answers("200 OK", 1024).await.members().await;
        assert!(members.unwrap().is_empty());
        let members = answers("200 OK", ANSWER_BYTES).await.members().await;
        assert!(matches!(members, Err(Error::Decode(_))), "{members:?}");
        let members = answers("503 Busy", ANSWER_BYTES).await.members().await;
        assert!(
            matches!(members, Err(Error::Api { status: 503, .. })),
            "{members:?}"
        );
    }
}
