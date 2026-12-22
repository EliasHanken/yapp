//! Search's filters, `from:`, `in:` and `when:`, as the buttons under the field write
//! them and as they're typed: the one being typed at the end offers what it can be
//! completed with.

use jiff::Zoned;
use yapp_client_core::{ParsedQuery, Sent};
use yapp_protocol::http::UserDto;

use super::ChannelEntry;
use crate::icons::Icon;

/// How many people or channels are offered at once.
const MAX_CHOICES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    From,
    In,
    When,
}

impl Filter {
    pub(super) const ALL: [Filter; 3] = [Filter::From, Filter::In, Filter::When];

    fn key(self) -> &'static str {
        match self {
            Filter::From => "from",
            Filter::In => "in",
            Filter::When => "when",
        }
    }

    /// Over the choices offered for it.
    pub(super) fn title(self) -> &'static str {
        match self {
            Filter::From => "Messages from",
            Filter::In => "Messages in",
            Filter::When => "Sent",
        }
    }

    /// When nothing can be offered for what's typed.
    pub(super) fn nothing(self) -> &'static str {
        match self {
            Filter::From => "Type someone's username",
            Filter::In => "Type a channel's name",
            Filter::When => "Try today, week or month",
        }
    }

    /// Its button's words, naming what `query` narrows it to.
    pub(super) fn button(self, query: &ParsedQuery, people: &[UserDto]) -> String {
        match self {
            Filter::From => match &query.from {
                Some(username) => {
                    let known = people.iter().find(|p| p.username == *username);
                    let name = known.map_or(username, |p| &p.display_name);
                    format!("From {name}")
                }
                None => "From".into(),
            },
            Filter::In => match &query.channel {
                Some(name) => format!("In #{name}"),
                None => "In".into(),
            },
            Filter::When => query.when.map_or("When".into(), |sent| label(sent).into()),
        }
    }

    pub(super) fn is_set(self, query: &ParsedQuery) -> bool {
        match self {
            Filter::From => query.from.is_some(),
            Filter::In => query.channel.is_some(),
            Filter::When => query.when.is_some(),
        }
    }
}

fn label(sent: Sent) -> &'static str {
    match sent {
        Sent::Today => "Today",
        Sent::Week => "Past 7 days",
        Sent::Month => "Past 30 days",
    }
}

/// Something a filter can be completed with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    pub filter: Filter,
    /// What goes after the colon.
    pub value: String,
    pub label: String,
    pub detail: Option<String>,
    pub icon: Icon,
    /// Drawn with their picture, if it's a person.
    pub person: Option<UserDto>,
}

/// `query` with `filter`'s old value gone and `filter:` at its end, to be completed.
pub(super) fn begin(query: &str, filter: Filter) -> String {
    let mut words: Vec<&str> = query
        .split_whitespace()
        .filter(|w| split(w).is_none_or(|(f, _)| f != filter))
        .collect();
    let start = format!("{}:", filter.key());
    words.push(&start);
    words.join(" ")
}

/// The filter being typed at the end of `query` and its value so far. A space after it
/// finishes it.
pub(super) fn being_typed(query: &str) -> Option<(Filter, &str)> {
    split(query.rsplit(char::is_whitespace).next()?)
}

/// `query` with the filter being typed completed as `choice`, ready for more words.
pub(super) fn complete(query: &str, choice: &Choice) -> String {
    let start = query
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let done = format!("{}:{} ", choice.filter.key(), choice.value);
    format!("{}{done}", &query[..start])
}

fn split(word: &str) -> Option<(Filter, &str)> {
    let (key, value) = word.split_once(':')?;
    let filter = Filter::ALL
        .into_iter()
        .find(|f| f.key().eq_ignore_ascii_case(key))?;
    Some((filter, value.trim_start_matches(['@', '#'])))
}

/// The people whose name or username `typed` starts a word of.
pub(super) fn people(typed: &str, everyone: &[UserDto]) -> Vec<Choice> {
    let typed = typed.to_lowercase();
    let starts = |name: &str| {
        name.to_lowercase()
            .split_whitespace()
            .any(|word| word.starts_with(&typed))
    };
    everyone
        .iter()
        .filter(|p| typed.is_empty() || starts(&p.display_name) || starts(&p.username))
        .take(MAX_CHOICES)
        .map(|p| Choice {
            filter: Filter::From,
            value: p.username.clone(),
            label: p.display_name.clone(),
            detail: Some(format!("@{}", p.username)),
            icon: Icon::Profile,
            person: Some(p.clone()),
        })
        .collect()
}

/// The channels whose name has `typed` in it, a name shared by several workspaces once
/// (`in:` means them all).
pub(super) fn channels(typed: &str, everywhere: &[ChannelEntry]) -> Vec<Choice> {
    let typed = typed.to_lowercase();
    let mut choices: Vec<Choice> = Vec::new();
    for entry in everywhere {
        let Some(name) = entry.channel_name().filter(|n| n.contains(&typed)) else {
            continue;
        };
        if let Some(shared) = choices.iter_mut().find(|c| c.value == name) {
            shared.detail = None;
        } else if choices.len() < MAX_CHOICES {
            choices.push(Choice {
                filter: Filter::In,
                value: name.to_owned(),
                label: entry.label.clone(),
                detail: Some(entry.context.clone()),
                icon: entry.icon(),
                person: None,
            });
        }
    }
    choices
}

pub(super) fn times(typed: &str) -> Vec<Choice> {
    let typed = typed.to_lowercase();
    Sent::ALL
        .into_iter()
        .filter(|sent| sent.word().starts_with(&typed))
        .map(|sent| Choice {
            filter: Filter::When,
            value: sent.word().into(),
            label: label(sent).into(),
            detail: None,
            icon: Icon::Pending,
            person: None,
        })
        .collect()
}

/// The first moment `sent` takes in at `now`, in Unix milliseconds: the start of a day
/// here.
pub(super) fn since(sent: Sent, now: &Zoned) -> Option<i64> {
    let first = now
        .date()
        .checked_sub(jiff::Span::new().days(sent.days_back()))
        .ok()?;
    let start = first.to_zoned(now.time_zone().clone()).ok()?;
    Some(start.timestamp().as_millisecond())
}

#[cfg(test)]
mod tests {
    use yapp_domain::{ChannelId, UserId};

    use super::super::EntryKind;
    use super::*;

    fn person(username: &str, display: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: display.into(),
            avatar: None,
            bot: false,
        }
    }

    fn channel(name: &str, workspace: &str) -> ChannelEntry {
        ChannelEntry {
            id: ChannelId::new(),
            label: format!("#{name}"),
            context: workspace.into(),
            kind: EntryKind::Channel(Icon::Channel),
        }
    }

    fn values(choices: &[Choice]) -> Vec<&str> {
        choices.iter().map(|c| c.value.as_str()).collect()
    }

    #[test]
    fn a_button_writes_its_filter_at_the_end_in_place_of_an_old_one() {
        assert_eq!(begin("", Filter::From), "from:");
        assert_eq!(begin("the plan ", Filter::In), "the plan in:");
        assert_eq!(
            begin("From:@mira plan in:design", Filter::From),
            "plan in:design from:"
        );
    }

    #[test]
    fn the_last_word_is_a_filter_being_typed_until_a_space() {
        assert_eq!(being_typed("plan from:"), Some((Filter::From, "")));
        assert_eq!(being_typed("IN:#des"), Some((Filter::In, "des")));
        assert_eq!(being_typed("from:mira "), None);
        assert_eq!(being_typed("see http://x"), None);
        assert_eq!(being_typed(""), None);
    }

    #[test]
    fn choosing_completes_it_and_leaves_room_for_words() {
        let everyone = [person("mira", "Mira Berg"), person("tom", "Tom")];
        let choice = &people("be", &everyone)[0];
        assert_eq!(complete("plan from:be", choice), "plan from:mira ");
        assert_eq!(complete("from:", choice), "from:mira ");
    }

    #[test]
    fn people_are_found_by_either_name_and_channels_once() {
        let everyone = [person("mira", "Mira Berg"), person("tom", "Bo")];
        assert_eq!(values(&people("", &everyone)), ["mira", "tom"]);
        assert_eq!(values(&people("b", &everyone)), ["mira", "tom"]);
        assert_eq!(values(&people("tom", &everyone)), ["tom"]);
        let everywhere = [
            channel("general", "Home"),
            channel("design", "Work"),
            channel("general", "Work"),
        ];
        let found = channels("e", &everywhere);
        assert_eq!(values(&found), ["general", "design"]);
        assert_eq!(found[0].detail, None, "in both workspaces");
        assert_eq!(found[1].detail.as_deref(), Some("Work"));
        assert_eq!(values(&times("")), ["today", "week", "month"]);
        assert_eq!(values(&times("w")), ["week"]);
    }

    #[test]
    fn a_button_says_what_it_narrows_to() {
        let everyone = [person("mira", "Mira Berg")];
        let says = |query: &str| {
            let query = ParsedQuery::parse(query);
            Filter::ALL.map(|f| f.button(&query, &everyone))
        };
        assert_eq!(says("plan"), ["From", "In", "When"]);
        assert_eq!(
            says("from:mira in:design when:week"),
            ["From Mira Berg", "In #design", "Past 7 days"]
        );
    }

    #[test]
    fn days_start_at_midnight_here() {
        let now: Zoned = "2026-12-22T09:00[Europe/Oslo]".parse().unwrap();
        let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap().as_millisecond();
        let midnight = |s| since(s, &now).unwrap();
        assert_eq!(midnight(Sent::Today), at("2026-12-21T23:00:00Z"));
        assert_eq!(midnight(Sent::Week), at("2026-12-15T23:00:00Z"));
        assert_eq!(midnight(Sent::Month), at("2026-11-22T23:00:00Z"));
    }
}
