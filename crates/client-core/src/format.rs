//! Inline formatting in message text (#165 step d): `**bold**`, `*italic*` or
//! `_italic_`, `` `code` `` and `[links](https://…)`. A message stays plain markdown
//! on the wire and in the cache; this reads it, the same way for the composer (which
//! shows the markers, dimmed, so the caret and the text never disagree) and for message
//! bodies (which hide them). [`toggle`] is what the selection bar and ⌘B ⌘I ⌘K do;
//! [`code`] is its Code, ⌘⇧C.
//!
//! A fenced code block (#252) is the one thing over several lines: ```` ``` ```` on a
//! line of its own, the code, and ```` ``` ```` again ([`code_blocks`]). [`code`] is the
//! one Code action: inline code on part of a line, a block over lines.
//!
//! The rules are small on purpose. Other formatting never crosses a line. Nothing is
//! formatted inside code. An opening marker is followed by a non-space and a closing
//! one follows a non-space. `_` only counts at a word's edge, so `snake_case` stays as
//! typed. A link's address must be `http://`, `https://` or `mailto:`, so nothing else
//! (`javascript:`, a file) can ever be opened from a message.

use std::ops::Range;
use std::sync::Arc;

/// How a run of text looks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    /// In a code block (`code` too): drawn in the block's box rather than on a fill.
    pub block: bool,
    /// Where it links to.
    pub link: Option<Arc<str>>,
    /// Markup (`**`, `` ` ``, a link's `](address)`): shown dimmed while writing,
    /// hidden in a message.
    pub marker: bool,
}

impl Style {
    /// Whether it looks like plain text.
    pub fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

/// A run of text and its look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub range: Range<usize>,
    pub style: Style,
}

/// `text`, cut into runs of one look each, covering all of it in order (byte ranges).
pub fn segments(text: &str) -> Vec<Segment> {
    let mut styles = vec![Style::default(); text.len()];
    let blocks = code_blocks(text);
    for b in &blocks {
        let bytes = text.as_bytes();
        for k in b.range.clone() {
            let style = &mut styles[k];
            style.code = true;
            style.block = true;
            // The fences' lines are markup, and so is a `\r` before a line break.
            let line_break = bytes[k] == b'\r' && bytes.get(k + 1) == Some(&b'\n');
            style.marker = !b.body.contains(&k) || line_break;
        }
    }
    let mut start = 0;
    let mut next = blocks.iter().peekable();
    for line in text.split('\n') {
        while next.next_if(|b| b.range.end < start).is_some() {}
        if !next.peek().is_some_and(|b| b.range.contains(&start)) {
            mark_line(line, start, &mut styles);
        }
        start += line.len() + 1;
    }
    runs(&styles)
}

/// A fenced code block: ```` ``` ```` (or more backticks) at the start of a line, up to
/// three spaces before it and a language after it if you like; the code; and as many
/// backticks again on a line of their own, or the text's end if it never closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlock {
    /// All of it: the opening fence's line to the closing fence's (or the text's end).
    pub range: Range<usize>,
    /// The code: the lines between the fences, without the line breaks next to them.
    pub body: Range<usize>,
    /// The language named after the opening fence (`rust`), if it's a plain word.
    pub language: Option<Range<usize>>,
    /// Whether a closing fence ends it.
    pub closed: bool,
}

/// The code blocks in `text`, in order.
pub fn code_blocks(text: &str) -> Vec<CodeBlock> {
    struct Open {
        start: usize,
        fence: usize,
        language: Option<Range<usize>>,
        body: usize,
    }
    let mut blocks = Vec::new();
    let mut open: Option<Open> = None;
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let content = line.strip_suffix('\r').unwrap_or(line);
        match &open {
            None => {
                if let Some((fence, info)) = opening_fence(content) {
                    open = Some(Open {
                        start,
                        fence,
                        language: language(&content[info.clone()])
                            .map(|r| start + info.start + r.start..start + info.start + r.end),
                        body: (end + 1).min(text.len()),
                    });
                }
            }
            Some(o) if closes(content, o.fence) => {
                // Up to the line break before this line, and its `\r`.
                let mut body_end = start.saturating_sub(1).max(o.body);
                if body_end > o.body && text.as_bytes()[body_end - 1] == b'\r' {
                    body_end -= 1;
                }
                blocks.push(CodeBlock {
                    range: o.start..end,
                    body: o.body..body_end,
                    language: o.language.clone(),
                    closed: true,
                });
                open = None;
            }
            Some(_) => {}
        }
        start = end + 1;
    }
    if let Some(o) = open {
        blocks.push(CodeBlock {
            range: o.start..text.len(),
            body: o.body..text.len(),
            language: o.language,
            closed: false,
        });
    }
    blocks
}

/// How far a fence may be indented.
const FENCE_INDENT: usize = 3;
/// The longest language name a fence may give.
const LANGUAGE_MAX: usize = 32;

/// `line` (its `\r` off) without its indent, if it's indented little enough for a fence.
fn unindented(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    (indent <= FENCE_INDENT).then_some((indent, rest))
}

/// If `line` opens a block: its fence's length, and where what follows the fence is.
fn opening_fence(line: &str) -> Option<(usize, Range<usize>)> {
    let (indent, rest) = unindented(line)?;
    let fence = rest.len() - rest.trim_start_matches('`').len();
    // What follows names a language; with a backtick in it, it's inline code instead.
    let after = &rest[fence..];
    (fence >= 3 && !after.contains('`')).then(|| (fence, indent + fence..line.len()))
}

/// Whether `line` closes a block opened with `fence` backticks.
fn closes(line: &str, fence: usize) -> bool {
    let Some((_, rest)) = unindented(line) else {
        return false;
    };
    let ticks = rest.len() - rest.trim_start_matches('`').len();
    ticks >= fence && rest[ticks..].trim().is_empty()
}

/// The language a fence's `info` names: its first word, if that's a plain one.
fn language(info: &str) -> Option<Range<usize>> {
    let lead = info.len() - info.trim_start().len();
    let word = info.split_whitespace().next()?;
    let plain = word.len() <= LANGUAGE_MAX
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-#._".contains(c));
    plain.then(|| lead..lead + word.len())
}

/// Whether the caret at `at` in `text` is in a code block: from the end of its opening
/// fence's line to the end of its code's last line. Enter there starts a new line.
pub fn in_code_block(text: &str, at: usize) -> bool {
    code_blocks(text).iter().any(|b| {
        let fence_end = text[b.range.start..]
            .find('\n')
            .map_or(text.len(), |i| b.range.start + i);
        (fence_end..=b.body.end).contains(&at)
    })
}

/// A message as it shows: its text without the markup, and the look of each run of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub text: String,
    /// Byte ranges into `text`, covering it in order; none is markup.
    pub segments: Vec<Segment>,
    /// Its code blocks: their code in `text`, and each one's language.
    pub blocks: Vec<ShownBlock>,
}

/// A code block as it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownBlock {
    /// Its code, in [`Rendered::text`].
    pub range: Range<usize>,
    pub language: Option<String>,
}

/// A piece of a message as it's laid out: words, or a code block's box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// In [`Rendered::text`].
    pub range: Range<usize>,
    pub kind: PartKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartKind {
    Prose,
    Code { language: Option<String> },
}

impl Rendered {
    /// The text cut into words and code blocks, in order. The line break on either side
    /// of a block is the block's edge, so it's in neither.
    pub fn parts(&self) -> Vec<Part> {
        if self.blocks.is_empty() {
            return vec![Part {
                range: 0..self.text.len(),
                kind: PartKind::Prose,
            }];
        }
        let mut parts = Vec::new();
        let mut at = 0;
        let prose = |range: Range<usize>, parts: &mut Vec<Part>| {
            if !range.is_empty() {
                parts.push(Part {
                    range,
                    kind: PartKind::Prose,
                });
            }
        };
        for b in &self.blocks {
            let mut end = b.range.start.max(at);
            if end > at && self.text.as_bytes()[end - 1] == b'\n' {
                end -= 1;
            }
            prose(at..end, &mut parts);
            parts.push(Part {
                range: b.range.clone(),
                kind: PartKind::Code {
                    language: b.language.clone(),
                },
            });
            at = b.range.end;
            if self.text[at..].starts_with('\n') {
                at += 1;
            }
        }
        prose(at..self.text.len(), &mut parts);
        parts
    }

    /// The segments over `range` of the text, as ranges into that range.
    pub fn segments_in(&self, range: Range<usize>) -> Vec<Segment> {
        self.segments
            .iter()
            .filter(|s| s.range.start < range.end && range.start < s.range.end)
            .map(|s| Segment {
                range: s.range.start.max(range.start) - range.start
                    ..s.range.end.min(range.end) - range.start,
                style: s.style.clone(),
            })
            .collect()
    }
}

/// `text` with its markup taken out.
pub fn rendered(text: &str) -> Rendered {
    let mut shown = String::with_capacity(text.len());
    let mut out: Vec<Segment> = Vec::new();
    let segs = segments(text);
    // Where a byte of `text` lands in what shows.
    let shown_at = |src: usize| -> usize {
        (segs.iter())
            .filter(|s| !s.style.marker)
            .map(|s| s.range.end.min(src).saturating_sub(s.range.start))
            .sum()
    };
    let blocks = code_blocks(text)
        .into_iter()
        .map(|b| ShownBlock {
            range: shown_at(b.body.start)..shown_at(b.body.end),
            language: b.language.map(|r| text[r].to_owned()),
        })
        .collect();
    for seg in segs.iter().cloned() {
        if seg.style.marker {
            continue;
        }
        let start = shown.len();
        shown.push_str(&text[seg.range]);
        match out.last_mut() {
            Some(last) if last.style == seg.style && last.range.end == start => {
                last.range.end = shown.len();
            }
            _ => out.push(Segment {
                range: start..shown.len(),
                style: seg.style,
            }),
        }
    }
    Rendered {
        text: shown,
        segments: out,
        blocks,
    }
}

/// The schemes a link may have: the only addresses ever opened from a message.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// Characters that change how text looks or which way it runs without showing
/// themselves (direction overrides, zero-width ones): they let a link read as one
/// address and be another, so text or an address holding one is never a link.
fn hides_something(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
    ) || c.is_control()
}

/// Where a link really goes: the address that opens, and its host as shown first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The address as the URL parser reads it; this, and only this, is what opens, so
    /// the host checked and shown is the host that opens.
    pub address: String,
    /// The host in ASCII (an international name as its `xn--` form, so a lookalike
    /// shows as what it is), with its port if it has one; for `mailto`, the address
    /// mailed.
    pub host: String,
}

/// Where `address` goes, if it may be opened at all, by the system's browser or mail
/// app: `http`, `https` or `mailto`, as the URL parser reads it. Never an address with
/// a user part (`https://good.example@evil.example`), a backslash (which browsers read
/// as `/`), a space, or a hidden character; nor `javascript:`, `file:`, `data:`, an
/// app's own scheme, or no scheme at all.
pub fn destination(address: &str) -> Option<Destination> {
    let plain = !address
        .chars()
        .any(|c| c == '\\' || c.is_whitespace() || hides_something(c));
    let scheme = SCHEMES.iter().find(|scheme| address.starts_with(*scheme))?;
    if !plain || address.len() == scheme.len() {
        return None;
    }
    let url = url::Url::parse(address).ok()?;
    let host = match url.scheme() {
        "mailto" => {
            let to = url.path();
            (!to.is_empty() && !to.contains(['/', ','])).then(|| to.to_ascii_lowercase())?
        }
        "http" | "https" => {
            if !url.username().is_empty() || url.password().is_some() {
                return None;
            }
            let host = url.host_str()?;
            match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            }
        }
        _ => return None,
    };
    Some(Destination {
        address: url.as_str().to_owned(),
        host,
    })
}

/// Whether `address` may be opened: see [`destination`].
pub fn opens(address: &str) -> bool {
    destination(address).is_some()
}

/// Whether a link's `text` names where it goes, so it can open at once: the text, read
/// by the same parser as an address (`a.example`, `https://a.example/x`), has the
/// address's host. Anything else (other words, another host, a lookalike, hidden
/// characters) shows the real destination first.
pub fn shows_its_target(text: &str, address: &str) -> bool {
    let Some(goes) = destination(address) else {
        return false;
    };
    let text = text.trim();
    if text.chars().any(hides_something) {
        return false;
    }
    if address.starts_with("mailto:") {
        // More recipients or a prepared text (`?cc=…&body=…`) aren't in the text.
        if address.contains('?') {
            return false;
        }
        let named = text.strip_prefix("mailto:").unwrap_or(text);
        return destination(&format!("mailto:{named}")).is_some_and(|d| d.host == goes.host);
    }
    let named = if SCHEMES.iter().any(|scheme| text.starts_with(scheme)) {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    destination(&named).is_some_and(|d| d.host == goes.host)
}

/// What the selection bar can do to a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Code,
    Link,
}

/// A code block's fences, put around the selection or the caret.
pub const CODE_BLOCK: (&str, &str) = ("```\n", "\n```");

impl Format {
    /// What goes before and after the caret to start `self` with nothing selected
    /// (the formatting menu): `**` and `**` for bold, a link's brackets and address.
    pub fn around_caret(self) -> (&'static str, &'static str) {
        match self {
            Format::Link => ("[", "](https://)"),
            other => (other.marker(), other.marker()),
        }
    }

    fn marker(self) -> &'static str {
        match self {
            Format::Bold => "**",
            Format::Italic => "*",
            Format::Code => "`",
            Format::Link => "[",
        }
    }
}

/// Text after a format was toggled, and what's selected then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toggled {
    pub text: String,
    pub selection: Range<usize>,
}

/// What a link's address starts as, selected so typing or pasting replaces it.
pub const LINK_PLACEHOLDER: &str = "https://";

/// Toggle `format` on the `selection` (byte offsets) in `text`: wrap it, or unwrap it
/// if it's wrapped already. Spaces at the selection's ends stay outside the markers.
/// Across several lines, bold, italic and code wrap each line; a link takes one line.
/// `None`: nothing to do (an empty selection, only spaces, a link over lines).
pub fn toggle(text: &str, selection: Range<usize>, format: Format) -> Option<Toggled> {
    let selection = within(text, selection)?;
    if let Some(unwrapped) = unwrap(text, selection.clone(), format) {
        return Some(unwrapped);
    }
    let selection = trimmed(text, selection)?;
    let chosen = &text[selection.clone()];
    if format == Format::Link {
        if chosen.contains('\n') {
            return None;
        }
        let wrapped = format!("[{chosen}]({LINK_PLACEHOLDER})");
        let at = selection.start + 1 + chosen.len() + 2;
        return Some(Toggled {
            text: splice(text, selection, &wrapped),
            selection: at..at + LINK_PLACEHOLDER.len(),
        });
    }
    let m = format.marker();
    let mut wrapped = String::with_capacity(chosen.len() + 8);
    for (i, line) in chosen.split('\n').enumerate() {
        if i > 0 {
            wrapped.push('\n');
        }
        let core = line.trim();
        if core.is_empty() {
            wrapped.push_str(line);
            continue;
        }
        let lead = &line[..line.len() - line.trim_start().len()];
        let tail = &line[lead.len() + core.len()..];
        wrapped.push_str(&format!("{lead}{m}{core}{m}{tail}"));
    }
    let (start, end) = match chosen.contains('\n') {
        // Several lines: all of it, markers included, stays selected.
        true => (selection.start, selection.start + wrapped.len()),
        false => (
            selection.start + m.len(),
            selection.start + m.len() + chosen.len(),
        ),
    };
    Some(Toggled {
        text: splice(text, selection, &wrapped),
        selection: start..end,
    })
}

/// The one Code action on the `selection` (byte offsets) in `text`: on part of a line,
/// inline code (or off again); over lines or all of a draft, a code block; with
/// nothing selected, a new block on a line of its own, the caret inside it. Selected
/// code in a block, or the whole block, takes the block's fences off. `None`: nothing
/// to do (the caret or the selection is in a block's fence or only partly in a block,
/// or the selection isn't in the text).
pub fn code(text: &str, selection: Range<usize>) -> Option<Toggled> {
    on_boundaries(text, &selection)?;
    for b in code_blocks(text) {
        let in_code = b.body.start <= selection.start && selection.end <= b.body.end;
        if (in_code && !selection.is_empty()) || selection == b.range {
            return Some(unfence(text, &b));
        }
        let touches = selection.start < b.range.end && b.range.start < selection.end;
        let caret_in = b.range.start < selection.start && selection.start < b.range.end;
        if in_code || touches || caret_in {
            return None;
        }
    }
    if selection.is_empty() {
        return code_block(text, selection);
    }
    let chosen = &text[selection.clone()];
    if chosen.contains('\n') || chosen.trim() == text.trim() {
        if let Some(off) = unwrap(text, selection.clone(), Format::Code) {
            return Some(off);
        }
        return code_block(text, selection);
    }
    toggle(text, selection, Format::Code)
}

/// The `selection` in `text` made a code block, its fences on lines of their own; the
/// code then selected, or with nothing selected the caret on the empty line inside.
pub fn code_block(text: &str, selection: Range<usize>) -> Option<Toggled> {
    on_boundaries(text, &selection)?;
    let (before, after) = (&text[..selection.start], &text[selection.end..]);
    let chosen = &text[selection.clone()];
    // Whole lines selected: their last line break goes after the fence.
    let (chosen, ended) = match chosen.strip_suffix('\n') {
        Some(lines) => (lines, true),
        None => (chosen, false),
    };
    let lead = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let trail = if ended || !(after.is_empty() || after.starts_with('\n')) {
        "\n"
    } else {
        ""
    };
    let (open, close) = CODE_BLOCK;
    let fenced = format!("{lead}{open}{chosen}{close}{trail}");
    let start = selection.start + lead.len() + open.len();
    Some(Toggled {
        text: splice(text, selection, &fenced),
        selection: start..start + chosen.len(),
    })
}

/// `text` without `block`'s fences, its code selected.
fn unfence(text: &str, block: &CodeBlock) -> Toggled {
    let code = &text[block.body.clone()];
    Toggled {
        text: splice(text, block.range.clone(), code),
        selection: block.range.start..block.range.start + code.len(),
    }
}

/// Whether `range` is in `text`, on character boundaries.
fn on_boundaries(text: &str, range: &Range<usize>) -> Option<()> {
    let ok = range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end);
    ok.then_some(())
}

/// `selection` if it's a non-empty range on character boundaries inside `text`.
fn within(text: &str, selection: Range<usize>) -> Option<Range<usize>> {
    let ok = selection.start < selection.end
        && selection.end <= text.len()
        && text.is_char_boundary(selection.start)
        && text.is_char_boundary(selection.end);
    ok.then_some(selection)
}

/// `selection` without spaces at its ends; `None` if that leaves nothing.
fn trimmed(text: &str, selection: Range<usize>) -> Option<Range<usize>> {
    let chosen = &text[selection.clone()];
    let start = selection.start + (chosen.len() - chosen.trim_start().len());
    let end = selection.end - (chosen.len() - chosen.trim_end().len());
    (start < end).then_some(start..end)
}

/// The text with `format` taken off the selection, if the selection is exactly what
/// it wraps (markers just outside it, or the selection's own ends).
fn unwrap(text: &str, selection: Range<usize>, format: Format) -> Option<Toggled> {
    let chosen = &text[selection.clone()];
    if chosen.contains('\n') {
        return None;
    }
    if format == Format::Link {
        return unlink(text, selection);
    }
    let m = format.marker().len();
    // Markers just outside: `**[word]**`; or selected too: `[**word**]`.
    let (open, inner) = if wrapped(text, selection.clone(), format) {
        (selection.start - m, selection.clone())
    } else if selection.len() > 2 * m
        && wrapped(text, selection.start + m..selection.end - m, format)
    {
        (selection.start, selection.start + m..selection.end - m)
    } else {
        return None;
    };
    let words = &text[inner.clone()];
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..open]);
    out.push_str(words);
    out.push_str(&text[inner.end + m..]);
    Some(Toggled {
        text: out,
        selection: open..open + words.len(),
    })
}

/// Whether `range` of `text` is words in `format`, with that format's markers right
/// around it: what toggling it again takes off. Not two spans and what's between them
/// (`**a** and **b**`), nor the words between two spans (`` `a` b `c` ``).
fn wrapped(text: &str, range: Range<usize>, format: Format) -> bool {
    let m = format.marker().len();
    if range.is_empty() || range.start < m || range.end + m > text.len() {
        return false;
    }
    let has = |s: &Style| match format {
        Format::Bold => s.bold,
        Format::Italic => s.italic,
        Format::Code => s.code,
        Format::Link => false,
    };
    let (open, close) = (range.start - m..range.start, range.end..range.end + m);
    segments(text).iter().all(|seg| {
        let over = |r: &Range<usize>| seg.range.start < r.end && r.start < seg.range.end;
        let words = !over(&range) || (has(&seg.style) && !seg.style.marker);
        let markers = !(over(&open) || over(&close)) || (has(&seg.style) && seg.style.marker);
        words && markers
    })
}

/// `[text](address)` around a selection of `text`: just the text again.
fn unlink(text: &str, selection: Range<usize>) -> Option<Toggled> {
    let before = text[..selection.start].strip_suffix('[')?;
    let after = text[selection.end..].strip_prefix("](")?;
    let close = after.find(')')?;
    if after[..close].contains(char::is_whitespace) {
        return None;
    }
    let open = before.len();
    let end = selection.end + 2 + close + 1;
    let chosen = &text[selection];
    Some(Toggled {
        text: splice(text, open..end, chosen),
        selection: open..open + chosen.len(),
    })
}

fn splice(text: &str, range: Range<usize>, with: &str) -> String {
    let mut out = String::with_capacity(text.len() + with.len());
    out.push_str(&text[..range.start]);
    out.push_str(with);
    out.push_str(&text[range.end..]);
    out
}

/// Find the formatting on one line (starting at byte `base` of the text) and mark it.
fn mark_line(line: &str, base: usize, styles: &mut [Style]) {
    let b = line.as_bytes();
    // What's taken: code, and a link's markup. Nothing else starts or ends there.
    let mut taken = vec![false; b.len()];

    // Code first: nothing inside it is formatting.
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'`'
            && let Some(len) = line[i + 1..].find('`')
            && len > 0
        {
            let close = i + 1 + len;
            for k in i..=close {
                taken[k] = true;
                let style = &mut styles[base + k];
                style.code = true;
                style.marker = k == i || k == close;
            }
            i = close + 1;
            continue;
        }
        i += 1;
    }

    // Links: `[text](address)`, the address one we'd open.
    let mut i = 0;
    while let Some(found) = line[i..].find('[') {
        match link_at(line, i + found, &taken) {
            Ok((text, address)) => {
                let url: Arc<str> = line[address.clone()].into();
                for k in text.start - 1..address.end + 1 {
                    if text.contains(&k) {
                        styles[base + k].link = Some(url.clone());
                    } else {
                        taken[k] = true;
                        styles[base + k].marker = true;
                    }
                }
                i = address.end + 1;
            }
            Err(next) => i = next,
        }
    }

    // Bold, then italic in what's left.
    pair(line, "**", &mut taken, |s| s.bold = true, base, styles);
    pair(line, "*", &mut taken, |s| s.italic = true, base, styles);
    pair(line, "_", &mut taken, |s| s.italic = true, base, styles);
}

/// The link opening at `open` (a `[`): its text and address ranges; or, when there's
/// none, where to look for the next one. Each byte is looked at a bounded number of
/// times, so a message full of brackets costs no more than a plain one.
fn link_at(line: &str, open: usize, taken: &[bool]) -> Result<(Range<usize>, Range<usize>), usize> {
    let Some(len) = line[open + 1..].find(']') else {
        return Err(line.len());
    };
    let close = open + 1 + len;
    if let Some(inner) = line[open + 1..close].rfind('[') {
        // `[a [b](…)`: the link, if any, starts at the last `[`.
        return Err(open + 1 + inner);
    }
    let no_link = Err(close + 1);
    if close == open + 1 || taken[open..close].iter().any(|t| *t) {
        return no_link;
    }
    let Some(rest) = line[close + 1..].strip_prefix('(') else {
        return no_link;
    };
    // The address ends at `)`; a space or a `[` first means it isn't one.
    let Some(end) = rest.find([')', '[', ' ', '\t']) else {
        return no_link;
    };
    let text = &line[open + 1..close];
    if !rest[end..].starts_with(')') || !opens(&rest[..end]) || text.chars().any(hides_something) {
        return no_link;
    }
    let start = close + 2;
    Ok((open + 1..close, start..start + end))
}

/// Mark each `m … m` pair on the line not already taken, its markers taken after.
fn pair(
    line: &str,
    m: &str,
    taken: &mut [bool],
    on: impl Fn(&mut Style),
    base: usize,
    styles: &mut [Style],
) {
    let n = m.len();
    let free = |taken: &[bool], at: usize| taken[at..at + n].iter().all(|t| !*t);
    let underscore = m == "_";
    let is_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut i = 0;
    while i + n <= line.len() {
        let opens = line.is_char_boundary(i)
            && line[i..].starts_with(m)
            && free(taken, i)
            && !sticks_to(line, i, m, taken)
            && line[i + n..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
            && !(underscore && is_word(line[..i].chars().next_back()));
        if !opens {
            i += 1;
            continue;
        }
        let mut j = i + n + 1;
        let mut closed = None;
        while j + n <= line.len() {
            let closes = line.is_char_boundary(j)
                && line[j..].starts_with(m)
                && free(taken, j)
                && !sticks_to(line, j, m, taken)
                && line[..j]
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace())
                && !(underscore && is_word(line[j + n..].chars().next()));
            if closes {
                closed = Some(j);
                break;
            }
            j += 1;
        }
        let Some(close) = closed else {
            // A closing marker's test doesn't depend on where the opening one was: with
            // none after this one, there's none after any later one either.
            break;
        };
        for k in i..close + n {
            let style = &mut styles[base + k];
            on(style);
            if k < i + n || k >= close {
                style.marker = true;
                taken[k] = true;
            }
        }
        i = close + n;
    }
}

/// Whether a single-character marker at `at` is part of a longer run of it (`**`
/// isn't two italics). Markers already `taken` don't count: in `***x***` the bold
/// pair leaves one `*` each side, an italic one.
fn sticks_to(line: &str, at: usize, m: &str, taken: &[bool]) -> bool {
    if m.len() != 1 {
        return false;
    }
    let c = m.as_bytes()[0];
    let b = line.as_bytes();
    let same = |k: usize| b.get(k) == Some(&c) && !taken[k];
    (at > 0 && same(at - 1)) || same(at + 1)
}

/// Runs of equal style.
fn runs(styles: &[Style]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for (i, style) in styles.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.style == *style => last.range.end = i + 1,
            _ => out.push(Segment {
                range: i..i + 1,
                style: style.clone(),
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of each styled run, as (text, look) with the look spelled short:
    /// `b` bold, `i` italic, `c` code, `l` link, `m` markup.
    fn looks(text: &str) -> Vec<(&str, String)> {
        segments(text)
            .into_iter()
            .filter(|s| !s.style.is_plain())
            .map(|s| (&text[s.range.clone()], short(&s.style)))
            .collect()
    }

    fn short(s: &Style) -> String {
        [
            (s.bold, 'b'),
            (s.italic, 'i'),
            (s.code, 'c'),
            (s.link.is_some(), 'l'),
            (s.marker, 'm'),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, c)| *c)
        .collect()
    }

    #[test]
    fn bold_italic_and_code_are_found_with_their_markers() {
        assert_eq!(
            looks("a **big** deal"),
            [
                ("**", "bm".into()),
                ("big", "b".into()),
                ("**", "bm".into())
            ]
        );
        assert_eq!(
            looks("*so* _very_"),
            [
                ("*", "im".into()),
                ("so", "i".into()),
                ("*", "im".into()),
                ("_", "im".into()),
                ("very", "i".into()),
                ("_", "im".into()),
            ]
        );
        assert_eq!(
            looks("run `cargo **test**` now"),
            [
                ("`", "cm".into()),
                ("cargo **test**", "c".into()),
                ("`", "cm".into())
            ],
            "nothing is formatted inside code"
        );
        assert_eq!(
            looks("**bold _and italic_**")
                .iter()
                .map(|(t, l)| format!("{t}:{l}"))
                .collect::<Vec<_>>(),
            [
                "**:bm",
                "bold :b",
                "_:bim",
                "and italic:bi",
                "_:bim",
                "**:bm"
            ]
        );
    }

    #[test]
    fn three_stars_are_bold_and_italic() {
        let shown = rendered("***big*** deal");
        assert_eq!(shown.text, "big deal");
        let big = &shown.segments[0];
        assert_eq!(
            (&shown.text[big.range.clone()], short(&big.style)),
            ("big", "bi".into())
        );
    }

    #[test]
    fn toggling_never_merges_or_breaks_spans_around_the_selection() {
        // Two spans and what's between them: wrapped as a whole, not torn apart.
        let both = toggle("**a** and **b**", 0..15, Format::Bold).unwrap();
        assert!(!both.text.starts_with("a**"), "{}", both.text);
        let code = toggle("`a` and `b`", 0..11, Format::Code).unwrap();
        assert!(!code.text.starts_with("a`"), "{}", code.text);
        // The words between two spans get the format, the spans stay.
        let between = toggle("`a` b `c`", 3..6, Format::Code).unwrap();
        assert_eq!(between.text, "`a` `b` `c`");
        let between = toggle("**a** b **c**", 5..8, Format::Bold).unwrap();
        assert_eq!(between.text, "**a** **b** **c**");
    }

    #[test]
    fn what_merely_looks_like_markup_stays_plain() {
        for plain in [
            "2 * 3 * 4",
            "snake_case_name",
            "** not bold **",
            "a lone * star",
            "``",
            "**",
            "*\n*",
            "**across\nlines**",
            "[no link](javascript:alert(1))",
            "[no link](file:///etc/passwd)",
            "[no link](https://)",
            "[spaces](https://a b)",
        ] {
            assert_eq!(looks(plain), [], "{plain:?}");
        }
    }

    #[test]
    fn a_link_keeps_its_text_and_hides_its_address() {
        let text = "see [the docs](https://yapp.example/docs) here";
        assert_eq!(
            looks(text),
            [
                ("[", "m".into()),
                ("the docs", "l".into()),
                ("](https://yapp.example/docs)", "m".into())
            ]
        );
        let shown = rendered(text);
        assert_eq!(shown.text, "see the docs here");
        let link = shown
            .segments
            .iter()
            .find(|s| s.style.link.is_some())
            .unwrap();
        assert_eq!(&shown.text[link.range.clone()], "the docs");
        assert_eq!(
            link.style.link.as_deref(),
            Some("https://yapp.example/docs")
        );
        assert!(!looks("mail [me](mailto:a@b.example)").is_empty());
        assert_eq!(
            rendered("[a [b](https://x.example) c]").text,
            "[a b c]",
            "the link starts at the last bracket"
        );
    }

    #[test]
    fn a_message_shows_without_its_markup() {
        let shown = rendered("**Hi** _there_, run `ls` ✨");
        assert_eq!(shown.text, "Hi there, run ls ✨");
        let parts: Vec<_> = shown
            .segments
            .iter()
            .map(|s| (&shown.text[s.range.clone()], short(&s.style)))
            .collect();
        assert_eq!(
            parts,
            [
                ("Hi", "b".into()),
                (" ", String::new()),
                ("there", "i".into()),
                (", run ", String::new()),
                ("ls", "c".into()),
                (" ✨", String::new()),
            ]
        );
        assert_eq!(rendered("plain").segments.len(), 1);
        assert_eq!(rendered("").text, "");
    }

    #[test]
    fn segments_cover_the_text_in_order() {
        let text = "é **ü** _ß_ `∑` [λ](https://x.example)\nnext *line*";
        let segs = segments(text);
        assert_eq!(segs.first().unwrap().range.start, 0);
        assert_eq!(segs.last().unwrap().range.end, text.len());
        for pair in segs.windows(2) {
            assert_eq!(pair[0].range.end, pair[1].range.start);
        }
        for s in &segs {
            assert!(text.is_char_boundary(s.range.start) && text.is_char_boundary(s.range.end));
        }
    }

    #[test]
    fn any_short_text_reads_and_toggles_without_trouble() {
        const PIECES: [&str; 10] = [
            "*",
            "_",
            "`",
            "[",
            "](https://x.y)",
            "a",
            " ",
            "é",
            "\n",
            "**",
        ];
        let mut texts = vec![String::new()];
        for pieces in 1..=4 {
            texts = texts
                .iter()
                .flat_map(|t| PIECES.iter().map(move |p| format!("{t}{p}")))
                .collect();
            for text in &texts {
                let segs = segments(text);
                assert_eq!(
                    segs.iter().map(|s| s.range.len()).sum::<usize>(),
                    text.len()
                );
                let _ = rendered(text);
                if pieces == 4 {
                    // Every selection of the longest texts takes too long to try.
                    continue;
                }
                let bounds: Vec<usize> = (0..=text.len())
                    .filter(|&i| text.is_char_boundary(i))
                    .collect();
                for (a, &start) in bounds.iter().enumerate() {
                    for &end in &bounds[a..] {
                        for f in [Format::Bold, Format::Italic, Format::Code, Format::Link] {
                            if let Some(t) = toggle(text, start..end, f) {
                                assert!(t.text.get(t.selection.clone()).is_some(), "{text:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn only_web_and_mail_addresses_open() {
        for ok in [
            "https://a.example",
            "http://a.example/x?y#z",
            "mailto:a@b.example",
        ] {
            assert!(opens(ok), "{ok}");
        }
        for refused in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>",
            "yapp://join/abc",
            "vscode://open",
            "a.example",
            "//a.example",
            "https://",
            "mailto:",
            "https://a.example/\u{0}x",
            "https://a b.example",
            "",
        ] {
            assert!(!opens(refused), "{refused:?}");
            assert_eq!(destination(refused), None);
        }
    }

    fn host(address: &str) -> Option<String> {
        destination(address).map(|d| d.host)
    }

    #[test]
    fn a_links_destination_is_the_host_the_system_opens() {
        assert_eq!(
            host("https://a.example/path?q#f").as_deref(),
            Some("a.example")
        );
        assert_eq!(
            host("http://A.Example:8080").as_deref(),
            Some("a.example:8080")
        );
        assert_eq!(
            host("mailto:a@b.example?subject=hi").as_deref(),
            Some("a@b.example")
        );
        // What opens is the address as parsed, so it's the host that was checked.
        let d = destination("https://A.example/a b").map(|d| d.address);
        assert_eq!(d, None, "a space is never part of a link");
        let d = destination("https://A.example/x").unwrap();
        assert_eq!(d.address, "https://a.example/x");
        // A lookalike name shows as the ASCII form it really is.
        assert_eq!(
            host("https://аpple.example").as_deref(),
            Some("xn--pple-43d.example")
        );
    }

    #[test]
    fn a_user_part_or_a_backslash_never_makes_a_link() {
        for address in [
            "https://good.example@evil.example",
            "https://good.example\\@evil.example",
            "https://good.example\\evil.example",
            "https://user:pw@good.example",
        ] {
            assert!(!opens(address), "{address}");
            assert_eq!(destination(address), None, "{address}");
            assert_eq!(
                rendered(&format!("[good.example]({address})"))
                    .segments
                    .len(),
                1
            );
        }
    }

    #[test]
    fn hidden_direction_or_format_characters_never_make_a_link() {
        for sneaky in ['\u{202e}', '\u{200b}', '\u{2066}', '\u{200f}', '\u{feff}'] {
            assert!(!opens(&format!("https://a.example/{sneaky}x")));
            let text = format!("[good{sneaky}.example](https://good.example)");
            assert!(
                rendered(&text)
                    .segments
                    .iter()
                    .all(|s| s.style.link.is_none()),
                "{sneaky:?}"
            );
            assert!(!shows_its_target(
                &format!("good{sneaky}.example"),
                "https://good.example"
            ));
        }
    }

    #[test]
    fn only_a_link_naming_its_own_host_opens_without_a_look_first() {
        assert!(shows_its_target("https://a.example/", "https://a.example"));
        assert!(shows_its_target("a.example", "https://a.example/docs"));
        assert!(shows_its_target(
            "A.example/other",
            "https://a.example/docs"
        ));
        assert!(shows_its_target("a@b.example", "mailto:a@b.example"));
        assert!(!shows_its_target(
            "a@b.example",
            "mailto:a@b.example?cc=x@evil.example"
        ));
        assert!(!shows_its_target("the docs", "https://a.example"));
        assert!(!shows_its_target("good.example", "https://evil.example"));
        assert!(!shows_its_target(
            "https://good.example",
            "https://evil.example"
        ));
        assert!(!shows_its_target(
            "good.example",
            "https://good.example.evil.example"
        ));
        assert!(
            !shows_its_target("apple.example", "https://аpple.example"),
            "a lookalike"
        );
        assert!(!shows_its_target(
            "good.example",
            "https://good.example:8443"
        ));
        assert!(!shows_its_target(
            "good.example\\@evil.example",
            "https://evil.example"
        ));
    }

    fn toggled(text: &str, sel: Range<usize>, f: Format) -> Option<(String, String)> {
        toggle(text, sel, f).map(|t| {
            let chosen = t.text[t.selection.clone()].to_owned();
            (t.text, chosen)
        })
    }

    #[test]
    fn the_selection_bar_wraps_a_selection_and_keeps_it_selected() {
        assert_eq!(
            toggled("make it big", 8..11, Format::Bold),
            Some(("make it **big**".into(), "big".into()))
        );
        assert_eq!(
            toggled("make it big", 8..11, Format::Italic),
            Some(("make it *big*".into(), "big".into()))
        );
        assert_eq!(
            toggled("run ls now", 4..6, Format::Code),
            Some(("run `ls` now".into(), "ls".into()))
        );
        // Spaces at the ends stay outside.
        assert_eq!(
            toggled("a word here", 1..7, Format::Bold),
            Some(("a **word** here".into(), "word".into()))
        );
        assert_eq!(toggled("a  b", 1..3, Format::Bold), None, "only spaces");
        assert_eq!(toggled("abc", 1..1, Format::Bold), None, "nothing selected");
    }

    #[test]
    fn toggling_again_takes_it_off() {
        let on = toggle("make it big", 8..11, Format::Bold).unwrap();
        let off = toggle(&on.text, on.selection.clone(), Format::Bold).unwrap();
        assert_eq!((off.text.as_str(), off.selection), ("make it big", 8..11));
        // With its markers selected too.
        assert_eq!(
            toggled("x **big** y", 2..9, Format::Bold),
            Some(("x big y".into(), "big".into()))
        );
        // Italic inside bold isn't bold's stars.
        assert_eq!(
            toggled("**big**", 2..5, Format::Italic),
            Some(("***big***".into(), "big".into()))
        );
        assert_eq!(
            toggled("***big***", 3..6, Format::Italic),
            Some(("**big**".into(), "big".into()))
        );
        assert_eq!(
            toggled("`ls`", 1..3, Format::Code),
            Some(("ls".into(), "ls".into()))
        );
        assert_eq!(
            toggled("***big***", 3..6, Format::Bold),
            Some(("*big*".into(), "big".into()))
        );
    }

    #[test]
    fn a_link_wraps_its_text_and_selects_the_address_to_type() {
        let t = toggle("read this", 5..9, Format::Link).unwrap();
        assert_eq!(t.text, "read [this](https://)");
        assert_eq!(&t.text[t.selection.clone()], LINK_PLACEHOLDER);
        let linked = "read [this](https://a.example) now";
        assert_eq!(
            toggled(linked, 6..10, Format::Link),
            Some(("read this now".into(), "this".into()))
        );
        assert_eq!(toggled("two\nlines", 0..9, Format::Link), None);
    }

    #[test]
    fn several_lines_wrap_line_by_line() {
        assert_eq!(
            toggled("one\n\n two", 0..9, Format::Bold),
            Some(("**one**\n\n **two**".into(), "**one**\n\n **two**".into()))
        );
    }

    #[test]
    fn with_nothing_selected_a_format_goes_around_the_caret() {
        assert_eq!(Format::Bold.around_caret(), ("**", "**"));
        assert_eq!(Format::Italic.around_caret(), ("*", "*"));
        assert_eq!(Format::Code.around_caret(), ("`", "`"));
        assert_eq!(Format::Link.around_caret(), ("[", "](https://)"));
        assert!(Format::Link.around_caret().1.contains(LINK_PLACEHOLDER));
    }

    // ---- code blocks (#252) ------------------------------------------------------

    fn block_texts(text: &str) -> Vec<(&str, Option<&str>, bool)> {
        code_blocks(text)
            .into_iter()
            .map(|b| {
                let lang = b.language.map(|r| &text[r]);
                (&text[b.body], lang, b.closed)
            })
            .collect()
    }

    #[test]
    fn a_fenced_block_spans_lines_and_keeps_them_as_written() {
        let text = "before\n```\nlet x = 1;\n\n    let y = 2;\n```\nafter";
        assert_eq!(
            block_texts(text),
            [("let x = 1;\n\n    let y = 2;", None, true)]
        );
        let shown = rendered(text);
        assert_eq!(shown.text, "before\nlet x = 1;\n\n    let y = 2;\nafter");
        assert_eq!(shown.blocks.len(), 1);
        assert_eq!(
            &shown.text[shown.blocks[0].range.clone()],
            "let x = 1;\n\n    let y = 2;"
        );
        let parts: Vec<_> = shown
            .parts()
            .into_iter()
            .map(|p| (&shown.text[p.range.clone()], p.kind))
            .collect();
        assert_eq!(
            parts,
            [
                ("before", PartKind::Prose),
                (
                    "let x = 1;\n\n    let y = 2;",
                    PartKind::Code { language: None }
                ),
                ("after", PartKind::Prose)
            ]
        );
        // Two blocks, one after the other, stay two.
        let two = rendered("```\na\n```\n```\nb\n```");
        assert_eq!(two.text, "a\nb");
        assert_eq!(two.parts().len(), 2);
    }

    #[test]
    fn nothing_inside_a_block_is_formatting() {
        let text = "```\n**not bold** [x](https://a.example) `y` _z_\n```";
        let shown = rendered(text);
        assert_eq!(shown.text, "**not bold** [x](https://a.example) `y` _z_");
        assert!(
            shown
                .segments
                .iter()
                .all(|s| s.style.code && s.style.block && !s.style.bold && s.style.link.is_none()),
            "{:?}",
            shown.segments
        );
        // While writing: the fences are markup, the code is code.
        assert_eq!(
            looks("```\nx\n```"),
            [
                ("```\n", "cm".into()),
                ("x", "c".into()),
                ("\n```", "cm".into())
            ]
        );
    }

    #[test]
    fn a_fence_never_closed_runs_to_the_end() {
        assert_eq!(
            block_texts("text\n```\nstill code\n**x**"),
            [("still code\n**x**", None, false)]
        );
        assert_eq!(rendered("```\nstill **code**").text, "still **code**");
        assert_eq!(block_texts("```"), [("", None, false)], "just the fence");
        assert_eq!(rendered("```").text, "");
    }

    #[test]
    fn a_language_after_the_fence_is_its_label() {
        let text = "```rust\nfn main() {}\n```";
        assert_eq!(block_texts(text), [("fn main() {}", Some("rust"), true)]);
        let shown = rendered(text);
        assert_eq!(shown.text, "fn main() {}");
        assert_eq!(shown.blocks[0].language.as_deref(), Some("rust"));
        assert_eq!(block_texts("``` c++ \nx\n```")[0].1, Some("c++"));
        assert_eq!(
            block_texts("```<script>\nx\n```")[0].1,
            None,
            "only a plain word names a language"
        );
        assert_eq!(block_texts("```a b\nx\n```")[0].1, Some("a"));
    }

    #[test]
    fn backticks_that_dont_start_a_line_make_no_block() {
        for text in [
            "use `` ``` `` to start one\nnext",
            "say ```hi``` there\nok",
            "```inline```\nand more",
            "    ```\nfour spaces is too many",
        ] {
            assert_eq!(block_texts(text), [], "{text:?}");
        }
        // Up to three spaces before a fence are fine, and a longer fence needs as long
        // a close.
        assert_eq!(block_texts("   ```\nx\n```")[0].0, "x");
        assert_eq!(block_texts("````\n```\n````")[0].0, "```");
    }

    #[test]
    fn windows_line_breaks_are_read_the_same() {
        let text = "```\r\na\r\nb\r\n```\r\nafter";
        assert_eq!(block_texts(text), [("a\r\nb", None, true)]);
        assert_eq!(rendered(text).text, "a\nb\nafter");
    }

    #[test]
    fn the_caret_is_in_a_block_from_its_fence_to_its_last_line() {
        assert!(in_code_block("```", 3), "just typed the fence");
        assert!(in_code_block("```rust", 7));
        assert!(in_code_block("```\nfoo", 7));
        assert!(in_code_block("```\nfoo\n```", 5));
        assert!(
            in_code_block("```\nfoo\n```", 7),
            "the end of its last line"
        );
        assert!(
            !in_code_block("```\nfoo\n```", 11),
            "after the closing fence"
        );
        assert!(!in_code_block("```\nfoo\n```\nbar", 15));
        assert!(!in_code_block("plain", 3));
        assert!(!in_code_block("a\n```", 1));
    }

    #[test]
    fn code_on_part_of_a_line_is_inline() {
        assert_eq!(
            coded("run ls now", 4..6),
            Some(("run `ls` now".into(), "ls".into()))
        );
        assert_eq!(
            coded("run `ls` now", 5..7),
            Some(("run ls now".into(), "ls".into()))
        );
    }

    #[test]
    fn code_over_lines_or_the_whole_draft_is_a_block() {
        assert_eq!(
            coded("look:\nfn a()\nfn b()", 6..19),
            Some((
                "look:\n```\nfn a()\nfn b()\n```".into(),
                "fn a()\nfn b()".into()
            ))
        );
        assert_eq!(
            coded("cargo test", 0..10),
            Some(("```\ncargo test\n```".into(), "cargo test".into())),
            "all of a one-line draft"
        );
        // Starting mid-line, the fence still gets a line of its own.
        assert_eq!(
            coded("see a\nb then", 4..7).map(|(t, _)| t),
            Some("see \n```\na\nb\n```\n then".into())
        );
        // Again on the code: the fences come off.
        let on = code("x\ny", 0..3).unwrap();
        let off = code(&on.text, on.selection.clone()).unwrap();
        assert_eq!(
            (off.text.as_str(), &off.text[off.selection.clone()]),
            ("x\ny", "x\ny")
        );
    }

    #[test]
    fn code_with_nothing_selected_starts_a_block_with_the_caret_inside() {
        let t = code("", 0..0).unwrap();
        assert_eq!(t.text, "```\n\n```");
        assert_eq!(t.selection, 4..4);
        let t = code("hello", 5..5).unwrap();
        assert_eq!(t.text, "hello\n```\n\n```");
        assert_eq!(t.selection, 10..10);
        let t = code("a\nb", 2..2).unwrap();
        assert_eq!(t.text, "a\n```\n\n```\nb");
        assert_eq!(t.selection, 6..6);
        assert_eq!(code("```\nx\n```", 5..5), None, "already in one");
    }

    #[test]
    fn a_code_block_can_be_chosen_for_one_line() {
        let t = code_block("say hi", 4..6).unwrap();
        assert_eq!(t.text, "say \n```\nhi\n```");
        assert_eq!(&t.text[t.selection.clone()], "hi");
    }

    fn coded(text: &str, sel: Range<usize>) -> Option<(String, String)> {
        code(text, sel).map(|t| {
            let chosen = t.text[t.selection.clone()].to_owned();
            (t.text, chosen)
        })
    }
}
