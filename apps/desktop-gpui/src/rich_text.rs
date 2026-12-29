//! How formatted text looks (#165 step d): the text runs for the runs of
//! `client_core::format`, shared by the composer (markers shown, dimmed) and message
//! bodies (markers already taken out). Bold and italic are the font's; code is the
//! platform's monospace on a quiet fill (a code block's, on its box); a link is the
//! accent, underlined.

use std::ops::Range;

use gpui::{
    Font, FontStyle, FontWeight, Hsla, SharedString, StrikethroughStyle, TextRun, UnderlineStyle,
    px,
};
use yapp_client_core::format::Segment;

use crate::theme::Theme;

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
    /// Behind code.
    pub code_fill: Hsla,
}

impl RichColors {
    /// `t`'s colours, with text in `text`.
    pub fn of(t: &Theme, text: Hsla) -> RichColors {
        RichColors {
            text,
            marker: t.colors.muted,
            link: t.colors.accent_text,
            code_fill: t.colors.hover,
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
            let color = match () {
                _ if style.marker => colors.marker,
                _ if style.link.is_some() => colors.link,
                _ => colors.text,
            };
            TextRun {
                len: s.range.len(),
                font,
                color,
                // A block's code sits on the block's box instead.
                background_color: (style.code && !style.block).then_some(colors.code_fill),
                underline: style.link.is_some().then(|| underline(colors.link)),
                strikethrough: (style.strike && !style.marker).then(|| StrikethroughStyle {
                    thickness: px(1.0),
                    color: Some(color),
                }),
            }
        })
        .collect()
}

/// `runs` with each of `spans` (byte ranges, in order) in its own colour: mentions.
pub fn recolor(runs: Vec<TextRun>, spans: &[(Range<usize>, Hsla)]) -> Vec<TextRun> {
    spans.iter().fold(runs, |runs, (range, color)| {
        restyle(runs, range, |run| run.color = *color)
    })
}

/// `runs` with `range` underlined in its own colour: what an IME is composing.
pub fn underlined(runs: Vec<TextRun>, range: Option<&Range<usize>>) -> Vec<TextRun> {
    match range {
        Some(range) => restyle(runs, range, |run| {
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
    edits.iter().fold(runs, |runs, (range, edit)| {
        restyle(runs, range, |run| match edit {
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
    })
}

fn underline(color: Hsla) -> UnderlineStyle {
    UnderlineStyle {
        color: Some(color),
        thickness: px(1.0),
        wavy: false,
    }
}

/// `runs`, cut where `range` starts and ends, with `change` made to the runs inside.
fn restyle(
    runs: Vec<TextRun>,
    range: &Range<usize>,
    change: impl Fn(&mut TextRun),
) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut at = 0;
    for run in runs {
        let (start, end) = (at, at + run.len);
        at = end;
        let cut_from = range.start.clamp(start, end);
        let cut_to = range.end.clamp(start, end);
        for (from, to, inside) in [
            (start, cut_from, false),
            (cut_from, cut_to, true),
            (cut_to, end, false),
        ] {
            if from < to {
                let mut piece = TextRun {
                    len: to - from,
                    ..run.clone()
                };
                if inside {
                    change(&mut piece);
                }
                out.push(piece);
            }
        }
    }
    out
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
            code_fill: hsla(0., 0., 0.9, 1.),
        }
    }

    fn lens(runs: &[TextRun]) -> Vec<usize> {
        runs.iter().map(|r| r.len).collect()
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
        assert_eq!(code.background_color, Some(c.code_fill));
        assert_eq!(runs[0].font.family.as_ref(), "X");
    }

    #[test]
    fn a_code_blocks_code_is_monospace_on_its_box_not_a_fill_of_its_own() {
        let c = colors();
        let shown = rendered("```\nlet x;\n```");
        let runs = styled_runs(&shown.segments, &font("X"), &c);
        assert_eq!(lens(&runs), ["let x;".len()]);
        assert_eq!(runs[0].font.family.as_ref(), MONO);
        assert_eq!(runs[0].background_color, None);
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
