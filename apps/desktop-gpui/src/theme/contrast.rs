//! WCAG contrast: the ratio a pairing must reach (4.5:1 for text, 3:1 for marks without
//! words), the palettes' pairings held to it (in tests), and moving a colour that isn't
//! a token (someone's own colour) until it reads. A see-through colour is measured as
//! it's painted: over the surface it sits on.

use gpui::{Hsla, Rgba};

use super::Theme;
#[cfg(test)]
use super::Token;

/// How much contrast a pairing needs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Need {
    /// Words at body size: 4.5:1.
    Words,
    /// Marks without words (dots, rings, badges' shapes): 3:1.
    Mark,
}

impl Need {
    fn ratio(self) -> f32 {
        match self {
            Need::Words => 4.5,
            Need::Mark => 3.0,
        }
    }
}

/// Every surface that holds text.
#[cfg(test)]
const SURFACES: [Token; 4] = [Token::Bg, Token::Sidebar, Token::Panel, Token::Raised];

/// What lies see-through on any of them, under words of its own.
#[cfg(test)]
const LAID_OVER: [Token; 3] = [Token::Hover, Token::Selected, Token::Fill];

/// Every pairing the views draw: (foreground, background, need).
#[cfg(test)]
fn pairings() -> Vec<(Token, Token, Need)> {
    use Token::*;
    let mut pairs = Vec::new();
    for surface in SURFACES {
        for text in [Text, Soft, Muted] {
            pairs.push((text, surface, Need::Words));
        }
        pairs.push((FocusRing, surface, Need::Mark));
    }
    // The faintest hints repeat what's said elsewhere (a placeholder's hint, a
    // command's usage): held to the 3:1 of large or incidental text, on the composer.
    for surface in [Bg, Raised] {
        pairs.push((Faint, surface, Need::Mark));
    }
    for surface in SURFACES {
        for words in [AccentText, Danger, Success, Warning] {
            pairs.push((words, surface, Need::Words));
        }
    }
    for surface in [Bg, Sidebar, Panel] {
        for mark in [Accent, AccentStrong, Success, DangerStrong, Warning, Muted] {
            pairs.push((mark, surface, Need::Mark));
        }
    }
    for mark in [Series1, Series2, Series3, Soft] {
        pairs.push((mark, Bg, Need::Mark));
    }
    pairs.extend([
        // What a chart says at a step.
        (Bg, Text, Need::Words),
        (Text, Rail, Need::Words),
        (OnAct, Act, Need::Words),
        (Act, Bg, Need::Mark),
        (Act, Sidebar, Need::Mark),
        (Act, Panel, Need::Mark),
        (Text, AccentPill, Need::Words),
        (AccentText, AccentPill, Need::Words),
        // Who wrote the message you were brought to and when (`small_moves/found.rs`).
        (Muted, AccentPill, Need::Words),
        (Danger, AccentPill, Need::Words),
        // A poll's bars, under its options' words and counts.
        (Soft, AccentPill, Need::Words),
        // A dot in a list, on the row the keys are on.
        (AccentText, Selected, Need::Mark),
        (AccentText, Hover, Need::Words),
        (Danger, Hover, Need::Words),
        (Success, Hover, Need::Words),
        (Warning, Hover, Need::Words),
        (Text, Fill, Need::Words),
        // The icon of what you've cut off (`ui/look.rs`).
        (Danger, DangerPill, Need::Mark),
        // What came and went in a page, and what they're underlined and struck through with.
        (Text, AddedPill, Need::Words),
        (Soft, AddedPill, Need::Words),
        (AccentText, AddedPill, Need::Words),
        (Danger, RemovedPill, Need::Words),
        (Success, AddedPill, Need::Mark),
        // Code among words: on every row it's on, see `rich_text.rs`.
        (Text, Code, Need::Words),
        (Text, MentionMe, Need::Words),
        (Muted, MentionMe, Need::Words),
        (AccentText, MentionMe, Need::Words),
        (Text, Selection, Need::Words),
        (OnStrong, AccentStrong, Need::Words),
        (OnDanger, DangerStrong, Need::Words),
        (ToastText, Toast, Need::Words),
        (ToastMuted, Toast, Need::Words),
        (ToastAction, Toast, Need::Words),
    ]);
    pairs
}

/// `color` as painted over the opaque `under`.
pub(crate) fn over(color: Hsla, under: Hsla) -> Rgba {
    let (c, u) = (Rgba::from(color), Rgba::from(under));
    let mix = |a: f32, b: f32| a * c.a + b * (1.0 - c.a);
    Rgba {
        r: mix(c.r, u.r),
        g: mix(c.g, u.g),
        b: mix(c.b, u.b),
        a: 1.0,
    }
}

/// WCAG relative luminance of an opaque sRGB colour.
fn luminance(c: Rgba) -> f32 {
    let linear = |v: f32| {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// WCAG contrast ratio of two opaque colours, 1 to 21.
pub(crate) fn ratio(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The contrast of `fg` on `bg` in `theme`, see-through ones laid over the page.
#[cfg(test)]
fn contrast(theme: &Theme, fg: Token, bg: Token) -> f32 {
    let c = theme.colors;
    let page = c.bg;
    let bg = over(c.get(bg), page);
    let fg = over(c.get(fg), bg.into());
    ratio(fg, bg)
}

/// `color` with its lightness moved away from the page until it reaches `need` on every
/// one of `surfaces` in `theme`. Hue and saturation stay, so it's still recognisably the
/// colour: someone's own colour on their name, readable in both themes.
pub(crate) fn legible_on(theme: &Theme, color: Hsla, surfaces: &[Hsla], need: Need) -> Hsla {
    let page = theme.colors.bg;
    let surfaces: Vec<Rgba> = surfaces.iter().map(|s| over(*s, page)).collect();
    let reads = |c: Hsla| {
        surfaces
            .iter()
            .all(|s| ratio(over(c, (*s).into()), *s) >= need.ratio())
    };
    // Lighter on a dark page, darker on a light one, a step at a time.
    let toward = if luminance(page.into()) < 0.2 {
        1.0
    } else {
        0.0
    };
    (0..=100)
        .map(|step| Hsla {
            l: color.l + (toward - color.l) * step as f32 / 100.0,
            ..color
        })
        .find(|c| reads(*c))
        .unwrap_or(Hsla { l: toward, ..color })
}

/// `fill` with its lightness lowered until `words` reach `need` on it: a colour under
/// white letters. Hue and saturation stay.
pub(crate) fn darkened_under(words: Hsla, fill: Hsla, need: Need) -> Hsla {
    let reads = |c: &Hsla| ratio(words.into(), (*c).into()) >= need.ratio();
    (0..=100)
        .map(|step| Hsla {
            l: fill.l * (1.0 - step as f32 / 100.0),
            ..fill
        })
        .find(reads)
        .unwrap_or(Hsla { l: 0.0, ..fill })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ratio_matches_wcag() {
        let white = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let black = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        assert!((ratio(white, black) - 21.0).abs() < 0.01);
        assert!((ratio(white, white) - 1.0).abs() < 0.01);
        // #767676 is the classic lightest grey that passes 4.5:1 on white.
        let grey = gpui::rgb(0x767676);
        assert!((ratio(grey, white) - 4.54).abs() < 0.01);
    }

    #[test]
    fn a_see_through_colour_is_measured_over_what_it_sits_on() {
        let half_black: Hsla = gpui::rgba(0x00000080).into();
        let white: Hsla = gpui::rgb(0xffffff).into();
        let mixed = over(half_black, white);
        assert!((mixed.r - 0.498).abs() < 0.01 && mixed.a == 1.0);
    }

    #[test]
    fn every_pairing_meets_wcag_aa_in_both_themes() {
        let mut failures = Vec::new();
        for dark in [false, true] {
            let theme = Theme::load(dark);
            for (fg, bg, need) in pairings() {
                let got = contrast(&theme, fg, bg);
                if got < need.ratio() {
                    let theme = if dark { "dark" } else { "light" };
                    failures.push(format!(
                        "{theme}: {fg:?} on {bg:?} is {got:.2}, needs {need:?}"
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// The contrast of the opaque `fg` on `bg` in `theme`, laid over the page as drawn.
    fn on(theme: &Theme, fg: Hsla, bg: Token) -> f32 {
        let bg = over(theme.colors.get(bg), theme.colors.bg);
        ratio(over(fg, bg.into()), bg)
    }

    #[test]
    fn words_read_on_what_lies_see_through_on_every_surface_in_both_themes() {
        let mut failures = Vec::new();
        for dark in [false, true] {
            let c = Theme::load(dark).colors;
            for surface in SURFACES {
                for laid in LAID_OVER {
                    let under = over(c.get(laid), c.get(surface));
                    for words in [Token::Text, Token::Soft, Token::Muted, Token::Danger] {
                        let got = ratio(c.get(words).into(), under);
                        if got < Need::Words.ratio() {
                            failures.push(format!(
                                "dark {dark}: {words:?} on {laid:?} on {surface:?} is {got:.2}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_faint_colour_is_moved_until_it_reads_on_every_surface_in_both_themes() {
        let surfaces = [Token::Bg, Token::Hover, Token::Panel];
        // A pale yellow on light, a deep blue on dark: neither reads as it is.
        for (dark, color) in [
            (false, gpui::hsla(0.15, 0.9, 0.6, 1.0)),
            (true, gpui::hsla(0.62, 0.8, 0.3, 1.0)),
        ] {
            let theme = Theme::load(dark);
            assert!(
                on(&theme, color, Token::Bg) < 4.5,
                "the test needs a faint colour"
            );
            let painted = surfaces.map(|s| theme.colors.get(s));
            let moved = legible_on(&theme, color, &painted, Need::Words);
            for surface in surfaces {
                let got = on(&theme, moved, surface);
                assert!(got >= 4.5, "dark {dark}: {surface:?} is {got:.2}");
            }
            assert_eq!(
                (moved.h, moved.s),
                (color.h, color.s),
                "still the same colour"
            );
            match dark {
                true => assert!(moved.l > color.l, "lighter on dark"),
                false => assert!(moved.l < color.l, "darker on light"),
            }
        }
    }

    #[test]
    fn a_colour_under_white_words_gets_only_as_dark_as_they_need() {
        let white = gpui::white();
        let bright = gpui::hsla(0.45, 0.5, 0.45, 1.0);
        assert!(
            ratio(white.into(), bright.into()) < 4.5,
            "too bright as it is"
        );
        let under = darkened_under(white, bright, Need::Words);
        let got = ratio(white.into(), under.into());
        assert!((4.5..4.8).contains(&got), "{got:.2}");
        assert_eq!((under.h, under.s), (bright.h, bright.s));

        let dark = gpui::hsla(0.7, 0.5, 0.3, 1.0);
        assert_eq!(
            darkened_under(white, dark, Need::Words),
            dark,
            "left as it is"
        );
    }

    #[test]
    fn a_colour_that_already_reads_is_left_as_it_is() {
        let theme = Theme::load(false);
        let ink = gpui::hsla(0.6, 0.5, 0.2, 1.0);
        assert_eq!(
            legible_on(&theme, ink, &[theme.colors.bg], Need::Words),
            ink
        );
    }

    #[test]
    fn every_token_is_held_to_some_pairing() {
        let paired: Vec<Token> = pairings()
            .into_iter()
            .flat_map(|(fg, bg, _)| [fg, bg])
            .collect();
        // Hairlines, the scrim and the focus glow are decoration; the toast's hint frame
        // too.
        let decorative = [
            Token::Line,
            Token::Edge,
            Token::EdgeFocus,
            Token::Lift,
            Token::Scrim,
            Token::ToastLine,
            Token::FocusGlow,
        ];
        for token in Token::ALL {
            assert!(
                paired.contains(token) || decorative.contains(token),
                "{token:?} is never checked"
            );
        }
    }
}
