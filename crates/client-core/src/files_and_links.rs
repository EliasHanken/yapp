//! What was lately brought to a channel: its latest files and links, from the server,
//! for the details panel.

use std::collections::HashSet;
use std::ops::Range;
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

/// The places on the web that `body` names, as `[words](address)` or as an address by
/// itself, each once: not what stands in code.
pub fn links(body: &str) -> Vec<format::Destination> {
    let mut to: Vec<format::Destination> = Vec::new();
    for segment in format::segments(body) {
        let found = match &segment.style.link {
            Some(link) => vec![&**link],
            None if segment.style.code || segment.style.marker => continue,
            None => addresses(body, segment.range),
        };
        for address in found {
            let web = WEB.iter().any(|scheme| address.starts_with(scheme));
            if let Some(there) = format::destination(address).filter(|_| web)
                && !to.contains(&there)
            {
                to.push(there);
            }
        }
    }
    to
}

const WEB: [&str; 2] = ["https://", "http://"];

/// The addresses that start in `part` of `body`, not in the middle of a word, each up to
/// the next space and without the sentence's own marks after it.
fn addresses(body: &str, part: Range<usize>) -> Vec<&str> {
    let starts = body[part.clone()].match_indices("http");
    let starts = starts.map(|(at, _)| part.start + at).filter(|at| {
        let in_a_word = body[..*at].ends_with(|c: char| c.is_alphanumeric());
        !in_a_word && WEB.iter().any(|scheme| body[*at..].starts_with(scheme))
    });
    starts
        .map(|at| {
            let rest = &body[at..];
            let address = &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())];
            let end = |c: char| ".,;:!?'\"*_>".contains(c);
            match address.contains('(') {
                true => address.trim_end_matches(end),
                false => address.trim_end_matches(|c| end(c) || c == ')'),
            }
        })
        .collect()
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
        assert!(hosts("`https://code.example` mail@post.example xhttps://a.example").is_empty());
    }
}
