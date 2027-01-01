//! How formatted text looks (#165 step d): the text runs for the runs of
//! `client_core::format`, shared by the composer (markers shown, dimmed) and message
//! bodies (markers already taken out). Bold and italic are the font's; code is the
//! platform's monospace on a quiet fill (a code block's, on its box); a link is the
//! accent, underlined. The fill isn't in the runs, for GPUI draws a line without its runs'
//! backgrounds: whoever draws the text draws it first, behind [`code_ranges`].

use std::ops::Range;

use gpui::{
    Font, FontStyle, FontWeight, Hsla, SharedString, StrikethroughStyle, TextRun, UnderlineStyle,
    px,
};
use yapp_client_core::format::Segment;

use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, over};

/// The monospace family code is set in; GPUI falls back to its own stack where it's
/// missing.
#[cfg(target_os = "macos")]
pub(crate) const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub(crate) const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) const MONO: &str = "DejaVu Sans Mono";

/// The colours formatted text is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RichColors {
    pub text: Hsla,
    /// Markup while writing: `**`, `` ` ``, a link's address.
    pub marker: Hsla,
    pub link: Hsla,
    /// Code among words: readable on its fill, on a lit row too.
    pub code: Hsla,
    /// Behind code among words.
    pub code_fill: Hsla,
    /// Behind a code block, while it's written.
    pub block_fill: Hsla,
}

impl RichColors {
    /// `t`'s colours, with text in `text`.
    pub fn of(t: &Theme, text: Hsla) -> RichColors {
        let c = t.colors;
        let rows = [c.bg, c.hover, over(c.mention_me, c.bg).into()];
        let fills = rows.map(|row| over(c.code, row).into());
        RichColors {
            text,
            marker: c.muted,
            link: c.accent_text,
            code: legible_on(t, text, &fills, Need::Words),
            code_fill: c.code,
            block_fill: c.hover,
        }
    }
}

/// One text run per segment, in `font` made bold, italic or monospace as it says.
pub fn styled_runs(segments: &[Segment], font: &Font, colors: &RichColors) -> Vec<TextRun> {
    segments
        .iter()
        .filter(|s| !s.range.is_empty())
        .map(|s| {
            let style = &s.style;
            let mut font = font.clone();
            if style.bold {
                font.weight = FontWeight::BOLD;
            }
            if style.italic {
                font.style = FontStyle::Italic;
            }
            if style.code {
                font.family = SharedString::new_static(MONO);
            }
            let among_words = style.code && !style.block;
            let color = match () {
                _ if style.marker => colors.marker,
                _ if style.link.is_some() => colors.link,
                _ if among_words => colors.code,
                _ => colors.text,
            };
            TextRun {
                len: s.range.len(),
                font,
                color,
                background_color: None,
                underline: style.link.is_some().then(|| underline(colors.link)),
                strikethrough: (style.strike && !style.marker).then(|| StrikethroughStyle {
                    thickness: px(1.0),
                    color: Some(color),
                }),
            }
        })
        .collect()
}

/// Where there's code among the words of `segments`, in order, its markers with it: what has a
/// fill. A block's code sits on the block's box instead.
pub fn code_ranges(segments: &[Segment]) -> Vec<Range<usize>> {
    let code = segments.iter().filter(|s| s.style.code && !s.style.block);
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for range in code.map(|s| &s.range).filter(|range| !range.is_empty()) {
        match ranges.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => ranges.push(range.clone()),
        }
    }
    ranges
}

/// `runs` with each of `spans` (byte ranges, in order) in its own colour: mentions.
pub fn recolor(runs: Vec<TextRun>, spans: &[(Range<usize>, Hsla)]) -> Vec<TextRun> {
    restyle(runs, spans, |run, color| run.color = *color)
}

/// `runs` with `range` underlined in its own colour: what an IME is composing.
pub fn underlined(runs: Vec<TextRun>, range: Option<&Range<usize>>) -> Vec<TextRun> {
    match range {
        Some(range) => restyle(runs, &[(range.clone(), ())], |run, ()| {
            run.underline = Some(underline(run.color))
        }),
        None => runs,
    }
}

/// Whether words came or went, where two versions of a text are shown as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Added,
    Removed,
}

/// `runs` with each of `edits` (byte ranges, in order) as it's written on paper: underlined if it
/// came, struck through if it went, so that it reads without its colour.
pub fn edited(runs: Vec<TextRun>, edits: &[(Range<usize>, Edit)], t: &Theme) -> Vec<TextRun> {
    let c = t.colors;
    restyle(runs, edits, |run, edit| match edit {
        Edit::Added => {
            run.underline = Some(UnderlineStyle {
                thickness: px(1.5),
                ..underline(c.success)
            })
        }
        Edit::Removed => {
            run.color = c.danger;
            run.underline = None;
            run.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            });
        }
    })
}

fn underline(color: Hsla) -> UnderlineStyle {
    UnderlineStyle {
        color: Some(color),
        thickness: px(1.0),
        wavy: false,
    }
}

/// `runs`, cut where each of `spans` (byte ranges, in order) starts and ends, with `change` made to
/// the runs inside. Both are gone through once, side by side: a long text may have thousands.
fn restyle<T>(
    runs: Vec<TextRun>,
    spans: &[(Range<usize>, T)],
    change: impl Fn(&mut TextRun, &T),
) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2 * spans.len());
    let mut spans = spans.iter().peekable();
    let mut at = 0;
    for run in runs {
        let end = at + run.len;
        while at < end {
            steps::take(1);
            while spans.next_if(|(span, _)| span.end <= at).is_some() {}
            let (to, inside) = match spans.peek() {
                Some((span, how)) if span.start <= at => (span.end.min(end), Some(how)),
                Some((span, _)) => (span.start.min(end), None),
                None => (end, None),
            };
            let mut piece = TextRun {
                len: to - at,
                ..run.clone()
            };
            if let Some(how) = inside {
                change(&mut piece, how);
            }
            out.push(piece);
            at = to;
        }
    }
    out
}

/// How much was gone through to draw a text or the pages of Docs, for tests: a clock says something else on every
/// machine.
pub(crate) mod steps {
    #[cfg(test)]
    thread_local! {
        static TAKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(test)]
    pub(crate) fn take(more: usize) {
        TAKEN.set(TAKEN.get() + more);
    }

    #[cfg(not(test))]
    pub(crate) fn take(_: usize) {}

    /// Those that `work` takes.
    #[cfg(test)]
    pub(crate) fn of(work: impl FnOnce()) -> usize {
        let before = TAKEN.get();
        work();
        TAKEN.get() - before
    }
}

#[cfg(test)]
mod tests {
    use gpui::{font, hsla};
    use yapp_client_core::format::{rendered, segments};

    use super::*;

    fn colors() -> RichColors {
        RichColors {
            text: hsla(0., 0., 0.1, 1.),
            marker: hsla(0., 0., 0.5, 1.),
            link: hsla(0.6, 0.8, 0.5, 1.),
            code: hsla(0., 0., 0.2, 1.),
            code_fill: hsla(0., 0., 0.9, 1.),
            block_fill: hsla(0., 0., 0.8, 1.),
        }
    }

    fn lens(runs: &[TextRun]) -> Vec<usize> {
        runs.iter().map(|r| r.len).collect()
    }

    #[test]
    fn what_came_and_went_is_marked_across_runs_and_the_rest_left_alone() {
        let (c, t) = (colors(), Theme::load(false));
        let runs = styled_runs(&segments("a **bold** end"), &font("X"), &c);
        let before = runs.clone();
        // "a **bo", nothing at 7, "ld** en".
        let edits = [
            (1..6, Edit::Removed),
            (7..7, Edit::Added),
            (7..13, Edit::Added),
        ];
        let after = edited(runs, &edits, &t);
        assert_eq!(lens(&after).iter().sum::<usize>(), 14);
        let at = |runs: &[TextRun], byte: usize| {
            let mut end = 0;
            let mut runs = runs.iter();
            let run = runs.find(|run| {
                end += run.len;
                byte < end
            });
            run.cloned().unwrap()
        };
        for byte in 0..14 {
            let (was, is) = (at(&before, byte), at(&after, byte));
            assert_eq!(was.font, is.font);
            let (gone, came) = ((1..6).contains(&byte), (7..13).contains(&byte));
            assert_eq!(is.strikethrough.is_some(), gone, "{byte}");
            assert_eq!(is.underline.is_some(), came, "{byte}");
            assert_eq!(is.color == was.color, !gone, "{byte}");
        }
    }

    #[test]
    fn many_marks_in_a_long_text_take_no_more_than_a_few_steps_each() {
        let t = Theme::load(false);
        let runs: Vec<TextRun> = (0..5_000)
            .map(|_| styled_runs(&segments("0123456789"), &font("X"), &colors()).remove(0))
            .collect();
        let edits: Vec<_> = (0..5_000)
            .map(|n| (n * 10 + 2..n * 10 + 6, Edit::Added))
            .collect();
        let mut pieces = 0;
        let steps = steps::of(|| pieces = edited(runs, &edits, &t).len());
        assert_eq!((pieces, steps), (15_000, 15_000));
    }

    #[test]
    fn writing_shows_the_markers_dimmed_and_the_words_styled() {
        let c = colors();
        let runs = styled_runs(&segments("a **b** `c`"), &font("X"), &c);
        assert_eq!(lens(&runs), [2, 2, 1, 2, 1, 1, 1, 1]);
        let marker = &runs[1];
        assert_eq!(marker.color, c.marker);
        assert_eq!(marker.font.weight, FontWeight::BOLD);
        let bold = &runs[2];
        assert_eq!((bold.color, bold.font.weight), (c.text, FontWeight::BOLD));
        let code = &runs[6];
        assert_eq!(code.font.family.as_ref(), MONO);
        assert_eq!(code.color, c.code);
        assert_eq!(
            code_ranges(&segments("a **b** `c`")).first(),
            Some(&(8..11))
        );
        assert_eq!(runs[0].font.family.as_ref(), "X");
    }

    #[test]
    fn a_code_blocks_code_is_monospace_on_its_box_not_a_fill_of_its_own() {
        let c = colors();
        let shown = rendered("```\nlet x;\n```");
        let runs = styled_runs(&shown.segments, &font("X"), &c);
        assert_eq!(lens(&runs), ["let x;".len()]);
        assert_eq!(runs[0].font.family.as_ref(), MONO);
        assert_eq!(runs[0].color, c.text);
        assert!(code_ranges(&shown.segments).is_empty());
    }

    #[test]
    fn code_has_one_fill_with_its_markers_and_whatever_it_is_in() {
        let text = "**run `ls -l`** or `go`";
        assert_eq!(code_ranges(&segments(text)), [6..13, 19..23]);
        let shown = rendered(text);
        assert_eq!(shown.text, "run ls -l or go");
        assert_eq!(code_ranges(&shown.segments), [4..9, 13..15]);
    }

    /// The fill can be seen on every row a message has, and what's on it read there.
    #[test]
    fn code_shows_and_reads_on_any_row_in_both_themes() {
        use crate::theme::contrast::ratio;
        for dark in [false, true] {
            let t = Theme::load(dark);
            let c = t.colors;
            for text in [c.text, c.muted, c.danger] {
                let rich = RichColors::of(&t, text);
                for row in [c.bg, c.hover, c.mention_me] {
                    let row = over(row, c.bg);
                    let fill = over(rich.code_fill, row.into());
                    assert!(ratio(fill, row) > 1.09, "dark {dark}: {row:?}");
                    let got = ratio(rich.code.into(), fill);
                    assert!(got >= 4.5, "dark {dark}: {got:.2} on {row:?}");
                }
            }
        }
    }

    #[test]
    fn a_message_shows_its_link_underlined_in_the_accent() {
        let c = colors();
        let shown = rendered("go [here](https://x.example) *now*");
        let runs = styled_runs(&shown.segments, &font("X"), &c);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), shown.text.len());
        let link = &runs[1];
        assert_eq!(link.len, "here".len());
        assert_eq!(link.color, c.link);
        assert!(link.underline.is_some());
        assert_eq!(runs.last().unwrap().font.style, FontStyle::Italic);
    }

    #[test]
    fn mentions_and_composition_cut_the_runs_they_cover() {
        let c = colors();
        let runs = styled_runs(&segments("hi **@ann** ok"), &font("X"), &c);
        let pill = hsla(0.3, 1., 0.5, 1.);
        let runs = recolor(runs, &[(5..9, pill)]);
        assert_eq!(lens(&runs), [3, 2, 4, 2, 3]);
        assert_eq!(runs[2].color, pill);
        assert_eq!(
            runs[2].font.weight,
            FontWeight::BOLD,
            "a bold mention stays bold"
        );
        let runs = underlined(runs, Some(&(1..4)));
        assert_eq!(lens(&runs), [1, 2, 1, 1, 4, 2, 3]);
        assert!(runs[1].underline.is_some() && runs[2].underline.is_some());
        assert!(runs[0].underline.is_none() && runs[3].underline.is_none());
    }
}
