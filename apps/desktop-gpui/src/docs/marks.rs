//! Markdown put on words and lines, and taken off again: what the menu, the bar at the
//! selection and the keys do. Each is a switch: on what has it, it takes it off.
//!
//! Nothing here knows of the editor: it's text in and a [`Rewrite`] out. That says only what
//! goes and what comes, marker by marker, so whatever stands between them stays where it is:
//! the cursors of others and the words with comments.
//!
//! Places are byte offsets into the whole text.

mod links;
mod look;

use std::ops::Range;

use yapp_client_core::format::{LINK_PLACEHOLDER, Pair, PairKind, opens, page_pairs};
use yapp_domain::code_blocks;

pub(crate) use links::link_to;

use super::cells;
use super::markdown::{self, Mark};

/// What can be put on what's selected, or in where the caret is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Markup {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Heading(u8),
    Bullets,
    Numbers,
    Tasks,
    Quote,
    CodeBlock,
    Table,
    Divider,
}

/// Replacements in a text, in order and apart, and what's selected in the text after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rewrite {
    pub parts: Vec<(Range<usize>, String)>,
    pub selected: Range<usize>,
}

impl Rewrite {
    /// `parts`, with what was `selected` still selected: what's put in around it isn't.
    pub(super) fn around(parts: Vec<(Range<usize>, String)>, selected: Range<usize>) -> Rewrite {
        let start = moved(&parts, selected.start, true);
        let end = moved(&parts, selected.end, selected.is_empty()).max(start);
        Rewrite {
            parts,
            selected: start..end,
        }
    }
}

/// Where the place `at` is after `parts`; `after`: behind what's put in right there.
fn moved(parts: &[(Range<usize>, String)], at: usize, after: bool) -> usize {
    let (mut added, mut gone) = (0, 0);
    for (range, text) in parts {
        let is_before = range.end < at || range.end == at && (range.start < at || after);
        if !is_before {
            if range.start < at {
                // In what goes: at its end.
                return range.start + added - gone + text.len();
            }
            break;
        }
        (added, gone) = (added + text.len(), gone + range.len());
    }
    at + added - gone
}

/// Put `what` on what's `selected` in `text`, or take it off if all of it has it. `None` where
/// it can't be.
pub(crate) fn switch(text: &str, selected: Range<usize>, what: Markup) -> Option<Rewrite> {
    text.get(selected.clone())?;
    match what {
        Markup::Bold => on_words(text, selected, PairKind::Bold),
        Markup::Italic => on_words(text, selected, PairKind::Italic),
        Markup::Strike => on_words(text, selected, PairKind::Strike),
        Markup::Link => on_words(text, selected, PairKind::Link),
        // Over lines, or in a block, code is a block.
        Markup::Code if text[selected.clone()].contains('\n') => code_block(text, selected),
        Markup::Code if block_at(text, &selected).is_some() => code_block(text, selected),
        Markup::Code => on_words(text, selected, PairKind::Code),
        Markup::CodeBlock => code_block(text, selected),
        Markup::Table => {
            let names = "| Name | Name |\n| --- | --- |\n|  |  |";
            put_in(text, selected.end, names, 2..6)
        }
        Markup::Divider => put_in(text, selected.end, "---\n", 4..4),
        Markup::Heading(_) | Markup::Bullets | Markup::Numbers | Markup::Tasks | Markup::Quote => {
            on_lines(text, selected, what)
        }
    }
}

/// Whether all that's `selected` has `what`, so that [`switch`] takes it off.
pub(crate) fn is_on(text: &str, selected: Range<usize>, what: Markup) -> bool {
    let kind = match what {
        Markup::Bold => PairKind::Bold,
        Markup::Italic => PairKind::Italic,
        Markup::Strike => PairKind::Strike,
        Markup::Link => PairKind::Link,
        Markup::Code if block_at(text, &selected).is_some() => return true,
        Markup::Code => PairKind::Code,
        Markup::CodeBlock => return block_at(text, &selected).is_some(),
        Markup::Table | Markup::Divider => return false,
        _ => {
            let lines = lines_to_mark(text, &selected);
            let on = |(_, line): &(usize, &str)| Prefix::of(line).kind == Some(what);
            return !lines.is_empty() && lines.iter().all(on);
        }
    };
    let pieces = pieces(text, &selected);
    !pieces.is_empty() && pieces.iter().all(|p| p.has(kind).is_some())
}

/// Tick the task on the line that `at` is in, or take the tick off again.
pub(crate) fn tick(text: &str, at: usize, selected: Range<usize>) -> Option<Rewrite> {
    let (start, line) = line_at(text, at)?;
    let ticked = task(line)?;
    let mark = start + line.find('[')? + 1;
    let now = if ticked { " " } else { "x" };
    Some(Rewrite::around(
        vec![(mark..mark + 1, now.to_owned())],
        selected,
    ))
}

/// Whether `line` is a task, and if so whether it's done.
pub(crate) fn task(line: &str) -> Option<bool> {
    match markdown::item(line.trim_start())?.0 {
        Mark::Tick(done) => Some(done),
        _ => None,
    }
}

/// The line that `at` is in: where it starts, and its words.
pub(crate) fn line_at(text: &str, at: usize) -> Option<(usize, &str)> {
    let start = text.get(..at)?.rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    Some((start, &text[start..end]))
}

/// The lines with something of `selected` in them: where each starts, and its words. Not one
/// where the selection only ends, before its first letter.
fn lines_in<'a>(text: &'a str, selected: &Range<usize>) -> Vec<(usize, &'a str)> {
    let ended = !selected.is_empty() && text[..selected.end].ends_with('\n');
    let until = selected.end - usize::from(ended);
    let mut at = text[..selected.start].rfind('\n').map_or(0, |i| i + 1);
    let mut lines = Vec::new();
    while at <= until {
        let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
        lines.push((at, &text[at..end]));
        at = end + 1;
    }
    lines
}

/// The code block that all of `selected` is in, its fences too: what goes at its start and at
/// its end to have its code as words again.
fn block_at(text: &str, selected: &Range<usize>) -> Option<[Range<usize>; 2]> {
    let mut blocks = code_blocks(text).into_iter();
    let block = blocks.find(|b| b.range.start <= selected.start && selected.end <= b.range.end)?;
    let line = text[block.range.start..].split('\n').next()?;
    let ticks = block.range.start + line.find('`')?;
    let info = text[ticks..].trim_start_matches('`');
    let info = text.len() - info.len()..block.range.start + line.len();
    // A language is a mark too, once there's code. Anything else there is somebody's words.
    let says = text[info.clone()].trim();
    let is_language = block.language.clone().is_some_and(|l| &text[l] == says);
    let has_code = block.closed || !block.body.is_empty();
    let opening = match says.is_empty() || is_language && has_code {
        true => block.range.start..block.body.start,
        false => ticks..info.start,
    };
    Some([opening, block.body.end..block.range.end])
}

fn touches_code(text: &str, range: &Range<usize>) -> bool {
    let blocks = code_blocks(text);
    let touches =
        |b: &yapp_domain::CodeBlock| range.start <= b.range.end && b.range.start <= range.end;
    blocks.iter().any(touches)
}

/// Words on one line that are to have a format, or have it.
struct Piece<'a> {
    /// Where the line starts.
    base: usize,
    line: &'a str,
    /// On the line.
    words: Range<usize>,
    pairs: Vec<Pair>,
}

impl Piece<'_> {
    /// The markers of `kind` that all of the words are between.
    fn has(&self, kind: PairKind) -> Option<&Pair> {
        let all = |p: &&Pair| {
            p.kind == kind && p.open.start <= self.words.start && self.words.end <= p.close.end
        };
        self.pairs.iter().find(all)
    }
}

/// What a format goes on of `selected`, line by line: without what makes a line an item or a
/// heading, and without spaces at the ends. At the caret it's the word around it. Nothing in a
/// code block.
fn pieces<'a>(text: &'a str, selected: &Range<usize>) -> Vec<Piece<'a>> {
    let blocks = code_blocks(text);
    let in_code = |at: usize| {
        blocks
            .iter()
            .any(|b| b.range.start <= at && at <= b.range.end)
    };
    let mut pieces = Vec::new();
    for (base, line) in lines_in(text, selected) {
        if in_code(base) {
            continue;
        }
        let from = selected.start.max(base) - base;
        let to = selected.end.min(base + line.len()) - base;
        let words = match selected.is_empty() {
            true => word_around(line, from),
            false => {
                let from = from.max(Prefix::of(line).end).min(to);
                let there = &line[from..to];
                let start = from + there.len() - there.trim_start().len();
                start..start + there.trim().len()
            }
        };
        if selected.is_empty() || !words.is_empty() {
            let pairs = page_pairs(line);
            let words = match selected.is_empty() {
                true => words,
                false => without_markers(line, words, &pairs),
            };
            pieces.push(Piece {
                base,
                line,
                words,
                pairs,
            });
        }
    }
    pieces
}

/// `words` without the markers they start or end with or in: a format is on what's between
/// those. In a marker alone, it's all that this one is for.
fn without_markers(line: &str, words: Range<usize>, pairs: &[Pair]) -> Range<usize> {
    let markers = || pairs.iter().flat_map(|p| [&p.open, &p.close]);
    let inner = |words: &Range<usize>| {
        let (mut start, mut end) = (words.start, words.end);
        loop {
            let before = (start, end);
            if let Some(m) = markers().find(|m| m.contains(&start)) {
                start = m.end;
            }
            if let Some(m) = markers().find(|m| m.start < end && end <= m.end) {
                end = m.start;
            }
            if start >= end {
                return None;
            }
            let there = &line[start..end];
            start += there.len() - there.trim_start().len();
            end = start + there.trim().len();
            if start >= end {
                return None;
            }
            if before == (start, end) {
                return Some(start..end);
            }
        }
    };
    inner(&words)
        .or_else(|| {
            let touched = |p: &&Pair| {
                [&p.open, &p.close]
                    .iter()
                    .any(|m| m.start < words.end && words.start < m.end)
            };
            let pair = pairs.iter().find(touched)?;
            inner(&(pair.open.end..pair.close.start))
        })
        .unwrap_or(words)
}

/// The letters and digits on both sides of `at`; empty between two spaces.
fn word_around(line: &str, at: usize) -> Range<usize> {
    let count = |c: &char| c.is_alphanumeric();
    let before = line[..at].chars().rev().take_while(count);
    let after = line[at..].chars().take_while(count);
    at - before.map(char::len_utf8).sum::<usize>()..at + after.map(char::len_utf8).sum::<usize>()
}

fn on_words(text: &str, selected: Range<usize>, kind: PairKind) -> Option<Rewrite> {
    let pieces = pieces(text, &selected);
    if kind == PairKind::Link && text[selected.clone()].contains('\n') {
        return None;
    }
    // In a marker alone, which may go: it's the words that are selected then.
    let selected = match pieces.as_slice() {
        [p] if !selected.is_empty() => {
            let words = p.base + p.words.start..p.base + p.words.end;
            let is_apart = selected.end <= words.start || words.end <= selected.start;
            if is_apart { words } else { selected }
        }
        _ => selected,
    };
    let mut parts = Vec::new();
    let on: Option<Vec<_>> = pieces
        .iter()
        .map(|p| Some((p.base, p.has(kind)?)))
        .collect();
    if let Some(on) = on.filter(|on| !on.is_empty()) {
        for (base, pair) in on {
            for marker in [&pair.open, &pair.close] {
                parts.push((base + marker.start..base + marker.end, String::new()));
            }
        }
        return Some(Rewrite::around(parts, selected));
    }
    let (open, close) = markers(kind);
    if let ([piece], true) = (pieces.as_slice(), selected.is_empty())
        && piece.words.is_empty()
    {
        // Nothing there yet: what's written next is between them.
        let between = selected.start + open.len();
        let both = vec![(selected, format!("{open}{close}"))];
        return Some(Rewrite {
            parts: both,
            selected: between..between,
        });
    }
    let mut address = None;
    for piece in &pieces {
        if piece.has(kind).is_some() {
            continue;
        }
        let Some((words, gone)) = piece.free_for(kind) else {
            continue;
        };
        let (start, end) = (piece.base + words.start, piece.base + words.end);
        // Markers of its own that already stand at an end stay.
        let opened = gone.first().is_some_and(|m| m.start == words.start);
        let closed = gone.last().is_some_and(|m| m.end == words.end);
        let stays = |ix: usize| opened && ix == 0 || closed && ix + 1 == gone.len();
        // Italic has two: both ends get the same.
        let written = |m: &Range<usize>| &piece.line[m.clone()];
        let place = |m: &Range<usize>| piece.base + m.start..piece.base + m.end;
        match gone.first().filter(|_| opened) {
            None => parts.push((start..start, open.to_owned())),
            Some(m) if written(m) != open => parts.push((place(m), open.to_owned())),
            Some(_) => {}
        }
        for (_, marker) in gone.iter().enumerate().filter(|(ix, _)| !stays(*ix)) {
            parts.push((place(marker), String::new()));
        }
        if !closed {
            let written = &piece.line[words.clone()];
            let close = match kind == PairKind::Link && opens(written) {
                true => format!("]({written})"),
                false => close.to_owned(),
            };
            if close == markers(PairKind::Link).1 {
                address = Some(end);
            }
            parts.push((end..end, close));
        } else if let Some(m) = gone.last().filter(|m| written(m) != close) {
            parts.push((place(m), close.to_owned()));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let mut done = Rewrite::around(parts, selected);
    if let Some(end) = address {
        // To be written over by the address.
        let at = moved(&done.parts, end, true) - LINK_PLACEHOLDER.len() - 1;
        done.selected = at..at + LINK_PLACEHOLDER.len();
    }
    Some(done)
}

fn markers(kind: PairKind) -> (&'static str, &'static str) {
    match kind {
        PairKind::Bold => ("**", "**"),
        PairKind::Italic => ("*", "*"),
        PairKind::Strike => ("~~", "~~"),
        PairKind::Code => ("`", "`"),
        PairKind::Link => ("[", "](https://)"),
    }
}

impl Piece<'_> {
    /// What `kind` goes around, and the markers of its own inside that, which go. It's more
    /// than the words where they start or end in the middle of something else. `None` where
    /// there's a marker that would end it too early.
    fn free_for(&self, kind: PairKind) -> Option<(Range<usize>, Vec<Range<usize>>)> {
        let mut words = self.words.clone();
        // The words of a link can't be code: it would be a link no more.
        let in_link = |p: &Pair| {
            p.kind == PairKind::Link && p.open.end <= words.start && words.end <= p.close.start
        };
        if kind == PairKind::Code && self.pairs.iter().any(in_link) {
            return None;
        }
        loop {
            let before = words.clone();
            for pair in &self.pairs {
                let (from, to) = (pair.open.start, pair.close.end);
                let apart = to <= words.start || words.end <= from;
                let around = from <= words.start && words.end <= to;
                let between = pair.open.end <= words.start && words.end <= pair.close.start;
                // Nothing in code is markup.
                let fine = between && pair.kind != PairKind::Code;
                if !apart && !fine && !(around && between && pair.kind == kind) {
                    words = words.start.min(from)..words.end.max(to);
                }
            }
            if words == before {
                break;
            }
        }
        let inside = |p: &&Pair| words.start <= p.open.start && p.close.end <= words.end;
        let own = self.pairs.iter().filter(|p| p.kind == kind).filter(inside);
        let mut gone: Vec<_> = own
            .flat_map(|p| [p.open.clone(), p.close.clone()])
            .collect();
        gone.sort_by_key(|marker| marker.start);
        let ticks = self.line[words.clone()].matches('`').count();
        (kind != PairKind::Code || ticks == gone.len()).then_some((words, gone))
    }
}

/// What makes a line a heading, an item or a quote.
struct Prefix {
    /// How far in it stands.
    indent: usize,
    /// Where its words start.
    end: usize,
    kind: Option<Markup>,
}

impl Prefix {
    fn of(line: &str) -> Prefix {
        let words = line.trim_start();
        let indent = line.len() - words.len();
        let to = |kind, text: &str| Prefix {
            indent,
            end: line.len() - text.len(),
            kind,
        };
        if markdown::is_line_across(words.trim_end()) {
            return to(None, words);
        }
        let text = words.trim_start_matches('#');
        let level = words.len() - text.len();
        if let (1..=6, Some(text)) = (level, text.strip_prefix(' ')) {
            let level = u8::try_from(level).unwrap_or(6);
            return to(Some(Markup::Heading(level)), text.trim_start());
        }
        if let Some((mark, text)) = markdown::item(words) {
            let kind = match mark {
                Mark::Point => Markup::Bullets,
                Mark::Number(_) => Markup::Numbers,
                Mark::Tick(_) => Markup::Tasks,
            };
            return to(Some(kind), text);
        }
        match words.strip_prefix('>') {
            Some(text) => to(Some(Markup::Quote), text.trim_start()),
            None => to(None, words),
        }
    }
}

/// The lines of `selected` that can be made something: none in a code block, and among several
/// no empty ones.
fn lines_to_mark<'a>(text: &'a str, selected: &Range<usize>) -> Vec<(usize, &'a str)> {
    let blocks = code_blocks(text);
    let mut lines = lines_in(text, selected);
    lines.retain(|(at, _)| {
        !blocks
            .iter()
            .any(|b| b.range.start <= *at && *at <= b.range.end)
    });
    if lines.len() > 1 {
        lines.retain(|(_, line)| !line.trim().is_empty());
    }
    lines
}

fn on_lines(text: &str, selected: Range<usize>, what: Markup) -> Option<Rewrite> {
    let lines = lines_to_mark(text, &selected);
    let (first, _) = *lines.first()?;
    let takes_off = is_on(text, selected.clone(), what);
    let mut numbers = Numbers::after(text, first);
    let mut parts = Vec::new();
    for (start, line) in lines {
        let prefix = Prefix::of(line);
        let new = match what {
            _ if takes_off => String::new(),
            Markup::Heading(level) => format!("{} ", "#".repeat(level.into())),
            Markup::Numbers => format!("{}. ", numbers.next(prefix.indent)),
            Markup::Tasks if prefix.kind == Some(what) => continue,
            Markup::Tasks => "- [ ] ".to_owned(),
            Markup::Quote => "> ".to_owned(),
            _ => "- ".to_owned(),
        };
        if line[prefix.indent..prefix.end] != new {
            parts.push((start + prefix.indent..start + prefix.end, new));
        }
    }
    (!parts.is_empty()).then(|| Rewrite::around(parts, selected))
}

/// The numbers of a list, as far in as each line stands.
struct Numbers(Vec<(usize, u32)>);

impl Numbers {
    /// They go on from the line over the one that starts at `at`.
    fn after(text: &str, at: usize) -> Numbers {
        let before = at.checked_sub(1).and_then(|end| line_at(text, end));
        let last = before.and_then(|(_, line)| {
            let words = line.trim_start();
            match markdown::item(words)?.0 {
                Mark::Number(n) => Some((line.len() - words.len(), n)),
                _ => None,
            }
        });
        Numbers(last.into_iter().collect())
    }

    fn next(&mut self, indent: usize) -> u32 {
        self.0.retain(|(other, _)| *other <= indent);
        match self.0.last_mut() {
            Some((same, number)) if *same == indent => {
                *number = number.saturating_add(1);
                *number
            }
            _ => {
                self.0.push((indent, 1));
                1
            }
        }
    }
}

/// The lines of `selected` as a block of code, or the block it's in as words again.
fn code_block(text: &str, selected: Range<usize>) -> Option<Rewrite> {
    if let Some(fences) = block_at(text, &selected) {
        let gone = fences.into_iter().filter(|fence| !fence.is_empty());
        let parts = gone.map(|fence| (fence, String::new())).collect();
        return Some(Rewrite::around(parts, selected));
    }
    let lines = lines_in(text, &selected);
    let ((start, _), (last, line)) = (*lines.first()?, *lines.last()?);
    let end = last + line.len();
    if touches_code(text, &(start..end)) || text[start..end].contains("```") {
        return None;
    }
    let (open, close) = ("```\n", "\n```");
    if start == end {
        let inside = start + open.len();
        return Some(Rewrite {
            parts: vec![(start..end, format!("{open}{close}"))],
            selected: inside..inside,
        });
    }
    let parts = vec![
        (start..start, open.to_owned()),
        (end..end, close.to_owned()),
    ];
    // At the end of the last line the caret stays in the code.
    let caret = moved(&parts, selected.end.min(end), false);
    let start = moved(&parts, selected.start, true).min(caret.max(open.len() + start));
    Some(Rewrite {
        parts,
        selected: start..caret.max(start),
    })
}

/// `block` on lines of its own under the line that `at` is in, or in place of it if that's
/// empty. `selects`: what of it is selected then.
fn put_in(text: &str, at: usize, block: &str, selects: Range<usize>) -> Option<Rewrite> {
    let (start, line) = line_at(text, at)?;
    if touches_code(text, &(at..at)) || cells::at(text, at).is_some() {
        return None;
    }
    let (range, mut new) = match line.trim().is_empty() {
        true => (start..start + line.len(), String::new()),
        false => (start + line.len()..start + line.len(), "\n".to_owned()),
    };
    let from = range.start + new.len();
    new.push_str(block);
    let rest = &text[range.end..];
    // What's under it doesn't become part of it.
    if rest
        .strip_prefix('\n')
        .is_some_and(|under| !under.trim_start_matches(' ').starts_with('\n') && !under.is_empty())
        && !block.ends_with('\n')
    {
        new.push('\n');
    }
    Some(Rewrite {
        parts: vec![(range, new)],
        selected: from + selects.start..from + selects.end,
    })
}

#[cfg(test)]
pub(super) mod tests;
