//! The `lines` block, its sheets and their lines.

use yapp_protocol::lines::{LINE_NUMBER, LineMark, SHEET_TITLE_CHARS};

use super::{Block, Field, Holds};

pub(super) const BLOCK: Block = Block {
    kind: "lines",
    says: "Text in letters of one width, line by line: code, a log, what a program printed.",
    fields: &[Field::needed(
        "sheets",
        Holds::Each(SHEET),
        "One for each file or log. With two or more, each gets a tab.",
    )
    .also(&["tabs", "files", "content", "text", "code"])],
    example: r#"{"type": "lines", "sheets": [
            {"id": "server", "title": "server.rs", "lines": [
                {"text": [["let", "purple"], " seats = ", ["10", "blue"], ";"], "n": 41, "mark": "added"},
                "",
                "// An open door."
            ]}
        ]}"#,
    also: &[
        "code", "log", "logs", "console", "terminal", "diff", "output", "pre",
    ],
};

const SHEET: &[Field] = &[
    Field::needed(
        "id",
        Holds::Name,
        "Your own name for it, used once on the page. Keep it, and people stay on their tab.",
    )
    .also(&["key", "sheet_id"]),
    Field::needed(
        "title",
        Holds::Line(SHEET_TITLE_CHARS),
        "What it is: server.rs, Game log.",
    )
    .also(&["name", "label", "file", "filename"]),
    Field::optional(
        "lines",
        Holds::Lines(LINE),
        "From the top, the newest last in a log.",
    )
    .also(&["content", "text", "code", "body"]),
    // Said once `yapp-panel` follows a file: a page alone never brings them.
    Field::optional(
        "live",
        Holds::YesOrNo,
        "Its lines come live, while somebody looks, and none are here.",
    )
    .unsaid(),
];

pub(crate) const LINE: &[Field] = &[
    Field::needed("text", Holds::Runs, "The words. Spaces before them stay.")
        .also(&["content", "line", "code"]),
    Field::optional(
        "n",
        Holds::Number(0, LINE_NUMBER),
        "Its number in the file.",
    )
    .also(&["number", "line_number", "no"]),
    Field::optional(
        "mark",
        Holds::Word(LineMark::WORDS),
        "What matters about it: a sign before it, which is read aloud too.",
    )
    .also(&["tone", "kind", "type", "status", "level"]),
];
