//! What a page's sheets of lines may hold. Each line is as [`Line::mended`] left it.

use yapp_protocol::lines::{Ink, LINES, Line, LineMark, SHEET_TITLE_CHARS, SHEETS, Sheet};

use super::{Check, Live, Total};
use crate::text::{Wrong, custom_ok, line_ok};

/// The words on `sheets`, each line as it stands, under the sheet's title.
pub(super) fn words(sheets: &[Sheet], out: &mut Vec<String>) {
    for sheet in sheets {
        out.push(sheet.title.clone());
        out.extend(sheet.lines.iter().map(Line::words));
    }
}

impl<'a> Check<'a> {
    pub(super) fn sheets(&mut self, sheets: &'a [Sheet], depth: usize, at: &str) {
        if depth > 1 {
            let what = "Lines can't stand in a list.";
            self.wrong(at, Wrong::new(what, what, "Put them on the page itself."));
        }
        if sheets.is_empty() || sheets.len() > SHEETS {
            let rule = format!("1 to {SHEETS} sheets");
            let what = format!("There are {} sheets in here.", sheets.len());
            let fix = format!("Use {rule}, or leave the block out.");
            self.wrong(format!("{at}.sheets"), Wrong::new(rule, what, fix));
        }
        for (i, sheet) in sheets.iter().enumerate() {
            let at = format!("{at}.sheets[{i}]");
            self.count(&at);
            self.sheet(sheet, &at);
        }
    }

    fn sheet(&mut self, sheet: &'a Sheet, at: &str) {
        self.is_ok(format!("{at}.id"), custom_ok(&sheet.id));
        if !self.sheets.insert(&sheet.id) {
            let what = "Another sheet on this page has this id.";
            let wrong = Wrong::new(what, what, "Give each sheet its own.");
            self.wrong(format!("{at}.id"), wrong);
        }
        self.is_ok(
            format!("{at}.title"),
            line_ok(&sheet.title, SHEET_TITLE_CHARS),
        );
        self.text(&sheet.title, at);
        match self.live {
            Live::Cant(why) if sheet.live => {
                let fix = "Put the last ones in `lines`.";
                self.wrong(format!("{at}.live"), Wrong::new(why, why, fix));
            }
            // They'd be kept with the page.
            Live::Can if sheet.live && !sheet.lines.is_empty() => {
                let what = "Lines that come live don't stand on the page.";
                let fix = "Leave `lines` out, and send them once somebody looks.";
                self.wrong(format!("{at}.lines"), Wrong::new(what, what, fix));
            }
            _ => {}
        }
        for (i, line) in sheet.lines.iter().enumerate() {
            self.sheet_line(line, &format!("{at}.lines[{i}]"));
        }
    }

    fn sheet_line(&mut self, line: &Line, at: &str) {
        if line.mark == Some(LineMark::Unknown) {
            let fix = format!("Use {}.", LineMark::WORDS.join(", "));
            let what = "There is no such mark.";
            self.wrong(format!("{at}.mark"), Wrong::new(what, what, fix));
        }
        if line.text.iter().any(|run| run.ink == Some(Ink::Unknown)) {
            let fix = format!("Use {}.", Ink::WORDS.join(", "));
            let what = "There is no such colour.";
            self.wrong(format!("{at}.text"), Wrong::new(what, what, fix));
        }
        self.in_sheets += 1;
        if self.in_sheets > LINES {
            let rule = format!("a page has at most {LINES} lines on its sheets");
            self.total(Total::InSheets, at, rule);
        }
        self.chars(line.chars(), at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::page_problems;
    use yapp_protocol::widgets::WidgetNode;

    /// Where they can't be followed they, they'd be a sheet with nothing on it, though the bot has lines.
    #[test]
    fn lines_that_come_live_are_refused_however_they_get_here() {
        let sheet = Sheet {
            id: "log".into(),
            title: "Game log".into(),
            live: true,
            lines: Vec::new(),
        };
        let sheets = vec![sheet];
        let page = [WidgetNode::Lines { sheets }];
        let wrong = page_problems(&page, Live::Cant("Not here."));
        assert_eq!(wrong[0].at, "content[0].sheets[0].live");
        assert_eq!(wrong[0].what, "Not here.");
        assert_eq!(page_problems(&page, Live::Can), []);
    }
}
