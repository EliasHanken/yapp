//! What a button says about what it stands for, in one look for each meaning. The shape
//! changes with the colour (a fill, an outline, an icon with a line through it), so it
//! also reads in grey.

use gpui::Hsla;

use crate::theme::ThemeColors;

/// How things are with what a button turns on and off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Nothing out of the ordinary: a grey line icon. An open microphone is at rest too.
    Rest,
    /// Starting (`on`) or stopping: an outline until it's there.
    OnItsWay { on: bool },
    /// Others get it from you: filled with the accent.
    Sending,
    /// You've cut it off, or someone has for you: soft red, with a line through the icon.
    CutOff,
    /// What it shows, a menu or a panel, is there now: a light tint.
    Open,
}

/// The colours of a [`Look`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Paint {
    pub fill: Option<Hsla>,
    pub ink: Hsla,
    pub edge: Option<Hsla>,
}

impl Look {
    /// For a button that opens something, `open` now or not.
    pub fn open(open: bool) -> Self {
        match open {
            true => Look::Open,
            false => Look::Rest,
        }
    }

    /// Whether a screen reader hears it as pressed.
    pub fn is_on(self) -> bool {
        match self {
            Look::Rest => false,
            Look::OnItsWay { on } => on,
            Look::Sending | Look::CutOff | Look::Open => true,
        }
    }

    pub(crate) fn paint(self, c: &ThemeColors) -> Paint {
        let (fill, ink, edge) = match self {
            Look::Rest => (None, c.soft, None),
            Look::OnItsWay { .. } => (None, c.accent_text, Some(c.accent)),
            Look::Sending => (Some(c.accent_strong), c.on_strong, None),
            Look::CutOff => (Some(c.danger_pill), c.danger, None),
            Look::Open => (Some(c.accent_pill), c.accent_text, None),
        };
        Paint { fill, ink, edge }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use crate::theme::contrast::{over, ratio};

    const LOOKS: [Look; 6] = [
        Look::Rest,
        Look::OnItsWay { on: true },
        Look::OnItsWay { on: false },
        Look::Sending,
        Look::CutOff,
        Look::Open,
    ];

    /// On the call bar (a panel), in the sidebar and on the page, in both themes.
    #[test]
    fn every_look_can_be_seen_where_its_drawn() {
        for dark in [false, true] {
            let c = Theme::load(dark).colors;
            for under in [c.panel, c.sidebar, c.bg] {
                for look in LOOKS {
                    let paint = look.paint(&c);
                    let fill = over(paint.fill.unwrap_or(under), under);
                    let seen = |what: &str, got: f32| {
                        assert!(got >= 3.0, "dark {dark}, {look:?}: {what} is {got:.2}");
                    };
                    seen("the icon", ratio(over(paint.ink, fill.into()), fill));
                    if let Some(edge) = paint.edge {
                        seen("the outline", ratio(over(edge, under), under.into()));
                    }
                    if look == Look::Sending {
                        seen("the fill", ratio(fill, under.into()));
                    }
                    seen("the ring", ratio(c.focus_ring.into(), under.into()));
                }
            }
        }
    }

    #[test]
    fn no_two_meanings_look_alike() {
        let c = Theme::load(true).colors;
        let meanings = [
            Look::Rest,
            Look::OnItsWay { on: true },
            Look::Sending,
            Look::CutOff,
            Look::Open,
        ];
        for (i, one) in meanings.iter().enumerate() {
            for other in &meanings[i + 1..] {
                assert_ne!(one.paint(&c), other.paint(&c), "{one:?} and {other:?}");
            }
        }
    }

    #[test]
    fn a_screen_reader_hears_whats_starting_as_on_and_whats_stopping_as_off() {
        let on: Vec<Look> = LOOKS.into_iter().filter(|look| look.is_on()).collect();
        assert_eq!(
            on,
            [
                Look::OnItsWay { on: true },
                Look::Sending,
                Look::CutOff,
                Look::Open
            ]
        );
    }
}
