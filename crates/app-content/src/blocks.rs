//! Every block a panel's page may hold, its fields, and what each is for: the one table
//! behind [`crate::page`], the JSON [`crate::schema`] and the [`crate::guide`] for people's own AIs.

pub(crate) mod lines;

use yapp_protocol::panels::{RowIcon, RowTone};

use crate::text::LABEL_CHARS;
use crate::tree::{
    BAR_FULL, LEAD_CHARS, NOTE_CHARS, PROGRESS_MAX, ROW_VALUE_CHARS, SHORT_CHARS, VALUE_CHARS,
    VALUE_NOTE_CHARS,
};

/// A kind of block.
#[derive(Debug)]
pub struct Block {
    /// Its `type`.
    pub kind: &'static str,
    /// What it's for, in one line.
    pub says: &'static str,
    pub fields: &'static [Field],
    /// A block with every field, as JSON.
    pub example: &'static str,
    /// What people call it elsewhere.
    pub also: &'static [&'static str],
}

/// One field of a block, a row or a button.
#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    pub required: bool,
    pub holds: Holds,
    pub empty: Empty,
    /// What it's for, in one line.
    pub says: &'static str,
    /// What people call it elsewhere.
    pub also: &'static [&'static str],
    /// It's read, and neither the schema, the guide nor a problem names it: no app shows it yet.
    pub unsaid: bool,
}

/// What becomes of a field whose words have nothing in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Empty {
    /// It's left out if it may be, and refused if it's needed.
    Gone,
    /// A dash is shown.
    Dash,
    /// A dash is shown unless this other field is there.
    DashWithout(&'static str),
}

/// What a field may hold.
#[derive(Debug)]
pub enum Holds {
    /// Words on one line, this many characters at most.
    Line(usize),
    /// Words on several lines.
    Paragraph,
    /// A name of the bot's own, which people never see.
    Name,
    /// A whole number, from and to.
    Number(u32, u32),
    /// Yes or no.
    YesOrNo,
    /// A moment with its zone, as in RFC 3339.
    Time,
    /// A person's id.
    Person,
    /// Ids of people, each once ([`PEOPLE`](crate::tree::PEOPLE) in a `people` block).
    People,
    /// A channel's id.
    Channel,
    /// One word of these.
    Word(&'static [&'static str]),
    /// More blocks.
    Blocks,
    /// A list of things with these fields.
    Each(&'static [Field]),
    /// One thing with these fields.
    One(&'static [Field]),
    /// Lines of letters of one width, each words or a thing with these fields.
    Lines(&'static [Field]),
    /// The words of such a line, some in a colour.
    Runs,
}

impl Field {
    const fn needed(name: &'static str, holds: Holds, says: &'static str) -> Self {
        Field {
            name,
            required: true,
            holds,
            empty: Empty::Gone,
            says,
            also: &[],
            unsaid: false,
        }
    }

    const fn optional(name: &'static str, holds: Holds, says: &'static str) -> Self {
        Field {
            required: false,
            ..Field::needed(name, holds, says)
        }
    }

    const fn or(self, empty: Empty) -> Self {
        Field { empty, ..self }
    }

    const fn also(self, also: &'static [&'static str]) -> Self {
        Field { also, ..self }
    }

    const fn unsaid(self) -> Self {
        Field {
            unsaid: true,
            ..self
        }
    }
}

/// A button's styles, by their words.
pub const STYLES: &[&str] = &["primary", "secondary", "danger"];

/// For how long a page may hold, in seconds: a minute to a week.
pub const FRESH_FOR: (u32, u32) = (60, 604_800);

/// What a bot sends for its panel.
pub const PAGE: &[Field] = &[
    Field::needed("content", Holds::Blocks, "The page's blocks, from the top.")
        .also(&["blocks", "page", "body", "items"]),
    Field::optional(
        "fresh_for",
        Holds::Number(FRESH_FOR.0, FRESH_FOR.1),
        "For how many seconds this page holds. After that it's shown as quiet.",
    )
    .also(&["ttl", "expires", "max_age"]),
];

const BUTTON: &[Field] = &[CUSTOM_ID, BUTTON_LABEL, STYLE];

const CUSTOM_ID: Field = Field::needed(
    "custom_id",
    Holds::Name,
    "Your own name for the button. You get it back when someone presses.",
)
.also(&["id", "action", "name"]);

const BUTTON_LABEL: Field = Field::needed("label", Holds::Line(LABEL_CHARS), "What it says.")
    .also(&["text", "title", "caption"]);

const STYLE: Field = Field::optional(
    "style",
    Holds::Word(STYLES),
    "How it looks. Primary stands out, danger is for what can't be undone.",
)
.also(&["colour", "color", "variant"]);

const ROW_BUTTON: &[Field] = &[
    CUSTOM_ID,
    BUTTON_LABEL,
    STYLE,
    Field::optional(
        "on",
        Holds::People,
        "The people it's on for: they see it pressed in.",
    )
    .also(&["pressed", "active", "selected"]),
];

const RUNS: &[Field] = &[
    Field::needed("from", Holds::Time, "When it began.").also(&["start", "since", "begin"]),
    Field::needed(
        "until",
        Holds::Time,
        "When it ends, within a year. Then it says \"any moment now\" until you send a new page.",
    )
    .also(&["end", "to", "ends"]),
];

const ROW: &[Field] = &[
    Field::needed(
        "id",
        Holds::Name,
        "Your own name for the row, used once on the page. A press says which row it was.",
    )
    .also(&["key", "row_id"]),
    Field::optional(
        "lead",
        Holds::Line(LEAD_CHARS),
        "A place or a day, before everything: 1, Fri.",
    )
    .also(&["rank", "place", "position"]),
    Field::optional("icon", Holds::Word(RowIcon::WORDS), "A small picture.")
        .also(&["emoji", "image"]),
    Field::optional(
        "person",
        Holds::Person,
        "Their picture, and their name if there's no title.",
    )
    .also(&["user", "user_id", "member", "avatar"]),
    Field::optional(
        "title",
        Holds::Line(SHORT_CHARS),
        "What the row is about. A row needs this or a person.",
    )
    .or(Empty::DashWithout("person"))
    .also(&["name", "label", "text", "heading"]),
    Field::optional("note", Holds::Line(NOTE_CHARS), "Smaller, under the title.").also(&[
        "subtitle",
        "description",
        "detail",
    ]),
    Field::optional(
        "value",
        Holds::Line(ROW_VALUE_CHARS),
        "On the right: 14, Down.",
    )
    .also(&["score", "status", "state"]),
    Field::optional(
        "value_note",
        Holds::Line(VALUE_NOTE_CHARS),
        "Smaller, under the value.",
    )
    .also(&["unit"]),
    Field::optional(
        "at",
        Holds::Time,
        "A moment, told in each reader's own zone. The value if there's none, else under it.",
    )
    .also(&["time", "date", "when", "since"]),
    Field::optional(
        "tone",
        Holds::Word(RowTone::WORDS),
        "How it's doing: a shape and a colour. Unsure is for when you don't know.",
    )
    .also(&["colour", "color", "level", "severity"]),
    Field::optional(
        "bar",
        Holds::Number(0, BAR_FULL as u32),
        "How full it is. You decide what full means.",
    )
    .also(&["progress", "percent", "percentage"]),
    Field::optional(
        "runs",
        Holds::One(RUNS),
        "For something with a known end: the bar moves and the time left counts down by \
         themselves, from one page. Send `bar` too, for an older YAPP.",
    )
    .also(&["countdown", "timer", "duration"]),
    Field::optional(
        "button",
        Holds::One(ROW_BUTTON),
        "One button, at the row's end.",
    )
    .also(&["action", "buttons"]),
];

const KEY_AND_VALUE: &[Field] = &[
    Field::needed("key", Holds::Line(SHORT_CHARS), "What it is.")
        .or(Empty::Dash)
        .also(&["label", "name"]),
    Field::needed("value", Holds::Line(VALUE_CHARS), "What it's like now.")
        .or(Empty::Dash)
        .also(&["text"]),
];

/// Every block, in the order a guide tells them.
pub const BLOCKS: &[Block] = &[
    Block {
        kind: "heading",
        says: "A short title for what follows.",
        fields: &[
            Field::needed("text", Holds::Line(SHORT_CHARS), "The title.")
                .or(Empty::Dash)
                .also(&["title", "label"]),
        ],
        example: r#"{"type": "heading", "text": "Thursday"}"#,
        also: &["title", "header", "h1"],
    },
    Block {
        kind: "text",
        says: "A paragraph. It may have line breaks.",
        fields: &[Field::needed("text", Holds::Paragraph, "The words.")
            .also(&["content", "body", "value"])],
        example: r#"{"type": "text", "text": "We start at the north gate.\nBring water."}"#,
        also: &["paragraph", "markdown", "body"],
    },
    Block {
        kind: "rows",
        says: "People, things or tasks one under another, in columns that line up.",
        fields: &[
            Field::needed("rows", Holds::Each(ROW), "The rows, from the top.")
                .also(&["items", "content"]),
        ],
        example: r#"{"type": "rows", "rows": [
            {"id": "lift-1", "lead": "1", "icon": "car", "person": "0193f000-0000-7000-8000-000000000001",
             "title": "Ada drives", "note": "From the station", "value": "3 of 4", "value_note": "leaves",
             "at": "2026-12-24T17:30:00Z", "tone": "good", "bar": 75,
             "runs": {"from": "2026-12-24T16:30:00Z", "until": "2026-12-24T17:30:00Z"},
             "button": {"custom_id": "in", "label": "Ride along", "style": "primary",
                        "on": ["0193f000-0000-7000-8000-000000000002"]}},
            {"id": "lift-2", "title": "One more car?", "value": "Not yet", "tone": "unsure"}
        ]}"#,
        also: &["table", "grid", "leaderboard", "status"],
    },
    lines::BLOCK,
    Block {
        kind: "list",
        says: "Blocks one under another, further in. A list may hold one more list.",
        fields: &[Field::needed("items", Holds::Blocks, "The blocks in it.")
            .also(&["content", "children"])],
        example: r#"{"type": "list", "items": [{"type": "text", "text": "Bring snacks"}]}"#,
        also: &["ul", "bullets"],
    },
    Block {
        kind: "key_value",
        says: "Names and their values, two columns.",
        fields: &[Field::needed(
            "rows",
            Holds::Each(KEY_AND_VALUE),
            "The names and values, from the top.",
        )
        .also(&["items", "pairs", "fields"])],
        example: r#"{"type": "key_value", "rows": [{"key": "Pitch", "value": "North, number 3"}]}"#,
        also: &["fields", "facts", "properties"],
    },
    Block {
        kind: "progress",
        says: "How far along something is.",
        fields: &[
            Field::optional("label", Holds::Line(SHORT_CHARS), "What it counts.")
                .also(&["text", "title"]),
            Field::needed(
                "value",
                Holds::Number(0, PROGRESS_MAX),
                "How far it is, not over max.",
            )
            .also(&["current", "progress"]),
            Field::needed("max", Holds::Number(1, PROGRESS_MAX), "How far it goes.")
                .also(&["total", "of"]),
        ],
        example: r#"{"type": "progress", "label": "Players", "value": 8, "max": 10}"#,
        also: &["bar", "progress_bar", "gauge"],
    },
    Block {
        kind: "time",
        says: "A moment, told in each reader's own zone, and how far off it is.",
        fields: &[
            Field::optional("label", Holds::Line(SHORT_CHARS), "What happens then.")
                .also(&["text", "title"]),
            Field::needed("at", Holds::Time, "The moment.").also(&["time", "date", "value"]),
        ],
        example: r#"{"type": "time", "label": "Kick-off", "at": "2026-12-24T18:00:00Z"}"#,
        also: &["date", "timestamp", "countdown"],
    },
    Block {
        kind: "people",
        says: "Pictures and names. Nobody is notified.",
        fields: &[
            Field::optional("label", Holds::Line(SHORT_CHARS), "Who they are.")
                .also(&["text", "title"]),
            Field::needed(
                "ids",
                Holds::People,
                "Their ids, in the order to show them.",
            )
            .also(&["users", "members", "people"]),
        ],
        example: r#"{"type": "people", "label": "In", "ids": ["0193f000-0000-7000-8000-000000000001"]}"#,
        also: &["users", "members", "avatars"],
    },
    Block {
        kind: "channel",
        says: "A way into a channel, for those who can see it.",
        fields: &[
            Field::needed("id", Holds::Channel, "Where it goes.").also(&["channel_id", "channel"])
        ],
        example: r#"{"type": "channel", "id": "0193f000-0000-7000-8000-00000000000a"}"#,
        also: &["channel_link"],
    },
    Block {
        kind: "button",
        says: "A button. You're told who pressed it.",
        fields: BUTTON,
        example: r#"{"type": "button", "custom_id": "in", "label": "I'm in", "style": "primary"}"#,
        also: &["action"],
    },
    Block {
        kind: "divider",
        says: "A line between parts.",
        fields: &[],
        example: r#"{"type": "divider"}"#,
        also: &["separator", "line", "hr"],
    },
];

/// The block of this kind, if there is one.
pub fn block(kind: &str) -> Option<&'static Block> {
    BLOCKS.iter().find(|block| block.kind == kind)
}
