//! What a widget or a message's card shows (M3 slice 6, ADR-0016 section 8), checked
//! strictly before it's stored: which nodes, how many, how deep, how long, and nothing
//! hidden. Plain text, numbers and ids only, so the app draws it in its own style and
//! fetches nothing from the bot.
//!
//! The ids in `people` and `channel` aren't looked up: they are stored and sent as the bot
//! gave them, never with a name, and a refusal here would tell a bot which ids exist.
//! Each reader's app names only those its own lists hold, which [`crate::authz`] decides.

use std::collections::HashSet;

use yapp_domain::{ChannelId, UserId, has_hidden_characters};
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

use crate::apps::components::{custom, label};
use crate::calendar;
use crate::error::AppError;

/// How much one tree may hold. A card sits among people's messages, so it gets less than
/// a widget, which has a panel to itself.
struct Limits {
    /// "a widget", to say what is over its limit.
    what: &'static str,
    /// Nodes at every depth (list items and rows count).
    nodes: usize,
    /// All its text together, in characters.
    chars: usize,
    /// Lines in its text nodes together.
    lines: usize,
    /// Buttons, or why there can be none.
    buttons: Result<usize, &'static str>,
}

const WIDGET: Limits = Limits {
    what: "a widget",
    nodes: 64,
    chars: 4_000,
    lines: 64 * TEXT_LINES,
    buttons: Ok(5),
};

const CARD: Limits = Limits {
    what: "a card",
    nodes: 32,
    chars: 2_000,
    lines: 40,
    // An app that doesn't know cards skips them whole, and must still show the buttons.
    buttons: Err("a card holds no buttons: put them beside it, as components"),
};

/// How deep lists nest: a list in a list in the tree, no deeper.
pub const MAX_DEPTH: usize = 3;
/// A heading, a key or a progress label, in characters.
pub const SHORT_CHARS: usize = 80;
/// A value in a key–value row, in characters.
pub const VALUE_CHARS: usize = 200;
/// A text node, in characters.
pub const TEXT_CHARS: usize = 1_000;
/// Lines in a text node.
pub const TEXT_LINES: usize = 10;
/// The largest `max` of a progress bar.
pub const PROGRESS_MAX: u32 = 1_000_000;
/// People in one `people` node.
pub const PEOPLE: usize = 50;
/// People in one tree.
pub const TOTAL_PEOPLE: usize = 100;
/// The years a `time` may be in: every app can show these.
pub const YEARS: std::ops::RangeInclusive<i32> = 2000..=2199;

/// A widget's content, checked: what a bot may store and people see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WidgetTree(Vec<WidgetNode>);

impl WidgetTree {
    /// Check `content` as a bot sent it.
    pub fn parse(content: Vec<WidgetNode>) -> Result<Self, AppError> {
        check(&content, &WIDGET, "content").map_err(AppError::InvalidRequest)?;
        Ok(WidgetTree(content))
    }

    pub fn as_slice(&self) -> &[WidgetNode] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<WidgetNode> {
        self.0
    }
}

/// Whether `content`, found at `at`, may be a message's card; why not, if it may not.
pub fn card_ok(content: &[WidgetNode], at: &str) -> Result<(), String> {
    if content.is_empty() {
        return Err(format!("{at}: at least one node"));
    }
    check(content, &CARD, at)
}

/// The people and channels in `content`, by id, each once, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub people: Vec<UserId>,
    pub channels: Vec<ChannelId>,
}

impl Named {
    pub fn on(content: &[WidgetNode]) -> Self {
        let mut named = Named::default();
        named.add(content);
        named
    }

    fn add(&mut self, content: &[WidgetNode]) {
        for node in content {
            match node {
                WidgetNode::List { items } => self.add(items),
                WidgetNode::People { ids, .. } => {
                    for id in ids {
                        if !self.people.contains(id) {
                            self.people.push(*id);
                        }
                    }
                }
                WidgetNode::Channel { id } if !self.channels.contains(id) => {
                    self.channels.push(*id);
                }
                _ => {}
            }
        }
    }
}

/// The words in `content`, a line each, in reading order: what it says without the app.
/// For the people and channels, which are ids, see [`Named`].
pub fn words(content: &[WidgetNode]) -> Vec<String> {
    let mut out = Vec::new();
    for node in content {
        match node {
            WidgetNode::Heading { text } | WidgetNode::Text { text } => out.push(text.clone()),
            WidgetNode::List { items } => out.extend(words(items)),
            WidgetNode::KeyValue { rows } => {
                out.extend(rows.iter().map(|r| format!("{}: {}", r.key, r.value)));
            }
            WidgetNode::Progress { label, value, max } => out.push(match label {
                Some(label) => format!("{label}: {value} of {max}"),
                None => format!("{value} of {max}"),
            }),
            WidgetNode::Button { label, .. } => out.push(label.clone()),
            WidgetNode::Time { label, .. } | WidgetNode::People { label, .. } => {
                out.extend(label.clone());
            }
            WidgetNode::Divider | WidgetNode::Channel { .. } | WidgetNode::Unknown(_) => {}
        }
    }
    out
}

fn check(content: &[WidgetNode], limits: &Limits, at: &str) -> Result<(), String> {
    nodes(content, 1, at, &mut Tally::new(limits))
}

/// Whether `content` has a button `custom_id` (people press only what's there).
pub fn has_button(content: &[WidgetNode], custom_id: &str) -> bool {
    content.iter().any(|node| match node {
        WidgetNode::Button { custom_id: id, .. } => id == custom_id,
        WidgetNode::List { items } => has_button(items, custom_id),
        _ => false,
    })
}

struct Tally<'a> {
    limits: &'a Limits,
    nodes: usize,
    chars: usize,
    lines: usize,
    people: usize,
    buttons: HashSet<&'a str>,
}

impl<'a> Tally<'a> {
    fn new(limits: &'a Limits) -> Self {
        Tally {
            limits,
            nodes: 0,
            chars: 0,
            lines: 0,
            people: 0,
            buttons: HashSet::new(),
        }
    }

    fn count(&mut self, at: &str) -> Result<(), String> {
        self.nodes += 1;
        let Limits { what, nodes, .. } = self.limits;
        if self.nodes > *nodes {
            return Err(format!(
                "{at}: {what} has at most {nodes} nodes, rows and items included"
            ));
        }
        Ok(())
    }

    fn text(&mut self, text: &str, at: &str) -> Result<(), String> {
        self.chars += text.chars().count();
        self.lines += text.split('\n').count();
        let Limits {
            what, chars, lines, ..
        } = self.limits;
        if self.chars > *chars {
            return Err(format!(
                "{at}: {what} holds at most {chars} characters of text"
            ));
        }
        if self.lines > *lines {
            return Err(format!("{at}: {what} holds at most {lines} lines of text"));
        }
        Ok(())
    }

    /// A short name beside something, if it has one.
    fn label(&mut self, label: Option<&String>, at: &str) -> Result<(), String> {
        let Some(label) = label else { return Ok(()) };
        line(label, SHORT_CHARS).map_err(|e| format!("{at}.label: {e}"))?;
        self.text(label, at)
    }

    fn people(&mut self, ids: &[UserId], at: &str) -> Result<(), String> {
        if ids.is_empty() || ids.len() > PEOPLE {
            return Err(format!("{at}.ids: 1 to {PEOPLE} people"));
        }
        if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(format!("{at}.ids: someone is there twice"));
        }
        self.people += ids.len();
        if self.people > TOTAL_PEOPLE {
            let what = self.limits.what;
            return Err(format!("{at}: {what} shows at most {TOTAL_PEOPLE} people"));
        }
        Ok(())
    }
}

fn nodes<'a>(
    list: &'a [WidgetNode],
    depth: usize,
    at: &str,
    tally: &mut Tally<'a>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{at}: lists nest at most {} deep", MAX_DEPTH - 1));
    }
    for (i, node) in list.iter().enumerate() {
        let at = format!("{at}[{i}]");
        tally.count(&at)?;
        node_ok(node, depth, &at, tally)?;
    }
    Ok(())
}

fn node_ok<'a>(
    node: &'a WidgetNode,
    depth: usize,
    at: &str,
    tally: &mut Tally<'a>,
) -> Result<(), String> {
    match node {
        WidgetNode::Heading { text } => {
            line(text, SHORT_CHARS).map_err(|e| format!("{at}.text: {e}"))?;
            tally.text(text, at)
        }
        WidgetNode::Text { text } => {
            paragraph(text).map_err(|e| format!("{at}.text: {e}"))?;
            tally.text(text, at)
        }
        WidgetNode::List { items } => {
            if items.is_empty() {
                return Err(format!("{at}.items: at least one"));
            }
            nodes(items, depth + 1, &format!("{at}.items"), tally)
        }
        WidgetNode::KeyValue { rows } => {
            if rows.is_empty() {
                return Err(format!("{at}.rows: at least one"));
            }
            for (j, KeyValueRow { key, value }) in rows.iter().enumerate() {
                let at = format!("{at}.rows[{j}]");
                tally.count(&at)?;
                line(key, SHORT_CHARS).map_err(|e| format!("{at}.key: {e}"))?;
                line(value, VALUE_CHARS).map_err(|e| format!("{at}.value: {e}"))?;
                tally.text(key, &at)?;
                tally.text(value, &at)?;
            }
            Ok(())
        }
        WidgetNode::Progress {
            label: name,
            value,
            max,
        } => {
            if *max == 0 || *max > PROGRESS_MAX || value > max {
                return Err(format!(
                    "{at}: max from 1 to {PROGRESS_MAX}, value from 0 to max"
                ));
            }
            tally.label(name.as_ref(), at)
        }
        WidgetNode::Button {
            custom_id,
            label: text,
            style,
        } => {
            let most = tally.limits.buttons.map_err(|why| format!("{at}: {why}"))?;
            label(text).map_err(|e| format!("{at}.label: {e}"))?;
            custom(custom_id).map_err(|e| format!("{at}.custom_id: {e}"))?;
            if *style == ButtonStyle::Unknown {
                return Err(format!("{at}.style: primary, secondary or danger"));
            }
            if !tally.buttons.insert(custom_id) {
                return Err(format!("{at}.custom_id: used twice in this widget"));
            }
            if tally.buttons.len() > most {
                return Err(format!("{at}: a widget has at most {most} buttons"));
            }
            tally.text(text, at)
        }
        WidgetNode::Divider => Ok(()),
        WidgetNode::Time { label, at: moment } => {
            if !calendar::in_utc(*moment).is_some_and(|at| YEARS.contains(&at.year())) {
                let (first, last) = YEARS.into_inner();
                return Err(format!("{at}.at: a time from {first} to {last}"));
            }
            tally.label(label.as_ref(), at)
        }
        WidgetNode::People { label, ids } => {
            tally.people(ids, at)?;
            tally.label(label.as_ref(), at)
        }
        // Just an id: see the module's words.
        WidgetNode::Channel { .. } => Ok(()),
        WidgetNode::Unknown(_) => Err(format!(
            "{at}: heading, text, list, key_value, progress, button, divider, time, people \
             or channel"
        )),
    }
}

/// One line of 1 to `max` characters, not blank, nothing hidden.
fn line(text: &str, max: usize) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().count() > max {
        return Err(format!("1 to {max} characters"));
    }
    if text.chars().any(char::is_control) {
        return Err("one line".into());
    }
    if has_hidden_characters(text) {
        return Err("nothing invisible".into());
    }
    Ok(())
}

/// A paragraph: up to [`TEXT_CHARS`] characters on up to [`TEXT_LINES`] lines, not
/// blank, nothing hidden.
fn paragraph(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().count() > TEXT_CHARS {
        return Err(format!("1 to {TEXT_CHARS} characters"));
    }
    if text.split('\n').count() > TEXT_LINES {
        return Err(format!("at most {TEXT_LINES} lines"));
    }
    let hidden = text
        .split('\n')
        .any(|l| l.chars().any(char::is_control) || has_hidden_characters(l));
    if hidden {
        return Err("nothing invisible (line breaks are fine)".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const MAX_NODES: usize = WIDGET.nodes;
    const TOTAL_CHARS: usize = WIDGET.chars;
    const MAX_BUTTONS: usize = 5;

    fn text(t: &str) -> WidgetNode {
        WidgetNode::Text { text: t.into() }
    }

    fn button(id: &str) -> WidgetNode {
        WidgetNode::Button {
            custom_id: id.into(),
            label: "Vote".into(),
            style: ButtonStyle::Primary,
        }
    }

    fn list(items: Vec<WidgetNode>) -> WidgetNode {
        WidgetNode::List { items }
    }

    fn ok(content: Vec<WidgetNode>) -> bool {
        WidgetTree::parse(content).is_ok()
    }

    #[test]
    fn every_kind_of_node_passes_when_its_parts_are_right() {
        let content = vec![
            WidgetNode::Heading {
                text: "Lunch poll".into(),
            },
            text("Where shall we go?\nVote below."),
            list(vec![text("Pizza"), list(vec![text("Margherita")])]),
            WidgetNode::KeyValue {
                rows: vec![KeyValueRow {
                    key: "Votes".into(),
                    value: "12".into(),
                }],
            },
            WidgetNode::Progress {
                label: Some("Turnout".into()),
                value: 12,
                max: 20,
            },
            button("vote:pizza"),
            WidgetNode::Divider,
        ];
        assert!(ok(content.clone()));
        assert!(has_button(&content, "vote:pizza"));
        assert!(!has_button(&content, "vote:tacos"));
        assert!(ok(Vec::new()), "an empty widget shows nothing");
    }

    #[test]
    fn size_and_depth_are_limited() {
        assert!(
            !ok(vec![list(vec![list(vec![list(vec![text("deep")])])])]),
            "too deep"
        );
        assert!(ok(vec![list(vec![list(vec![text("deep enough")])])]));
        assert!(ok(vec![WidgetNode::Divider; MAX_NODES]));
        assert!(!ok(vec![WidgetNode::Divider; MAX_NODES + 1]));
        let rows = (0..MAX_NODES)
            .map(|i| KeyValueRow {
                key: format!("k{i}"),
                value: "v".into(),
            })
            .collect();
        assert!(
            !ok(vec![WidgetNode::KeyValue { rows }]),
            "rows count as nodes"
        );
        let long = "x".repeat(TEXT_CHARS);
        assert!(ok(vec![text(&long)]));
        assert!(!ok(vec![text(&format!("{long}x"))]));
        let much = vec![text(&long); TOTAL_CHARS / TEXT_CHARS + 1];
        assert!(!ok(much), "all text together");
        assert!(!ok(vec![text(&"line\n".repeat(TEXT_LINES + 1))]));
        let buttons = (0..=MAX_BUTTONS)
            .map(|i| button(&format!("b{i}")))
            .collect();
        assert!(!ok(buttons));
        assert!(!ok(vec![button("same"), button("same")]));
    }

    #[test]
    fn nothing_hidden_blank_or_unknown_gets_in() {
        assert!(!ok(vec![text("look\u{202E}here")]), "a bidi override");
        assert!(!ok(vec![text("bell\u{7}")]));
        assert!(!ok(vec![WidgetNode::Heading {
            text: "two\nlines".into()
        }]));
        assert!(!ok(vec![WidgetNode::Heading { text: "  ".into() }]));
        assert!(!ok(vec![list(Vec::new())]));
        assert!(!ok(vec![WidgetNode::KeyValue { rows: Vec::new() }]));
        assert!(!ok(vec![WidgetNode::Unknown(Default::default())]));
        assert!(!ok(vec![WidgetNode::Progress {
            label: None,
            value: 3,
            max: 2
        }]));
        assert!(!ok(vec![WidgetNode::Progress {
            label: None,
            value: 0,
            max: 0
        }]));
        assert!(!ok(vec![WidgetNode::Button {
            custom_id: "has space".into(),
            label: "Go".into(),
            style: ButtonStyle::Secondary
        }]));
        assert!(!ok(vec![WidgetNode::Button {
            custom_id: "go".into(),
            label: "Go".into(),
            style: ButtonStyle::Unknown
        }]));
    }

    fn people(n: usize) -> WidgetNode {
        WidgetNode::People {
            label: Some("In".into()),
            ids: (0..n).map(|_| UserId::new()).collect(),
        }
    }

    fn refused(card: Vec<WidgetNode>) -> String {
        card_ok(&card, "card").expect_err("refused")
    }

    #[test]
    fn times_people_and_channels_pass_in_both_places() {
        let content = vec![
            WidgetNode::Time {
                label: Some("Starts".into()),
                at: datetime!(2026-12-22 20:00 UTC),
            },
            people(3),
            WidgetNode::Channel {
                id: ChannelId::new(),
            },
        ];
        assert!(ok(content.clone()));
        assert_eq!(card_ok(&content, "card"), Ok(()));
    }

    #[test]
    fn a_crowd_someone_twice_and_a_far_off_time_are_refused() {
        assert_eq!(card_ok(&[people(PEOPLE)], "card"), Ok(()));
        assert!(refused(vec![people(PEOPLE + 1)]).contains("1 to 50 people"));
        assert!(refused(vec![people(0)]).contains("1 to 50 people"));
        let three = vec![people(PEOPLE), people(PEOPLE), people(1)];
        assert!(refused(three).contains("at most 100 people"));
        let ada = UserId::new();
        let twice = WidgetNode::People {
            label: None,
            ids: vec![ada, ada],
        };
        assert!(refused(vec![twice]).contains("twice"));
        let at = |at| WidgetNode::Time { label: None, at };
        assert!(refused(vec![at(datetime!(1999-12-31 23:59 UTC))]).contains("2000 to 2199"));
        assert!(refused(vec![at(datetime!(2200-01-01 00:00 UTC))]).contains("2000 to 2199"));
        assert!(refused(vec![at(datetime!(2199-12-31 23:59 -1))]).contains("2000 to 2199"));
    }

    #[test]
    fn new_labels_hide_nothing_and_count_as_text() {
        for bad in ["", "two\nlines", "look\u{202E}here", "zero\u{200b}width"] {
            let group = WidgetNode::People {
                label: Some(bad.into()),
                ids: vec![UserId::new()],
            };
            assert!(refused(vec![group]).contains("label"), "{bad:?}");
            let moment = WidgetNode::Time {
                label: Some(bad.into()),
                at: datetime!(2026-12-22 20:00 UTC),
            };
            assert!(refused(vec![moment]).contains("label"), "{bad:?}");
        }
    }

    #[test]
    fn a_card_holds_less_than_a_widget_and_no_buttons() {
        assert!(refused(Vec::new()).contains("at least one"));
        assert_eq!(
            card_ok(&vec![WidgetNode::Divider; CARD.nodes], "card"),
            Ok(())
        );
        assert!(refused(vec![WidgetNode::Divider; CARD.nodes + 1]).contains("a card has at most"));
        let long = text(&"x".repeat(TEXT_CHARS));
        assert_eq!(card_ok(&vec![long.clone(); 2], "card"), Ok(()));
        assert!(refused(vec![long.clone(), long, text("x")]).contains("2000 characters"));
        let tall = text(&format!("a{}", "\na".repeat(TEXT_LINES - 1)));
        assert_eq!(card_ok(&vec![tall.clone(); 4], "card"), Ok(()));
        assert!(refused(vec![tall; 5]).contains("lines"));
        assert!(refused(vec![button("in")]).contains("beside it"));
        assert!(refused(vec![list(vec![button("in")])]).contains("beside it"));
        assert!(refused(vec![list(vec![list(vec![list(vec![text("deep")])])])]).contains("deep"));
    }

    #[test]
    fn a_cards_words_are_its_text_without_ids() {
        let ada = UserId::new();
        let content = vec![
            WidgetNode::Heading {
                text: "Valorant".into(),
            },
            WidgetNode::KeyValue {
                rows: vec![KeyValueRow {
                    key: "Asked by".into(),
                    value: "Ada".into(),
                }],
            },
            list(vec![text("Bring snacks")]),
            WidgetNode::Progress {
                label: Some("Players".into()),
                value: 3,
                max: 5,
            },
            WidgetNode::People {
                label: Some("In".into()),
                ids: vec![ada],
            },
        ];
        let words = words(&content).join("\n");
        assert_eq!(
            words,
            "Valorant\nAsked by: Ada\nBring snacks\nPlayers: 3 of 5\nIn"
        );
    }

    /// Told in UTC, a time near either end of the calendar may fall off it.
    #[test]
    fn a_time_off_the_calendar_is_refused() {
        for at in [
            datetime!(9999-12-31 23:59 -1),
            datetime!(9999-12-31 23:59 UTC),
            datetime!(-9999-01-01 00:01 +1),
            datetime!(0000-01-01 00:01 +1),
        ] {
            let why = card_ok(&[WidgetNode::Time { label: None, at }], "card");
            assert_eq!(why, Err("card[0].at: a time from 2000 to 2199".to_owned()));
        }
    }
}
