//! Mentions drawn as pills in a message (#141): `@name`, `@here` and `@channel` on a
//! tint of the accent, solid when it's you. Which spans are mentions is
//! `yapp_domain::mention_spans`; this says how each one looks.

use std::ops::Range;

use gpui::{
    AnyElement, Bounds, Hsla, IntoElement as _, ParentElement as _, Pixels, Styled as _, div,
    point, px,
};

use crate::flags;
use crate::theme::Theme;

/// The names that mention everyone reading the channel.
const EVERYONE: [&str; 2] = ["here", "channel"];

/// Who a mention names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    /// You.
    You,
    /// Someone else.
    Someone,
    /// Everyone here (`@here`, `@channel`).
    Everyone,
}

/// One mention in a text: its byte range, `@` included, and who it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pill {
    pub range: Range<usize>,
    pub named: Named,
}

/// The mentions in `text`, read by `me` (a username).
pub fn pills(text: &str, me: &str) -> Vec<Pill> {
    yapp_domain::mention_spans(text)
        .map(|(range, name)| {
            let named = if name.eq_ignore_ascii_case(me) {
                Named::You
            } else if EVERYONE.iter().any(|e| name.eq_ignore_ascii_case(e)) {
                Named::Everyone
            } else {
                Named::Someone
            };
            Pill { range, named }
        })
        .collect()
}

/// How a pill looks: its fill and its text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PillColors {
    pub fill: Hsla,
    pub text: Hsla,
}

impl PillColors {
    /// A faint tint of the accent for others and everyone; the strong accent, solid,
    /// for you.
    pub fn of(named: Named, t: &Theme) -> PillColors {
        let c = t.colors;
        match named {
            Named::You => PillColors {
                fill: c.accent_strong,
                text: c.on_strong,
            },
            Named::Someone | Named::Everyone => PillColors {
                fill: c.accent_pill,
                text: c.accent_text,
            },
        }
    }
}

/// How far a pill reaches past its text on each side, and stays inside its row above
/// and below.
const PAD_X: f32 = 2.0;
const INSET_Y: f32 = 2.0;

/// The pill drawn behind a mention's text on one row, from that row's bounds.
pub fn pill_bounds(row: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(
        row.origin + point(px(-PAD_X), px(INSET_Y)),
        row.bottom_right() + point(px(PAD_X), px(-INSET_Y)),
    )
}

/// How round a pill's corners are.
pub const RADIUS: f32 = crate::theme::RADIUS.xs;

/// A short piece of text (a word, where a message is laid out word by word) as an
/// element, its mentions as pills.
pub fn word(text: &str, me: &str, t: &Theme) -> AnyElement {
    let pills = pills(text, me);
    let plain = |s: &str| flags::word(s).into_any_element();
    if pills.is_empty() {
        return plain(text);
    }
    let mut parts = Vec::with_capacity(pills.len() * 2 + 1);
    let mut at = 0;
    for pill in pills {
        if pill.range.start > at {
            parts.push(plain(&text[at..pill.range.start]));
        }
        let colors = PillColors::of(pill.named, t);
        parts.push(
            div()
                .px(px(PAD_X))
                .mx(px(-PAD_X))
                .rounded(px(RADIUS))
                .bg(colors.fill)
                .text_color(colors.text)
                .child(text[pill.range.clone()].to_owned())
                .into_any_element(),
        );
        at = pill.range.end;
    }
    if at < text.len() {
        parts.push(plain(&text[at..]));
    }
    div().flex().children(parts).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_of_you_others_and_everyone_are_told_apart() {
        let text = "@Alice and @bob, ask @here or @channel. mail me@example.org";
        let found: Vec<_> = pills(text, "alice")
            .into_iter()
            .map(|p| (&text[p.range], p.named))
            .collect();
        assert_eq!(
            found,
            [
                ("@Alice", Named::You),
                ("@bob", Named::Someone),
                ("@here", Named::Everyone),
                ("@channel", Named::Everyone),
            ]
        );
    }

    #[test]
    fn a_text_without_mentions_has_no_pills() {
        assert!(pills("no one @ all", "alice").is_empty());
        assert!(pills("", "alice").is_empty());
    }

    #[test]
    fn a_pill_reaches_past_its_text_and_stays_inside_its_row() {
        let row = Bounds::from_corners(point(px(10.), px(0.)), point(px(50.), px(20.)));
        let pill = pill_bounds(row);
        assert!(pill.left() < row.left() && pill.right() > row.right());
        assert!(pill.top() > row.top() && pill.bottom() < row.bottom());
    }

    #[test]
    fn your_pill_is_stronger_than_others() {
        for dark in [false, true] {
            let t = Theme::load(dark);
            let you = PillColors::of(Named::You, &t);
            let someone = PillColors::of(Named::Someone, &t);
            assert!(you.fill.a > someone.fill.a, "solid against a tint");
            assert_eq!(someone, PillColors::of(Named::Everyone, &t));
            assert!(
                (you.fill.h - t.colors.accent.h).abs() < 0.01,
                "the accent's own hue"
            );
        }
    }
}
