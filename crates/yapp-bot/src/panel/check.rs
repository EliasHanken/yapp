//! What the server refuses on a page, said before it's sent, in the same words and at the
//! same places. The server decides; `crates/app-content/tests/sdk.rs` holds the two against
//! each other with made-up pages.
//!
//! Words that are too long or hold something hidden are no problem: the server mends them.
//! What's counted here is what it keeps then ([`mended`]).

mod lines;

use std::collections::HashSet;

use time::{OffsetDateTime, UtcOffset};
use yapp_domain::{has_hidden_characters, without_hidden_characters};
use yapp_protocol::chart::Chart;
use yapp_protocol::lines::LINES as LINES_ON_SHEETS;
use yapp_protocol::panels::{PageProblem, PanelRow};
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

use super::chart;
use super::page::PanelPage;
use super::runs::wrong_length;

/// Rows in one block.
pub(super) const ROWS: usize = 50;
const MAX_PROBLEMS: usize = 20;
const PAGE_BYTES: usize = 24 * 1024;
const NODES: usize = 150;
const CHARS: usize = 12_000;
const LINES: usize = NODES * TEXT_LINES;
const PEOPLE: usize = 200;
const BUTTONS: usize = 15;
const CHARTS: usize = 8;
const PEOPLE_IN_BLOCK: usize = 50;
const TEXT_CHARS: usize = 1_000;
const TEXT_LINES: usize = 10;
const SHORT_CHARS: usize = 80;
const VALUE_CHARS: usize = 200;
const LABEL_CHARS: usize = 40;
const NAME_CHARS: usize = 100;
const PROGRESS_MAX: u32 = 1_000_000;
const FRESH_FOR: std::ops::RangeInclusive<u32> = 60..=604_800;
const YEARS: std::ops::RangeInclusive<i32> = 2000..=2199;

pub(super) fn problems(page: &PanelPage) -> Vec<PageProblem> {
    let content = mended(&page.content);
    let mut check = Check::default();
    if let Some(seconds) = page.fresh_for {
        check.number("fresh_for", seconds, FRESH_FOR);
    }
    let bytes = serde_json::to_vec(&content).map_or(0, |json| json.len());
    if bytes > PAGE_BYTES {
        let kept = PAGE_BYTES / 1024;
        check.wrong(
            "content",
            format!("This page is {} KB.", bytes.div_ceil(1024)),
            format!("Keep it to {kept} KB: show fewer things, or say them shorter."),
        );
    }
    check.blocks(&content, "content");
    check.problems.truncate(MAX_PROBLEMS);
    check.problems
}

/// What a page may only have so much of: each is told once.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Total {
    Nodes,
    Chars,
    Lines,
    People,
    Buttons,
    InSheets,
    Charts,
}

#[derive(Default)]
struct Check<'a> {
    problems: Vec<PageProblem>,
    nodes: usize,
    chars: usize,
    lines: usize,
    people: usize,
    charts: usize,
    /// The names of the buttons outside rows.
    buttons: HashSet<&'a str>,
    rows: HashSet<&'a str>,
    /// The ids of the sheets, and their lines together.
    sheets: HashSet<&'a str>,
    in_sheets: usize,
    /// The totals already told of.
    over: HashSet<Total>,
}

impl<'a> Check<'a> {
    fn wrong(&mut self, at: impl Into<String>, what: impl Into<String>, fix: impl Into<String>) {
        self.problems.push(PageProblem {
            at: at.into(),
            what: what.into(),
            fix: fix.into(),
        });
    }

    /// Tell of a total that's over its limit, the first time.
    fn total(&mut self, which: Total, at: &str) {
        if !self.over.insert(which) {
            return;
        }
        let (rule, fix) = match which {
            Total::Nodes => (
                format!("a page has at most {NODES} nodes, rows and items included"),
                "Show fewer things, or put what belongs together in one text.",
            ),
            Total::Chars => (
                format!("a page holds at most {CHARS} characters of text"),
                "Say it shorter, or show less.",
            ),
            Total::Lines => (
                format!("a page holds at most {LINES} lines of text"),
                "Use fewer line breaks.",
            ),
            Total::People => (
                format!("a page shows at most {PEOPLE} people"),
                "Show fewer people, or only say how many.",
            ),
            Total::Buttons => (
                format!("a page has at most {BUTTONS} buttons"),
                "Take some out, or put them on rows.",
            ),
            Total::InSheets => (
                format!("a page has at most {LINES_ON_SHEETS} lines on its sheets"),
                "Show the last ones, or the part that matters.",
            ),
            Total::Charts => (
                format!("a page has at most {CHARTS} charts"),
                "Show fewer, or put several series in one chart.",
            ),
        };
        self.wrong(at, format!("From here on it's too much: {rule}."), fix);
    }

    fn count(&mut self, at: &str) {
        self.nodes += 1;
        if self.nodes > NODES {
            self.total(Total::Nodes, at);
        }
    }

    fn chars(&mut self, more: usize, at: &str) {
        self.chars += more;
        if self.chars > CHARS {
            self.total(Total::Chars, at);
        }
    }

    fn text(&mut self, text: &str, at: &str) {
        self.chars(text.chars().count(), at);
        self.lines += text.split('\n').count();
        if self.lines > LINES {
            self.total(Total::Lines, at);
        }
    }

    fn count_people(&mut self, more: usize, at: &str) {
        self.people += more;
        if self.people > PEOPLE {
            self.total(Total::People, at);
        }
    }

    /// Words that must be there.
    fn needed(&mut self, text: &str, max: usize, at: String) {
        if text.is_empty() {
            self.wrong(
                at,
                "This is empty.",
                format!("Write 1 to {max} characters."),
            );
        }
    }

    /// Whether `n` is one of `fits`.
    fn number(&mut self, at: &str, n: u32, fits: std::ops::RangeInclusive<u32>) -> bool {
        if !fits.contains(&n) {
            let (least, most) = fits.into_inner();
            let what = format!("This isn't a whole number from {least} to {most}.");
            self.wrong(at, what, "Use one that is.");
            return false;
        }
        true
    }

    fn name(&mut self, name: &str, at: String) {
        let fits = (1..=NAME_CHARS).contains(&name.len());
        if !fits || !name.bytes().all(|b| b.is_ascii_graphic()) {
            let fix = format!("Use 1 to {NAME_CHARS} visible ASCII characters, no spaces.");
            self.wrong(at, "This name can't be used.", fix);
        }
    }

    fn year(&mut self, moment: OffsetDateTime, at: String) {
        let utc = moment.checked_to_offset(UtcOffset::UTC);
        if !utc.is_some_and(|utc| YEARS.contains(&utc.year())) {
            let (first, last) = YEARS.into_inner();
            let fix = format!("Use a time from {first} to {last}.");
            self.wrong(at, "This year can't be shown.", fix);
        }
    }

    fn blocks(&mut self, blocks: &'a [WidgetNode], at: &str) {
        for (i, block) in blocks.iter().enumerate() {
            let at = format!("{at}[{i}]");
            self.count(&at);
            self.block(block, &at);
        }
    }

    fn block(&mut self, block: &'a WidgetNode, at: &str) {
        match block {
            WidgetNode::Heading { text } => self.text(text, at),
            WidgetNode::Text { text, .. } => {
                self.needed(text, TEXT_CHARS, format!("{at}.text"));
                self.text(text, at);
            }
            WidgetNode::List { items } => self.blocks(items, &format!("{at}.items")),
            WidgetNode::KeyValue { rows } => {
                for (j, KeyValueRow { key, value }) in rows.iter().enumerate() {
                    let at = format!("{at}.rows[{j}]");
                    self.count(&at);
                    self.text(key, &at);
                    self.text(value, &at);
                }
            }
            WidgetNode::Progress { label, value, max } => {
                let value_fits = self.number(&format!("{at}.value"), *value, 0..=PROGRESS_MAX);
                let max_fits = self.number(&format!("{at}.max"), *max, 1..=PROGRESS_MAX);
                if !value_fits || !max_fits {
                    return;
                }
                if value > max {
                    let fix = format!("Use max from 1 to {PROGRESS_MAX}, value from 0 to max.");
                    self.wrong(at, format!("This is {value} of {max}."), fix);
                }
                self.some_text(label.as_ref(), at);
            }
            WidgetNode::Button {
                custom_id, label, ..
            } => {
                self.needed(label, LABEL_CHARS, format!("{at}.label"));
                self.name(custom_id, format!("{at}.custom_id"));
                if !self.buttons.insert(custom_id) {
                    self.wrong(
                        format!("{at}.custom_id"),
                        "Another button has this name.",
                        "Give each button outside rows its own.",
                    );
                }
                if self.buttons.len() > BUTTONS {
                    self.total(Total::Buttons, at);
                }
                self.text(label, at);
            }
            WidgetNode::Time { label, at: moment } => {
                self.year(*moment, format!("{at}.at"));
                self.some_text(label.as_ref(), at);
            }
            WidgetNode::People { label, ids } => {
                if ids.len() > PEOPLE_IN_BLOCK {
                    let what = format!("There are {} people in here.", ids.len());
                    let fix = format!("Name 1 to {PEOPLE_IN_BLOCK} people.");
                    self.wrong(format!("{at}.ids"), what, fix);
                }
                self.count_people(ids.len(), at);
                self.some_text(label.as_ref(), at);
            }
            WidgetNode::Rows { rows } => {
                for (j, row) in rows.iter().enumerate() {
                    let at = format!("{at}.rows[{j}]");
                    self.count(&at);
                    self.row(row, &at);
                }
            }
            WidgetNode::Lines { sheets } => self.sheets(sheets, at),
            WidgetNode::Chart(chart) => self.chart(chart, at),
            // An id or nothing, and what the builder can't make.
            WidgetNode::Divider | WidgetNode::Channel { .. } | WidgetNode::Unknown(_) => {}
        }
    }

    fn some_text(&mut self, text: Option<&String>, at: &str) {
        if let Some(text) = text {
            self.text(text, at);
        }
    }

    fn chart(&mut self, chart: &Chart, at: &str) {
        if let Some((field, what, fix)) = chart::wrong_step(chart) {
            return self.wrong(format!("{at}.{field}"), what, fix);
        }
        self.charts += 1;
        if self.charts > CHARTS {
            self.total(Total::Charts, at);
        }
        self.text(&chart.label, at);
        self.some_text(chart.unit.as_ref(), at);
        self.year(chart.from, format!("{at}.from"));
        self.year(chart::last(chart), format!("{at}.every_seconds"));
        self.some_text(chart.limit.as_ref().map(|limit| &limit.label), at);
        for series in &chart.series {
            self.text(&series.name, at);
        }
        for (field, what, fix) in chart::problems(chart) {
            self.wrong(format!("{at}.{field}"), what, fix);
        }
    }

    fn row(&mut self, row: &'a PanelRow, at: &str) {
        self.name(&row.id, format!("{at}.id"));
        if !self.rows.insert(&row.id) {
            self.wrong(
                format!("{at}.id"),
                "Another row on this page has this id.",
                "Give each row its own.",
            );
        }
        if row.title.is_none() && row.person.is_none() {
            self.wrong(
                at,
                "This row says nothing about what it is.",
                "Give it a `title` or a `person`.",
            );
        }
        for text in [
            &row.lead,
            &row.title,
            &row.note,
            &row.value,
            &row.value_note,
        ] {
            self.some_text(text.as_ref(), at);
        }
        if let Some(moment) = row.at {
            self.year(moment, format!("{at}.at"));
        }
        if let Some(runs) = &row.runs {
            self.year(runs.from, format!("{at}.runs.from"));
            self.year(runs.until, format!("{at}.runs.until"));
            if let Some((what, fix)) = wrong_length(runs) {
                self.wrong(format!("{at}.runs.until"), what, fix);
            }
        }
        self.count_people(row.person.iter().len(), at);
        if let Some(button) = &row.button {
            let at = format!("{at}.button");
            self.needed(&button.label, LABEL_CHARS, format!("{at}.label"));
            self.name(&button.custom_id, format!("{at}.custom_id"));
            self.count_people(button.on.len(), &at);
            self.text(&button.label, &at);
        }
    }
}

// ---- the words as the server keeps them ----------------------------------------------

/// `content` with its words as the server mends them.
fn mended(content: &[WidgetNode]) -> Vec<WidgetNode> {
    let mut content = content.to_vec();
    content.iter_mut().for_each(mend);
    content
}

fn mend(block: &mut WidgetNode) {
    match block {
        WidgetNode::Heading { text } => *text = or_dash(line(text, SHORT_CHARS)),
        WidgetNode::Text { text, .. } => *text = paragraph(text),
        WidgetNode::List { items } => items.iter_mut().for_each(mend),
        WidgetNode::KeyValue { rows } => {
            for row in rows {
                row.key = or_dash(line(&row.key, SHORT_CHARS));
                row.value = or_dash(line(&row.value, VALUE_CHARS));
            }
        }
        WidgetNode::Progress { label, .. }
        | WidgetNode::Time { label, .. }
        | WidgetNode::People { label, .. } => mend_some(label, SHORT_CHARS),
        WidgetNode::Button { label, .. } => *label = line(label, LABEL_CHARS),
        WidgetNode::Rows { rows } => rows.iter_mut().for_each(mend_row),
        WidgetNode::Lines { sheets } => lines::mend(sheets),
        WidgetNode::Chart(chart) => mend_chart(chart),
        WidgetNode::Divider | WidgetNode::Channel { .. } | WidgetNode::Unknown(_) => {}
    }
}

fn mend_row(row: &mut PanelRow) {
    let named = row.title.is_some();
    for (text, max) in [
        (&mut row.lead, 4),
        (&mut row.title, SHORT_CHARS),
        (&mut row.note, 120),
        (&mut row.value, 24),
        (&mut row.value_note, 40),
    ] {
        mend_some(text, max);
    }
    if named && row.title.is_none() && row.person.is_none() {
        row.title = Some(or_dash(String::new()));
    }
    if let Some(button) = &mut row.button {
        button.label = line(&button.label, LABEL_CHARS);
    }
}

fn mend_chart(chart: &mut Chart) {
    chart.label = or_dash(line(&chart.label, SHORT_CHARS));
    mend_some(&mut chart.unit, 8);
    let limit = chart.limit.iter_mut().map(|limit| &mut limit.label);
    let names = chart.series.iter_mut().map(|series| &mut series.name);
    for name in limit.chain(names) {
        *name = or_dash(line(name, LABEL_CHARS));
    }
}

/// Words that may be left out are, if there's nothing in them.
fn mend_some(text: &mut Option<String>, max: usize) {
    *text = (text.take())
        .map(|text| line(&text, max))
        .filter(|text| !text.is_empty());
}

fn or_dash(text: String) -> String {
    match text.is_empty() {
        true => "–".to_owned(),
        false => text,
    }
}

fn line(text: &str, max: usize) -> String {
    let breaks = |c: char| c.is_control() || breaks_a_line(c);
    let line = text.trim().replace("\r\n", " ").replace(breaks, " ");
    let line = without_hidden(line.trim());
    cut(line.trim(), max)
}

fn paragraph(text: &str) -> String {
    let text = text.trim().replace("\r\n", "\n");
    let lines = text.split('\n').take(TEXT_LINES);
    let lines: Vec<String> = lines
        .map(|line| without_hidden(&line.replace(breaks_a_line, " ")))
        .collect();
    cut(lines.join("\n").trim(), TEXT_CHARS)
}

/// Hidden, and between words: gone without a space, it would join them.
fn breaks_a_line(c: char) -> bool {
    c.is_whitespace() && (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn without_hidden(text: &str) -> String {
    match has_hidden_characters(text) {
        true => without_hidden_characters(text),
        false => text.to_owned(),
    }
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 1).collect();
    // Cut through an emoji made of several, its joiner would be left hanging.
    let kept: Vec<String> = kept.split('\n').map(without_hidden_characters).collect();
    format!("{}…", kept.join("\n").trim_end())
}

#[cfg(test)]
mod tests {
    use super::super::page::{PanelPage, Row};

    /// Where something's wrong with `page`.
    fn places(page: &PanelPage) -> Vec<String> {
        page.problems().into_iter().map(|p| p.at).collect()
    }

    #[test]
    fn whats_wrong_names_the_place_and_the_fix() {
        let page = PanelPage::new()
            .text(" ")
            .progress("Players", 12, 10)
            .button("I am in", "I'm in")
            .row(Row::new("a").title("Ada"))
            .row(Row::new("a").value("3"));
        assert_eq!(
            places(&page),
            [
                "content[0].text",
                "content[1]",
                "content[2].custom_id",
                "content[3].rows[1].id",
                "content[3].rows[1]",
            ]
        );
        let first = &page.problems()[0];
        assert_eq!(first.what, "This is empty.");
        assert_eq!(first.fix, "Write 1 to 1000 characters.");
    }

    #[test]
    fn long_words_are_cut_and_no_problem() {
        let page = PanelPage::new()
            .heading("x".repeat(500))
            .text("x\n".repeat(50))
            .row(Row::new("a").title("").note("two\nlines"));
        assert_eq!(places(&page), [""; 0]);
    }

    #[test]
    fn too_much_is_told_once_where_it_begins() {
        let page = (0..170).fold(PanelPage::new(), |page, _| page.divider());
        assert_eq!(places(&page), ["content[150]"]);
        let long = (0..30).fold(PanelPage::new(), |page, _| page.text("ü".repeat(900)));
        assert_eq!(places(&long), ["content", "content[13]"]);
    }
}
