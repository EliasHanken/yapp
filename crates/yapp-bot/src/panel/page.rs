//! What a panel shows: a page of blocks, from the top.

use std::collections::HashSet;
use std::time::Duration;

use time::{OffsetDateTime, UtcOffset};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::panels::{
    PageProblem, PanelRow, RowButton, RowIcon, RowTone, Runs, SetPanelRequest,
};
use yapp_protocol::version::{LINES, LINES_LIVE, PANEL_CHARTS, PANELS_2};
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

use super::chart::Chart;
use super::runs::still_bar;
use super::{Sheet, check};

/// A panel's page, built block by block. The app draws it in its own style.
///
/// ```
/// # use yapp_bot::{PanelPage, Row, types::{RowIcon, RowTone}};
/// # let (ada, kick_off) = (yapp_bot::types::UserId::new(), time::OffsetDateTime::now_utc());
/// let page = PanelPage::new()
///     .time("Kick-off", kick_off)
///     .people("Who's in", [ada])
///     .heading("What we need")
///     .row(Row::new("snacks").icon(RowIcon::Food).title("Snacks").button("bring", "I'll bring it"))
///     .row(Row::new("ball").title("A ball").person(ada).tone(RowTone::Good))
///     .primary("in", "I'm in");
/// assert!(page.problems().is_empty());
/// ```
///
/// - **People and times go as such**, never in words: each reader sees names as they are
///   now, and times in their own zone.
/// - **Words that don't fit are cut** by the server, so one long name never costs the page.
///   What can't be shown at all is in [`Self::problems`].
/// - **At most:** 150 blocks (a row counts as one), 12,000 characters, 200 people, 15
///   buttons besides one on each row, and 24 KB in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelPage {
    pub(super) content: Vec<WidgetNode>,
    /// In seconds.
    pub(super) fresh_for: Option<u32>,
}

impl PanelPage {
    /// An empty page: "Nothing here right now."
    pub fn new() -> PanelPage {
        PanelPage::default()
    }

    /// A page of blocks made elsewhere, true for `fresh_for` seconds if that's given.
    pub fn of(content: Vec<WidgetNode>, fresh_for: Option<u32>) -> PanelPage {
        PanelPage { content, fresh_for }
    }

    /// A short title for what follows.
    pub fn heading(self, text: impl Into<String>) -> PanelPage {
        self.block(WidgetNode::Heading { text: text.into() })
    }

    /// A paragraph; may hold line breaks.
    pub fn text(self, text: impl Into<String>) -> PanelPage {
        self.block(WidgetNode::text(text))
    }

    /// A remark, small and grey. Right after [`Self::lines`] it's at the foot of their box, and
    /// after a button beside it.
    pub fn small(self, text: impl Into<String>) -> PanelPage {
        self.block(WidgetNode::Text {
            text: text.into(),
            small: true,
            stands_in: false,
        })
    }

    /// Lines with a bullet each. None at all adds nothing.
    pub fn list<T: Into<String>>(self, items: impl IntoIterator<Item = T>) -> PanelPage {
        let items = items.into_iter();
        let items: Vec<WidgetNode> = items.map(WidgetNode::text).collect();
        match items.is_empty() {
            true => self,
            false => self.block(WidgetNode::List { items }),
        }
    }

    /// A name and its value, in two columns with those added right before and after it.
    pub fn pair(mut self, key: impl Into<String>, value: impl Into<String>) -> PanelPage {
        let pair = KeyValueRow {
            key: key.into(),
            value: value.into(),
        };
        if let Some(WidgetNode::KeyValue { rows }) = self.content.last_mut() {
            rows.push(pair);
            return self;
        }
        self.block(WidgetNode::KeyValue { rows: vec![pair] })
    }

    /// How far along something is: `value` of `max`, no further.
    pub fn progress(self, label: impl Into<String>, value: u32, max: u32) -> PanelPage {
        self.block(WidgetNode::Progress {
            label: Some(label.into()),
            value,
            max,
        })
    }

    /// A moment, which each reader sees in their own zone, with how far off it is.
    pub fn time(self, label: impl Into<String>, at: OffsetDateTime) -> PanelPage {
        self.block(WidgetNode::Time {
            label: Some(label.into()),
            at: in_utc(at),
        })
    }

    /// People, as pictures and names, without notifying them: up to 50, each once. Nobody
    /// at all adds nothing.
    pub fn people(
        self,
        label: impl Into<String>,
        ids: impl IntoIterator<Item = UserId>,
    ) -> PanelPage {
        let ids = each_once(ids);
        match ids.is_empty() {
            true => self,
            false => self.block(WidgetNode::People {
                label: Some(label.into()),
                ids,
            }),
        }
    }

    /// A way into a channel of the workspace, for readers who can see it.
    pub fn channel(self, id: ChannelId) -> PanelPage {
        self.block(WidgetNode::Channel { id })
    }

    /// A line between parts.
    pub fn divider(self) -> PanelPage {
        self.block(WidgetNode::Divider)
    }

    /// A row. It lines up with those added right before and after it.
    pub fn row(mut self, row: Row) -> PanelPage {
        if let Some(WidgetNode::Rows { rows }) = self.content.last_mut()
            && rows.len() < check::ROWS
        {
            rows.push(row.0);
            return self;
        }
        self.block(WidgetNode::Rows { rows: vec![row.0] })
    }

    /// A row for each of `rows`.
    pub fn rows(self, rows: impl IntoIterator<Item = Row>) -> PanelPage {
        rows.into_iter().fold(self, PanelPage::row)
    }

    /// Text in letters of one width: code, a log, what a program printed. With two sheets or
    /// more, each gets a tab. None at all adds nothing.
    pub fn lines(self, sheets: impl IntoIterator<Item = Sheet>) -> PanelPage {
        let sheets: Vec<_> = sheets.into_iter().map(|sheet| sheet.0).collect();
        match sheets.is_empty() {
            true => self,
            false => self.block(WidgetNode::Lines { sheets }),
        }
    }

    /// Numbers over time.
    pub fn chart(self, chart: Chart) -> PanelPage {
        self.block(WidgetNode::Chart(chart.0))
    }

    /// A button. Pressing it runs the [`crate::Bot::button`] of its route: `custom_id`, or
    /// what's before the `:` in it.
    pub fn button(self, custom_id: impl Into<String>, label: impl Into<String>) -> PanelPage {
        self.styled(custom_id, label, ButtonStyle::Secondary)
    }

    /// The button for the main thing to do.
    pub fn primary(self, custom_id: impl Into<String>, label: impl Into<String>) -> PanelPage {
        self.styled(custom_id, label, ButtonStyle::Primary)
    }

    /// A button for something that can't be undone.
    pub fn danger(self, custom_id: impl Into<String>, label: impl Into<String>) -> PanelPage {
        self.styled(custom_id, label, ButtonStyle::Danger)
    }

    /// For how long this page is true, from a minute to a week. If nothing newer comes, it
    /// fades and says since when the bot is quiet. A [`super::Panel`] sends it again in time.
    pub fn fresh_for(mut self, time: Duration) -> PanelPage {
        self.fresh_for = Some(u32::try_from(time.as_secs()).unwrap_or(u32::MAX));
        self
    }

    /// Why the server would refuse this page: where, what, and what to do, 20 at most. None
    /// if it's fine. Worth a test of your own with the longest page you can think of.
    pub fn problems(&self) -> Vec<PageProblem> {
        check::problems(self)
    }

    /// The page as the bot API takes it.
    pub fn into_request(self) -> SetPanelRequest {
        SetPanelRequest {
            content: self.content,
            fresh_for: self.fresh_for,
        }
    }

    fn styled(
        self,
        custom_id: impl Into<String>,
        label: impl Into<String>,
        style: ButtonStyle,
    ) -> PanelPage {
        self.block(WidgetNode::Button {
            custom_id: custom_id.into(),
            label: label.into(),
            style,
        })
    }

    /// What the server has to be able to do for its blocks, beyond panels.
    pub(crate) fn needs(&self) -> impl Iterator<Item = &'static str> {
        let second = self.content.iter().any(is_second).then_some(PANELS_2);
        self.content.iter().flat_map(needs).chain(second)
    }

    /// Without what a server that can do no more than `features` would refuse the page for: a
    /// block it doesn't know, the sheets of one whose lines come live, and of others how they
    /// look.
    pub(crate) fn for_a_server_with(mut self, features: &[String]) -> PanelPage {
        let can = |need: &str| features.iter().any(|f| f == need);
        self.content.retain_mut(|block| match block {
            WidgetNode::Lines { sheets } => {
                sheets.retain(|sheet| !sheet.live || can(LINES_LIVE));
                can(LINES) && !sheets.is_empty()
            }
            block => needs(block).all(can),
        });
        if !can(PANELS_2) {
            self.content.iter_mut().for_each(as_before);
        }
        self
    }

    fn block(mut self, block: WidgetNode) -> PanelPage {
        self.content.push(block);
        self
    }
}

/// One row of a page or a card: a person in a score list, a lift, a machine, a task. It needs a
/// [`title`](Self::title) or a [`person`](Self::person); the rest is up to you.
///
/// ```text
/// lead  icon  Title                 value   [ button ]
///  1    ( )   note   ████████░░  value_note
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row(PanelRow);

impl Row {
    pub(crate) fn into_row(self) -> PanelRow {
        self.0
    }

    /// `id` is your own name for the row, once on the page and without spaces. The app
    /// follows the row by it when it moves, and a press says it ([`crate::Interaction::row`]).
    pub fn new(id: impl Into<String>) -> Row {
        Row(PanelRow::new(id))
    }

    /// A place or a day, before everything: "1", "Fri". Up to 4 characters.
    pub fn lead(mut self, lead: impl Into<String>) -> Row {
        self.0.lead = Some(lead.into());
        self
    }

    pub fn icon(mut self, icon: RowIcon) -> Row {
        self.0.icon = Some(icon).filter(|icon| *icon != RowIcon::Unknown);
        self
    }

    /// Their picture, and their name if there's no title.
    pub fn person(mut self, who: UserId) -> Row {
        self.0.person = Some(who);
        self
    }

    /// Up to 80 characters.
    pub fn title(mut self, title: impl Into<String>) -> Row {
        self.0.title = Some(title.into());
        self
    }

    /// Smaller, under the title. Up to 120 characters.
    pub fn note(mut self, note: impl Into<String>) -> Row {
        self.0.note = Some(note.into());
        self
    }

    /// On the right: "14", "Down". Up to 24 characters.
    pub fn value(mut self, value: impl Into<String>) -> Row {
        self.0.value = Some(value.into());
        self
    }

    /// Smaller, under the value. Up to 40 characters.
    pub fn value_note(mut self, note: impl Into<String>) -> Row {
        self.0.value_note = Some(note.into());
        self
    }

    /// A moment, in each reader's own zone: the value if there's none, else under it.
    pub fn at(mut self, at: OffsetDateTime) -> Row {
        self.0.at = Some(in_utc(at));
        self
    }

    /// How it's doing: a shape and a colour.
    pub fn tone(mut self, tone: RowTone) -> Row {
        self.0.tone = Some(tone).filter(|tone| *tone != RowTone::Unknown);
        self
    }

    /// A bar, `value` of `full` long.
    pub fn bar(mut self, value: u64, full: u64) -> Row {
        let hundredths = u128::from(value) * 100 / u128::from(full.max(1));
        self.0.bar = Some(u8::try_from(hundredths.min(100)).unwrap_or(100));
        self
    }

    /// It goes on from `from` until `until`, a year at most: the app moves the bar and counts
    /// down by itself, all of it from this one page. After `until` it says "any moment now",
    /// and what comes then is yours to send.
    ///
    /// The time left is the [`value`](Self::value) if there's none. An app from before this
    /// shows a [`bar`](Self::bar) that stands still: how far it is now, unless you gave one.
    pub fn runs(mut self, from: OffsetDateTime, until: OffsetDateTime) -> Row {
        let runs = Runs {
            from: in_utc(from),
            until: in_utc(until),
        };
        let still = still_bar(&runs, OffsetDateTime::now_utc());
        self.0.bar.get_or_insert(still);
        self.0.runs = Some(runs);
        self
    }

    /// The row's one button. All rows may have the same `custom_id`.
    pub fn button(self, custom_id: impl Into<String>, label: impl Into<String>) -> Row {
        self.with(RowButton::new(custom_id, label))
    }

    /// The same, for the main thing to do.
    pub fn primary(self, custom_id: impl Into<String>, label: impl Into<String>) -> Row {
        self.with(RowButton {
            style: ButtonStyle::Primary,
            ..RowButton::new(custom_id, label)
        })
    }

    /// The same, for something that can't be undone.
    pub fn danger(self, custom_id: impl Into<String>, label: impl Into<String>) -> Row {
        self.with(RowButton {
            style: ButtonStyle::Danger,
            ..RowButton::new(custom_id, label)
        })
    }

    /// A button that's on for some: `on` see it pressed in ("I'm in", "I'm on it"). What the
    /// next press does is yours to decide.
    pub fn toggle(
        self,
        custom_id: impl Into<String>,
        label: impl Into<String>,
        on: impl IntoIterator<Item = UserId>,
    ) -> Row {
        self.with(RowButton {
            on: each_once(on),
            ..RowButton::new(custom_id, label)
        })
    }

    fn with(mut self, button: RowButton) -> Row {
        self.0.button = Some(button);
        self
    }
}

/// The features a server must have for this block, if it's newer than panels.
fn needs(block: &WidgetNode) -> impl Iterator<Item = &'static str> {
    let (first, live) = match block {
        WidgetNode::Lines { sheets } => (Some(LINES), sheets.iter().any(|sheet| sheet.live)),
        WidgetNode::Chart(_) => (Some(PANEL_CHARTS), false),
        _ => (None, false),
    };
    first.into_iter().chain(live.then_some(LINES_LIVE))
}

/// Whether something in it takes `panels.v2`.
fn is_second(block: &WidgetNode) -> bool {
    match block {
        WidgetNode::Text { small, .. } => *small,
        WidgetNode::List { items } => items.iter().any(is_second),
        WidgetNode::Rows { rows } => {
            (rows.iter()).any(|row| row.icon.is_some_and(RowIcon::is_second))
        }
        _ => false,
    }
}

/// The same words without it.
fn as_before(block: &mut WidgetNode) {
    match block {
        WidgetNode::Text { small, .. } => *small = false,
        WidgetNode::List { items } => items.iter_mut().for_each(as_before),
        WidgetNode::Rows { rows } => {
            for row in rows {
                row.icon = row.icon.filter(|icon| !icon.is_second());
            }
        }
        _ => {}
    }
}

fn each_once(ids: impl IntoIterator<Item = UserId>) -> Vec<UserId> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

/// The same moment, as every zone can be written.
pub(super) fn in_utc(at: OffsetDateTime) -> OffsetDateTime {
    at.checked_to_offset(UtcOffset::UTC).unwrap_or(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_belongs_together_is_one_block() {
        let page = PanelPage::new()
            .pair("Pitch", "North")
            .pair("Bring", "Water")
            .rows((0..60).map(|n| Row::new(format!("r{n}")).title("Someone")))
            .divider()
            .row(Row::new("last").title("Someone"));
        let rows = |n: usize| match &page.content[n] {
            WidgetNode::Rows { rows } => rows.len(),
            WidgetNode::KeyValue { rows } => rows.len(),
            _ => 0,
        };
        assert_eq!([0, 1, 2, 3, 4].map(rows), [2, 50, 10, 0, 1]);
        assert_eq!(page.problems(), []);
    }

    #[test]
    fn nobody_is_there_twice_and_nothing_empty_is_a_block() {
        let ada = UserId::new();
        let page = PanelPage::new()
            .people("In", [ada, ada])
            .people("Out", [])
            .list(Vec::<String>::new())
            .row(Row::new("a").title("A").toggle("in", "In", [ada, ada]));
        assert_eq!(page.content.len(), 2);
        assert_eq!(page.problems(), []);
    }

    #[test]
    fn a_bar_is_never_more_than_full() {
        let bar = |value, full| Row::new("a").bar(value, full).0.bar;
        assert_eq!(bar(3, 4), Some(75));
        assert_eq!(bar(9, 4), Some(100));
        assert_eq!(bar(1, 0), Some(100));
        assert_eq!(bar(0, 0), Some(0));
        assert_eq!(bar(u64::MAX, u64::MAX), Some(100));
    }
}
