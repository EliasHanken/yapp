//! Server-side search (M1 slice 8): every channel you can read, not only what's cached.
//! A hit can be brought into view by loading history back to it, so the channel shows
//! one unbroken stretch from the hit to the newest message.

use yapp_domain::{ChannelId, MessageId, Seq, UserId, WorkspaceId};
use yapp_protocol::http::SearchResponse;

use crate::client::ClientHandle;
use crate::error::ClientError;

/// How many pages of older history [`ClientHandle::reveal`] loads at most (each up to
/// the API's page size), so a hit years back doesn't download a whole channel.
pub const MAX_REVEAL_PAGES: usize = 20;

/// What [`ClientHandle::reveal`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revealed {
    /// Cached now, with this local id, in one unbroken stretch to the newest message.
    Here(i64),
    /// Further back than [`MAX_REVEAL_PAGES`] pages.
    TooFarBack,
    /// Newer than what's cached (it arrives with the live updates), or gone.
    NotHereYet,
}

/// Where to search: everywhere you can read, or narrowed to a workspace or channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchScope {
    pub workspace: Option<WorkspaceId>,
    pub channel: Option<ChannelId>,
    /// Only messages by this person.
    pub author: Option<UserId>,
}

/// How recently a message was sent, for `when:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Today,
    /// Today and the six days before it.
    Week,
    /// Today and the 29 days before it.
    Month,
}

impl Sent {
    pub const ALL: [Sent; 3] = [Sent::Today, Sent::Week, Sent::Month];

    /// The word after `when:`.
    pub fn word(self) -> &'static str {
        match self {
            Sent::Today => "today",
            Sent::Week => "week",
            Sent::Month => "month",
        }
    }

    /// How many days before today it goes back.
    pub fn days_back(self) -> i64 {
        match self {
            Sent::Today => 0,
            Sent::Week => 6,
            Sent::Month => 29,
        }
    }
}

/// What someone typed into search: its words, and the `from:`, `in:` and `when:` filters
/// in it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ParsedQuery {
    /// The words, single-spaced.
    pub text: String,
    /// `from:alice` or `from:@alice`: by this username (lowercased).
    pub from: Option<String>,
    /// `in:general` or `in:#general`: in the channel of this name (lowercased).
    pub channel: Option<String>,
    /// `when:today`, `when:week` or `when:month`. When a day starts is the caller's to
    /// say ([`ClientHandle::search_since`]): client-core knows no time zone.
    pub when: Option<Sent>,
}

impl ParsedQuery {
    pub fn parse(input: &str) -> Self {
        let mut parsed = Self::default();
        let mut words = Vec::new();
        for token in input.split_whitespace() {
            let filter = token.split_once(':').and_then(|(key, value)| {
                let key = key.to_lowercase();
                let value = value.trim_start_matches(['@', '#']).to_lowercase();
                (!value.is_empty()).then_some((key, value))
            });
            match filter {
                Some((key, value)) if key == "from" => parsed.from = Some(value),
                Some((key, value)) if key == "in" => parsed.channel = Some(value),
                Some((key, value)) if key == "when" => {
                    match Sent::ALL.into_iter().find(|s| s.word() == value) {
                        Some(sent) => parsed.when = Some(sent),
                        None => words.push(token),
                    }
                }
                _ => words.push(token),
            }
        }
        parsed.text = words.join(" ");
        parsed
    }

    /// Does it narrow anything (so it means something without words)?
    pub fn has_filters(&self) -> bool {
        self.from.is_some() || self.channel.is_some() || self.when.is_some()
    }
}

impl ClientHandle {
    /// Messages matching every word of `query` (each as a word or its start), newest
    /// first; `before` pages back from a hit. `from:` and `in:` in it narrow `scope` (a
    /// name you don't know, or no words, finds nothing). Needs a connection.
    pub async fn search_messages(
        &self,
        query: &str,
        scope: SearchScope,
        before: Option<MessageId>,
    ) -> Result<SearchResponse, ClientError> {
        let parsed = ParsedQuery::parse(query);
        let nothing = SearchResponse {
            messages: Vec::new(),
            has_more: false,
        };
        let Some(scope) = self.narrow(&parsed, scope)? else {
            return Ok(nothing);
        };
        if parsed.text.is_empty() {
            return Ok(nothing);
        }
        Ok(self.shared.api.search(&parsed.text, scope, before).await?)
    }

    /// `scope` narrowed by `parsed`'s filters, or `None` if one names nobody or no
    /// channel you have. A channel name in several workspaces means the one in
    /// `scope.workspace` if set, else the first.
    fn narrow(
        &self,
        parsed: &ParsedQuery,
        mut scope: SearchScope,
    ) -> Result<Option<SearchScope>, ClientError> {
        if let Some(username) = &parsed.from {
            let Some(id) = self.shared.cache.user_id_by_username(username)? else {
                return Ok(None);
            };
            scope.author = Some(id);
        }
        if let Some(name) = &parsed.channel {
            let workspaces = self.workspaces()?;
            let mut named = workspaces
                .iter()
                .filter(|w| scope.workspace.is_none_or(|ws| ws == w.id))
                .flat_map(|w| &w.channels)
                .filter(|c| c.name == *name);
            let Some(channel) = named.next() else {
                return Ok(None);
            };
            scope.channel = Some(channel.id);
        }
        Ok(Some(scope))
    }

    /// Load `channel`'s history back to `message` (at `seq`) so it can be shown.
    pub async fn reveal(
        &self,
        channel: ChannelId,
        message: MessageId,
        seq: Seq,
    ) -> Result<Revealed, ClientError> {
        if !self.load_back_to(channel, seq).await? {
            return Ok(Revealed::TooFarBack);
        }
        let local = self.shared.cache.local_id_of(message)?;
        Ok(local.map_or(Revealed::NotHereYet, Revealed::Here))
    }

    /// Load `channel`'s history back to the first message you haven't read. `false` when
    /// it's further back than [`MAX_REVEAL_PAGES`] pages (what was loaded stays).
    pub async fn load_unread(&self, channel: ChannelId) -> Result<bool, ClientError> {
        let read = self.read_up_to(channel)?;
        let first =
            Seq::try_from(read.get() + 1).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        self.load_back_to(channel, first).await
    }

    /// Load `channel`'s history back to `seq`, or to its start. `false` when that's more
    /// than [`MAX_REVEAL_PAGES`] pages.
    async fn load_back_to(&self, channel: ChannelId, seq: Seq) -> Result<bool, ClientError> {
        for _ in 0..=MAX_REVEAL_PAGES {
            let reached = match self.shared.cache.older_cursor(channel)? {
                None => true,
                Some(start) => start <= seq,
            };
            if reached && self.shared.cache.has_sent_messages(channel)? {
                return Ok(true);
            }
            if self.load_older(channel).await? == 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, from: Option<&str>, channel: Option<&str>) -> ParsedQuery {
        ParsedQuery {
            text: text.into(),
            from: from.map(Into::into),
            channel: channel.map(Into::into),
            when: None,
        }
    }

    #[test]
    fn filters_come_out_and_the_words_stay() {
        assert_eq!(
            ParsedQuery::parse("release notes"),
            q("release notes", None, None)
        );
        assert_eq!(
            ParsedQuery::parse("  release  from:Alice  in:#General notes "),
            q("release notes", Some("alice"), Some("general"))
        );
        assert_eq!(ParsedQuery::parse("from:@bob"), q("", Some("bob"), None));
        assert_eq!(
            ParsedQuery::parse("from:a from:b"),
            q("", Some("b"), None),
            "the last one counts"
        );
        assert_eq!(
            ParsedQuery::parse("from: in:"),
            q("from: in:", None, None),
            "empty filters are words"
        );
        assert_eq!(ParsedQuery::parse("FROM:x"), q("", Some("x"), None));
    }

    #[test]
    fn when_takes_the_words_it_knows() {
        let parsed = ParsedQuery::parse("plan When:Week");
        assert_eq!(
            (parsed.text.as_str(), parsed.when),
            ("plan", Some(Sent::Week))
        );
        assert!(parsed.has_filters());
        assert_eq!(
            ParsedQuery::parse("when:someday"),
            q("when:someday", None, None)
        );
    }
}
