//! What changed in a page from one version to another: the newer one's blocks, with what came
//! marked as added and what went still in its place, marked as removed.
//!
//! Blocks are lined up first, and then the words of those that are the same one changed: in code
//! its lines, in a table its rows and what's in their cells. A change that no word shows (a task
//! that was done, a heading that's a point now) is said in words under its block.
//!
//! How long it may take is limited ([`matching::Work`]), and so is how many changes one text shows
//! ([`MOST_CHANGES`]). Beyond that more counts as changed than
//! did, and never less: what's marked as in both versions is in both.

mod matching;

use std::collections::HashMap;
use std::ops::Range;

use gpui::SharedString;
use unicode_segmentation::UnicodeSegmentation as _;
use yapp_client_core::format::{Segment, Style};
use yapp_domain::mention_spans;

use self::matching::{Fate, Piece, Work, line_up, same};
use super::markdown::{Kind, Mark};
use super::said::{self, Change, Said, Words, code_style};
use super::table::Side;
use crate::rich_text::Edit;
use crate::selectable_text::links_in;

/// How many changes are shown one by one in a text. With more than that nobody can read it, and
/// every one of them is drawn: then it's shown as it was and after that as it is. Code can't have
/// more, as a page has at most 2,000 lines.
const MOST_CHANGES: usize = 1_000;
/// How long the words may be, together, that are in both versions and are still shown as part of
/// what's written anew around them: two short ones.
const CRUMB: usize = 8;

/// Two versions in one.
pub(super) struct Compared {
    /// The page's name is the first of them.
    pub(super) blocks: Vec<Said>,
    /// They were too different to compare word by word all through.
    pub(super) is_rough: bool,
}

/// `new` with what's another in it than in `old`; each is a page's name and its Markdown.
pub(super) fn compare(old: (&str, &str), new: (&str, &str)) -> Compared {
    compare_within(old, new, Work::new())
}

fn compare_within(old: (&str, &str), new: (&str, &str), mut work: Work) -> Compared {
    let (was, name) = (said::title(old.0), said::title(new.0));
    let name = match was.says_the_same(&name) {
        true => name,
        false => changed(&was, name, &mut work),
    };
    let (old, new) = (said::read(old.1), said::read(new.1));
    let fates = {
        let mut numbers = Numbers::default();
        let (old, new) = (numbers.pieces(&old), numbers.pieces(&new));
        line_up(&old, &new, &mut work)
    };
    let mut new: Vec<Option<Said>> = new.into_iter().map(Some).collect();
    let mut take = |ix: usize| new[ix].take();
    let blocks = fates.into_iter().filter_map(|fate| match fate {
        Fate::Same(_, b) => take(b),
        Fate::Changed(a, b) => Some(changed(&old[a], take(b)?, &mut work)),
        Fate::Gone(a) => Some(whole(old[a].clone(), Edit::Removed)),
        Fate::New(b) => Some(whole(take(b)?, Edit::Added)),
    });
    let blocks = std::iter::once(name).chain(blocks).collect();
    Compared {
        blocks,
        is_rough: work.ran_out(),
    }
}

/// The first block of each change, in order. What came or went as a whole beside each other is
/// one.
pub(super) fn starts(blocks: &[Said]) -> Vec<usize> {
    let is_whole = |b: &Said| b.change.as_ref().is_some_and(|c| c.all.is_some());
    let begins = |ix: &usize| {
        let before = ix.checked_sub(1).map(|before| &blocks[before]);
        blocks[*ix].change.is_some() && !(is_whole(&blocks[*ix]) && before.is_some_and(is_whole))
    };
    (0..blocks.len()).filter(begins).collect()
}

/// A block's texts, each with how it looks.
type Texts<'a> = Vec<(&'a str, &'a [Segment])>;

/// All that makes two blocks the same one: what it is, its language, its columns and its texts.
type Block<'a> = (Kind, Option<&'a str>, &'a [Side], Texts<'a>);

/// A word, and from where in it which look it has.
type Look<'a> = (&'a str, Vec<(usize, &'a Style)>);

/// Numbers for what's compared: the same one for the same.
#[derive(Default)]
struct Numbers<'a> {
    blocks: HashMap<Block<'a>, u32>,
    words: HashMap<String, u32>,
}

impl<'a> Numbers<'a> {
    fn pieces(&mut self, all: &'a [Said]) -> Vec<Piece> {
        all.iter().map(|said| self.piece(said)).collect()
    }

    fn piece(&mut self, said: &'a Said) -> Piece {
        let kind = match said.kind {
            // What comes before it in the list may have moved it on.
            Kind::Item {
                depth,
                mark: Mark::Number(_),
            } => Kind::Item {
                depth,
                mark: Mark::Number(0),
            },
            kind => kind,
        };
        let texts = said
            .texts
            .iter()
            .map(|w| (w.text.as_ref(), &w.segments[..]));
        let key = (
            kind,
            said.language.as_deref(),
            &said.columns[..],
            texts.collect(),
        );
        let next = self.blocks.len() as u32;
        Piece {
            is: *self.blocks.entry(key).or_insert(next),
            sort: match kind {
                Kind::Heading(_)
                | Kind::Item { .. }
                | Kind::Quote
                | Kind::Paragraph
                | Kind::AsWritten => 0,
                Kind::Code => 1,
                Kind::Line => 2,
                Kind::Picture(_) => 3,
                Kind::Table => 4 + said.columns.len() as u8,
            },
            words: match kind {
                // It's the same picture whatever is said of it.
                Kind::Picture(id) => vec![(self.word(&id.to_string()), 1)],
                _ => self.words(&said.texts),
            },
        }
    }

    fn word(&mut self, word: &str) -> u32 {
        if let Some(known) = self.words.get(word) {
            return *known;
        }
        let next = self.words.len() as u32;
        self.words.insert(word.to_owned(), next);
        next
    }

    fn words(&mut self, texts: &[Words]) -> Vec<(u32, u32)> {
        let mut all = Vec::new();
        for text in texts {
            let words = parts(&text.text).filter(|(_, sort)| *sort == Sort::Word);
            let words = words.map(|(range, _)| &text.text[range]);
            all.extend(words.map(|word| (self.word(word), word.chars().count() as u32)));
        }
        all.sort_unstable();
        all
    }
}

/// A block that came or went as a whole.
fn whole(said: Said, edit: Edit) -> Said {
    let is_new = edit == Edit::Added;
    let note = |new: &'static str, gone: &'static str| Some(if is_new { new } else { gone });
    let is_empty = said.texts.iter().all(|words| words.text.is_empty());
    let note = match said.kind {
        Kind::Picture(_) => note("This picture is new", "This picture was taken out"),
        Kind::Line => note("This line is new", "This line was taken out"),
        Kind::Table => note("This table is new", "This table was taken out"),
        _ if is_empty => note("New, with nothing in it", "Taken out, with nothing in it"),
        _ => None,
    };
    let texts = said.texts.into_iter();
    Said {
        texts: match said.kind {
            // What it shows is said, not read.
            Kind::Picture(_) => texts.collect(),
            _ => texts.map(|words| words.all(edit)).collect(),
        },
        // What's gone isn't in the Markdown of what's shown.
        source: if is_new { said.source } else { 0..0 },
        change: Some(Change {
            all: Some(edit),
            note: note.map(SharedString::from),
        }),
        ..said
    }
}

/// `new`, which was `old`.
fn changed(old: &Said, new: Said, work: &mut Work) -> Said {
    let mut notes: Vec<String> = Vec::new();
    notes.extend(was(old.kind, new.kind));
    if old.language != new.language {
        notes.push(match &old.language {
            Some(language) => format!("Was marked as {language}"),
            None => "Had no language".to_owned(),
        });
    }
    let first = |said: &Said| said.texts.first().cloned().unwrap_or_default();
    let texts = match new.kind {
        Kind::Table => rows(old, &new, work),
        Kind::Code => vec![lines(&first(old), &first(&new), work)],
        Kind::Picture(_) => {
            let shown = first(old).text;
            notes.push(match shown.is_empty() {
                true => "Had no description".to_owned(),
                false => format!("Was described as “{shown}”"),
            });
            new.texts.clone()
        }
        _ => vec![words(&first(old), &first(&new), work)],
    };
    if texts.iter().any(goes_elsewhere) {
        notes.push("A link goes somewhere else now".to_owned());
    }
    if notes.is_empty() && texts.iter().all(|words| words.edits.is_empty()) {
        notes.push("Looks different".to_owned());
    }
    Said {
        texts,
        change: Some(Change {
            all: None,
            note: (!notes.is_empty()).then(|| notes.join(". ").into()),
        }),
        ..new
    }
}

/// What a block was before, if that's not what it is now: "Was a heading".
fn was(old: Kind, new: Kind) -> Option<String> {
    let what = match (old, new) {
        (Kind::Heading(old), Kind::Heading(new)) if old != new => match old < new {
            true => "a larger heading",
            false => "a smaller heading",
        },
        (
            Kind::Item {
                depth: from,
                mark: old,
            },
            Kind::Item {
                depth: to,
                mark: new,
            },
        ) => match (old, new) {
            (Mark::Tick(false), Mark::Tick(true)) => "not done",
            (Mark::Tick(true), Mark::Tick(false)) => "done",
            _ if std::mem::discriminant(&old) != std::mem::discriminant(&new) => named(item(old)),
            _ if from < to => "further out",
            _ if from > to => "further in",
            _ => return None,
        },
        _ if std::mem::discriminant(&old) == std::mem::discriminant(&new) => return None,
        _ => named(old),
    };
    Some(format!("Was {what}"))
}

fn item(mark: Mark) -> Kind {
    Kind::Item { depth: 0, mark }
}

fn named(kind: Kind) -> &'static str {
    match kind {
        Kind::Heading(_) => "a heading",
        Kind::Item { mark, .. } => match mark {
            Mark::Point => "a point in a list",
            Mark::Number(_) => "a numbered point",
            Mark::Tick(_) => "a task",
        },
        Kind::Quote => "a quote",
        Kind::Code => "code",
        Kind::Table => "a table",
        Kind::Picture(_) => "a picture",
        Kind::Line => "a line",
        Kind::Paragraph | Kind::AsWritten => "plain text",
    }
}

/// Whether a link in `words` says what it did and has another address.
fn goes_elsewhere(words: &Words) -> bool {
    let links = links_in(&words.segments);
    let of = |range: &Range<usize>| {
        let mut links = links.iter();
        let link = links.find(|l| l.range.start < range.end && range.start < l.range.end)?;
        Some(&link.address)
    };
    words.edits.windows(2).any(|pair| {
        let [(old, Edit::Removed), (new, Edit::Added)] = pair else {
            return false;
        };
        let (from, to) = (of(old), of(new));
        words.text[old.clone()] == words.text[new.clone()]
            && from.is_some()
            && to.is_some()
            && from != to
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Word,
    /// Spaces and signs.
    Sign,
    Break,
}

/// The words of `text` and what's between them, all of it in order. Somebody's name is one word
/// with its `@`.
fn parts(text: &str) -> impl Iterator<Item = (Range<usize>, Sort)> {
    let mut names = mention_spans(text).map(|(range, _)| range).peekable();
    let mut until = 0usize;
    text.split_word_bound_indices()
        .filter_map(move |(at, part)| {
            // A name may end in the middle of what's one word otherwise: "ada's".
            let (at, part) = match until.checked_sub(at).filter(|n| *n > 0) {
                Some(n) if n >= part.len() => return None,
                Some(n) => (at + n, &part[n..]),
                None => (at, part),
            };
            if let Some(name) = names.next_if(|name| name.start == at) {
                until = name.end;
                return Some((name, Sort::Word));
            }
            let sort = match part {
                _ if part.contains(['\n', '\r']) => Sort::Break,
                _ if part.chars().any(char::is_alphanumeric) => Sort::Word,
                // Emoji and the like; not the signs a sentence has.
                _ if part.chars().any(|c| c > '\u{2fff}') => Sort::Word,
                _ => Sort::Sign,
            };
            Some((at..at + part.len(), sort))
        })
}

/// What a sentence ends with, in the languages that write one.
const ENDS: [char; 8] = ['.', '!', '?', '…', '。', '！', '？', '؟'];

/// A word with how it looks, or something between words.
struct Token {
    range: Range<usize>,
    sort: Sort,
    /// The same number means it says and looks the same.
    is: u32,
    letters: usize,
    /// A full stop, or what else a sentence ends with.
    ends_sentence: bool,
}

/// The tokens of both, with the same numbers.
fn tokens(old: &Words, new: &Words) -> (Vec<Token>, Vec<Token>) {
    let mut numbers: HashMap<Look, u32> = HashMap::new();
    let [old, new] = [old, new].map(|words| {
        let mut looks = words.segments.iter().peekable();
        let mut all = Vec::new();
        for (range, sort) in parts(&words.text) {
            while looks.next_if(|s| s.range.end <= range.start).is_some() {}
            let here = looks.clone().take_while(|s| s.range.start < range.end);
            let from = |s: &Segment| s.range.start.saturating_sub(range.start);
            let look = here.map(|s| (from(s), &s.style)).collect();
            let next = numbers.len() as u32;
            let is = *(numbers.entry((&words.text[range.clone()], look))).or_insert(next);
            let part = &words.text[range.clone()];
            all.push(Token {
                letters: part.chars().count(),
                ends_sentence: sort == Sort::Sign && part.contains(ENDS),
                range,
                sort,
                is,
            });
        }
        all
    });
    (old, new)
}

/// Some tokens of each: the same ones, or those of the one that became those of the other.
#[derive(Clone)]
struct Run {
    old: Range<usize>,
    new: Range<usize>,
    is_same: bool,
}

/// All of two rows as runs, a change after what's the same and the other way round.
fn runs(old: usize, new: usize, stays: &[(usize, usize)]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut at = (0, 0);
    for (a, b) in stays.iter().copied().chain([(old, new)]) {
        if at != (a, b) {
            runs.push(Run {
                old: at.0..a,
                new: at.1..b,
                is_same: false,
            });
        }
        if a == old {
            break;
        }
        match runs.last_mut() {
            Some(run) if run.is_same => (run.old.end, run.new.end) = (a + 1, b + 1),
            _ => runs.push(Run {
                old: a..a + 1,
                new: b..b + 1,
                is_same: true,
            }),
        }
        at = (a + 1, b + 1);
    }
    runs
}

/// The words of `old` and `new` as one text.
fn words(old: &Words, new: &Words, work: &mut Work) -> Words {
    let (a, b) = tokens(old, new);
    let is = |all: &[Token]| all.iter().map(|token| token.is).collect::<Vec<_>>();
    let stays = same(&is(&a), &is(&b), work);
    let mut out = Text::default();
    let mut runs = neat(readable(runs(a.len(), b.len(), &stays), &a, &b), &a, &b);
    if runs.iter().filter(|run| !run.is_same).count() > MOST_CHANGES {
        work.is_too_much();
        runs = vec![Run {
            old: 0..a.len(),
            new: 0..b.len(),
            is_same: false,
        }];
    }
    for run in runs {
        let bytes = |all: &[Token], run: Range<usize>| match all.get(run) {
            Some([first, .., last]) => first.range.start..last.range.end,
            Some([one]) => one.range.clone(),
            _ => 0..0,
        };
        let (gone, came) = (bytes(&a, run.old), bytes(&b, run.new));
        if run.is_same {
            out.add(new, came, None);
            continue;
        }
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let ends = old.text[gone.clone()].chars().next_back();
        let begins = new.text[came.clone()].chars().next();
        out.add_marked(old, gone, Edit::Removed);
        if !space(ends) && !space(begins) {
            // Or they'd read as one word.
            out.add_gone(" ", Style::default());
        }
        out.add_marked(new, came, Edit::Added);
    }
    out.done()
}

/// `runs` with each change where whoever wrote it would say it is: what both sides of it end with
/// isn't part of it, and a sentence that came begins after the full stop before it, not with that.
fn neat(runs: Vec<Run>, old: &[Token], new: &[Token]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    let mut runs = runs.into_iter().peekable();
    while let Some(mut run) = runs.next() {
        if run.is_same {
            out.push(run);
            continue;
        }
        let both = |old_at: usize, new_at: usize| old[old_at].is == new[new_at].is;
        let mut alike = 0;
        while run.old.len() > 1 && run.new.len() > 1 && both(run.old.end - 1, run.new.end - 1) {
            (run.old.end, run.new.end) = (run.old.end - 1, run.new.end - 1);
            alike += 1;
        }
        if alike > 0 {
            let rest = Run {
                old: run.old.end..run.old.end + alike,
                new: run.new.end..run.new.end + alike,
                is_same: true,
            };
            match runs.peek_mut() {
                Some(next) if next.is_same => {
                    (next.old.start, next.new.start) = (rest.old.start, rest.new.start);
                    out.push(run);
                }
                _ => out.extend([run, rest]),
            }
            continue;
        }
        let is_sign = |at: usize| new[at].sort == Sort::Sign;
        if let Some(next) = runs.peek_mut()
            && run.new.len() > 1
            && !run.old.is_empty()
            && is_sign(run.new.start)
            && both(next.old.start, run.new.start)
        {
            // The sign after it is the one before it, and it ends with another.
            let (sign, after) = (run.new.start, next.old.start);
            let went = Run {
                old: run.old,
                new: sign..sign,
                is_same: false,
            };
            let stays = Run {
                old: after..after + 1,
                new: sign..sign + 1,
                is_same: true,
            };
            let came = Run {
                old: after + 1..after + 1,
                new: sign + 1..run.new.end + 1,
                is_same: false,
            };
            (next.old.start, next.new.start) = (after + 1, next.new.start + 1);
            out.extend([went, stays, came]);
            if next.old.is_empty() {
                runs.next();
            }
            continue;
        }
        out.push(run);
    }
    out
}

/// `runs` without the crumbs: a word or two that happen to be in both, in the middle of what's
/// written anew, are part of that. Never more than [`CRUMB`], and never what ends a sentence.
fn readable(runs: Vec<Run>, old: &[Token], new: &[Token]) -> Vec<Run> {
    let letters = |all: &[Token]| {
        let words = all.iter().filter(|token| token.sort == Sort::Word);
        words.map(|token| token.letters).sum::<usize>()
    };
    let size = |run: &Run| letters(&old[run.old.clone()]).max(letters(&new[run.new.clone()]));
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    // How large the last change is by itself: what it was joined with doesn't count, or everything
    // after a few crumbs would be one.
    let mut last = 0;
    for mut run in runs {
        if run.is_same {
            out.push(run);
            continue;
        }
        let own = size(&run);
        if let [.., before, between] = &out[..] {
            let between = &new[between.new.clone()];
            let is_crumb = match letters(between) {
                0 => true,
                few => {
                    let ends = between.iter().any(|token| token.ends_sentence);
                    few <= CRUMB && few * 2 <= last.min(own) && !ends
                }
            };
            if is_crumb && !between.iter().any(|token| token.sort == Sort::Break) {
                run.old.start = before.old.start;
                run.new.start = before.new.start;
                out.truncate(out.len() - 2);
            }
        }
        last = own;
        out.push(run);
    }
    out
}

/// The code of `old` and `new` as one, line by line.
fn lines(old: &Words, new: &Words, work: &mut Work) -> Words {
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let [a, b] = [old, new].map(|words| {
        let mut at = 0;
        let mut all = Vec::new();
        // Code with nothing in it has no line, not an empty one.
        let lines = (!words.text.is_empty()).then(|| words.text.split('\n'));
        for line in lines.into_iter().flatten() {
            let next = numbers.len() as u32;
            let is = *numbers.entry(line).or_insert(next);
            all.push((at..at + line.len(), is));
            at += line.len() + 1;
        }
        all
    });
    let is = |all: &[(Range<usize>, u32)]| all.iter().map(|(_, is)| *is).collect::<Vec<_>>();
    let stays = same(&is(&a), &is(&b), work);
    let mut out = Text::default();
    let mut is_first = true;
    // Whether a line of the newer one is there already, which the next of them ends.
    let mut has_new = false;
    let mut add = |words: &Words, lines: &[(Range<usize>, u32)], edit: Option<Edit>| {
        for (line, _) in lines {
            let went = edit == Some(Edit::Removed);
            if !std::mem::take(&mut is_first) {
                match went || !has_new {
                    true => out.add_gone("\n", code_style()),
                    false => out.add_in("\n", code_style()),
                }
            }
            has_new |= !went;
            out.add(words, line.clone(), edit);
            if let Some(edit) = edit.filter(|_| line.is_empty()) {
                out.mark_empty_line(edit);
            }
        }
    };
    for run in runs(a.len(), b.len(), &stays) {
        if run.is_same {
            add(new, &b[run.new], None);
        } else {
            add(old, &a[run.old], Some(Edit::Removed));
            add(new, &b[run.new], Some(Edit::Added));
        }
    }
    out.done()
}

/// The cells of two tables with as many columns as one table's. The first row names the columns in
/// both.
fn rows(old: &Said, new: &Said, work: &mut Work) -> Vec<Words> {
    let wide = new.columns.len().max(1);
    let (a, b): (Vec<_>, Vec<_>) = (
        old.texts.chunks(wide).collect(),
        new.texts.chunks(wide).collect(),
    );
    let mut numbers = Numbers::default();
    let mut known: HashMap<Texts, u32> = HashMap::new();
    let [from, to] = [&a, &b].map(|rows| {
        let pieces = rows.iter().map(|row| {
            let texts = row.iter().map(|w| (w.text.as_ref(), &w.segments[..]));
            let next = known.len() as u32;
            Piece {
                is: *known.entry(texts.collect()).or_insert(next),
                sort: 0,
                words: numbers.words(row),
            }
        });
        pieces.collect::<Vec<_>>()
    });
    let names = (!a.is_empty() && !b.is_empty()).then_some(Fate::Changed(0, 0));
    let first = usize::from(names.is_some());
    let rest = line_up(&from[first..], &to[first..], work).into_iter();
    let rest = rest.map(|fate| match fate {
        Fate::Same(x, y) => Fate::Same(x + first, y + first),
        Fate::Changed(x, y) => Fate::Changed(x + first, y + first),
        Fate::Gone(x) => Fate::Gone(x + first),
        Fate::New(y) => Fate::New(y + first),
    });
    let all = |row: &[Words], edit: Edit| -> Vec<Words> {
        row.iter().map(|cell| cell.clone().all(edit)).collect()
    };
    let cells = names.into_iter().chain(rest).flat_map(|fate| match fate {
        Fate::Same(_, y) => b[y].to_vec(),
        Fate::Changed(x, y) => (a[x].iter().zip(b[y]))
            .map(|(old, new)| words(old, new, work))
            .collect(),
        Fate::Gone(x) => all(a[x], Edit::Removed),
        Fate::New(y) => all(b[y], Edit::Added),
    });
    cells.collect()
}

/// A text put together from pieces of others.
#[derive(Default)]
struct Text {
    text: String,
    segments: Vec<Segment>,
    edits: Vec<(Range<usize>, Edit)>,
    gone: Vec<Range<usize>>,
}

impl Text {
    /// That part of `words`, which looks as it does there.
    fn add(&mut self, words: &Words, range: Range<usize>, edit: Option<Edit>) {
        let from = self.text.len();
        let first = (words.segments).partition_point(|s| s.range.end <= range.start);
        for segment in &words.segments[first..] {
            if segment.range.start >= range.end {
                break;
            }
            let here = segment.range.start.max(range.start)..segment.range.end.min(range.end);
            self.add_in(&words.text[here], segment.style.clone());
        }
        let all = from..self.text.len();
        if let Some(edit) = edit.filter(|_| !all.is_empty()) {
            if edit == Edit::Removed {
                self.gone.push(all.clone());
            }
            self.edits.push((all, edit));
        }
    }

    fn mark_empty_line(&mut self, edit: Edit) {
        let at = self.text.len();
        self.edits.push((at..at, edit));
    }

    /// The same, marked but for the spaces around its words.
    fn add_marked(&mut self, words: &Words, range: Range<usize>, edit: Edit) {
        let text = &words.text[range.clone()];
        let inner = text.trim();
        if inner.is_empty() {
            return self.add(words, range, Some(edit));
        }
        let from = range.start + (text.len() - text.trim_start().len());
        let to = from + inner.len();
        let before = self.gone.len();
        let all = self.text.len();
        self.add(words, range.start..from, None);
        self.add(words, from..to, Some(edit));
        self.add(words, to..range.end, None);
        if edit == Edit::Removed {
            // The spaces went as well.
            self.gone.truncate(before);
            self.gone.push(all..self.text.len());
        }
    }

    /// Something between the words that isn't in the newer version.
    fn add_gone(&mut self, text: &str, style: Style) {
        let from = self.text.len();
        self.add_in(text, style);
        self.gone.push(from..self.text.len());
    }

    fn add_in(&mut self, text: &str, style: Style) {
        let from = self.text.len();
        self.text.push_str(text);
        match self.segments.last_mut() {
            Some(last) if last.style == style => last.range.end = self.text.len(),
            _ => self.segments.push(Segment {
                range: from..self.text.len(),
                style,
            }),
        }
    }

    fn done(self) -> Words {
        Words {
            text: self.text.into(),
            segments: self.segments,
            edits: self.edits,
            gone: self.gone,
        }
    }
}

#[cfg(test)]
mod tests;
