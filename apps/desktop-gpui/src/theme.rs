//! Design tokens (#140, direction "Workbench"): every colour a view uses comes from the
//! semantic set below, in a light and a dark palette ([`palette`]); spacing, radii, type
//! sizes and the shell's measurements are named scales ([`scale`]). Which palette a
//! window gets is `appearance::theme`. The values and why they are what they are:
//! `docs/design/README.md`.

use gpui::{Hsla, Pixels, px, rgba};

mod palette;
mod scale;

pub(crate) mod contrast;

pub use scale::{FontSize, LAYOUT, Layout, RADIUS, Radius, SIZE};

/// Lists every colour token once, with what it's for: the palette type (hex values),
/// the theme's colours, and (in tests) a [`Token`] to look each one up by.
macro_rules! tokens {
    ($($(#[doc = $doc:literal])* $name:ident => $token:ident,)*) => {
        /// One palette as `0xRRGGBBAA` values.
        #[derive(Clone, Copy)]
        pub struct Hexes {
            $($(#[doc = $doc])* pub $name: u32,)*
        }

        /// One palette, ready to paint with.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct ThemeColors {
            $($(#[doc = $doc])* pub $name: Hsla,)*
        }

        impl ThemeColors {
            fn from_hexes(h: &Hexes) -> ThemeColors {
                ThemeColors { $($name: rgba(h.$name).into(),)* }
            }
        }

        /// A colour token by name, to look it up in either palette.
        #[cfg(test)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Token {
            $($token,)*
        }

        #[cfg(test)]
        impl Token {
            pub const ALL: &[Token] = &[$(Token::$token,)*];
        }

        #[cfg(test)]
        impl ThemeColors {
            /// The colour of `token` in this palette.
            pub fn get(&self, token: Token) -> Hsla {
                match token {
                    $(Token::$token => self.$name,)*
                }
            }
        }
    };
}

tokens! {
    /// The page, a sheet on the window's ground: messages, settings pages, dialogs' fields.
    bg => Bg,
    /// The window's ground, with the channel list and the details on it.
    sidebar => Sidebar,
    /// The same under the workspace rail at the far left.
    rail => Rail,
    /// Raised surfaces: menus, dialogs, cards.
    panel => Panel,
    /// The composer's surface: one step lighter than the page it sits on.
    raised => Raised,
    /// The composer's hairline at rest.
    edge => Edge,
    /// The composer's hairline while you write in it: brighter, no colour.
    edge_focus => EdgeFocus,
    /// The soft shadow under the composer while you write in it.
    lift => Lift,
    /// Hairlines between areas and around fields and cards.
    line => Line,
    /// Under the pointer.
    hover => Hover,
    /// Behind code among words. See-through: `hover` can't be seen on a row the pointer is on.
    code => Code,
    /// The chosen row: the open channel, the current tab.
    selected => Selected,
    /// A quiet button, tag or track at rest.
    fill => Fill,
    /// Body text and headings.
    text => Text,
    /// Secondary text: rows that aren't chosen, quiet icon buttons.
    soft => Soft,
    /// Labels, hints, timestamps, placeholders.
    muted => Muted,
    /// The quietest words: a hint that repeats what's said elsewhere ("/ commands", a
    /// command's usage after the caret). Never the only place something is said.
    faint => Faint,
    /// The one main action, and what's switched on: white on dark, black on light.
    act => Act,
    /// Words on that.
    on_act => OnAct,
    /// YAPP's one accent, which means new or for you, for marks without words on them: unread dots, ticks, rings.
    accent => Accent,
    /// The accent under words: count badges, a mention of you.
    accent_strong => AccentStrong,
    /// The accent as words on the page: links, mentions of others.
    accent_text => AccentText,
    /// Words on the strong accent.
    on_strong => OnStrong,
    /// Words and signs on the strong red.
    on_danger => OnDanger,
    /// Behind a mention of someone else.
    accent_pill => AccentPill,
    /// Behind a message that mentions you.
    mention_me => MentionMe,
    /// Selected text.
    selection => Selection,
    /// The keyboard focus ring.
    focus_ring => FocusRing,
    /// A soft halo outside a focused field's ring (the composer).
    focus_glow => FocusGlow,
    /// Errors and what can't be undone, as words and icons.
    danger => Danger,
    /// Under the words of a button that can't be undone, and of a mention count.
    danger_strong => DangerStrong,
    /// Behind the icon of what you've cut off: muted, deafened.
    danger_pill => DangerPill,
    /// Behind words that came, where two versions of a page are compared. The same on the page
    /// and on code's box, so that the words on it read as well on both.
    added_pill => AddedPill,
    /// Behind words that went.
    removed_pill => RemovedPill,
    /// Done, connected, online.
    success => Success,
    /// Needs attention soon: idle, reconnecting.
    warning => Warning,
    /// Tooltips and the notes about your call: an inverted chip over the page.
    toast => Toast,
    /// Words on such a note or tooltip.
    toast_text => ToastText,
    /// A shortcut hint on a tooltip.
    toast_muted => ToastMuted,
    /// The frame of a shortcut hint on a tooltip.
    toast_line => ToastLine,
    /// What such a note offers to press.
    toast_action => ToastAction,
    /// The first series of a chart, its line or its bars; the others are told apart by how they go
    /// too.
    series_1 => Series1,
    series_2 => Series2,
    series_3 => Series3,
    /// Behind a dialog: dims the app.
    scrim => Scrim,
}

/// The tokens a window paints with: one palette and the shared scales.
#[derive(Clone, Copy)]
pub struct Theme {
    pub colors: ThemeColors,
    pub radius: Radius,
    pub size: FontSize,
    pub layout: Layout,
}

impl Theme {
    /// The dark or the light theme.
    pub fn load(dark: bool) -> Theme {
        let hexes = if dark {
            &palette::DARK
        } else {
            &palette::LIGHT
        };
        Theme {
            colors: ThemeColors::from_hexes(hexes),
            radius: RADIUS,
            size: SIZE,
            layout: LAYOUT,
        }
    }

    /// The spacing scale: 1 → 4, 2 → 8, 3 → 12, 4 → 16, 5 and up → 24 px.
    pub fn space(step: u8) -> Pixels {
        px(scale::space(step))
    }
}

#[cfg(test)]
mod tests {
    use gpui::Rgba;

    use super::*;

    fn hex(c: Hsla) -> u32 {
        let c = Rgba::from(c);
        let ch = |v: f32| (v * 255.0).round() as u32;
        ch(c.r) << 24 | ch(c.g) << 16 | ch(c.b) << 8 | ch(c.a)
    }

    #[test]
    fn each_theme_looks_its_tokens_up_in_its_own_palette() {
        for (dark, hexes) in [(false, &palette::LIGHT), (true, &palette::DARK)] {
            let colors = Theme::load(dark).colors;
            assert_eq!(hex(colors.get(Token::Bg)), hexes.bg, "dark: {dark}");
            assert_eq!(hex(colors.get(Token::Accent)), hexes.accent, "dark: {dark}");
            assert_eq!(hex(colors.get(Token::Toast)), hexes.toast, "dark: {dark}");
        }
        assert_eq!(hex(Theme::load(false).colors.bg), 0xffffffff);
        assert_eq!(hex(Theme::load(true).colors.bg), 0x0b0b0cff);
    }

    #[test]
    fn the_main_action_is_white_on_dark_and_black_on_light() {
        for (dark, fill, words) in [
            (false, 0x000000ff, 0xffffffff),
            (true, 0xffffffff, 0x000000ff),
        ] {
            let colors = Theme::load(dark).colors;
            assert_eq!((hex(colors.act), hex(colors.on_act)), (fill, words));
        }
    }

    #[test]
    fn light_is_light_and_dark_is_dark() {
        let (light, dark) = (Theme::load(false).colors, Theme::load(true).colors);
        for token in [Token::Bg, Token::Sidebar, Token::Panel, Token::Raised] {
            assert!(light.get(token).l > 0.85, "{token:?}");
            assert!(dark.get(token).l < 0.15, "{token:?}");
        }
        assert!(light.text.l < dark.text.l);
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
    fn only_tints_and_overlays_are_see_through() {
        let see_through = [
            Token::Line,
            Token::Hover,
            Token::Selected,
            Token::Fill,
            Token::Code,
            Token::Edge,
            Token::EdgeFocus,
            Token::Lift,
            Token::AccentPill,
            Token::DangerPill,
            Token::MentionMe,
            Token::Selection,
            Token::FocusGlow,
            Token::Scrim,
        ];
        for dark in [false, true] {
            let colors = Theme::load(dark).colors;
            for &token in Token::ALL {
                let opaque = colors.get(token).a == 1.0;
                assert_eq!(opaque, !see_through.contains(&token), "{token:?}");
            }
        }
    }
}
