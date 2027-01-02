//! What an app from before `message_cards.v2` shows in the place of a chart or of rows in a card: a
//! `text` node before each, which a newer app leaves out. It's made here, for every bot alike, from
//! what the block holds. The server can't know its reader's zone, so times are in UTC.

use serde_json::Number;
use time::OffsetDateTime;
use time::macros::format_description;
use yapp_protocol::chart::{Chart, Series, digits};
use yapp_protocol::panels::{PanelRow, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::chart::moment;
use crate::tree::row_words;

/// So many rows are said; the rest are counted.
const ROWS_SAID: usize = 5;
const DAY: u32 = 86_400;
/// Smaller numbers than this are written as they came, or two decimals would make them zero.
const SMALL: f64 = 0.01;

/// `content` without such words. A bot sends them when it sends back a card it read, or makes
/// them up.
pub fn removed(mut content: Vec<WidgetNode>) -> Vec<WidgetNode> {
    content.retain(|node| !node.stands_in());
    content
}

/// `content` with words before each block that needs them.
pub fn added(content: Vec<WidgetNode>) -> Vec<WidgetNode> {
    let mut out = Vec::with_capacity(content.len());
    for node in removed(content) {
        let words = match &node {
            WidgetNode::Rows { rows } => Some(rows_say(rows)),
            WidgetNode::Chart(chart) => Some(chart_says(chart)),
            _ => None,
        };
        out.extend(words.map(|text| WidgetNode::Text {
            text,
            small: false,
            stands_in: true,
        }));
        out.push(node);
    }
    out
}

fn rows_say(rows: &[PanelRow]) -> String {
    let mut lines: Vec<String> = rows.iter().take(ROWS_SAID).map(row_says).collect();
    if let Some(more) = rows.len().checked_sub(ROWS_SAID).filter(|more| *more > 0) {
        lines.push(format!("and {more} more"));
    }
    lines.join("\n")
}

/// A row's words, and in words what's drawn on it.
fn row_says(row: &PanelRow) -> String {
    // Never who: the server doesn't put names on a card.
    let someone = (row.title.is_none() && row.person.is_some()).then(|| "Someone".to_owned());
    let words = Some(row_words(row)).filter(|words| !words.is_empty());
    let at = row.at.map(|at| said(at, false));
    let tone = row.tone.and_then(RowTone::word).map(str::to_owned);
    let bar = row.bar.map(|full| format!("{full} %"));
    let parts = [someone, words, at, tone, bar];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// "Memory: first 1.2 GB (1 Jan 2027), last 3 GB (5 Jan 2027), lowest 1.2 GB, highest 3 GB."
fn chart_says(chart: &Chart) -> String {
    let mut says = match &chart.series[..] {
        [one] => format!("{}: {}.", chart.label, series_says(chart, one)),
        several => {
            let each = several.iter().map(|one| {
                let numbers = series_says(chart, one);
                format!(" {}: {numbers}.", one.name)
            });
            format!("{}.{}", chart.label, each.collect::<String>())
        }
    };
    if let Some(limit) = &chart.limit {
        let at = number(chart, &limit.at);
        says.push_str(&format!(" The line at {at}: {}.", limit.label));
    }
    says
}

fn series_says(chart: &Chart, series: &Series) -> String {
    let numbers = series.values.iter().enumerate();
    let numbers: Vec<(usize, &Number)> = numbers
        .filter_map(|(step, number)| Some((step, number.as_ref()?)))
        .collect();
    let by_size = |a: &&(usize, &Number), b: &&(usize, &Number)| {
        let size = |number: &Number| number.as_f64().unwrap_or_default();
        size(a.1).total_cmp(&size(b.1))
    };
    let (Some(first), Some(last)) = (numbers.first(), numbers.last()) else {
        return "no numbers".to_owned();
    };
    let lowest = numbers.iter().min_by(by_size).unwrap_or(first);
    let highest = numbers.iter().max_by(by_size).unwrap_or(first);
    let when = |step: usize| said(moment(chart, step), chart.every_seconds.is_multiple_of(DAY));
    let at = |(step, n): &(usize, &Number)| format!("{} ({})", number(chart, n), when(*step));
    format!(
        "first {}, last {}, lowest {}, highest {}",
        at(first),
        at(last),
        number(chart, lowest.1),
        number(chart, highest.1)
    )
}

fn number(chart: &Chart, number: &Number) -> String {
    let size = number.as_f64().unwrap_or_default();
    let text = match size != 0.0 && size.abs() < SMALL {
        true => number.to_string(),
        false => digits(size, 2),
    };
    match &chart.unit {
        Some(unit) => format!("{text} {unit}"),
        None => text,
    }
}

fn said(at: OffsetDateTime, day_only: bool) -> String {
    let at = at.checked_to_offset(time::UtcOffset::UTC).unwrap_or(at);
    let day = format_description!("[day padding:none] [month repr:short] [year]");
    let whole =
        format_description!("[day padding:none] [month repr:short] [year] [hour]:[minute] UTC");
    let said = match day_only {
        true => at.format(&day),
        false => at.format(&whole),
    };
    said.unwrap_or_else(|_| at.date().to_string())
}
