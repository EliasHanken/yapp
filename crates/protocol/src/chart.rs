//! Numbers over time on a panel or in a message's card
//! ([`WidgetNode::Chart`](crate::widgets::WidgetNode::Chart)):
//! one to three series with the same steps, drawn by the app as lines or bars, in its own
//! colours. The numbers go as they are, so nothing is rounded on the way.

use serde::{Deserialize, Serialize};
use serde_json::Number;
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chart {
    /// What it's about: "Memory".
    pub label: String,
    /// After each number: "%", "GB".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "ChartShape::is_line")]
    pub shape: ChartShape,
    /// When the first step begins.
    #[serde(with = "time::serde::rfc3339")]
    pub from: OffsetDateTime,
    /// How long a step is.
    pub every_seconds: u32,
    /// Where the axis ends below and above, if the numbers don't go further. The app always
    /// writes both, whoever chose them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<ChartLimit>,
    pub series: Vec<Series>,
}

/// How a chart is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartShape {
    #[default]
    Line,
    Bars,
    /// A shape a newer server knows: drawn as a line. A bot may never send it.
    #[serde(other)]
    Unknown,
}

impl ChartShape {
    /// Every shape a bot may send, by its word.
    pub const WORDS: &[&str] = &["line", "bars"];

    fn is_line(&self) -> bool {
        *self == ChartShape::Line
    }
}

/// A line across a chart that means something: "Full", "Too dry below 30 %".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartLimit {
    pub at: Number,
    pub label: String,
}

/// One thing that was counted or measured, once each step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    /// The oldest first; `None` where there was no number, which isn't zero.
    pub values: Vec<Option<Number>>,
}

/// `number` with so many decimals at most, and commas from five digits on.
pub fn digits(number: f64, decimals: usize) -> String {
    let mut text = format!("{:.*}", decimals, number.abs());
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    let whole = text.find('.').unwrap_or(text.len());
    // Four digits read well as they are.
    if whole > 4 {
        for at in (1..whole).rev().filter(|at| (whole - at) % 3 == 0) {
            text.insert(at, ',');
        }
    }
    if number < 0.0 && text != "0" {
        text.insert(0, '−');
    }
    text
}
