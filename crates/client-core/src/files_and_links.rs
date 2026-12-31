//! What was lately brought to a channel: its latest files and links, from the server,
//! for the details panel.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId, Seq, UserId};
use yapp_protocol::http::{MessageDto, UserDto};

use crate::client::ClientHandle;
use crate::error::Result;
use crate::format;

/// The most listed.
const LISTED: usize = 30;

/// A file or a link in a channel, and the message that brought it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Find {
    pub message: MessageId,
    pub seq: Seq,
    pub author: UserDto,
    pub at: OffsetDateTime,
    pub what: Brought,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Brought {
    File(String),
    Link(format::Destination),
}

/// The files and links in `messages` (newest first), but not from those `blocked`. A
/// place linked to again and again is listed once, where it last was.
fn finds(messages: Vec<MessageDto>, blocked: impl Fn(UserId) -> bool) -> Vec<Find> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for m in messages {
        let Some(seq) = m.seq.filter(|_| !m.deleted && !blocked(m.author.id)) else {
            continue;
        };
        let files =
            (m.attachments.iter().filter(|a| !a.sticker)).map(|a| Brought::File(a.name.clone()));
        let links = links(&m.body)
            .into_iter()
            .filter(|link| seen.insert(link.address.clone()))
            .map(Brought::Link);
        let brought: Vec<Brought> = files.chain(links).collect();
        found.extend(brought.into_iter().map(|what| Find {
            message: m.id,
            seq,
            author: m.author.clone(),
            at: m.created_at,
            what,
        }));
    }
    found.truncate(LISTED);
    found
}

/// The places on the web that `body` links to, each once.
pub fn links(body: &str) -> Vec<format::Destination> {
    let mut to: Vec<format::Destination> = Vec::new();
    for segment in format::segments(body) {
        let web = (segment.style.link).filter(|address| !address.starts_with("mailto:"));
        if let Some(there) = web.and_then(|address| format::destination(&address))
            && !to.contains(&there)
        {
            to.push(there);
        }
    }
    to
}

impl ClientHandle {
    /// Whether the server lists a channel's latest files and links
    /// (`files_and_links.v1`), as of the last connection; false until connected once.
    pub fn server_lists_files_and_links(&self) -> bool {
        (self.shared.server_files_and_links).load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server lists them, for an app's
    /// tests without one.
    #[cfg(feature = "testing")]
    pub fn pretend_files_and_links(&self, has: bool) {
        (self.shared.server_files_and_links).store(has, Ordering::Relaxed);
    }

    /// The latest files and links in `channel`, newest first; not from people you've
    /// blocked.
    pub async fn files_and_links(&self, channel: ChannelId) -> Result<Vec<Find>> {
        let messages = self.shared.api.files_and_links(channel).await?;
        Ok(finds(messages, |author| {
            self.shared.blocks.contains(author)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(body: &str) -> Vec<String> {
        links(body).into_iter().map(|l| l.host).collect()
    }

    #[test]
    fn a_message_s_links_are_those_it_shows() {
        assert_eq!(
            hosts("see https://a.example/x and [prices](https://b.example), https://a.example/x"),
            ["a.example", "b.example"],
            "each once"
        );
        let one = |body: &str| {
            links(body)
                .into_iter()
                .map(|l| l.address)
                .collect::<Vec<_>>()
        };
        assert_eq!(one("(see https://a.example/b)."), ["https://a.example/b"]);
        assert_eq!(
            one("https://a.example/wiki/Tide_(sea), yes"),
            ["https://a.example/wiki/Tide_(sea)"]
        );
        assert_eq!(one("www.a.example"), ["https://www.a.example/"]);
        assert!(hosts("`https://code.example` mail@post.example xhttps://a.example").is_empty());
    }
}
