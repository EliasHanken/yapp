//! What a widget, a message's card or a panel's page shows (M3 slice 6, ADR-0016 section 8),
//! checked strictly before it's stored: which nodes, how many, how deep, how long, and
//! nothing hidden. Plain text, numbers and ids only, so the app draws it in its own style
//! and fetches nothing from the bot.
//!
//! The ids in `people`, `channel` and `rows` aren't looked up: they are stored and sent as
//! the bot gave them, never with a name, and a refusal here would tell a bot which ids
//! exist. Each reader's app names only those its own lists hold, which the server decides.

mod lines;

use std::collections::{HashMap, HashSet};

use time::UtcOffset;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::chart::{Chart, ChartShape};
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::panels::{PageProblem, PanelRow, RowButton, RowIcon, RowTone};
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

use crate::chart::{self, CHART_CHARS, CHARTS, NAME_CHARS, UNIT_CHARS};
use crate::runs::length_ok;
pub use crate::text::{TEXT_CHARS, TEXT_LINES};
use crate::text::{Wrong, custom_ok, label_ok, line_ok, paragraph_ok};

/// How much one tree may hold. A card sits among people's messages, so it gets less than
/// a widget, which has a panel to itself; a page has the whole channel's width.
pub(crate) struct Limits {
    /// "a widget", to say what is over its limit.
    what: &'static str,
    /// Nodes at every depth (list items and rows count).
    pub nodes: usize,
    /// All its text together, in characters.
    pub chars: usize,
    /// Lines of its text together, without its rows.
    lines: usize,
    /// People, each time they're named.
    pub people: usize,
    /// Buttons outside rows, or why there can be none.
    pub buttons: Result<usize, &'static str>,
    /// Whether it's a panel's page, which alone holds lines and small text, and buttons and
    /// what runs by itself on its rows.
    page: bool,
    /// Rows of all its lists together. A widget has none: an app from before them would leave a
    /// hole there, and in a card words stand in ([`crate::stand_in`]).
    rows: usize,
    pub charts: usize,
    /// How many problems to tell of: all that's wrong with a page, else the first.
    problems: usize,
}

const WIDGET: Limits = Limits {
    what: "a widget",
    nodes: 64,
    chars: 4_000,
    lines: 64 * TEXT_LINES,
    people: TOTAL_PEOPLE,
    buttons: Ok(5),
    page: false,
    rows: 0,
    charts: 0,
    problems: 1,
};

const CARD: Limits = Limits {
    what: "a card",
    nodes: 40,
    chars: 3_500,
    lines: 40,
    people: TOTAL_PEOPLE,
    // An app that doesn't know cards skips them whole, and must still show the buttons.
    buttons: Err("a card holds no buttons: put them beside it, as components"),
    page: false,
    rows: 30,
    charts: 1,
    problems: 1,
};

pub(crate) const PAGE: Limits = Limits {
    what: "a page",
    nodes: 150,
    chars: 12_000,
    lines: 150 * TEXT_LINES,
    people: 200,
    buttons: Ok(15),
    page: true,
    // As many as it has room for.
    rows: 150,
    charts: CHARTS,
    problems: MAX_PROBLEMS,
};

/// The most problems told of one page.
pub const MAX_PROBLEMS: usize = 20;
/// How deep lists nest: a list in a list in the tree, no deeper.
pub const MAX_DEPTH: usize = 3;
/// A heading, a key, a progress label or a row's title, in characters.
pub const SHORT_CHARS: usize = 80;
/// A value in a key–value row, in characters.
pub const VALUE_CHARS: usize = 200;
/// The largest `max` of a progress bar.
pub const PROGRESS_MAX: u32 = 1_000_000;
/// People in one `people` node.
pub const PEOPLE: usize = 50;
/// People in one widget or card.
pub const TOTAL_PEOPLE: usize = 100;
/// Rows in one `rows` node.
pub const ROWS: usize = 50;
/// What stands before a row, in characters.
pub const LEAD_CHARS: usize = 4;
/// A row's note, in characters.
pub const NOTE_CHARS: usize = 120;
/// A row's value, in characters.
pub const ROW_VALUE_CHARS: usize = 24;
/// What stands under a row's value, in characters.
pub const VALUE_NOTE_CHARS: usize = 40;
/// A row's bar when it's full.
pub const BAR_FULL: u8 = 100;
/// The years a `time` may be in: every app can show these.
pub const YEARS: std::ops::RangeInclusive<i32> = 2000..=2199;

/// A widget's content, checked: what a bot may store and people see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WidgetTree(Vec<WidgetNode>);

impl WidgetTree {
    /// Check `content` as a bot sent it.
    pub fn parse(content: Vec<WidgetNode>) -> Result<Self, String> {
        first_wrong(&content, &WIDGET, "content")?;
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
    first_wrong(content, &CARD, at)
}

/// All that's wrong with a panel's page, in reading order, [`MAX_PROBLEMS`] at most. Kinds
/// it doesn't know only count: [`crate::page`] has refused them by then.
pub(crate) fn page_problems(content: &[WidgetNode], live: Live) -> Vec<PageProblem> {
    let mut check = Check {
        live,
        ..Check::new(&PAGE)
    };
    check.nodes(content, 1, "content");
    let told = check.problems.into_iter();
    told.map(|Problem { at, wrong }| PageProblem {
        at,
        what: wrong.what,
        fix: wrong.fix,
    })
    .collect()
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
                WidgetNode::People { ids, .. } => self.add_people(ids),
                WidgetNode::Rows { rows } => {
                    for row in rows {
                        self.add_people(&row.person);
                        self.add_people(row.button.iter().flat_map(|b| &b.on));
                    }
                }
                WidgetNode::Channel { id } if !self.channels.contains(id) => {
                    self.channels.push(*id);
                }
                _ => {}
            }
        }
    }

    fn add_people<'a>(&mut self, ids: impl IntoIterator<Item = &'a UserId>) {
        for id in ids {
            if !self.people.contains(id) {
                self.people.push(*id);
            }
        }
    }
}

/// Puts whom `who` has for an id in its place, wherever `content` names people.
pub fn name(content: &mut [WidgetNode], who: &HashMap<UserId, UserId>) {
    let put = |id: &mut UserId| {
        if let Some(who) = who.get(id) {
            *id = *who;
        }
    };
    for node in content {
        match node {
            WidgetNode::List { items } => name(items, who),
            WidgetNode::People { ids, .. } => ids.iter_mut().for_each(put),
            WidgetNode::Rows { rows } => {
                for row in rows {
                    let pressed = row.button.iter_mut().flat_map(|b| &mut b.on);
                    row.person.iter_mut().chain(pressed).for_each(put);
                }
            }
            _ => {}
        }
    }
}

/// The words in `content`, a line each, in reading order: what it says without the app.
/// For the people and channels, which are ids, see [`Named`]. What stands in for a block isn't
/// in it, as the block is.
pub fn words(content: &[WidgetNode]) -> Vec<String> {
    let mut out = Vec::new();
    for node in content {
        match node {
            node if node.stands_in() => {}
            WidgetNode::Heading { text } | WidgetNode::Text { text, .. } => out.push(text.clone()),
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
            WidgetNode::Rows { rows } => out.extend(rows.iter().map(row_words)),
            WidgetNode::Lines { sheets } => lines::words(sheets, &mut out),
            WidgetNode::Chart(chart) => out.push(chart::words(chart)),
            WidgetNode::Divider | WidgetNode::Channel { .. } | WidgetNode::Unknown(_) => {}
        }
    }
    out
}

pub(crate) fn row_words(row: &PanelRow) -> String {
    let texts = [
        &row.lead,
        &row.title,
        &row.note,
        &row.value,
        &row.value_note,
    ];
    let button = row.button.iter().map(|b| b.label.as_str());
    let words: Vec<&str> = (texts.into_iter().flatten().map(String::as_str))
        .chain(button)
        .collect();
    words.join(" · ")
}

/// Whether `content` has a button `custom_id` outside rows (people press only what's there).
pub fn has_button(content: &[WidgetNode], custom_id: &str) -> bool {
    content.iter().any(|node| match node {
        WidgetNode::Button { custom_id: id, .. } => id == custom_id,
        WidgetNode::List { items } => has_button(items, custom_id),
        _ => false,
    })
}

/// Whether row `row` has a button `custom_id`.
pub fn has_row_button(content: &[WidgetNode], row: &str, custom_id: &str) -> bool {
    content.iter().any(|node| match node {
        WidgetNode::Rows { rows } => rows
            .iter()
            .any(|r| r.id == row && r.button.as_ref().is_some_and(|b| b.custom_id == custom_id)),
        _ => false,
    })
}

/// Whether the lines on a page's sheets may come live ([`yapp_protocol::live_lines`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    /// Its bot can hear that somebody looks.
    Can,
    /// They can't, and this is why.
    Cant(&'static str),
}

/// Something wrong, and where.
struct Problem {
    at: String,
    wrong: Wrong,
}

/// The first thing wrong with `content`, in the words widgets and cards get.
fn first_wrong(content: &[WidgetNode], limits: &Limits, at: &str) -> Result<(), String> {
    let mut check = Check::new(limits);
    check.nodes(content, 1, at);
    match check.problems.first() {
        Some(Problem { at, wrong }) => Err(format!("{at}: {}", wrong.rule)),
        None => Ok(()),
    }
}

/// What a whole tree may only have so much of: each is told once.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Total {
    Nodes,
    Chars,
    Lines,
    People,
    Buttons,
    InSheets,
    Rows,
    Charts,
}

struct Check<'a> {
    limits: &'a Limits,
    nodes: usize,
    chars: usize,
    lines: usize,
    people: usize,
    charts: usize,
    in_rows: usize,
    /// The names of the buttons outside rows.
    buttons: HashSet<&'a str>,
    rows: HashSet<&'a str>,
    /// The ids of the sheets, and their lines together.
    sheets: HashSet<&'a str>,
    in_sheets: usize,
    live: Live,
    /// The totals already told of.
    over: HashSet<Total>,
    problems: Vec<Problem>,
}

impl<'a> Check<'a> {
    fn new(limits: &'a Limits) -> Self {
        Check {
            limits,
            nodes: 0,
            chars: 0,
            lines: 0,
            people: 0,
            charts: 0,
            in_rows: 0,
            buttons: HashSet::new(),
            rows: HashSet::new(),
            sheets: HashSet::new(),
            in_sheets: 0,
            live: Live::Cant("Only a panel has live lines."),
            over: HashSet::new(),
            problems: Vec::new(),
        }
    }

    fn wrong(&mut self, at: impl Into<String>, wrong: Wrong) {
        if self.problems.len() < self.limits.problems {
            let at = at.into();
            self.problems.push(Problem { at, wrong });
        }
    }

    fn is_ok(&mut self, at: impl Into<String>, found: Result<(), Wrong>) {
        if let Err(wrong) = found {
            self.wrong(at, wrong);
        }
    }

    /// Tell of a total that's over its limit, the first time.
    fn total(&mut self, which: Total, at: &str, rule: String) {
        if self.over.insert(which) {
            let fix = match which {
                Total::Nodes => "Show fewer things, or put what belongs together in one text.",
                Total::Chars => "Say it shorter, or show less.",
                Total::Lines => "Use fewer line breaks.",
                Total::People => "Show fewer people, or only say how many.",
                Total::Buttons => "Take some out, or put them on rows.",
                Total::InSheets => "Show the last ones, or the part that matters.",
                Total::Rows => "Show the ones that matter, and say how many more there are.",
                Total::Charts => "Show fewer, or put several series in one chart.",
            };
            let what = format!("From here on it's too much: {rule}.");
            self.wrong(at, Wrong::new(rule, what, fix));
        }
    }

    fn count(&mut self, at: &str) {
        self.nodes += 1;
        let Limits { what, nodes, .. } = self.limits;
        if self.nodes > *nodes {
            let rule = format!("{what} has at most {nodes} nodes, rows and items included");
            self.total(Total::Nodes, at, rule);
        }
    }

    fn text(&mut self, text: &str, at: &str) {
        self.chars(text.chars().count(), at);
        self.lines += text.split('\n').count();
        let Limits { what, lines, .. } = self.limits;
        if self.lines > *lines {
            let rule = format!("{what} holds at most {lines} lines of text");
            self.total(Total::Lines, at, rule);
        }
    }

    fn chars(&mut self, more: usize, at: &str) {
        self.chars += more;
        let Limits { what, chars, .. } = self.limits;
        if self.chars > *chars {
            let rule = format!("{what} holds at most {chars} characters of text");
            self.total(Total::Chars, at, rule);
        }
    }

    /// One line of `max` characters in `field`, which counts as text.
    fn line(&mut self, text: &str, max: usize, at: &str, field: &str) {
        self.is_ok(format!("{at}.{field}"), line_ok(text, max));
        self.text(text, at);
    }

    /// The same, if it's there.
    fn some_line(&mut self, text: Option<&String>, max: usize, at: &str, field: &str) {
        if let Some(text) = text {
            self.line(text, max, at, field);
        }
    }

    /// Count `ids`, which stand in `field`, where nobody may be twice.
    fn people(&mut self, ids: &[UserId], at: &str, field: &str) {
        if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            let rule = "someone is there twice";
            let wrong = Wrong::new(rule, "Someone is in here twice.", "Name each person once.");
            self.wrong(format!("{at}.{field}"), wrong);
        }
        self.count_people(ids.len(), at);
    }

    fn count_people(&mut self, more: usize, at: &str) {
        self.people += more;
        let Limits { what, people, .. } = self.limits;
        if self.people > *people {
            let rule = format!("{what} shows at most {people} people");
            self.total(Total::People, at, rule);
        }
    }

    fn year(&mut self, moment: time::OffsetDateTime, at: String) {
        // Told in UTC, a time near either end of the calendar may fall off it.
        let utc = moment.checked_to_offset(UtcOffset::UTC);
        if !utc.is_some_and(|utc| YEARS.contains(&utc.year())) {
            let (first, last) = YEARS.into_inner();
            let rule = format!("a time from {first} to {last}");
            let fix = format!("Use {rule}.");
            self.wrong(at, Wrong::new(rule, "This year can't be shown.", fix));
        }
    }

    /// "Put it on the page itself."
    fn itself(&self, put: &str) -> String {
        let place = self.limits.what.trim_start_matches("a ");
        format!("{put} on the {place} itself.")
    }

    fn style(&mut self, style: ButtonStyle, at: &str) {
        if style == ButtonStyle::Unknown {
            let rule = "primary, secondary or danger";
            let wrong = Wrong::new(rule, "There is no such style.", format!("Use {rule}."));
            self.wrong(format!("{at}.style"), wrong);
        }
    }

    fn nodes(&mut self, list: &'a [WidgetNode], depth: usize, at: &str) {
        if depth > MAX_DEPTH {
            let rule = format!("lists nest at most {} deep", MAX_DEPTH - 1);
            let fix = "Move these up into the list around them.";
            let wrong = Wrong::new(&rule, format!("This is too deep: {rule}."), fix);
            return self.wrong(at, wrong);
        }
        for (i, node) in list.iter().enumerate() {
            let at = format!("{at}[{i}]");
            self.count(&at);
            self.node(node, depth, &at);
        }
    }

    fn node(&mut self, node: &'a WidgetNode, depth: usize, at: &str) {
        match node {
            WidgetNode::Heading { text } => self.line(text, SHORT_CHARS, at, "text"),
            WidgetNode::Text {
                text,
                small,
                stands_in,
            } => {
                if *stands_in {
                    let what = "Only YAPP says what stands in for a block.";
                    let wrong = Wrong::new(what, what, "Leave stands_in out.");
                    self.wrong(format!("{at}.stands_in"), wrong);
                }
                if *small && !self.limits.page {
                    let rule = "small text is for a panel's page";
                    let what = "Text can't be small here.";
                    let wrong = Wrong::new(rule, what, "Leave small out.");
                    self.wrong(format!("{at}.small"), wrong);
                }
                self.is_ok(format!("{at}.text"), paragraph_ok(text));
                self.text(text, at);
            }
            WidgetNode::List { items } => {
                let at = format!("{at}.items");
                if items.is_empty() {
                    self.wrong(&at, none_there());
                }
                self.nodes(items, depth + 1, &at);
            }
            WidgetNode::KeyValue { rows } => {
                if rows.is_empty() {
                    self.wrong(format!("{at}.rows"), none_there());
                }
                for (j, KeyValueRow { key, value }) in rows.iter().enumerate() {
                    let at = format!("{at}.rows[{j}]");
                    self.count(&at);
                    self.is_ok(format!("{at}.key"), line_ok(key, SHORT_CHARS));
                    self.is_ok(format!("{at}.value"), line_ok(value, VALUE_CHARS));
                    self.text(key, &at);
                    self.text(value, &at);
                }
            }
            WidgetNode::Progress { label, value, max } => {
                if *max == 0 || *max > PROGRESS_MAX || value > max {
                    let rule = format!("max from 1 to {PROGRESS_MAX}, value from 0 to max");
                    let what = format!("This is {value} of {max}.");
                    self.wrong(at, Wrong::new(&rule, what, format!("Use {rule}.")));
                }
                self.some_line(label.as_ref(), SHORT_CHARS, at, "label");
            }
            WidgetNode::Button {
                custom_id,
                label,
                style,
            } => self.button(custom_id, label, *style, at),
            WidgetNode::Divider => {}
            WidgetNode::Time { label, at: moment } => {
                self.year(*moment, format!("{at}.at"));
                self.some_line(label.as_ref(), SHORT_CHARS, at, "label");
            }
            WidgetNode::People { label, ids } => {
                if ids.is_empty() || ids.len() > PEOPLE {
                    let rule = format!("1 to {PEOPLE} people");
                    let what = format!("There are {} people in here.", ids.len());
                    let wrong = Wrong::new(&rule, what, format!("Name {rule}."));
                    self.wrong(format!("{at}.ids"), wrong);
                }
                self.people(ids, at, "ids");
                self.some_line(label.as_ref(), SHORT_CHARS, at, "label");
            }
            // Just an id: see the module's words.
            WidgetNode::Channel { .. } => {}
            WidgetNode::Rows { rows } if self.limits.rows > 0 => {
                if depth > 1 {
                    let what = "Rows can't stand in a list.";
                    self.wrong(at, Wrong::new(what, what, self.itself("Put them")));
                }
                self.rows(rows, at);
            }
            WidgetNode::Lines { sheets } if self.limits.page => self.sheets(sheets, depth, at),
            WidgetNode::Chart(chart) if self.limits.charts > 0 => {
                if depth > 1 {
                    let what = "A chart can't stand in a list.";
                    self.wrong(at, Wrong::new(what, what, self.itself("Put it")));
                }
                self.chart(chart, at);
            }
            // The front said so (`page_problems`).
            WidgetNode::Unknown(_) if self.limits.page => {}
            WidgetNode::Rows { .. }
            | WidgetNode::Lines { .. }
            | WidgetNode::Chart(_)
            | WidgetNode::Unknown(_) => {
                let rule = match self.limits.rows {
                    0 => {
                        "heading, text, list, key_value, progress, button, divider, time, \
                         people or channel"
                    }
                    _ => {
                        "heading, text, list, key_value, progress, divider, time, people, \
                         channel, rows or chart"
                    }
                };
                let wrong = Wrong::new(rule, "This can't stand here.", format!("Use {rule}."));
                self.wrong(at, wrong);
            }
        }
    }

    fn button(&mut self, custom_id: &'a str, label: &str, style: ButtonStyle, at: &str) {
        let what = self.limits.what;
        let most = match self.limits.buttons {
            Ok(most) => most,
            Err(why) => return self.wrong(at, Wrong::new(why, why, "Take it out.")),
        };
        self.is_ok(format!("{at}.label"), label_ok(label));
        self.is_ok(format!("{at}.custom_id"), custom_ok(custom_id));
        self.style(style, at);
        if !self.buttons.insert(custom_id) {
            let wrong = Wrong::new(
                "used twice in this widget",
                "Another button has this name.",
                "Give each button outside rows its own.",
            );
            self.wrong(format!("{at}.custom_id"), wrong);
        }
        if self.buttons.len() > most {
            let rule = format!("{what} has at most {most} buttons");
            self.total(Total::Buttons, at, rule);
        }
        self.text(label, at);
    }

    fn rows(&mut self, rows: &'a [PanelRow], at: &str) {
        if rows.is_empty() || rows.len() > ROWS {
            let rule = format!("1 to {ROWS} rows");
            let what = format!("There are {} rows in here.", rows.len());
            let fix = format!("Use {rule}, or leave the block out.");
            self.wrong(format!("{at}.rows"), Wrong::new(rule, what, fix));
        }
        for (j, row) in rows.iter().enumerate() {
            let at = format!("{at}.rows[{j}]");
            self.in_rows += 1;
            if self.in_rows > self.limits.rows {
                let Limits { what, rows, .. } = self.limits;
                self.total(Total::Rows, &at, format!("{what} has at most {rows} rows"));
            }
            self.count(&at);
            self.row(row, &at);
        }
    }

    fn row(&mut self, row: &'a PanelRow, at: &str) {
        self.is_ok(format!("{at}.id"), custom_ok(&row.id));
        if !self.rows.insert(&row.id) {
            let what = "Another row on this page has this id.";
            let wrong = Wrong::new(what, what, "Give each row its own.");
            self.wrong(format!("{at}.id"), wrong);
        }
        if row.title.is_none() && row.person.is_none() {
            let what = "This row says nothing about what it is.";
            self.wrong(
                at,
                Wrong::new(what, what, "Give it a `title` or a `person`."),
            );
        }
        if row.icon == Some(RowIcon::Unknown) {
            let fix = format!("Use {}.", RowIcon::WORDS.join(", "));
            let what = "There is no such icon.";
            self.wrong(format!("{at}.icon"), Wrong::new(what, what, fix));
        }
        if row.tone == Some(RowTone::Unknown) {
            let fix = format!("Use {}.", RowTone::WORDS.join(", "));
            let what = "There is no such tone.";
            self.wrong(format!("{at}.tone"), Wrong::new(what, what, fix));
        }
        for (text, max, field) in [
            (&row.lead, LEAD_CHARS, "lead"),
            (&row.title, SHORT_CHARS, "title"),
            (&row.note, NOTE_CHARS, "note"),
            (&row.value, ROW_VALUE_CHARS, "value"),
            (&row.value_note, VALUE_NOTE_CHARS, "value_note"),
        ] {
            if let Some(text) = text {
                self.is_ok(format!("{at}.{field}"), line_ok(text, max));
                self.chars(text.chars().count(), at);
            }
        }
        if let Some(moment) = row.at {
            self.year(moment, format!("{at}.at"));
        }
        if row.bar.is_some_and(|bar| bar > BAR_FULL) {
            let what = "This bar is more than full.";
            let fix = format!("Use 0 to {BAR_FULL}.");
            self.wrong(format!("{at}.bar"), Wrong::new(what, what, fix));
        }
        if row.runs.is_some() && !self.limits.page {
            let what = "Nothing runs by itself here: this stays as it is.";
            let wrong = Wrong::new(what, what, "Use `at` for when it ends.");
            self.wrong(format!("{at}.runs"), wrong);
        } else if let Some(runs) = &row.runs {
            self.year(runs.from, format!("{at}.runs.from"));
            self.year(runs.until, format!("{at}.runs.until"));
            self.is_ok(format!("{at}.runs.until"), length_ok(runs));
        }
        self.count_people(row.person.iter().len(), at);
        if row.button.is_some()
            && let Err(why) = self.limits.buttons
        {
            self.wrong(format!("{at}.button"), Wrong::new(why, why, "Take it out."));
        } else if let Some(button) = &row.button {
            self.row_button(button, &format!("{at}.button"));
        }
    }

    fn chart(&mut self, chart: &Chart, at: &str) {
        self.charts += 1;
        let Limits { what, charts, .. } = self.limits;
        if self.charts > *charts {
            let many = if *charts == 1 { "chart" } else { "charts" };
            let rule = format!("{what} has at most {charts} {many}");
            self.total(Total::Charts, at, rule);
        }
        self.line(&chart.label, CHART_CHARS, at, "label");
        self.some_line(chart.unit.as_ref(), UNIT_CHARS, at, "unit");
        if chart.shape == ChartShape::Unknown {
            let what = "There is no such shape.";
            let fix = format!("Use {}.", ChartShape::WORDS.join(" or "));
            self.wrong(format!("{at}.shape"), Wrong::new(what, what, fix));
        }
        self.year(chart.from, format!("{at}.from"));
        self.year(chart::last(chart), format!("{at}.every_seconds"));
        if let Some(limit) = &chart.limit {
            self.line(&limit.label, NAME_CHARS, at, "limit.label");
        }
        for (i, series) in chart.series.iter().enumerate() {
            self.line(&series.name, NAME_CHARS, at, &format!("series[{i}].name"));
        }
        for (field, wrong) in chart::problems(chart) {
            self.wrong(format!("{at}.{field}"), wrong);
        }
    }

    /// A press names the row too, so a row's button may be called as another one is.
    fn row_button(&mut self, button: &RowButton, at: &str) {
        self.is_ok(format!("{at}.label"), label_ok(&button.label));
        self.is_ok(format!("{at}.custom_id"), custom_ok(&button.custom_id));
        self.style(button.style, at);
        self.people(&button.on, at, "on");
        self.text(&button.label, at);
    }
}

fn none_there() -> Wrong {
    let fix = "Put something in, or leave the block out.";
    Wrong::new("at least one", "There's nothing in here.", fix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const MAX_NODES: usize = WIDGET.nodes;
    const TOTAL_CHARS: usize = WIDGET.chars;
    const MAX_BUTTONS: usize = 5;

    fn text(t: &str) -> WidgetNode {
        WidgetNode::text(t)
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
    fn whoever_is_put_in_an_ids_place_is_there_wherever_it_was() {
        let [ada, bo, number] = [(); 3].map(|()| UserId::new());
        let content = |id: UserId| -> Vec<WidgetNode> {
            serde_json::from_value(serde_json::json!([
                { "type": "rows", "rows": [{ "id": "1", "person": id, "button":
                    { "custom_id": "cheer", "label": "Cheer", "on": [bo, id] } }] },
                { "type": "list", "items": [{ "type": "people", "ids": [id, bo] }] },
                { "type": "people", "ids": [id] }
            ]))
            .unwrap()
        };
        let mut page = content(number);
        name(&mut page, &HashMap::from([(number, ada)]));
        assert_eq!(page, content(ada));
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

    /// A remark belongs to a page (`panels.v2`), and not to a card among people's messages.
    #[test]
    fn small_text_is_for_pages_only() {
        let small = WidgetNode::Text {
            text: "by the way".into(),
            small: true,
            stands_in: false,
        };
        for content in [vec![small.clone()], vec![list(vec![small.clone()])]] {
            assert!(card_ok(&content, "card").is_err());
            assert!(refused(content).contains("small"));
        }
        assert_eq!(page_problems(&[small], Live::Can), []);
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
        assert_eq!(card_ok(&vec![long.clone(); 3], "card"), Ok(()));
        assert!(refused(vec![long; 4]).contains("3500 characters"));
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
