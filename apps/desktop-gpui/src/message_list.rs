//! Virtualized message list over a `TimelineView`: rows are fetched in chunks on demand
//! and measured lazily by GPUI's `ListState`, so a 100k-row channel costs the visible
//! rows, not all of them.

use std::collections::HashMap;

use gpui::{FollowMode, ListAlignment, ListState, px};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use yapp_client_core::cache::{MessageView, TimelineView};
use yapp_domain::{MessageId, UserId};

use crate::small_moves::RowMoves;

/// Consecutive messages by one author less than this far apart share a header.
pub const GROUP_GAP_MS: i64 = 5 * 60 * 1000;
const CHUNK: usize = 128;
const MAX_CHUNKS: usize = 64;
/// How far an answer is looked for from what it answers, in rows.
const NEAR: usize = 150;
/// After a refresh, this many trailing rows are re-measured (pending rows that became
/// sent, or changed delivery state, live at the tail).
const TAIL_REMEASURE: usize = 50;

#[derive(Debug, PartialEq, Eq)]
pub struct RowLayout {
    /// Day label to draw above this row.
    pub day_separator: Option<String>,
    /// Draw author and time (start of a group).
    pub header: bool,
}

pub fn layout_for(prev: Option<&MessageView>, row: &MessageView, tz: &TimeZone) -> RowLayout {
    let day = |m: &MessageView| local(m.created_at_ms, tz).map(|z| z.date());
    let new_day = match prev {
        None => true,
        Some(p) => day(p) != day(row),
    };
    let header = new_day
        || prev.is_none_or(|p| {
            // A call record, or "Message deleted", is a line of its own, not a
            // message to group under.
            p.call.is_some()
                || p.deleted
                || p.author.id != row.author.id
                || row.created_at_ms - p.created_at_ms >= GROUP_GAP_MS
        });
    RowLayout {
        day_separator: new_day.then(|| day_label(row.created_at_ms, tz)),
        header,
    }
}

/// The row drawn above row `ix`: the list's own previous row, or for a thread's first
/// reply the thread's root (its `head`), which sits above the list. So a reply on the
/// root's day gets no day line, and one from the root's author groups under it.
pub fn row_before(
    ix: usize,
    head: Option<&MessageView>,
    row: impl FnOnce(usize) -> Option<MessageView>,
) -> Option<MessageView> {
    match ix.checked_sub(1) {
        Some(p) => row(p),
        None => head.cloned(),
    }
}

fn local(ms: i64, tz: &TimeZone) -> Option<jiff::Zoned> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| t.to_zoned(tz.clone()))
}

pub fn day_label(ms: i64, tz: &TimeZone) -> String {
    local(ms, tz).map_or_else(
        || "Unknown date".into(),
        |z| z.strftime("%A, %-d %B %Y").to_string(),
    )
}

/// How long a message may be in flight before it shows as "Sending…". Most sends finish
/// well within this, and showing the state for a few milliseconds reads as a flicker.
pub const PENDING_GRACE_MS: i64 = 500;

/// Should a message queued at `queued_at_ms` (Unix ms) show as pending at `now_ms`?
pub fn shows_pending(queued_at_ms: i64, now_ms: i64) -> bool {
    now_ms - queued_at_ms >= PENDING_GRACE_MS
}

/// The wall clock in Unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A date and time, for lists of past events.
pub fn moment_label(ms: i64, tz: &TimeZone) -> String {
    local(ms, tz).map_or_else(String::new, |z| z.strftime("%-d %b %Y, %H:%M").to_string())
}

/// When something happened, said as shortly as is clear at `now_ms`: "18:02" today,
/// "yesterday 18:02", "Mon 18:02" within the week, then "12 Dec, 18:02" and, in another
/// year, "12 Dec 2025, 18:02".
pub fn past_label(ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let (Some(at), Some(now)) = (local(ms, tz), local(now_ms, tz)) else {
        return String::new();
    };
    let days = (now.date() - at.date()).get_days();
    let says = match days {
        0 => "%H:%M",
        1 => "yesterday %H:%M",
        2..=6 => "%a %H:%M",
        _ if at.year() == now.year() => "%-d %b, %H:%M",
        _ => "%-d %b %Y, %H:%M",
    };
    at.strftime(says).to_string()
}

pub fn time_label(ms: i64, tz: &TimeZone) -> String {
    local(ms, tz).map_or_else(String::new, |z| z.strftime("%H:%M").to_string())
}

pub struct MessageList {
    pub view: TimelineView,
    pub state: ListState,
    chunks: HashMap<usize, Vec<MessageView>>,
    /// What just moved in it, to show it moving (`small_moves.rs`).
    pub(crate) moves: RowMoves,
}

impl MessageList {
    /// A channel's list: rows sit at the bottom, next to the composer.
    pub fn new(view: TimelineView) -> MessageList {
        MessageList::aligned(view, ListAlignment::Bottom)
    }

    /// A thread's list: its replies sit right under the root above it, and a long
    /// thread still follows its newest reply.
    pub fn new_thread(view: TimelineView) -> MessageList {
        MessageList::aligned(view, ListAlignment::Top)
    }

    fn aligned(view: TimelineView, alignment: ListAlignment) -> MessageList {
        let state = ListState::new(view.len(), alignment, px(800.0));
        state.set_follow_mode(FollowMode::Tail);
        MessageList {
            view,
            state,
            chunks: HashMap::new(),
            moves: RowMoves::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.view.len()
    }

    /// Row `ix`, fetched with its chunk on a miss. `None` if out of range or on a read
    /// error (logged); the list then draws an empty row rather than failing the frame.
    pub fn row(&mut self, ix: usize) -> Option<MessageView> {
        self.read(ix).cloned()
    }

    fn read(&mut self, ix: usize) -> Option<&MessageView> {
        let chunk = ix / CHUNK;
        if !self.chunks.contains_key(&chunk) {
            if self.chunks.len() >= MAX_CHUNKS {
                self.chunks.clear();
                self.moves.forget();
            }
            let start = chunk * CHUNK;
            match self.view.rows(start..start + CHUNK) {
                Ok(rows) => {
                    self.moves.read(&rows);
                    self.chunks.insert(chunk, rows);
                }
                Err(e) => {
                    log::warn!("reading rows {start}..: {e}");
                    return None;
                }
            }
        }
        self.chunks.get(&chunk)?.get(ix % CHUNK)
    }

    /// About how many messages there are before the first one here that aren't loaded. The
    /// server numbers a channel's messages from 1, and some of the numbers are replies in
    /// threads, so it goes by how many of those from the first one here on are rows.
    pub(crate) fn not_loaded(&self) -> f32 {
        let number = |ix| self.view.seq_at(ix).map(|seq| seq.get());
        let last = (0..self.len()).rev().find_map(|ix| Some((ix, number(ix)?)));
        match (number(0), last) {
            (Some(first), Some((ix, last))) => unloaded(first, last, ix + 1),
            _ => 0.0,
        }
    }

    /// The rows read so far, in list order: the ones around what's been on screen, not
    /// the whole channel (that could be 100k rows).
    pub fn loaded_rows(&self) -> impl Iterator<Item = &MessageView> {
        let mut chunks: Vec<_> = self.chunks.iter().collect();
        chunks.sort_by_key(|(chunk, _)| **chunk);
        chunks.into_iter().flat_map(|(_, rows)| rows.iter())
    }

    /// Whether row `ix` is the first with which `who` answers `order`. Not if `order` is further up
    /// than [`NEAR`] or isn't loaded, as then there may be one before.
    pub(crate) fn is_first_answer(&mut self, ix: usize, order: MessageId, who: UserId) -> bool {
        for at in (ix.saturating_sub(NEAR)..ix).rev() {
            match self.read(at) {
                Some(row) if row.id == Some(order) => return true,
                Some(row) if !answers(row, order, who) => {}
                _ => return false,
            }
        }
        false
    }

    /// Whether `who` answers `order`, which is row `ix`, in one of the [`NEAR`] rows under it.
    pub(crate) fn is_answered(&mut self, ix: usize, order: MessageId, who: UserId) -> bool {
        let end = self.len().min(ix + 1 + NEAR);
        (ix + 1..end).any(|at| self.read(at).is_some_and(|row| answers(row, order, who)))
    }

    /// The row with `local_id` among those already read (a row on screen is), without
    /// reading more.
    pub fn loaded_row(&self, local_id: i64) -> Option<MessageView> {
        self.chunks
            .values()
            .flatten()
            .find(|r| r.local_id == local_id)
            .cloned()
    }

    /// Re-read the channel index and tell the list which items changed, keeping the
    /// scroll position: rows loaded above are spliced in at the top, and the tail is
    /// re-measured. Reports how existing row indices moved.
    pub fn refresh(&mut self) -> yapp_client_core::error::Result<Refreshed> {
        let old_len = self.view.len();
        let old_first = self.row(0).map(|r| r.local_id);
        let end_in_view = self.state.is_following_tail();
        self.view.refresh()?;
        self.chunks.clear();
        let new_len = self.view.len();
        let prepended = match old_first {
            Some(id) => self.view.position_of(id)?.unwrap_or(0),
            None => 0,
        };
        match splice_plan(old_len, new_len, prepended) {
            Some(plan) => {
                move_rows(&self.state, &plan);
                let mut moves = std::mem::take(&mut self.moves);
                let sizes = [old_len, prepended, new_len];
                moves.grew(sizes, end_in_view, |ix| self.row(ix).map(|r| r.local_id));
                self.moves = moves;
                Ok(Refreshed::Kept { prepended })
            }
            None => {
                self.state.reset(new_len);
                Ok(Refreshed::Reset)
            }
        }
    }
}

fn answers(row: &MessageView, order: MessageId, who: UserId) -> bool {
    let to = row.reply_to.as_ref().map(|to| to.id);
    row.author.id == who && to == Some(order) && !row.deleted
}

/// About how many rows are before number `first`, when `rows` are from there to `last`.
fn unloaded(first: i64, last: i64, rows: usize) -> f32 {
    let numbers = (last - first + 1).max(1) as f32;
    (first - 1).max(0) as f32 * (rows as f32 / numbers).min(1.0)
}

/// How a refresh moved the rows that were already in the list.
#[derive(Debug, PartialEq, Eq)]
pub enum Refreshed {
    /// Rows kept their order; `prepended` older rows were inserted above them.
    Kept { prepended: usize },
    /// The list was rebuilt; old row indices mean nothing.
    Reset,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SplicePlan {
    pub prepend: usize,
    /// Item range (after the prepend) to replace...
    pub tail_old: std::ops::Range<usize>,
    /// ...with this many items.
    pub tail_new: usize,
}

/// How to update the list's items from `old_len` to `new_len` rows when `prepended`
/// rows were added above the old first row. `None`: counts don't fit; reset the list.
pub fn splice_plan(old_len: usize, new_len: usize, prepended: usize) -> Option<SplicePlan> {
    let base = prepended + old_len;
    let tail_start = base - old_len.min(TAIL_REMEASURE);
    let tail_new = new_len.checked_sub(tail_start)?;
    Some(SplicePlan {
        prepend: prepended,
        tail_old: tail_start..base,
        tail_new,
    })
}

/// Carry out `plan`, leaving the reader where they are. The rows that stay are measured
/// again rather than replaced: replacing the row someone is reading sends them to the
/// first of the replaced ones.
fn move_rows(state: &ListState, plan: &SplicePlan) {
    if plan.prepend > 0 {
        state.splice(0..0, plan.prepend);
    }
    let (start, old_end) = (plan.tail_old.start, plan.tail_old.end);
    let new_end = start + plan.tail_new;
    let kept = old_end.min(new_end);
    state.splice(kept..old_end, new_end - kept);
    state.remeasure_items(start..kept);
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_client_core::cache::DeliveryState;
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    #[test]
    fn whats_not_loaded_goes_by_the_messages_numbers() {
        assert_eq!(unloaded(1, 50, 50), 0.0, "all of it is here");
        assert_eq!(unloaded(951, 1000, 50), 950.0);
        // Half of the numbers are replies in threads.
        assert_eq!(unloaded(901, 1000, 50), 450.0);
        assert_eq!(unloaded(7, 7, 1), 6.0);
    }

    #[test]
    fn a_past_time_is_said_as_shortly_as_is_clear() {
        let at = |s: &str| s.parse::<Timestamp>().unwrap().as_millisecond();
        let now = at("2026-12-22T09:00:00Z"); // a Tuesday
        let label = |s: &str| past_label(at(s), now, &TimeZone::UTC);
        assert_eq!(label("2026-12-22T08:05:00Z"), "08:05");
        assert_eq!(label("2026-12-21T18:02:00Z"), "yesterday 18:02");
        assert_eq!(label("2026-12-18T18:02:00Z"), "Fri 18:02");
        assert_eq!(label("2026-12-12T18:02:00Z"), "12 Dec, 18:02");
        assert_eq!(label("2025-12-12T18:02:00Z"), "12 Dec 2025, 18:02");
    }

    fn m(author: UserId, ms: i64) -> MessageView {
        MessageView {
            components: Vec::new(),
            local_id: ms,
            id: None,
            seq: None,
            author: UserDto {
                id: author,
                username: "u".into(),
                display_name: "U".into(),
                avatar: None,
                bot: false,
            },
            body: "b".into(),
            created_at_ms: ms,
            state: DeliveryState::Sent,
            edited: false,
            attachments: Vec::new(),
            reply_to: None,
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            gif: None,
            poll: None,
            event: None,
            play: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        }
    }

    // 2025-01-06 09:00:00 UTC
    const T0: i64 = 1_736_154_000_000;

    #[test]
    fn a_call_record_stands_apart_from_messages() {
        let tz = TimeZone::UTC;
        let a = UserId::new();
        let record = MessageView {
            components: Vec::new(),
            call: Some(yapp_protocol::http::CallRecordDto {
                started_at: time::OffsetDateTime::UNIX_EPOCH,
                ended_at: time::OffsetDateTime::UNIX_EPOCH,
                missed: true,
            }),
            ..m(a, T0)
        };
        let after = layout_for(Some(&record), &m(a, T0 + 1000), &tz);
        assert!(
            after.header,
            "a message after a call record shows who wrote it"
        );
    }

    /// #237 review: "Message deleted" stands apart too, so the next message says who
    /// wrote it, and a deleted root still gets the day line above it.
    #[test]
    fn a_deleted_root_stands_apart_from_messages() {
        let tz = TimeZone::UTC;
        let a = UserId::new();
        let gone = MessageView {
            deleted: true,
            ..m(a, T0)
        };
        assert!(layout_for(Some(&gone), &m(a, T0 + 1000), &tz).header);
        assert!(layout_for(None, &gone, &tz).day_separator.is_some());
    }

    #[test]
    fn a_threads_first_reply_follows_its_root() {
        let tz = TimeZone::UTC;
        let (a, b) = (UserId::new(), UserId::new());
        let root = m(a, T0);
        let first = m(b, T0 + 60_000);
        let prev = row_before(0, Some(&root), |_| None);
        assert_eq!(
            prev.as_ref().map(|p| p.author.id),
            Some(a),
            "the root comes first"
        );
        let layout = layout_for(prev.as_ref(), &first, &tz);
        assert_eq!(
            layout.day_separator, None,
            "a reply on the root's day needs no day line under it"
        );
        let later = row_before(1, Some(&root), |ix| (ix == 0).then(|| first.clone()));
        assert_eq!(
            later.map(|p| p.author.id),
            Some(b),
            "after the first reply, the list's own row"
        );
        assert!(
            row_before(0, None, |_| None).is_none(),
            "a channel has no head"
        );
    }

    #[test]
    fn groups_by_author_within_five_minutes_and_separates_days() {
        let tz = TimeZone::UTC;
        let (a, b) = (UserId::new(), UserId::new());
        let first = layout_for(None, &m(a, T0), &tz);
        assert_eq!(
            first.day_separator.as_deref(),
            Some("Monday, 6 January 2025")
        );
        assert!(first.header);

        let same = layout_for(Some(&m(a, T0)), &m(a, T0 + GROUP_GAP_MS - 1), &tz);
        assert_eq!(
            same,
            RowLayout {
                day_separator: None,
                header: false
            }
        );

        let late = layout_for(Some(&m(a, T0)), &m(a, T0 + GROUP_GAP_MS), &tz);
        assert!(late.header && late.day_separator.is_none());

        let other = layout_for(Some(&m(a, T0)), &m(b, T0 + 1000), &tz);
        assert!(other.header);

        let next_day = layout_for(Some(&m(a, T0)), &m(a, T0 + 15 * 3_600_000), &tz);
        assert_eq!(
            next_day.day_separator.as_deref(),
            Some("Tuesday, 7 January 2025")
        );
        assert!(next_day.header, "a new day always starts a group");
        assert_eq!(time_label(T0, &tz), "09:00");
    }

    #[test]
    fn splice_plan_keeps_old_rows_and_remeasures_the_tail() {
        // One message appended to a long channel.
        assert_eq!(
            splice_plan(1000, 1001, 0),
            Some(SplicePlan {
                prepend: 0,
                tail_old: 950..1000,
                tail_new: 51
            })
        );
        // 100 older rows loaded above, nothing new below.
        assert_eq!(
            splice_plan(1000, 1100, 100),
            Some(SplicePlan {
                prepend: 100,
                tail_old: 1050..1100,
                tail_new: 50
            })
        );
        // Empty channel gets its first row.
        assert_eq!(
            splice_plan(0, 1, 0),
            Some(SplicePlan {
                prepend: 0,
                tail_old: 0..0,
                tail_new: 1
            })
        );
        // A pending row disappeared (e.g. channel purge): shrinking past the tail resets.
        assert_eq!(
            splice_plan(10, 0, 0),
            Some(SplicePlan {
                prepend: 0,
                tail_old: 0..10,
                tail_new: 0
            })
        );
        assert_eq!(splice_plan(1000, 10, 0), None);
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;

    #[test]
    fn a_quick_send_never_shows_as_pending() {
        let sent_at = 1_000_000;
        assert!(
            !shows_pending(sent_at, sent_at + 100),
            "a fast round trip looks sent"
        );
        assert!(!shows_pending(sent_at, sent_at + 499));
        assert!(
            shows_pending(sent_at, sent_at + PENDING_GRACE_MS),
            "a slow one says so"
        );
        assert!(
            !shows_pending(sent_at, sent_at - 50),
            "a clock step back is not slow"
        );
    }
}

#[cfg(test)]
mod place_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use gpui::{
        Context, IntoElement, ListOffset, Render, TestAppContext, VisualTestContext, Window, div,
        list, point, prelude::*, size,
    };

    /// A list of rows this high, as a channel draws its messages.
    struct Rows {
        state: ListState,
        heights: Rc<RefCell<Vec<f32>>>,
    }

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let heights = self.heights.clone();
            list(self.state.clone(), move |ix, _, _| {
                div().h(px(heights.borrow()[ix])).w_full().into_any()
            })
            .size_full()
        }
    }

    /// Thirty rows of 20 px in a window of 100, following the newest.
    fn thirty(cx: &mut VisualTestContext) -> (gpui::Entity<Rows>, Rc<RefCell<Vec<f32>>>) {
        let state = ListState::new(30, ListAlignment::Bottom, px(40.));
        state.set_follow_mode(FollowMode::Tail);
        let heights = Rc::new(RefCell::new(vec![20.; 30]));
        let rows = cx.new(|_| Rows {
            state,
            heights: heights.clone(),
        });
        draw(&rows, cx);
        (rows, heights)
    }

    fn draw(rows: &gpui::Entity<Rows>, cx: &mut VisualTestContext) {
        let view = rows.clone();
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, _| {
            view.into_any_element()
        });
    }

    /// A card near the newest message changes, over and over, while someone reads a
    /// little further up: what they read stays where it is.
    #[gpui::test]
    fn a_changed_message_leaves_the_reader_where_they_were(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let (rows, heights) = thirty(cx);
        let state = rows.read_with(cx, |r, _| r.state.clone());
        let place = ListOffset {
            item_ix: 12,
            offset_in_item: px(7.),
        };
        state.pause_following_tail();
        state.scroll_to(place);
        draw(&rows, cx);
        for height in [60., 80., 40.] {
            heights.borrow_mut()[28] = height;
            move_rows(&state, &splice_plan(30, 30, 0).unwrap());
            draw(&rows, cx);
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (12, px(7.)));
        }
        // And so does a new message, which only adds a row below.
        heights.borrow_mut().push(20.);
        move_rows(&state, &splice_plan(30, 31, 0).unwrap());
        draw(&rows, cx);
        assert_eq!(state.item_count(), 31);
        assert_eq!(state.logical_scroll_top().item_ix, 12);
        // Or one that goes, as a failed send you discard.
        heights.borrow_mut().pop();
        move_rows(&state, &splice_plan(31, 30, 0).unwrap());
        draw(&rows, cx);
        assert_eq!(state.item_count(), 30);
        assert_eq!(state.logical_scroll_top().item_ix, 12);
    }

    #[gpui::test]
    fn a_reader_at_the_newest_message_stays_there_as_a_card_grows(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let (rows, heights) = thirty(cx);
        let state = rows.read_with(cx, |r, _| r.state.clone());
        heights.borrow_mut()[29] = 60.;
        move_rows(&state, &splice_plan(30, 30, 0).unwrap());
        draw(&rows, cx);
        assert!(state.is_following_tail());
        assert_eq!(state.logical_scroll_top().item_ix, 30, "past the last row");
    }
}
