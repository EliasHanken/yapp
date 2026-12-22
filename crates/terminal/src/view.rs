//! A viewer's copy of a shared screen. Updates come from another person's app, which may
//! have been changed, so every number is checked before it is used and the memory it can
//! take has a ceiling.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar as _;

use crate::wire::{Attrs, COLS, MARKS, PACKET, PARTS, ROWS, Row, SCROLL, Update, hidden};

/// Lines kept from when watching began.
const KEPT: usize = 5_000;

/// What became of a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// The screen is as the sharer sent it.
    Current,
    /// More is to come before the screen changes, or a first full screen is.
    Waiting,
    /// An update went missing: ask for a fresh screen.
    Gap,
    /// An honest `yapp-term` never sends this: stop watching.
    Bad,
}

/// How the share goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    /// Changes are told as they happen.
    #[default]
    Live,
    /// The sharer paused; the screen is blank, or the last one from before.
    Paused,
    /// It is over; the screen is the last one, or blank if the sharer stopped it.
    Ended,
}

/// Something above the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Past {
    /// A line that scrolled off.
    Line(Row),
    /// That many lines went by too fast to send.
    Skipped(u64),
}

/// The screen, what came before it, and where the sharing stands.
#[derive(Debug, Default)]
pub struct View {
    state: State,
    size: [u16; 2],
    cursor: Option<[u16; 2]>,
    screen: Vec<Row>,
    past: VecDeque<Past>,
    epoch: u32,
    n: u64,
    /// There is a full screen to build on.
    ready: bool,
    /// Of the update that is coming in, the packets so far.
    parts: Vec<Update>,
}

impl View {
    /// How the share goes.
    pub fn state(&self) -> State {
        self.state
    }

    /// Columns and rows; zero before the first screen.
    pub fn size(&self) -> [u16; 2] {
        self.size
    }

    /// The cursor's row and column, always on the screen; none while it's hidden.
    pub fn cursor(&self) -> Option<[u16; 2]> {
        self.cursor
    }

    /// The screen's rows, from the top.
    pub fn screen(&self) -> &[Row] {
        &self.screen
    }

    /// What scrolled off, the oldest first.
    pub fn past(&self) -> &VecDeque<Past> {
        &self.past
    }

    /// Takes the next packet from the sharer.
    pub fn take(&mut self, packet: &[u8]) -> Took {
        if packet.len() > PACKET {
            return Took::Bad;
        }
        let Ok(update) = serde_json::from_slice::<Update>(packet) else {
            return Took::Bad;
        };
        let (n, epoch, [part, of], whole) = match &update {
            Update::Screen { n, epoch, part, .. } => (*n, *epoch, *part, true),
            Update::Rows { n, epoch, part, .. } => (*n, *epoch, *part, false),
            Update::Paused => return self.goes(State::Paused),
            Update::Ended => return self.goes(State::Ended),
            Update::Unknown => return self.took(),
        };
        if part == 0 || part > of || usize::from(of) > PARTS {
            return Took::Bad;
        }
        if !whole && !self.ready {
            return Took::Waiting;
        }
        if !whole && n <= self.n {
            // Sent before the fresh screen this view got meanwhile.
            return Took::Current;
        }
        if usize::from(part) != self.parts.len() + 1 {
            self.parts.clear();
            if part != 1 {
                return self.gap();
            }
        }
        self.parts.push(update);
        if part < of {
            return Took::Waiting;
        }
        let parts = std::mem::take(&mut self.parts);
        if !whole && (n != self.n.wrapping_add(1) || epoch != self.epoch) {
            return self.gap();
        }
        for (i, update) in parts.into_iter().enumerate() {
            if self.apply(update, i == 0).is_none() {
                self.ready = false;
                return Took::Bad;
            }
        }
        (self.n, self.epoch, self.ready) = (n, epoch, true);
        if whole {
            self.state = State::Live;
        }
        Took::Current
    }

    fn goes(&mut self, state: State) -> Took {
        self.state = state;
        self.took()
    }

    fn took(&self) -> Took {
        if self.ready {
            Took::Current
        } else {
            Took::Waiting
        }
    }

    fn gap(&mut self) -> Took {
        self.ready = false;
        Took::Gap
    }

    /// None if a number in it can't be true.
    fn apply(&mut self, update: Update, first: bool) -> Option<()> {
        match update {
            Update::Screen {
                size: [cols, rows],
                cursor,
                lines,
                past,
                ..
            } => {
                if cols == 0 || rows == 0 || cols > COLS || rows > ROWS {
                    return None;
                }
                if first {
                    self.size = [cols, rows];
                    self.screen = vec![Row::default(); usize::from(rows)];
                    self.past.clear();
                }
                self.replace(lines)?;
                if self.past.len() + past.len() > SCROLL {
                    return None;
                }
                for row in past {
                    let row = self.checked(row)?;
                    self.past.push_front(Past::Line(row));
                }
                self.point(cursor);
            }
            Update::Rows {
                cursor,
                shift,
                skipped,
                scrolled,
                lines,
                ..
            } => {
                if first {
                    self.scroll(usize::from(shift), skipped)?;
                }
                let start = self.past.len().checked_sub(usize::from(shift))?;
                for (i, row) in scrolled {
                    if i >= shift {
                        return None;
                    }
                    let row = self.checked(row)?;
                    *self.past.get_mut(start + usize::from(i))? = Past::Line(row);
                }
                self.replace(lines)?;
                self.point(cursor);
            }
            Update::Paused | Update::Ended | Update::Unknown => {}
        }
        Some(())
    }

    /// Moves the screen up by `shift` rows, or past `skipped` lines.
    fn scroll(&mut self, shift: usize, skipped: u64) -> Option<()> {
        if shift > SCROLL {
            return None;
        }
        let rows = self.screen.len();
        if skipped > 0 {
            self.past.push_back(Past::Skipped(skipped));
            self.screen.fill(Row::default());
        }
        for _ in 0..shift.min(rows) {
            // Blank after a skip, when `scrolled` brings every line.
            self.past.push_back(Past::Line(self.screen.remove(0)));
            self.screen.push(Row::default());
        }
        for _ in rows..shift {
            self.past.push_back(Past::Line(Row::default()));
        }
        while self.past.len() > KEPT {
            self.past.pop_front();
        }
        Some(())
    }

    fn replace(&mut self, lines: Vec<(u16, Row)>) -> Option<()> {
        for (i, row) in lines {
            let row = self.checked(row)?;
            *self.screen.get_mut(usize::from(i))? = row;
        }
        Some(())
    }

    fn point(&mut self, cursor: Option<[u16; 2]>) {
        let [cols, rows] = self.size;
        self.cursor = cursor.map(|[row, col]| [row.min(rows - 1), col.min(cols - 1)]);
    }

    /// `row` with a box for every character that hides or turns text or doesn't fit its
    /// cell; none if the row is wider than the screen or a cell holds more than one could.
    ///
    /// Boxes rather than a refusal: the sharer's version may know other characters.
    fn checked(&self, mut row: Row) -> Option<Row> {
        let mut width = 0usize;
        for run in &mut row.runs {
            width += run.width();
            let one_cell = run.look.attrs.has(Attrs::ONE_CELL);
            if run.text.is_empty()
                || width > usize::from(self.size[0])
                || (one_cell && run.text.chars().count() > 1 + MARKS)
            {
                return None;
            }
            let cell = if run.look.attrs.has(Attrs::WIDE) {
                2
            } else {
                1
            };
            let fits =
                |c: char| !hidden(c) && matches!(c.width(), Some(w) if (1..=cell).contains(&w));
            let is_mark = |c: char| !hidden(c) && c.width() == Some(0);
            let boxed = |c: char| if fits(c) { c } else { '\u{fffd}' };
            run.text = if one_cell {
                let mut chars = run.text.chars();
                let base = chars.next().map(boxed);
                base.into_iter()
                    .chain(chars.filter(|c| is_mark(*c)))
                    .collect()
            } else {
                run.text.chars().map(boxed).collect()
            };
        }
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn json(text: &str) -> &[u8] {
        text.as_bytes()
    }

    fn watching() -> View {
        let mut view = View::default();
        let first = r#"{"t":"screen","epoch":1,"n":4,"part":[1,1],"size":[10,3],"cursor":[1,2],
            "lines":[[0,{"r":["one"]}],[1,{"r":["two"]}]],"past":[{"r":["newer"]},{"r":["older"]}]}"#;
        assert_eq!(view.take(json(first)), Took::Current);
        view
    }

    fn texts(view: &View) -> Vec<String> {
        view.screen().iter().map(Row::text).collect()
    }

    fn past(view: &View) -> Vec<String> {
        view.past()
            .iter()
            .map(|p| match p {
                Past::Line(row) => row.text(),
                Past::Skipped(n) => format!("({n} skipped)"),
            })
            .collect()
    }

    #[test]
    fn rows_that_leave_the_top_become_the_past() {
        let mut view = watching();
        let scroll = r#"{"t":"rows","epoch":1,"n":5,"part":[1,1],"cursor":[2,0],"shift":1,
            "lines":[[2,{"r":["four"]}]]}"#;
        assert_eq!(view.take(json(scroll)), Took::Current);
        assert_eq!(texts(&view), ["two", "", "four"]);
        assert_eq!(past(&view), ["older", "newer", "one"]);
    }

    #[test]
    fn skipped_lines_are_said_and_the_screen_starts_blank() {
        let mut view = watching();
        let flood = r#"{"t":"rows","epoch":1,"n":5,"part":[1,1],"cursor":[2,0],"shift":2,"skipped":90,
            "scrolled":[[0,{"r":["y"]}],[1,{"r":["z"]}]],"lines":[[0,{"r":["end"]}]]}"#;
        assert_eq!(view.take(json(flood)), Took::Current);
        assert_eq!(texts(&view), ["end", "", ""]);
        assert_eq!(past(&view), ["older", "newer", "(90 skipped)", "y", "z"]);
    }

    #[test]
    fn a_missing_update_is_a_gap_until_a_fresh_screen_comes() {
        let mut view = watching();
        let late = r#"{"t":"rows","epoch":1,"n":6,"part":[1,1],"cursor":[0,0]}"#;
        assert_eq!(view.take(json(late)), Took::Gap);
        assert_eq!(texts(&view), ["one", "two", ""], "the old screen stays up");
        let next = r#"{"t":"rows","epoch":1,"n":7,"part":[1,1],"cursor":[0,0]}"#;
        assert_eq!(view.take(json(next)), Took::Waiting);
        let fresh = r#"{"t":"screen","epoch":2,"n":7,"part":[1,1],"size":[10,3],"cursor":[0,0]}"#;
        assert_eq!(view.take(json(fresh)), Took::Current);
        assert_eq!(texts(&view), ["", "", ""]);
    }

    #[test]
    fn a_pause_keeps_the_screen_and_a_new_one_ends_it() {
        let mut view = watching();
        assert_eq!(view.take(json(r#"{"t":"paused"}"#)), Took::Current);
        assert_eq!(view.state(), State::Paused);
        assert_eq!(texts(&view), ["one", "two", ""]);
        let on = r#"{"t":"screen","epoch":2,"n":5,"part":[1,1],"size":[10,3],"cursor":[0,0]}"#;
        assert_eq!(view.take(json(on)), Took::Current);
        assert_eq!(view.state(), State::Live);
        assert_eq!(view.take(json(r#"{"t":"ended"}"#)), Took::Current);
        assert_eq!(view.state(), State::Ended);
    }

    #[test]
    fn what_an_honest_helper_never_sends_is_bad() {
        let rows = |rest: &str| {
            format!(r#"{{"t":"rows","epoch":1,"n":5,"part":[1,1],"cursor":[0,0],{rest}}}"#)
        };
        let screen = |size: &str| {
            format!(r#"{{"t":"screen","epoch":1,"n":5,"part":[1,1],"size":{size},"cursor":[0,0]}}"#)
        };
        for bad in [
            "\u{1b}[31m".to_owned(),
            "x".repeat(PACKET + 1),
            screen("[501,3]"),
            screen("[10,201]"),
            screen("[0,0]"),
            rows(r#""lines":[[3,{}]]"#),
            rows(r#""lines":[[0,{"r":["eleven wide"]}]]"#),
            rows(r#""lines":[[0,{"r":[["wide!!",null,null,64]]}]]"#),
            rows(r#""lines":[[0,{"r":[["abcdef",null,null,128]]}]]"#),
            rows(r#""lines":[[0,{"r":[""]}]]"#),
            rows(r#""shift":201"#),
            rows(r#""shift":1,"scrolled":[[1,{}]]"#),
            r#"{"t":"rows","epoch":1,"n":5,"part":[1,129],"cursor":[0,0]}"#.to_owned(),
            r#"{"t":"rows","epoch":1,"n":5,"part":[0,1],"cursor":[0,0]}"#.to_owned(),
        ] {
            assert_eq!(watching().take(json(&bad)), Took::Bad, "{bad:.90}");
        }
    }

    #[test]
    fn a_cursor_off_the_screen_is_put_on_it_and_hidden_characters_are_boxes() {
        let mut view = watching();
        let odd = r#"{"t":"rows","epoch":1,"n":5,"part":[1,1],"cursor":[65535,65535],
            "lines":[[0,{"r":["a\u202eb\u001b"]}]]}"#;
        assert_eq!(view.take(json(odd)), Took::Current);
        assert_eq!(view.cursor(), Some([2, 9]));
        assert_eq!(texts(&view)[0], "a\u{fffd}b\u{fffd}");
    }

    #[test]
    fn no_character_is_drawn_outside_its_cells() {
        // What is sent, and what a viewer draws. The screen has ten columns.
        for (sent, drawn) in [
            // Wide ones, said to be narrow.
            (r#"["\u4f60\u4f60"]"#, "\u{fffd}\u{fffd}"),
            (r#"[["\u4f60",null,null,128]]"#, "\u{fffd}"),
            // Marks without a character of their own, which would go on the one before.
            (r#"["ab",["\u0301\u0302",1,null,0]]"#, "ab\u{fffd}\u{fffd}"),
            // More characters in one cell.
            (r#"[["abc",null,null,128]]"#, "a"),
            (r#"[["a\u0301b\u4f60",null,null,128]]"#, "a\u{301}"),
            (r#"[["a\u202e\u200b",null,null,128]]"#, "a"),
            // As honest ones are.
            (
                r#"[["\u4f60x\ufffd",null,null,64],["\u4f60\u0301",null,null,192]]"#,
                "\u{4f60}x\u{fffd}\u{4f60}\u{301}",
            ),
            (
                r#"[["e\u0301\u0302",null,null,128],"\ue0b0"]"#,
                "e\u{301}\u{302}\u{e0b0}",
            ),
        ] {
            let mut view = watching();
            let update = format!(
                r#"{{"t":"rows","epoch":1,"n":5,"part":[1,1],"cursor":[0,0],"lines":[[0,{{"r":{sent}}}]]}}"#
            );
            assert_eq!(view.take(json(&update)), Took::Current, "{sent}");
            assert_eq!(texts(&view)[0], drawn, "{sent}");
        }
    }

    #[test]
    fn years_of_output_take_no_more_than_the_kept_lines() {
        let mut view = watching();
        for n in 5..200 {
            let more = format!(
                r#"{{"t":"rows","epoch":1,"n":{n},"part":[1,1],"cursor":[0,0],"shift":200,"skipped":1}}"#
            );
            assert_eq!(view.take(json(&more)), Took::Current);
        }
        assert_eq!(view.past().len(), KEPT);
    }
}
