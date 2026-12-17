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
//! England, Scotland and Wales are a black flag and tag characters (🏴 + `gbeng` + a
//! cancel tag). DirectWrite doesn't join those into the font's flag (a black flag
//! showed, #98), so those three are shaped with stand-ins from the Private Use Area that
//! the bundled font maps to the same glyphs, which it does join ([`for_shaping`]).
//!
//! macOS (Apple Color Emoji) and Linux (Noto Color Emoji, through cosmic-text's emoji
//! fallback) have flags, so there nothing changes and nothing is bundled.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::OnceLock;

use gpui::{App, Div, Font, ParentElement as _, SharedString, Styled, TextRun, div};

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

/// The black flag's stand-in in the bundled font: a Private Use Area character mapped
/// to the black flag's glyph. A tag's stand-in is the tag plus [`TAG_SHIFT`].
const BLACK_FLAG_STAND_IN: char = '\u{F0000}';
/// From a tag (U+E0020 to U+E007F) to its stand-in (U+F0020 to U+F007F).
const TAG_SHIFT: u32 = 0x1_0000;

/// The flags made of a black flag and tags that the bundled font has: England,
/// Scotland and Wales, the only ones in Unicode's emoji list.
const TAG_FLAGS: [&str; 3] = [
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}",
];

/// `text` as it is laid out in the bundled flags font: England, Scotland and Wales
/// spelled with their stand-ins, which the font joins into the flag where DirectWrite
/// won't join the tags. Every character keeps its length in bytes, so offsets into the
/// laid-out text (the caret, a selection) are offsets into `text`. Borrowed when `text`
/// has none of those flags.
pub fn for_shaping(text: &str) -> Cow<'_, str> {
    if !text.contains(BLACK_FLAG) || !TAG_FLAGS.iter().any(|flag| text.contains(flag)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(BLACK_FLAG) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match TAG_FLAGS.iter().find(|flag| rest.starts_with(**flag)) {
            Some(flag) => {
                out.extend(flag.chars().map(stand_in));
                rest = &rest[flag.len()..];
            }
            None => {
                out.push(BLACK_FLAG);
                rest = &rest[BLACK_FLAG.len_utf8()..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The stand-in for a black flag or tag; any other character as it is.
fn stand_in(c: char) -> char {
    if c == BLACK_FLAG {
        BLACK_FLAG_STAND_IN
    } else if is_tag(c) || c == CANCEL_TAG {
        char::from_u32(u32::from(c) + TAG_SHIFT).unwrap_or(c)
    } else {
        c
    }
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
    match family_for(text, flag_font()) {
        Some(family) => div()
            .font_family(family)
            .child(for_shaping(text).into_owned()),
        None => div().child(text.to_owned()),
    }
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

    /// Scotland and Wales, as in [`TAG_FLAGS`].
    const SCOTLAND: &str = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}";
    const WALES: &str = "\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}";

    #[test]
    fn england_scotland_and_wales_are_shaped_with_stand_ins() {
        let text = format!("go {ENGLAND}!");
        let shaped = for_shaping(&text);
        assert_ne!(shaped, text);
        assert!(shaped.starts_with("go \u{F0000}\u{F0067}\u{F0062}"));
        assert!(shaped.ends_with("\u{F007F}!"));
        for flag in [SCOTLAND, WALES] {
            assert!(!for_shaping(flag).contains(BLACK_FLAG));
        }
    }

    #[test]
    fn stand_ins_keep_every_offset() {
        // The caret and selections index the laid-out text with offsets into the real one.
        let text = format!("a{ENGLAND}{NORWAY} {WALES}b{SCOTLAND}");
        let shaped = for_shaping(&text);
        assert_eq!(shaped.len(), text.len());
        let starts = |s: &str| s.char_indices().map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(starts(&shaped), starts(&text));
    }

    #[test]
    fn other_text_is_shaped_as_it_is() {
        for text in [
            "hello",
            NORWAY,
            PIRATE,
            "🏴",
            // A tag sequence that isn't one of the three, and England without its end.
            "\u{1F3F4}\u{E0075}\u{E0073}\u{E0074}\u{E0078}\u{E007F}",
            &ENGLAND[..ENGLAND.len() - 4],
        ] {
            assert!(
                matches!(for_shaping(text), Cow::Borrowed(t) if t == text),
                "{text:?}"
            );
        }
        let text = format!("🏴 {ENGLAND}");
        assert!(for_shaping(&text).starts_with("🏴 \u{F0000}"));
    }

    /// The bundled font, whatever the platform, to check it with a shaper.
    const FONT: &[u8] = include_bytes!("../assets/fonts/TwemojiFlags.ttf");

    /// The glyphs and advances HarfBuzz's port gives `text` in the bundled font.
    fn shape(text: &str) -> Vec<(u32, i32)> {
        let font = harfrust::FontRef::new(FONT).expect("the bundled font parses");
        let data = harfrust::ShaperData::new(&font);
        let shaper = data.shaper(&font).build();
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
        shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, pos)| (info.glyph_id, pos.x_advance))
            .collect()
    }

    #[test]
    fn the_font_joins_the_stand_ins_into_the_same_flag() {
        for flag in [ENGLAND, SCOTLAND, WALES] {
            let real = shape(flag);
            let stood_in = shape(&for_shaping(flag));
            assert_eq!(stood_in.len(), 1, "{flag:?} is one glyph");
            assert_eq!(stood_in, real, "{flag:?} is the same flag");
            assert!(stood_in[0].1 > 0, "{flag:?} takes room");
        }
        // Not the plain black flag.
        assert_ne!(shape(&for_shaping(ENGLAND)), shape("🏴"));
    }

    #[test]
    fn the_fonts_tags_take_no_room_where_they_are_not_joined() {
        let shaped = shape("\u{F0000}\u{F0067}\u{F0062}\u{F007F}");
        assert_eq!(shaped.len(), 4);
        assert!(shaped[1..].iter().all(|&(_, advance)| advance == 0));
    }

    #[test]
    fn only_windows_bundles_the_flags_font() {
        assert_eq!(BUNDLED.is_some(), cfg!(target_os = "windows"));
    }
}
