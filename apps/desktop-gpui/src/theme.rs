//! Design tokens from `docs/design/tokens.json` (the single source of truth), resolved
//! for the window's light or dark appearance.

use gpui::{Hsla, Pixels, Rgba, WindowAppearance, px};
use serde::Deserialize;

const TOKENS: &str = include_str!("../../../docs/design/tokens.json");

#[derive(Deserialize)]
struct Tokens {
    radius: Radius,
    font: Font,
    layout: Layout,
    color: Colors,
}

#[derive(Deserialize, Clone, Copy)]
pub struct Radius {
    pub sm: f32,
    pub md: f32,
}

#[derive(Deserialize)]
struct Font {
    size: FontSize,
}

#[derive(Deserialize, Clone, Copy)]
pub struct FontSize {
    pub caption: f32,
    pub small: f32,
    pub body: f32,
    pub title: f32,
}

#[derive(Deserialize, Clone, Copy)]
pub struct Layout {
    pub rail_width: f32,
    pub sidebar_width: f32,
    pub inspector_width: f32,
    pub header_height: f32,
    pub avatar_size: f32,
    pub message_group_gap: f32,
}

#[derive(Deserialize)]
struct Colors {
    light: Palette,
    dark: Palette,
}

#[derive(Deserialize)]
struct Palette {
    surface_base: String,
    surface_side: String,
    surface_rail: String,
    surface_hover: String,
    ink: String,
    ink_muted: String,
    line: String,
    accent: String,
    focus_ring: String,
    state_danger: String,
    state_warning: String,
    pending: String,
    /// Behind a dialog: dims the app, in both appearances.
    scrim: String,
}

#[derive(Clone, Copy)]
pub struct ThemeColors {
    pub surface_base: Hsla,
    pub surface_side: Hsla,
    pub surface_rail: Hsla,
    pub surface_hover: Hsla,
    pub ink: Hsla,
    pub ink_muted: Hsla,
    pub line: Hsla,
    pub accent: Hsla,
    pub focus_ring: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub scrim: Hsla,
    pub pending: Hsla,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub colors: ThemeColors,
    pub radius: Radius,
    pub size: FontSize,
    pub layout: Layout,
}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance) -> Theme {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        Self::load(dark)
    }

    #[allow(clippy::expect_used)] // the tokens are compiled in; the unit test parses them
    pub fn load(dark: bool) -> Theme {
        let t: Tokens = serde_json::from_str(TOKENS).expect("tokens.json parses");
        let p = if dark { &t.color.dark } else { &t.color.light };
        let c = |hex: &str| -> Hsla {
            parse_hex(hex)
                .expect("tokens.json colors are #rrggbb or #rrggbbaa")
                .into()
        };
        Theme {
            colors: ThemeColors {
                surface_base: c(&p.surface_base),
                surface_side: c(&p.surface_side),
                surface_rail: c(&p.surface_rail),
                surface_hover: c(&p.surface_hover),
                ink: c(&p.ink),
                ink_muted: c(&p.ink_muted),
                line: c(&p.line),
                accent: c(&p.accent),
                focus_ring: c(&p.focus_ring),
                danger: c(&p.state_danger),
                warning: c(&p.state_warning),
                scrim: c(&p.scrim),
                pending: c(&p.pending),
            },
            radius: t.radius,
            size: t.font.size,
            layout: t.layout,
        }
    }

    /// Spacing scale from tokens.json: 4 / 8 / 12 / 16 / 24.
    pub fn space(step: u8) -> Pixels {
        px(match step {
            1 => 4.0,
            2 => 8.0,
            3 => 12.0,
            4 => 16.0,
            _ => 24.0,
        })
    }
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let h = hex.strip_prefix('#')?;
    // #rrggbb, or #rrggbbaa with an alpha.
    let v = match h.len() {
        6 => u32::from_str_radix(h, 16).ok()? << 8 | 0xff,
        8 => u32::from_str_radix(h, 16).ok()?,
        _ => return None,
    };
    let ch = |shift: u32| ((v >> shift) & 0xff) as f32 / 255.0;
    Some(Rgba {
        r: ch(24),
        g: ch(16),
        b: ch(8),
        a: ch(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_parse_for_both_appearances() {
        let light = Theme::load(false);
        let dark = Theme::load(true);
        assert!(light.colors.surface_base.l > dark.colors.surface_base.l);
        assert_eq!(light.layout.rail_width, 64.0);
        assert_eq!(light.size.body, 14.0);
    }

    #[test]
    fn an_eight_digit_hex_keeps_its_alpha() {
        let c = parse_hex("#0000008c").expect("parses");
        assert!((c.a - 140.0 / 255.0).abs() < 1e-6);
        assert_eq!(parse_hex("#416d65").map(|c| c.a), Some(1.0));
    }

    #[test]
    fn the_backdrop_behind_a_dialog_darkens_in_both_appearances() {
        for dark in [false, true] {
            let scrim = Theme::load(dark).colors.scrim;
            assert!(scrim.l < 0.15, "dark: {dark}, lightness {}", scrim.l);
            assert!(
                scrim.a > 0.0 && scrim.a < 1.0,
                "dark: {dark}, alpha {}",
                scrim.a
            );
        }
    }

    #[test]
    fn hex_parsing_rejects_malformed_values() {
        assert!(parse_hex("#416d65").is_some());
        assert!(parse_hex("416d65").is_none());
        assert!(parse_hex("#41").is_none());
        assert!(parse_hex("#zzzzzz").is_none());
    }
}
