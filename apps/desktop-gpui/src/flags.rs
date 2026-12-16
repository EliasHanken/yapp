//! Country flags on Windows. Windows' emoji font, Segoe UI Emoji, has no country flags
//! on purpose, so a flag (two regional-indicator letters, such as 🇳🇴) shows as its
//! letters ("NO"). There we bundle Mozilla's Twemoji font (`assets/fonts/`) and lay out
//! flag sequences in it; everything else keeps the system's fonts.
//!
//! Why runs and not a fallback font: GPUI's DirectWrite backend builds a font's
//! fallbacks from the *system* font collection only (`generate_font_fallbacks` in
//! gpui_platform_windows 0.3), so a font added with `add_fonts` can't be a fallback.
//! A text run in a font family is looked up in the added fonts first, so it can be.
//! DirectWrite then shapes the pair into one flag (the font's `ccmp` ligatures) and GPUI
//! draws it in colour, because the font is COLR version 0, the colour format GPUI
//! renders on Windows.
//!
//! macOS (Apple Color Emoji) and Linux (Noto Color Emoji, through cosmic-text's emoji
//! fallback) have flags, so there nothing changes and nothing is bundled.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

use gpui::{
    App, Div, Font, ParentElement as _, SharedString, Styled, TextRun, div,
    prelude::FluentBuilder as _,
};

/// The bundled font's family name, from its `name` table.
const FAMILY: &str = "Twemoji Mozilla";

/// The bundled font where the system's emoji font has no flags: the flags of Twemoji
/// Mozilla 0.7.0, cut out with fontTools; source, checksums, the exact command and the
/// licence in `assets/fonts/README.md`.
#[cfg(target_os = "windows")]
const BUNDLED: Option<&[u8]> = Some(include_bytes!("../assets/fonts/TwemojiFlags.ttf"));
#[cfg(not(target_os = "windows"))]
const BUNDLED: Option<&[u8]> = None;

/// Set once the bundled font is registered; never set where none is bundled.
static FLAG_FONT: OnceLock<Font> = OnceLock::new();

/// Registers the bundled flags font with GPUI's text system, where there is one. If that
/// fails, flags show as their letters, as before.
pub fn register(cx: &App) {
    let Some(bytes) = BUNDLED else {
        return;
    };
    match cx.text_system().add_fonts(vec![Cow::Borrowed(bytes)]) {
        Ok(()) => {
            let _ = FLAG_FONT.set(gpui::font(FAMILY));
        }
        Err(e) => log::warn!("loading the flags font: {e}"),
    }
}

/// The font flags are laid out in, if this platform needs ours and it loaded.
pub fn flag_font() -> Option<&'static Font> {
    FLAG_FONT.get()
}

/// Byte ranges of the flags in `text`: pairs of regional-indicator letters (🇳🇴) and
/// tag sequences on a black flag (England, Scotland, Wales).
pub fn flag_ranges(text: &str) -> Vec<Range<usize>> {
    let mut flags = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        match flag_at(&text[at..]) {
            Some(len) => {
                flags.push(at..at + len);
                at += len;
            }
            None => at += c.len_utf8(),
        }
    }
    flags
}

const BLACK_FLAG: char = '\u{1F3F4}';
const CANCEL_TAG: char = '\u{E007F}';

fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

fn is_tag(c: char) -> bool {
    ('\u{E0020}'..='\u{E007E}').contains(&c)
}

/// The length in bytes of the flag `rest` starts with, if it starts with one. Regional
/// indicators pair up from the left, as Unicode's text segmentation pairs them.
fn flag_at(rest: &str) -> Option<usize> {
    let mut chars = rest.chars();
    let first = chars.next()?;
    if is_regional_indicator(first) {
        let second = chars.next().filter(|&c| is_regional_indicator(c))?;
        return Some(first.len_utf8() + second.len_utf8());
    }
    if first != BLACK_FLAG {
        return None;
    }
    let mut len = first.len_utf8();
    for c in chars {
        if is_tag(c) {
            len += c.len_utf8();
        } else {
            let has_tags = len > first.len_utf8();
            return (c == CANCEL_TAG && has_tags).then_some(len + c.len_utf8());
        }
    }
    None
}

/// `runs` over `text` with its flags in `flag_font`, everything else as it was; `None`
/// when `text` has no flags (use `runs` as they are).
pub fn with_flag_font(text: &str, runs: &[TextRun], flag_font: &Font) -> Option<Vec<TextRun>> {
    let flags = flag_ranges(text);
    if flags.is_empty() {
        return None;
    }
    let mut flags = flags.into_iter().peekable();
    let mut out = Vec::with_capacity(runs.len() + 2 * flags.len());
    let mut run_start = 0;
    for run in runs {
        let run_end = run_start + run.len;
        let mut at = run_start;
        while at < run_end {
            while flags.next_if(|flag| flag.end <= at).is_some() {}
            let (end, in_flag) = match flags.peek() {
                Some(flag) if flag.start <= at => (flag.end.min(run_end), true),
                Some(flag) => (flag.start.min(run_end), false),
                None => (run_end, false),
            };
            out.push(TextRun {
                len: end - at,
                font: if in_flag {
                    flag_font.clone()
                } else {
                    run.font.clone()
                },
                ..run.clone()
            });
            at = end;
        }
        run_start = run_end;
    }
    Some(out)
}

/// The family to show `text` in when it is one flag this platform needs our font for.
fn family_for(text: &str, flag_font: Option<&Font>) -> Option<SharedString> {
    let font = flag_font?;
    let whole = 0..text.len();
    matches!(flag_ranges(text).as_slice(), [only] if *only == whole).then(|| font.family.clone())
}

/// A `div` showing a short `text` (an emoji, a word), in the flags font when it is one
/// flag that needs it. For text drawn as a plain element rather than through
/// `text_layout::lay_out`, which handles flags anywhere in a text.
pub fn word(text: &str) -> Div {
    div()
        .when_some(family_for(text, flag_font()), Styled::font_family)
        .child(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Hsla, UnderlineStyle, px};

    const NORWAY: &str = "🇳🇴";
    const SWEDEN: &str = "🇸🇪";
    const ENGLAND: &str = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}";
    const PIRATE: &str = "🏴\u{200D}☠\u{FE0F}";

    fn run(len: usize, family: &str) -> TextRun {
        TextRun {
            len,
            font: gpui::font(family.to_owned()),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn families(runs: &[TextRun]) -> Vec<(usize, String)> {
        runs.iter()
            .map(|r| (r.len, r.font.family.to_string()))
            .collect()
    }

    #[test]
    fn two_regional_indicator_letters_are_a_flag() {
        assert_eq!(flag_ranges(NORWAY), vec![0..8]);
        let text = format!("hei {NORWAY}!");
        assert_eq!(flag_ranges(&text), vec![4..12]);
    }

    #[test]
    fn flags_side_by_side_pair_up_from_the_left() {
        let text = format!("{NORWAY}{SWEDEN}");
        assert_eq!(flag_ranges(&text), vec![0..8, 8..16]);
        // An odd letter left over is no flag.
        let text = format!("{NORWAY}🇸");
        assert_eq!(flag_ranges(&text), vec![0..8]);
        assert_eq!(flag_ranges("🇳"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn a_black_flag_with_tags_is_a_flag() {
        assert_eq!(flag_ranges(ENGLAND), vec![0..ENGLAND.len()]);
        // Without the cancel tag that ends it, it isn't.
        let open = &ENGLAND[..ENGLAND.len() - 4];
        assert_eq!(flag_ranges(open), Vec::<Range<usize>>::new());
    }

    #[test]
    fn other_flags_and_text_keep_the_system_font() {
        // The pirate flag, a lone black flag and letters are in Windows' own emoji font.
        assert_eq!(flag_ranges(PIRATE), Vec::<Range<usize>>::new());
        assert_eq!(flag_ranges("🏴 NO 😀"), Vec::<Range<usize>>::new());
        assert_eq!(flag_ranges(""), Vec::<Range<usize>>::new());
    }

    #[test]
    fn text_without_flags_keeps_its_runs() {
        let flags = gpui::font(FAMILY);
        assert!(with_flag_font("hello 😀", &[run(10, "Segoe UI")], &flags).is_none());
    }

    #[test]
    fn a_flag_gets_a_run_of_its_own_in_the_flags_font() {
        let flags = gpui::font(FAMILY);
        let text = format!("hei {NORWAY}{SWEDEN}!");
        let runs = with_flag_font(&text, &[run(text.len(), "Segoe UI")], &flags).unwrap();
        assert_eq!(
            families(&runs),
            vec![
                (4, "Segoe UI".to_owned()),
                (8, FAMILY.to_owned()),
                (8, FAMILY.to_owned()),
                (1, "Segoe UI".to_owned()),
            ]
        );
    }

    #[test]
    fn a_flag_keeps_its_runs_colour_and_underline() {
        let flags = gpui::font(FAMILY);
        let text = format!("a{NORWAY}");
        let underline = Some(UnderlineStyle {
            color: None,
            thickness: px(1.0),
            wavy: false,
        });
        // The typing underline (IME) covers the flag's second letter and nothing else.
        let red = gpui::red();
        let runs = [
            run(5, "Segoe UI"),
            TextRun {
                color: red,
                underline,
                ..run(4, "Segoe UI")
            },
        ];
        let out = with_flag_font(&text, &runs, &flags).unwrap();
        assert_eq!(
            families(&out),
            vec![
                (1, "Segoe UI".to_owned()),
                (4, FAMILY.to_owned()),
                (4, FAMILY.to_owned()),
            ]
        );
        assert_eq!(out[2].color, red);
        assert_eq!(out[2].underline, underline);
        assert_eq!(out[1].underline, None);
    }

    #[test]
    fn a_lone_flag_is_shown_in_the_flags_font_where_needed() {
        let flags = gpui::font(FAMILY);
        assert_eq!(
            family_for(NORWAY, Some(&flags)),
            Some(SharedString::from(FAMILY))
        );
        assert_eq!(family_for(ENGLAND, Some(&flags)).as_deref(), Some(FAMILY));
        // Not a flag, more than a flag, or a platform with its own flags.
        assert_eq!(family_for("😀", Some(&flags)), None);
        assert_eq!(family_for(PIRATE, Some(&flags)), None);
        assert_eq!(family_for(&format!("{NORWAY}!"), Some(&flags)), None);
        assert_eq!(family_for(NORWAY, None), None);
    }

    #[test]
    fn only_windows_bundles_the_flags_font() {
        assert_eq!(BUNDLED.is_some(), cfg!(target_os = "windows"));
    }
}
