//! The six read-only tools, their definitions and their answers.
//!
//! A call runs in one order: the daily caps (the call is written to Recent use), the
//! token's scope for the tool, its arguments, then the tool, whose every query holds
//! `authz::mcp_reach!` ([`super::reach`]). Out of reach is "not found", as for what
//! doesn't exist.
//!
//! An answer is JSON in one text block, after [`DATA_WARNING`]. Everything people wrote
//! (message text, channel names and topics, display names, file names, forum titles,
//! poll options, the workspace's name) is a JSON string in it: quoted data that can't
//! break out of its field. A message comes without file contents or links to them;
//! deleted messages and calls' records are left out.

use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::ai_tokens::AiTool;
use yapp_protocol::http::{MessageDto, RateLimitKind};

use super::activity::{self, Capped, Settled};
use super::reach::{self, Reached};
use super::{DATA_WARNING, MAX_ANSWER_BYTES};
use crate::ai_tokens::AiTokenCaller;
use crate::app::AppState;
use crate::error::AppError;
use crate::messaging::Page;
use crate::search;

/// Most results a search returns, and by default.
const SEARCH_MAX: u16 = 20;
const SEARCH_DEFAULT: u16 = 10;
/// Most messages a channel read returns, and by default.
const READ_MAX: u16 = 50;
const READ_DEFAULT: u16 = 20;
/// Most replies a thread read returns, after its root.
const THREAD_REPLIES: u16 = 100;
/// Most members listed.
const MEMBERS_MAX: usize = 200;
/// Room kept in an answer for what surrounds the list.
const ENVELOPE_BYTES: usize = 4 * 1024;

/// How a call went wrong.
#[derive(Debug)]
pub(super) enum Failure {
    /// Told to the AI tool as the tool's error (`isError`), in our own words.
    Tool(String),
    /// Over a limit: `429` with `Retry-After`.
    Limited {
        what: &'static str,
        retry_after_s: u64,
    },
    Internal(AppError),
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Failure {
        match e {
            AppError::NotFound => Failure::Tool(
                "Not found: it doesn't exist, or this token can't read it.".to_owned(),
            ),
            // Our own sentences (search's rules, mostly): never the input.
            AppError::InvalidRequest(why) => Failure::Tool(why),
            AppError::RateLimited { retry_after_s, .. } => Failure::Limited {
                what: "over your search limit: wait and try again",
                retry_after_s,
            },
            other => Failure::Internal(other),
        }
    }
}

/// A tool's answer, and what Recent use records of it.
#[derive(Debug)]
pub(super) struct Answer {
    pub body: Value,
    pub count: usize,
    pub channel: Option<ChannelId>,
    pub search: Option<String>,
}

impl Answer {
    fn of(body: Value, count: usize) -> Answer {
        Answer {
            body,
            count,
            channel: None,
            search: None,
        }
    }
}

/// The tools `caller`'s token may use, as `tools/list` gives them, in a fixed order.
pub(super) fn definitions(caller: &AiTokenCaller) -> Vec<Value> {
    AiTool::ALL
        .into_iter()
        .filter(|t| caller.may(t.scope()))
        .map(definition)
        .collect()
}

fn definition(tool: AiTool) -> Value {
    let channel = json!({
        "type": "string",
        "description": "A channel's id, from list_channels."
    });
    let (title, about, properties, required): (&str, &str, Value, Vec<&str>) = match tool {
        AiTool::About => (
            "About this token",
            "Who this token reads for, the workspace, what it may read, whether private \
             channels are included, and what's left of today's limits.",
            json!({}),
            vec![],
        ),
        AiTool::ListChannels => (
            "List channels",
            "The workspace's channels this token can read: id, name, topic, public or \
             private, and text, forum or voice.",
            json!({}),
            vec![],
        ),
        AiTool::SearchMessages => (
            "Search messages",
            "Messages matching every word of a query (each as a word or its start), newest \
             first, in channels this token can read. Never direct messages.",
            json!({
                "query": { "type": "string", "description": "Words to find, at most 8.", "maxLength": search::MAX_QUERY_CHARS },
                "channel": channel,
                "author": { "type": "string", "description": "Only messages by this member's username." },
                "before": { "type": "string", "description": "Only messages older than this message id, for the next page." },
                "limit": { "type": "integer", "minimum": 1, "maximum": SEARCH_MAX, "default": SEARCH_DEFAULT }
            }),
            vec!["query"],
        ),
        AiTool::ReadChannel => (
            "Read a channel",
            "A channel's recent messages, oldest first, or those before a message.",
            json!({
                "channel": channel,
                "before": { "type": "string", "description": "Only messages older than this message id, for the page before." },
                "limit": { "type": "integer", "minimum": 1, "maximum": READ_MAX, "default": READ_DEFAULT }
            }),
            vec!["channel"],
        ),
        AiTool::ReadThread => (
            "Read a thread",
            "A message and up to 100 of its thread's latest replies, oldest first.",
            json!({
                "channel": channel,
                "message": { "type": "string", "description": "The id of the message that starts the thread." }
            }),
            vec!["channel", "message"],
        ),
        AiTool::ListMembers => (
            "List members",
            "The workspace's members: username, display name, bot or not, and role.",
            json!({
                "query": { "type": "string", "description": "Only members whose username or display name holds this." }
            }),
            vec![],
        ),
        AiTool::Unknown => ("", "", json!({}), vec![]),
    };
    json!({
        "name": tool.as_str(),
        "title": title,
        "description": format!("{about} Read-only. {DATA_WARNING}"),
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false }
    })
}

/// A call's arguments, checked.
#[derive(Debug)]
enum Args {
    About,
    ListChannels,
    Search {
        query: String,
        channel: Option<ChannelId>,
        author: Option<String>,
        before: Option<MessageId>,
        limit: u16,
    },
    ReadChannel {
        channel: ChannelId,
        before: Option<MessageId>,
        limit: u16,
    },
    ReadThread {
        channel: ChannelId,
        message: MessageId,
    },
    ListMembers {
        query: Option<String>,
    },
}

impl Args {
    /// The most messages the call may return: what it holds of the daily cap.
    fn wants(&self) -> u32 {
        match self {
            Args::Search { limit, .. } | Args::ReadChannel { limit, .. } => u32::from(*limit),
            Args::ReadThread { .. } => u32::from(THREAD_REPLIES) + 1,
            _ => 0,
        }
    }
}

/// Reads arguments, refusing what a tool doesn't take, in our own words.
struct Reader<'a> {
    args: &'a Map<String, Value>,
}

impl Reader<'_> {
    fn only(&self, names: &[&str]) -> Result<(), String> {
        match self.args.keys().find(|k| !names.contains(&k.as_str())) {
            // The name isn't echoed: it's the client's text.
            Some(_) => Err(format!(
                "This tool takes only these arguments: {}.",
                if names.is_empty() {
                    "none".to_owned()
                } else {
                    names.join(", ")
                }
            )),
            None => Ok(()),
        }
    }

    fn text(&self, name: &str) -> Result<Option<String>, String> {
        match self.args.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("`{name}` must be text.")),
        }
    }

    fn id(&self, name: &str) -> Result<Option<Uuid>, String> {
        match self.text(name)? {
            None => Ok(None),
            Some(s) => s
                .parse::<Uuid>()
                .map(Some)
                .map_err(|_| format!("`{name}` must be an id from an earlier result.")),
        }
    }

    fn required_id(&self, name: &str) -> Result<Uuid, String> {
        self.id(name)?
            .ok_or_else(|| format!("`{name}` is required."))
    }

    fn limit(&self, max: u16, default: u16) -> Result<u16, String> {
        match self.args.get("limit") {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Number(n)) => n
                .as_u64()
                .filter(|n| (1..=u64::from(max)).contains(n))
                .map(|n| n as u16)
                .ok_or_else(|| format!("`limit` is a whole number from 1 to {max}.")),
            Some(_) => Err(format!("`limit` is a whole number from 1 to {max}.")),
        }
    }
}

fn parse(tool: AiTool, args: &Map<String, Value>) -> Result<Args, String> {
    let r = Reader { args };
    Ok(match tool {
        AiTool::Unknown => return Err("Unknown tool.".to_owned()),
        AiTool::About => {
            r.only(&[])?;
            Args::About
        }
        AiTool::ListChannels => {
            r.only(&[])?;
            Args::ListChannels
        }
        AiTool::SearchMessages => {
            r.only(&["query", "channel", "author", "before", "limit"])?;
            Args::Search {
                query: r.text("query")?.ok_or("`query` is required.")?,
                channel: r.id("channel")?.map(ChannelId::from_uuid),
                author: r.text("author")?,
                before: r.id("before")?.map(MessageId::from_uuid),
                limit: r.limit(SEARCH_MAX, SEARCH_DEFAULT)?,
            }
        }
        AiTool::ReadChannel => {
            r.only(&["channel", "before", "limit"])?;
            Args::ReadChannel {
                channel: ChannelId::from_uuid(r.required_id("channel")?),
                before: r.id("before")?.map(MessageId::from_uuid),
                limit: r.limit(READ_MAX, READ_DEFAULT)?,
            }
        }
        AiTool::ReadThread => {
            r.only(&["channel", "message"])?;
            Args::ReadThread {
                channel: ChannelId::from_uuid(r.required_id("channel")?),
                message: MessageId::from_uuid(r.required_id("message")?),
            }
        }
        AiTool::ListMembers => {
            r.only(&["query"])?;
            Args::ListMembers {
                query: r.text("query")?,
            }
        }
    })
}

/// Call `tool` with `args` for `caller`: the daily caps first (writing the call to
/// Recent use), then the scope, the arguments and the tool. What it did is recorded
/// whatever happens, unless a cap refused it before it was written.
///
/// A call whose client hangs up while it runs is dropped before it settles: its row
/// keeps the messages it reserved, `ok: false`, and stays charged against the daily
/// caps. That's conservative on purpose (no drop guard): it can only undercount
/// what's left, never let a call through past the cap.
pub(super) async fn call(
    state: &AppState,
    caller: &AiTokenCaller,
    tool: AiTool,
    args: &Map<String, Value>,
) -> Result<Answer, Failure> {
    let parsed = parse(tool, args);
    let wants = parsed.as_ref().map(Args::wants).unwrap_or(0);
    let reservation =
        match activity::reserve(&state.pool, state.config.mcp_daily, caller, tool, wants).await? {
            Ok(r) => r,
            Err(Capped::Calls { retry_after_s }) => {
                return Err(Failure::Limited {
                    what: "over this token's limit of calls a day",
                    retry_after_s,
                });
            }
            Err(Capped::Messages { retry_after_s }) => {
                return Err(Failure::Limited {
                    what: "over your limit of messages a day for AI tools in this workspace",
                    retry_after_s,
                });
            }
        };
    let granted = reservation.granted;
    let outcome = if !caller.may(tool.scope()) {
        Err(Failure::Tool(format!(
            "This token may not use {}: it needs {}.",
            tool.as_str(),
            tool.scope().as_str()
        )))
    } else {
        match parsed {
            Err(why) => Err(Failure::Tool(why)),
            Ok(args) => run(state, caller, args, granted).await,
        }
    };
    let settled = match &outcome {
        Ok(a) => Settled {
            ok: true,
            result_count: u32::try_from(a.count).unwrap_or(u32::MAX),
            channel: a.channel,
            search: a.search.clone(),
        },
        Err(_) => Settled::default(),
    };
    activity::settle(&state.pool, reservation, settled).await?;
    outcome
}

async fn run(
    state: &AppState,
    caller: &AiTokenCaller,
    args: Args,
    granted: u32,
) -> Result<Answer, Failure> {
    let pool = &state.pool;
    // What a message tool may return: its own limit, cut to what's left today.
    let cut = |limit: u16| limit.min(u16::try_from(granted).unwrap_or(u16::MAX)).max(1);
    match args {
        Args::About => about(state, caller).await,
        Args::ListChannels => {
            let channels = reach::in_reach(pool, caller).await?;
            let items: Vec<Value> = channels
                .into_iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "topic": c.topic,
                        "private": c.kind == "private",
                        "kind": c.medium,
                    })
                })
                .collect();
            Ok(listed("channels", items, Drop::FromEnd, Map::new()))
        }
        Args::Search {
            query,
            channel,
            author,
            before,
            limit,
        } => {
            let words = search::terms(&query)?.join(" ");
            let mut scope = search::Scope::for_token(caller);
            let mut used = None;
            if let Some(channel) = channel {
                let reached = reach::reach(pool, caller, channel).await?;
                scope.channel = Some(reached.id());
                used = Some(reached.id());
            }
            if let Some(author) = author {
                match member_named(state, caller, &author).await? {
                    Some(id) => scope.author = Some(id),
                    // Not a member of this workspace: matches nothing.
                    None => {
                        let mut answer = listed("messages", Vec::new(), Drop::FromEnd, more(false));
                        answer.channel = used;
                        answer.search = Some(words);
                        return Ok(answer);
                    }
                }
            }
            // MCP doesn't double what one person may ask of the database.
            state.limit(RateLimitKind::Search, caller.user_id())?;
            let (messages, has_more) =
                search::search(pool, caller.user_id(), &query, scope, before, cut(limit)).await?;
            let names = channel_names(state, caller).await?;
            let items = messages
                .iter()
                .filter(|m| shown(m))
                .map(|m| message(m, names.get(&m.channel_id.as_uuid()).map(String::as_str)))
                .collect();
            let mut answer = listed("messages", items, Drop::FromEnd, more(has_more));
            answer.channel = used;
            answer.search = Some(words);
            Ok(answer)
        }
        Args::ReadChannel {
            channel,
            before,
            limit,
        } => {
            let reached = reach::reach(pool, caller, channel).await?;
            let page = match before {
                Some(m) => Page::Before(reach::seq_of(pool, &reached, m).await?),
                None => Page::Latest,
            };
            let (messages, has_more) =
                reach::history(pool, caller, &reached, page, cut(limit)).await?;
            let items = messages
                .iter()
                .filter(|m| shown(m))
                .map(|m| message(m, Some(reached.name())))
                .collect();
            let mut extra = more(has_more);
            extra.insert("channel".into(), channel_ref(&reached));
            // Oldest first: when it's too long, the oldest go.
            let mut answer = listed("messages", items, Drop::FromStart, extra);
            answer.channel = Some(reached.id());
            Ok(answer)
        }
        Args::ReadThread {
            channel,
            message: root,
        } => {
            let reached = reach::reach(pool, caller, channel).await?;
            // The root counts as one of what's left today.
            let replies = u16::try_from(granted.saturating_sub(1))
                .unwrap_or(u16::MAX)
                .min(THREAD_REPLIES);
            let (root, mut messages, has_more) =
                reach::thread(pool, caller, &reached, root, replies.max(1)).await?;
            // Room today for the root alone: the one reply fetched is left out, and said
            // to be there.
            let has_more = match replies {
                0 => {
                    let any = has_more || !messages.is_empty();
                    messages.clear();
                    any
                }
                _ => has_more,
            };
            let items: Vec<Value> = messages
                .iter()
                .filter(|m| shown(m))
                .map(|m| self::message(m, Some(reached.name())))
                .collect();
            let mut extra = more(has_more);
            extra.insert("channel".into(), channel_ref(&reached));
            // A deleted root keeps its thread, its text gone; so does one by someone with
            // a block between them and the token's person.
            let root = root.filter(shown);
            let root_shown = root.is_some();
            extra.insert(
                "root".into(),
                root.map_or(Value::Null, |r| self::message(&r, Some(reached.name()))),
            );
            let mut answer = listed("replies", items, Drop::FromStart, extra);
            answer.count += usize::from(root_shown);
            answer.channel = Some(reached.id());
            Ok(answer)
        }
        Args::ListMembers { query } => {
            let members =
                crate::workspaces::members(pool, caller.user_id(), caller.workspace, None, false)
                    .await?;
            let query = query.map(|q| q.to_lowercase());
            let mut matching: Vec<_> = members
                .into_iter()
                .filter(|m| match &query {
                    None => true,
                    Some(q) => {
                        m.user.username.to_lowercase().contains(q)
                            || m.user.display_name.to_lowercase().contains(q)
                    }
                })
                .collect();
            let has_more = matching.len() > MEMBERS_MAX;
            matching.truncate(MEMBERS_MAX);
            let items: Vec<Value> = matching
                .into_iter()
                .map(|m| {
                    json!({
                        "username": m.user.username,
                        "display_name": m.user.display_name,
                        "bot": m.user.bot,
                        "role": m.role,
                    })
                })
                .collect();
            Ok(listed("members", items, Drop::FromEnd, more(has_more)))
        }
    }
}

async fn about(state: &AppState, caller: &AiTokenCaller) -> Result<Answer, Failure> {
    let (workspace, token, expires_at): (String, String, OffsetDateTime) = sqlx::query_as(
        "SELECT w.name, t.name, t.expires_at FROM access_tokens t \
         JOIN workspaces w ON w.id = t.workspace_id WHERE t.id = $1",
    )
    .bind(caller.token.as_uuid())
    .fetch_one(&state.pool)
    .await
    .map_err(AppError::from)?;
    let today = activity::today(&state.pool, state.config.mcp_daily, caller).await?;
    let body = json!({
        "you": {
            "username": caller.user.username,
            "display_name": caller.user.display_name,
        },
        "workspace": { "id": caller.workspace, "name": workspace },
        "token": {
            "name": token,
            "scopes": caller.scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            "private_channels": caller.private_channels,
            "expires_at": rfc3339(expires_at),
        },
        "today": {
            "calls_left": today.calls_left,
            "messages_left": today.messages_left,
        },
        "never_included": "direct messages and group conversations, message requests, \
             other workspaces, deleted messages, files' contents",
    });
    Ok(Answer::of(body, 1))
}

/// Whether a message is shown: not deleted, not a call's record.
fn shown(m: &MessageDto) -> bool {
    !m.deleted && m.call.is_none()
}

/// The member of `caller`'s workspace with `username`, if any: an author filter matches
/// no one outside it.
async fn member_named(
    state: &AppState,
    caller: &AiTokenCaller,
    username: &str,
) -> Result<Option<yapp_domain::UserId>, AppError> {
    let id: Option<Uuid> = sqlx::query_scalar(concat!(
        "SELECT u.id FROM users u JOIN memberships m ON m.user_id = u.id \
         WHERE m.workspace_id = $1 AND lower(u.username) = lower($2) AND ",
        crate::apps::live::known_to!("u.id", "$3"),
    ))
    .bind(caller.workspace.as_uuid())
    .bind(username.trim_start_matches('@'))
    .bind(caller.user_id().as_uuid())
    .fetch_optional(&state.pool)
    .await?;
    Ok(id.map(yapp_domain::UserId::from_uuid))
}

/// Names of the channels in reach, for search results (every hit is in one).
async fn channel_names(
    state: &AppState,
    caller: &AiTokenCaller,
) -> Result<std::collections::HashMap<Uuid, String>, AppError> {
    Ok(reach::in_reach(&state.pool, caller)
        .await?
        .into_iter()
        .map(|c| (c.id, c.name))
        .collect())
}

fn channel_ref(channel: &Reached) -> Value {
    json!({ "id": channel.id(), "name": channel.name() })
}

fn more(has_more: bool) -> Map<String, Value> {
    let mut extra = Map::new();
    extra.insert("has_more".into(), has_more.into());
    extra
}

fn rfc3339(t: OffsetDateTime) -> Value {
    t.format(&Rfc3339).map(Value::String).unwrap_or(Value::Null)
}

/// A message as a tool returns it.
fn message(m: &MessageDto, channel: Option<&str>) -> Value {
    let mut v = json!({
        "id": m.id,
        "channel": { "id": m.channel_id, "name": channel },
        "author": {
            "username": m.author.username,
            "display_name": m.author.display_name,
            "bot": m.author.bot,
        },
        "at": rfc3339(m.created_at),
        "edited": m.edited_at.is_some(),
        "text": m.body,
        "link": format!("yapp://message/{}", m.id),
    });
    let fields = v.as_object_mut();
    let Some(fields) = fields else { return v };
    if let Some(thread) = &m.thread {
        fields.insert("replies".into(), thread.reply_count.into());
    }
    if let Some(root) = m.thread_root {
        fields.insert("in_thread_of".into(), json!(root));
    }
    if let Some(reply) = &m.reply_to {
        fields.insert("reply_to".into(), json!(reply.id));
    }
    if !m.attachments.is_empty() {
        let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
        fields.insert("files".into(), json!(names));
    }
    if let Some(title) = m.forum_post.as_ref().and_then(|p| p.title.as_deref()) {
        fields.insert("forum_title".into(), title.into());
    }
    if let Some(poll) = &m.poll {
        let options: Vec<&str> = poll.options.iter().map(|o| o.text.as_str()).collect();
        fields.insert("poll_options".into(), json!(options));
    }
    if m.forwarded.is_some() {
        fields.insert("forwarded".into(), true.into());
    }
    v
}

/// Which end of a list goes when an answer is too long.
#[derive(Clone, Copy)]
enum Drop {
    FromStart,
    FromEnd,
}

/// An answer holding `items` under `key`, with `extra` beside it, cut to fit
/// [`MAX_ANSWER_BYTES`] once encoded in the response (where it's text inside JSON, so
/// measured as such), saying so when it was cut.
fn listed(key: &str, mut items: Vec<Value>, drop: Drop, mut extra: Map<String, Value>) -> Answer {
    let encoded = |v: &Value| {
        serde_json::to_string(&v.to_string())
            .map(|s| s.len() + 1)
            .unwrap_or(usize::MAX)
    };
    let budget = MAX_ANSWER_BYTES
        - ENVELOPE_BYTES
        - extra
            .values()
            .map(encoded)
            .sum::<usize>()
            .min(MAX_ANSWER_BYTES / 2);
    let mut total: usize = items.iter().map(encoded).sum();
    let mut left_out = 0usize;
    while total > budget && !items.is_empty() {
        let gone = match drop {
            Drop::FromStart => items.remove(0),
            Drop::FromEnd => items.pop().unwrap_or(Value::Null),
        };
        total -= encoded(&gone);
        left_out += 1;
    }
    if left_out > 0 {
        extra.insert(
            "cut".into(),
            format!("{left_out} more left out to keep this answer under 64 KiB").into(),
        );
    }
    let count = items.len();
    extra.insert(key.into(), Value::Array(items));
    Answer::of(Value::Object(extra), count)
}

/// The text block a tool answers with: the warning, then the answer as JSON.
pub(super) fn text(body: &Value) -> String {
    format!("{DATA_WARNING}\n\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_in_our_own_words() {
        let args = |v: Value| v.as_object().unwrap().clone();
        let secret = "secret-arg-1d9";
        for (tool, a) in [
            (AiTool::ListChannels, json!({ secret: 1 })),
            (AiTool::SearchMessages, json!({})),
            (AiTool::SearchMessages, json!({ "query": 5 })),
            (AiTool::SearchMessages, json!({ "query": "x", "limit": 21 })),
            (AiTool::SearchMessages, json!({ "query": "x", "limit": 0 })),
            (
                AiTool::SearchMessages,
                json!({ "query": "x", "channel": secret }),
            ),
            (AiTool::ReadChannel, json!({ "channel": secret })),
            (AiTool::ReadChannel, json!({})),
            (
                AiTool::ReadThread,
                json!({ "channel": Uuid::nil().to_string() }),
            ),
        ] {
            let why = parse(tool, &args(a.clone())).unwrap_err();
            assert!(!why.contains(secret), "{tool:?} {a}: {why}");
        }
        let ok = parse(AiTool::SearchMessages, &args(json!({ "query": "venue" }))).unwrap();
        assert_eq!(ok.wants(), u32::from(SEARCH_DEFAULT));
        let ok = parse(
            AiTool::ReadChannel,
            &args(json!({ "channel": Uuid::nil().to_string(), "limit": 50 })),
        )
        .unwrap();
        assert_eq!(ok.wants(), 50);
    }

    #[test]
    fn every_definition_says_its_data_is_data() {
        for tool in AiTool::ALL {
            let d = definition(tool);
            assert!(d["description"].as_str().unwrap().contains(DATA_WARNING));
            assert_eq!(d["inputSchema"]["additionalProperties"], false);
            assert_eq!(d["annotations"]["readOnlyHint"], true);
        }
    }

    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let big = "x".repeat(10_000);
        let items: Vec<Value> = (0..20).map(|i| json!({ "i": i, "text": big })).collect();
        let a = listed("messages", items, Drop::FromStart, more(true));
        assert!(a.count < 20 && a.count > 0);
        let text = text(&a.body);
        assert!(serde_json::to_string(&text).unwrap().len() <= MAX_ANSWER_BYTES);
        assert!(a.body["cut"].as_str().unwrap().contains("left out"));
        // The oldest went: the newest is still last.
        assert_eq!(
            a.body["messages"].as_array().unwrap().last().unwrap()["i"],
            19
        );
    }
}
