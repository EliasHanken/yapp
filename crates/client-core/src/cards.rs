//! What a card in a message (`message_cards.v1`) or a widget says to the person reading
//! it. A bot sends ids; what this reader sees for them comes only from what their own
//! app already holds: who can read this channel, and the channels they have. For anyone
//! or anything else it says no more than that there is something. Pure, so every app
//! says the same.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use time::{Duration, OffsetDateTime};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::lines::Line;
use yapp_protocol::panels::{PanelRow, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::cache::ChannelSummary;
use crate::running::Running;

/// The most people drawn in one group; the rest are counted.
pub const MOST_SHOWN: usize = 12;

/// What stands for a channel the reader can't see: private, gone, or in another
/// workspace, all alike, so it doesn't tell which.
pub const NO_CHANNEL: &str = "A channel you can't see";

/// What stands for a person the reader can't see.
pub const SOMEONE_ELSE: &str = "Someone else";

/// Who is reading, and what they may be shown.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    /// Who can read the channel the card is in; `None` while that isn't known here.
    pub people: Option<&'a [UserDto]>,
    /// The channels the reader has in the card's workspace.
    pub channels: &'a [ChannelSummary],
    pub you: UserId,
    pub now: OffsetDateTime,
    /// How far the server's clock is ahead of this one's, for what runs by itself.
    pub ahead: Duration,
    pub zone: &'a TimeZone,
}

/// A group of people as one reader sees it.
#[derive(Debug, PartialEq, Eq)]
pub struct Group<'a> {
    /// Drawn with picture and name, in the bot's order.
    pub shown: Vec<&'a UserDto>,
    /// What stands for the rest: "and 3 more", "1 person not in this channel".
    pub rest: Option<String>,
}

impl<'a> Reader<'a> {
    /// The people `ids` are, as far as this reader may know them.
    pub fn group(&self, ids: &[UserId]) -> Group<'a> {
        let Some(people) = self.people else {
            return Group {
                shown: Vec::new(),
                rest: Some(count(ids.len())),
            };
        };
        let here: Vec<&UserDto> = ids
            .iter()
            .filter_map(|id| people.iter().find(|p| p.id == *id))
            .collect();
        let elsewhere = ids.len() - here.len();
        let more = here.len().saturating_sub(MOST_SHOWN);
        let rest = match (more, elsewhere) {
            (0, 0) => None,
            (0, n) => Some(format!("{} not in this channel", count(n))),
            (more, 0) => Some(format!("and {more} more")),
            (more, n) => Some(format!("and {more} more, {} not in this channel", count(n))),
        };
        Group {
            shown: here.into_iter().take(MOST_SHOWN).collect(),
            rest,
        }
    }

    /// Person `id`, if this reader may know them.
    pub fn person(&self, id: UserId) -> Option<&'a UserDto> {
        self.people?.iter().find(|p| p.id == id)
    }

    /// What a row is about: its title, or else its person.
    pub fn row_name(&self, row: &'a PanelRow) -> &'a str {
        match (&row.title, row.person) {
            (Some(title), _) => title,
            (None, Some(id)) => self.person(id).map_or(SOMEONE_ELSE, name),
            (None, None) => "",
        }
    }

    /// How far a row that runs by itself is now.
    pub fn running(&self, row: &PanelRow) -> Option<Running> {
        let now = self.now.saturating_add(self.ahead);
        row.runs.as_ref().map(|runs| Running::at(now, runs))
    }

    /// Whether a row is about the reader.
    pub fn is_you(&self, row: &PanelRow) -> bool {
        row.person == Some(self.you)
    }

    /// Those of `ids` this reader's list of people, once here, doesn't have: they may
    /// have joined since it was fetched.
    pub fn unknown(&self, ids: &[UserId]) -> Vec<UserId> {
        let Some(people) = self.people else {
            return Vec::new();
        };
        (ids.iter().copied())
            .filter(|id| people.iter().all(|p| p.id != *id))
            .collect()
    }

    /// Channel `id`, if this reader has it.
    pub fn channel(&self, id: ChannelId) -> Option<&'a ChannelSummary> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// `at` on the reader's clock, and how far off: "Today 21:00, in 2 hours".
    pub fn moment(&self, at: OffsetDateTime) -> String {
        let (Some(then), Some(now)) = (self.civil(at), self.civil(self.now)) else {
            return "At an unknown time".to_owned();
        };
        let days = days_between(now.date(), then.date());
        let day = self.day(at);
        let clock = then.strftime("%H:%M");
        match distance((at - self.now).whole_seconds(), days) {
            Some(off) => format!("{day} {clock}, {off}"),
            None => format!("{day} {clock}"),
        }
    }

    /// The day `at` is on: "Today", "Fri 2 Oct".
    pub fn day(&self, at: OffsetDateTime) -> String {
        let (Some(then), Some(now)) = (self.civil(at), self.civil(self.now)) else {
            return "An unknown day".to_owned();
        };
        match days_between(now.date(), then.date()) {
            0 => "Today".to_owned(),
            1 => "Tomorrow".to_owned(),
            -1 => "Yesterday".to_owned(),
            _ if then.year() == now.year() => then.strftime("%a %-d %b").to_string(),
            _ => then.strftime("%a %-d %b %Y").to_string(),
        }
    }

    /// How long ago `at` was, or once that's long, when: "2 minutes ago".
    pub fn ago(&self, at: OffsetDateTime) -> String {
        let days = (self.civil(self.now).zip(self.civil(at)))
            .map_or(0, |(now, then)| days_between(now.date(), then.date()));
        match distance((at - self.now).whole_seconds().min(0), days) {
            Some(off) if off == "now" => "just now".to_owned(),
            Some(off) => off,
            None => self.moment(at),
        }
    }

    /// The same in a word or two, for where there's little room: "2 min", "3 h", "5 d".
    pub fn ago_short(&self, at: OffsetDateTime) -> String {
        let minutes = ((self.now - at).whole_seconds().max(0) + 30) / 60;
        match minutes {
            0 => "now".to_owned(),
            m if m < 60 => format!("{m} min"),
            m if m < 24 * 60 => format!("{} h", (m + 30) / 60),
            m => format!("{} d", m / (24 * 60)),
        }
    }

    /// `at` as short as it can be said: "20:41", "Yesterday 20:41", "Fri 2 Oct 20:41".
    pub fn since(&self, at: OffsetDateTime) -> String {
        let said = self.moment(at);
        // Without how far off it is, which a sentence with "since" says already.
        let said = said.split(',').next().unwrap_or_default();
        said.strip_prefix("Today ").unwrap_or(said).to_owned()
    }

    /// The same with its seconds: "20:41:07".
    pub fn since_to_the_second(&self, at: OffsetDateTime) -> String {
        let seconds = self.civil(at).map_or(0, |at| at.second());
        format!("{}:{seconds:02}", self.since(at))
    }

    fn civil(&self, at: OffsetDateTime) -> Option<jiff::civil::DateTime> {
        let stamp = Timestamp::from_second(at.unix_timestamp()).ok()?;
        Some(stamp.to_zoned(self.zone.clone()).datetime())
    }

    /// All of `nodes` as a screen reader says it: "Starts: Today 21:00, in 2 hours.
    /// Players: 3 of 5. In: Ada, Bo and Cy."
    pub fn spoken(&self, nodes: &[WidgetNode]) -> String {
        let parts: Vec<String> = drawn(nodes).filter_map(|n| self.say(n)).collect();
        let mut said = String::new();
        for part in parts {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(&part);
            if !part.ends_with(['.', '!', '?', ':']) {
                said.push('.');
            }
        }
        said
    }

    /// All of `nodes` as plain text to paste elsewhere: a line for each thing.
    pub fn written(&self, nodes: &[WidgetNode]) -> String {
        let mut lines: Vec<String> = Vec::new();
        for node in drawn(nodes) {
            match node {
                WidgetNode::Text { text, .. } => lines.push(text.clone()),
                WidgetNode::List { items } => {
                    let items = items.iter().filter_map(|item| self.say(item));
                    lines.extend(items.map(|item| format!("- {item}")));
                }
                WidgetNode::KeyValue { rows } => {
                    lines.extend(rows.iter().map(|r| format!("{}: {}", r.key, r.value)));
                }
                WidgetNode::Rows { rows } => lines.extend(rows.iter().map(|r| self.say_row(r))),
                WidgetNode::Lines { sheets } => {
                    for sheet in sheets {
                        lines.push(sheet.title.clone());
                        lines.extend(sheet.lines.iter().map(Line::words));
                    }
                }
                other => lines.extend(self.say(other)),
            }
        }
        lines.join("\n")
    }

    /// All a row says, from left to right: "1, Ada, in 3 games, 14, something's wrong".
    /// Not that it's the reader's own ([`Self::is_you`]): a bot could write the same.
    pub fn say_row(&self, row: &PanelRow) -> String {
        let at = row.at.map(|at| self.moment(at));
        let running = self.running(row).map(|now| now.said);
        let still = row.bar.filter(|_| running.is_none());
        let bar = still.map(|full| format!("{full} %"));
        let parts = [
            row.lead.as_deref(),
            Some(self.row_name(row)),
            row.note.as_deref(),
            row.value.as_deref(),
            row.value_note.as_deref(),
            running.as_deref(),
            at.as_deref(),
            row.tone.and_then(RowTone::word),
            bar.as_deref(),
        ];
        let parts: Vec<&str> = (parts.into_iter().flatten())
            .filter(|part| !part.is_empty())
            .collect();
        parts.join(", ")
    }

    fn say(&self, node: &WidgetNode) -> Option<String> {
        Some(match node {
            WidgetNode::Heading { text } | WidgetNode::Text { text, .. } => text.replace('\n', " "),
            WidgetNode::List { items } => {
                let items: Vec<String> = items.iter().filter_map(|n| self.say(n)).collect();
                items.join(", ")
            }
            WidgetNode::KeyValue { rows } => {
                let rows: Vec<String> = (rows.iter())
                    .map(|r| format!("{}: {}", r.key, r.value))
                    .collect();
                rows.join(". ")
            }
            WidgetNode::Progress { label, value, max } => {
                labelled(label, format!("{value} of {max}"))
            }
            WidgetNode::Time { label, at } => labelled(label, self.moment(*at)),
            WidgetNode::People { label, ids } => {
                let group = self.group(ids);
                let names: Vec<&str> = (group.shown.iter().map(|u| name(u)))
                    .chain(group.rest.as_deref())
                    .collect();
                labelled(label, listed(&names, group.rest.is_some()))
            }
            WidgetNode::Channel { id } => match self.channel(*id) {
                None => NO_CHANNEL.to_owned(),
                Some(c) if c.medium == ChannelMedium::Voice => format!("Voice channel {}", c.name),
                Some(c) => format!("Channel {}", c.name),
            },
            WidgetNode::Rows { rows } => {
                let rows: Vec<String> = rows.iter().map(|r| self.say_row(r)).collect();
                rows.join(". ")
            }
            // Each line says itself (`apps/desktop-gpui`).
            WidgetNode::Lines { sheets } => {
                let titles: Vec<&str> = sheets.iter().map(|s| s.title.as_str()).collect();
                titles.join(", ")
            }
            WidgetNode::Chart(chart) => self.chart(chart).said,
            // A button says itself, and the rest says nothing.
            WidgetNode::Button { .. } | WidgetNode::Divider | WidgetNode::Unknown(_) => {
                return None;
            }
        })
    }
}

/// `nodes` without the words for an app that can't draw what they stand for.
fn drawn(nodes: &[WidgetNode]) -> impl Iterator<Item = &WidgetNode> {
    nodes.iter().filter(|node| !node.stands_in())
}

/// What `person` goes by: their username until they set a name.
pub fn name(person: &UserDto) -> &str {
    match person.display_name.is_empty() {
        true => &person.username,
        false => &person.display_name,
    }
}

/// "1 person", "3 people".
fn count(n: usize) -> String {
    match n {
        1 => "1 person".to_owned(),
        n => format!("{n} people"),
    }
}

fn labelled(label: &Option<String>, what: String) -> String {
    match label {
        Some(label) => format!("{label}: {what}"),
        None => what,
    }
}

/// "Ada, Bo and Cy"; `counted`: the last one is a count, which reads better after a comma.
fn listed(names: &[&str], counted: bool) -> String {
    match names {
        [all @ .., last] if !all.is_empty() && !counted => {
            format!("{} and {last}", all.join(", "))
        }
        names => names.join(", "),
    }
}

/// Whole days from `from` to `to`, by the calendar.
fn days_between(from: Date, to: Date) -> i32 {
    from.until(to).map_or(0, |span| span.get_days())
}

/// How far off something is that is `seconds` ahead (behind, if negative) and `days`
/// away by the calendar; `None` once the date says it better.
fn distance(seconds: i64, days: i32) -> Option<String> {
    let minutes = (seconds.abs() + 30) / 60;
    let (n, unit) = match minutes {
        0 => return Some("now".to_owned()),
        m if m < 60 => (m, "minute"),
        m if m < 24 * 60 => ((m + 30) / 60, "hour"),
        _ if days.abs() <= 30 => (i64::from(days.abs()), "day"),
        _ => return None,
    };
    let plural = if n == 1 { "" } else { "s" };
    Some(match seconds > 0 {
        true => format!("in {n} {unit}{plural}"),
        false => format!("{n} {unit}{plural} ago"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;
    use yapp_domain::{ChannelKind, Seq, WorkspaceId};
    use yapp_protocol::panels::Runs;
    use yapp_protocol::widgets::KeyValueRow;

    static UTC: TimeZone = TimeZone::UTC;
    const NOW: OffsetDateTime = datetime!(2026-12-22 18:00 UTC);

    fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.to_owned(),
            avatar: None,
            bot: false,
        }
    }

    fn channel(name: &str, medium: ChannelMedium) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            name: name.to_owned(),
            kind: ChannelKind::Public,
            medium,
            latest_seq: Seq::ZERO,
            contiguous_seq: Seq::ZERO,
            unread: 0,
            mentions: 0,
            topic: String::new(),
            muted: false,
            muted_until: None,
        }
    }

    fn ids(people: &[UserDto]) -> Vec<UserId> {
        people.iter().map(|p| p.id).collect()
    }

    fn reader<'a>(people: Option<&'a [UserDto]>, zone: &'a TimeZone) -> Reader<'a> {
        Reader {
            people,
            channels: &[],
            you: UserId::new(),
            now: NOW,
            ahead: Duration::ZERO,
            zone,
        }
    }

    #[test]
    fn only_people_the_reader_has_are_named() {
        let here = [person("Ada"), person("Bo")];
        let gone = person("Mallory");
        let r = reader(Some(&here), &UTC);
        let group = r.group(&[here[1].id, gone.id, here[0].id]);
        let names: Vec<&str> = (group.shown.iter())
            .map(|p| p.display_name.as_str())
            .collect();
        assert_eq!(names, ["Bo", "Ada"], "in the bot's order");
        assert_eq!(group.rest.as_deref(), Some("1 person not in this channel"));
        assert_eq!(r.unknown(&[here[0].id, gone.id]), [gone.id]);
        let node = WidgetNode::People {
            label: Some("In".into()),
            ids: vec![here[0].id, gone.id],
        };
        assert_eq!(r.spoken(&[node]), "In: Ada, 1 person not in this channel.");
    }

    #[test]
    fn a_row_says_all_it_shows_and_names_only_who_the_reader_has() {
        let here = [person("Ada")];
        let r = reader(Some(&here), &UTC);
        let full = PanelRow {
            lead: Some("1".into()),
            person: Some(here[0].id),
            note: Some("3 games".into()),
            value: Some("14".into()),
            value_note: Some("since".into()),
            at: Some(datetime!(2026-12-22 17:00 UTC)),
            tone: Some(RowTone::Warning),
            bar: Some(40),
            ..PanelRow::new("ada")
        };
        let hidden = PanelRow {
            person: Some(UserId::new()),
            tone: Some(RowTone::Unknown),
            ..PanelRow::new("x")
        };
        let named = PanelRow {
            title: Some("The mill".into()),
            person: Some(here[0].id),
            ..PanelRow::new("mill")
        };
        let rows = vec![full, hidden, named];
        assert_eq!(
            r.spoken(&[WidgetNode::Rows { rows: rows.clone() }]),
            "1, Ada, 3 games, 14, since, Today 17:00, 1 hour ago, something's wrong, 40 %. \
             Someone else. The mill."
        );
        let heading = WidgetNode::Heading {
            text: "Scores".into(),
        };
        let list = WidgetNode::List {
            items: vec![WidgetNode::text("one"), WidgetNode::text("two")],
        };
        let all = [
            heading,
            list,
            WidgetNode::Divider,
            WidgetNode::Rows { rows },
        ];
        assert_eq!(
            r.written(&all),
            "Scores\n- one\n- two\n\
             1, Ada, 3 games, 14, since, Today 17:00, 1 hour ago, something's wrong, 40 %\n\
             Someone else\nThe mill"
        );
    }

    #[test]
    fn how_long_ago_something_was() {
        let r = reader(None, &UTC);
        for (at, says) in [
            (NOW, "just now"),
            // The server's clock may be ahead of this one.
            (datetime!(2026-12-22 18:03 UTC), "just now"),
            (datetime!(2026-12-22 17:58 UTC), "2 minutes ago"),
            (datetime!(2026-12-20 18:00 UTC), "2 days ago"),
            (datetime!(2026-10-02 18:00 UTC), "Fri 2 Oct 18:00"),
        ] {
            assert_eq!(r.ago(at), says);
        }
        for (at, says) in [
            (datetime!(2026-12-22 17:41 UTC), "17:41"),
            (datetime!(2026-12-21 20:41 UTC), "Yesterday 20:41"),
            (datetime!(2026-10-02 18:00 UTC), "Fri 2 Oct 18:00"),
        ] {
            assert_eq!(r.since(at), says);
        }
    }

    /// On a computer whose clock is three minutes slow.
    #[test]
    fn what_runs_goes_by_the_servers_clock() {
        let r = Reader {
            ahead: Duration::minutes(3),
            ..reader(None, &UTC)
        };
        let row = PanelRow {
            title: Some("The wing".into()),
            bar: Some(10),
            runs: Some(Runs {
                from: NOW,
                until: NOW + Duration::minutes(5),
            }),
            ..PanelRow::new("print")
        };
        assert_eq!(r.running(&row).unwrap().left, "2:00");
        assert_eq!(r.say_row(&row), "The wing, 2 minutes left");
    }

    #[test]
    fn someone_without_a_name_goes_by_their_username() {
        let nameless = [UserDto {
            display_name: String::new(),
            ..person("Ada")
        }];
        let node = WidgetNode::People {
            label: None,
            ids: ids(&nameless),
        };
        let r = reader(Some(&nameless), &UTC);
        assert_eq!(r.spoken(&[node]), "ada.");
    }

    #[test]
    fn before_the_people_are_known_they_are_only_counted() {
        let r = reader(None, &UTC);
        let group = r.group(&[UserId::new(), UserId::new()]);
        assert!(group.shown.is_empty());
        assert_eq!(group.rest.as_deref(), Some("2 people"));
        assert!(r.unknown(&[UserId::new()]).is_empty(), "on their way");
    }

    #[test]
    fn a_crowd_is_cut_short_and_counted() {
        let crowd: Vec<UserDto> = (0..50).map(|n| person(&format!("P{n}"))).collect();
        let r = reader(Some(&crowd), &UTC);
        let mut all = ids(&crowd);
        let group = r.group(&all);
        assert_eq!(group.shown.len(), MOST_SHOWN);
        assert_eq!(group.rest.as_deref(), Some("and 38 more"));
        all.push(UserId::new());
        assert_eq!(
            r.group(&all).rest.as_deref(),
            Some("and 38 more, 1 person not in this channel")
        );
    }

    /// A private channel, one that's gone and one that never was all read the same.
    #[test]
    fn a_channel_the_reader_doesnt_have_is_never_named() {
        let (general, lobby) = (
            channel("general", ChannelMedium::Text),
            channel("Lobby", ChannelMedium::Voice),
        );
        let channels = [general.clone(), lobby.clone()];
        let r = Reader {
            channels: &channels,
            ..reader(None, &UTC)
        };
        assert_eq!(r.channel(general.id), Some(&channels[0]));
        let say = |id| r.spoken(&[WidgetNode::Channel { id }]);
        assert_eq!(say(general.id), "Channel general.");
        assert_eq!(say(lobby.id), "Voice channel Lobby.");
        assert_eq!(say(ChannelId::new()), "A channel you can't see.");
    }

    #[test]
    fn a_row_says_the_same_to_whom_its_about() {
        let here = [person("Ada")];
        let r = Reader {
            you: here[0].id,
            ..reader(Some(&here), &UTC)
        };
        let row = |person| PanelRow {
            lead: Some("1".into()),
            person: Some(person),
            value: Some("14".into()),
            bar: Some(100),
            ..PanelRow::new("a")
        };
        assert_eq!(r.say_row(&row(here[0].id)), "1, Ada, 14, 100 %");
        assert!(r.is_you(&row(here[0].id)) && !r.is_you(&row(UserId::new())));
        assert_eq!(r.say_row(&row(UserId::new())), "1, Someone else, 14, 100 %");
    }

    #[test]
    fn how_long_ago_in_a_word_or_two() {
        let r = reader(None, &UTC);
        let ago = |minutes| r.ago_short(NOW - time::Duration::minutes(minutes));
        let said = [0, 3, 59, 60, 23 * 60, 49 * 60].map(ago);
        assert_eq!(said, ["now", "3 min", "59 min", "1 h", "23 h", "2 d"]);
        assert_eq!(ago(-5), "now", "the clocks differ a little");
    }

    #[test]
    fn a_moment_is_on_the_readers_own_clock() {
        let at = datetime!(2026-12-22 20:00 UTC);
        let zone = |name| TimeZone::get(name).expect("a zone");
        let say = |name| {
            let zone = zone(name);
            reader(None, &zone).moment(at)
        };
        assert_eq!(say("Europe/Amsterdam"), "Today 21:00, in 2 hours");
        assert_eq!(say("America/New_York"), "Today 15:00, in 2 hours");
        assert_eq!(say("Asia/Tokyo"), "Today 05:00, in 2 hours");
        // The bot's own offset changes nothing.
        let same = at.to_offset(time::macros::offset!(+9));
        assert_eq!(
            reader(None, &zone("Europe/Amsterdam")).moment(same),
            "Today 21:00, in 2 hours"
        );
    }

    #[test]
    fn how_far_off_is_in_plain_words() {
        let r = reader(None, &UTC);
        for (at, said) in [
            (NOW, "Today 18:00, now"),
            (datetime!(2026-12-22 18:01 UTC), "Today 18:01, in 1 minute"),
            (
                datetime!(2026-12-22 18:45 UTC),
                "Today 18:45, in 45 minutes",
            ),
            (
                datetime!(2026-12-22 17:55 UTC),
                "Today 17:55, 5 minutes ago",
            ),
            (
                datetime!(2026-12-23 09:00 UTC),
                "Tomorrow 09:00, in 15 hours",
            ),
            (
                datetime!(2026-12-21 17:00 UTC),
                "Yesterday 17:00, 1 day ago",
            ),
            (
                datetime!(2026-12-26 18:00 UTC),
                "Sat 26 Dec 18:00, in 4 days",
            ),
            (
                datetime!(2027-01-02 18:00 UTC),
                "Sat 2 Jan 2027 18:00, in 11 days",
            ),
            (datetime!(2027-06-01 18:00 UTC), "Tue 1 Jun 2027 18:00"),
        ] {
            assert_eq!(r.moment(at), said);
        }
        // To the nearest minute; the messages of "Who's in?" count the same way
        // (`words.rs` in official-bots).
        for (seconds, said) in [
            (29, "now"),
            (30, "in 1 minute"),
            (50 * 60 + 29, "in 50 minutes"),
            (50 * 60 + 30, "in 51 minutes"),
            (59 * 60 + 30, "in 1 hour"),
        ] {
            assert_eq!(distance(seconds, 0).as_deref(), Some(said), "{seconds}");
        }
    }

    #[test]
    fn the_words_for_an_older_app_are_neither_said_nor_copied() {
        let text = |text: &str, stands_in| WidgetNode::Text {
            text: text.to_owned(),
            small: false,
            stands_in,
        };
        let nodes = [text("The shop.", false), text("Mug · 3 left", true)];
        let reader = reader(None, &UTC);
        assert_eq!(reader.spoken(&nodes), "The shop.");
        assert_eq!(reader.written(&nodes), "The shop.");
    }

    #[test]
    fn a_card_is_said_in_one_go() {
        let here = [person("Ada"), person("Bo"), person("Cy")];
        let r = reader(Some(&here), &UTC);
        let text = |t: &str| WidgetNode::text(t);
        let nodes = [
            WidgetNode::Heading {
                text: "Ranked?".into(),
            },
            WidgetNode::Time {
                label: Some("Starts".into()),
                at: datetime!(2026-12-22 20:00 UTC),
            },
            WidgetNode::Progress {
                label: Some("Players".into()),
                value: 3,
                max: 5,
            },
            WidgetNode::Divider,
            WidgetNode::KeyValue {
                rows: vec![KeyValueRow {
                    key: "Map".into(),
                    value: "Ascent".into(),
                }],
            },
            WidgetNode::People {
                label: Some("In".into()),
                ids: ids(&here),
            },
            WidgetNode::List {
                items: vec![text("Snacks"), text("Drinks")],
            },
            WidgetNode::Unknown(Default::default()),
        ];
        assert_eq!(
            r.spoken(&nodes),
            "Ranked? Starts: Today 20:00, in 2 hours. Players: 3 of 5. Map: Ascent. \
             In: Ada, Bo and Cy. Snacks, Drinks."
        );
    }
}
