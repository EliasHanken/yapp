//! What the tests here are made of: messages, items and a server that answers as told.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use time::OffsetDateTime;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use yapp_domain::{
    ChannelId, ClientMessageId, DocId, DocMentionId, MessageId, Seq, UserId, WorkspaceId,
};
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::inbox::{InboxItemDto, InboxKind, InboxResponse};

pub(crate) fn seq(n: i64) -> Seq {
    Seq::try_from(n).unwrap()
}

pub(crate) fn at(second: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_766_000_000 + second).unwrap()
}

pub(crate) fn user(name: &str) -> UserDto {
    UserDto {
        id: UserId::new(),
        username: name.into(),
        display_name: name.to_uppercase(),
        avatar: None,
        bot: false,
    }
}

pub(crate) fn message(channel: ChannelId, author: &UserDto, n: i64) -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        id: MessageId::new(),
        channel_id: channel,
        seq: Some(seq(n)),
        author: author.clone(),
        client_message_id: ClientMessageId::new(),
        body: format!("@me number {n}"),
        created_at: at(n),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: Vec::new(),
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        components: Vec::new(),
        poll: None,
        event: None,
        play: None,
        ask: None,
        silent: false,
        link_cards: None,
    }
}

/// The `n`th reply in the thread under `root`, only there.
pub(crate) fn reply(channel: ChannelId, author: &UserDto, root: MessageId, n: i64) -> MessageDto {
    MessageDto {
        seq: None,
        thread_root: Some(root),
        thread_seq: Some(seq(n)),
        ..message(channel, author, n)
    }
}

pub(crate) fn item(message: MessageDto) -> InboxItemDto {
    InboxItemDto {
        kind: InboxKind::Mention,
        since: message.created_at,
        event_at: None,
        seen: false,
        done_at: None,
        message,
    }
}

/// `by` mentioned you in the page Raid plan of `workspace`, at the `n`th second.
pub(crate) fn doc_mention(workspace: WorkspaceId, by: &UserDto, n: i64) -> DocMentionDto {
    DocMentionDto {
        id: DocMentionId::new(),
        doc_id: DocId::new(),
        workspace_id: workspace,
        title: "Raid plan".into(),
        thread: None,
        by: Some(by.clone()),
        line: format!("@me brings {n} potions"),
        at: at(n),
        done: false,
    }
}

pub(crate) fn listing(items: &[InboxItemDto]) -> String {
    let answer = InboxResponse {
        items: items.to_vec(),
        next_cursor: None,
        done: Vec::new(),
    };
    serde_json::to_string(&answer).unwrap()
}

/// A request the [`FakeServer`] got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    /// Method and path.
    pub(crate) what: String,
    pub(crate) body: String,
}

/// A server on this computer that notes what it's asked and answers as `answer` says:
/// a status and a body.
pub(crate) struct FakeServer {
    pub(crate) origin: url::Url,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl FakeServer {
    pub(crate) async fn start(
        answer: impl Fn(&Asked) -> (u16, String) + Send + Sync + 'static,
    ) -> FakeServer {
        FakeServer::start_slow(std::time::Duration::ZERO, answer).await
    }

    /// One that answers only `wait` after it was asked.
    pub(crate) async fn start_slow(
        wait: std::time::Duration,
        answer: impl Fn(&Asked) -> (u16, String) + Send + Sync + 'static,
    ) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let notes = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut got = Vec::new();
                let request = loop {
                    let mut part = [0u8; 4096];
                    let n = socket.read(&mut part).await.unwrap_or(0);
                    got.extend_from_slice(&part[..n]);
                    if let Some(request) = whole(&got) {
                        break Some(request);
                    }
                    if n == 0 {
                        break None;
                    }
                };
                let Some(request) = request else { continue };
                let (status, body) = answer(&request);
                notes.lock().unwrap().push(request);
                tokio::time::sleep(wait).await;
                let text = format!(
                    "HTTP/1.1 {status} Told\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(text.as_bytes()).await;
            }
        });
        FakeServer {
            origin: origin.parse().unwrap(),
            asked,
        }
    }

    pub(crate) fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// The bodies of the requests for `what`, in order.
    pub(crate) fn bodies(&self, what: &str) -> Vec<String> {
        (self.asked().into_iter())
            .filter(|a| a.what.starts_with(what))
            .map(|a| a.body)
            .collect()
    }
}

fn whole(got: &[u8]) -> Option<Asked> {
    let text = std::str::from_utf8(got).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let length = (head.lines())
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, n)| n.trim().parse().unwrap());
    let what = head.lines().next()?.rsplit_once(' ')?.0.to_owned();
    (body.len() >= length).then(|| Asked {
        what,
        body: body.to_owned(),
    })
}
