//! The app's text font: the system's UI font, and on Windows Segoe UI Emoji named as its
//! first fallback. Windows' own fallback list lags its emoji font: Segoe UI Emoji 1.7
//! draws Emoji 16 and 17 (🫩, U+1FAE9), but the system fallback doesn't send those
//! code points to it, so they showed as an empty box (#98). Naming the font as a
//! fallback maps every character it has to it first; the system's list still follows.
//! macOS and Linux find their emoji font on their own.

use std::sync::Arc;

use gpui::{Font, FontFallbacks, FontFeatures, Pixels, TextRun, WindowTextSystem, font, px};

/// The family GPUI resolves to the system's UI font.
const SYSTEM_UI: &str = ".SystemUIFont";

/// Fonts tried, in order, for a character the UI font lacks, before the system's list.
fn fallbacks() -> Option<FontFallbacks> {
    cfg!(target_os = "windows")
        .then(|| FontFallbacks::from_fonts(vec!["Segoe UI Emoji".to_owned()]))
}

/// The font for the app's text, with its fallbacks; for the root of each window.
pub fn ui_font() -> Font {
    Font {
        fallbacks: fallbacks(),
        ..font(SYSTEM_UI)
    }
}

/// The same, its digits all as wide, so numbers under one another line up. A font without
/// such digits keeps its own.
pub fn number_font() -> Font {
    Font {
        features: FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)])),
        ..ui_font()
    }
}

/// How wide `words` are in `font`, on one line.
pub(crate) fn width_of(text: &WindowTextSystem, words: &str, size: f32, font: Font) -> Pixels {
    let run = TextRun {
        len: words.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    // Nothing a bot sends has more lines, but an older app may be shown one that does.
    let words = words.replace('\n', " ");
    let line = text.layout_line(words, px(size), &[run], None);
    line.width.ceil()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_in_the_system_ui_font() {
        assert_eq!(ui_font().family.as_ref(), SYSTEM_UI);
    }

    #[test]
    fn windows_tries_its_emoji_font_before_the_systems_fallbacks() {
        let fallbacks = ui_font().fallbacks;
        let list = fallbacks.as_ref().map(|f| f.fallback_list().to_vec());
        if cfg!(target_os = "windows") {
            assert_eq!(list, Some(vec!["Segoe UI Emoji".to_owned()]));
        } else {
            assert_eq!(list, None);
        }
    }
}
