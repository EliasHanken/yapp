//! What the server refuses of a page's sheets of lines, and what it makes of their words.

use yapp_protocol::lines::{LINE_NUMBER, LINES, Line, SHEET_TITLE_CHARS, SHEETS, Sheet};

use super::{Check, Total, line};

/// The words on `sheets` as the server keeps them.
pub(super) fn mend(sheets: &mut [Sheet]) {
    for sheet in sheets {
        sheet.title = line(&sheet.title, SHEET_TITLE_CHARS);
        for line in &mut sheet.lines {
            *line = std::mem::take(line).mended().0;
        }
    }
}

impl<'a> Check<'a> {
    pub(super) fn sheets(&mut self, sheets: &'a [Sheet], at: &str) {
        if sheets.len() > SHEETS {
            let what = format!("There are {} sheets in here.", sheets.len());
            let fix = format!("Use 1 to {SHEETS} sheets, or leave the block out.");
            self.wrong(format!("{at}.sheets"), what, fix);
        }
        for (i, sheet) in sheets.iter().enumerate() {
            let at = format!("{at}.sheets[{i}]");
            self.count(&at);
            self.sheet(sheet, &at);
        }
    }

    fn sheet(&mut self, sheet: &'a Sheet, at: &str) {
        self.name(&sheet.id, format!("{at}.id"));
        if !self.sheets.insert(&sheet.id) {
            self.wrong(
                format!("{at}.id"),
                "Another sheet on this page has this id.",
                "Give each sheet its own.",
            );
        }
        self.needed(&sheet.title, SHEET_TITLE_CHARS, format!("{at}.title"));
        self.text(&sheet.title, at);
        // They'd be kept with the page.
        if sheet.live && !sheet.lines.is_empty() {
            self.wrong(
                format!("{at}.lines"),
                "Lines that come live don't stand on the page.",
                "Leave `lines` out, and send them once somebody looks.",
            );
        }
        for (i, line) in sheet.lines.iter().enumerate() {
            self.sheet_line(line, &format!("{at}.lines[{i}]"));
        }
    }

    fn sheet_line(&mut self, line: &Line, at: &str) {
        if let Some(n) = line.n {
            self.number(&format!("{at}.n"), n, 0..=LINE_NUMBER);
        }
        self.in_sheets += 1;
        if self.in_sheets > LINES {
            self.total(Total::InSheets, at);
        }
        self.chars(line.chars(), at);
    }
}
