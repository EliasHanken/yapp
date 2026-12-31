//! How wide a menu is: as its widest row, so no words in it are cut. Measured before it's
//! drawn, so a submenu's side is chosen by the width it will have.

use gpui::{App, Pixels, SharedString, WindowTextSystem};

use super::owner::Action;
use super::{Entry, Menu, MenuItem, row, slider};
use crate::theme::Theme;
use crate::ui::{shortcut, switch};
use crate::ui_font::{ui_font, width_of};

/// The widest words make a menu; longer ones (a long channel name in them) are cut.
pub(super) const MAX_WIDTH: f32 = 340.0;

/// Measures words as the menu will draw them.
struct Ruler<'a> {
    text: WindowTextSystem,
    t: &'a Theme,
}

impl Ruler<'_> {
    fn words(&self, words: &SharedString, size: f32) -> Pixels {
        width_of(&self.text, words, size, ui_font())
    }

    /// What `item` needs, with its icon, and the shortcut or hint and the marks after it.
    fn item(&self, item: &MenuItem<Action>) -> Pixels {
        let size = self.t.size;
        let label = self.words(&item.label, size.body);
        let detail = item.detail.as_ref().map(|d| self.words(d, size.caption));
        let keys = item.keys.map(|k| SharedString::from(shortcut::label(k)));
        let hint = keys.as_ref().or(item.hint.as_ref());
        let after = [
            hint.map(|h| self.words(h, size.caption)),
            match (item.switch, item.checked) {
                (true, _) => Some(switch::WIDTH),
                (false, Some(true)) => Some(row::CHECK),
                (false, _) => None,
            },
            item.submenu.is_some().then_some(row::CHEVRON),
        ];
        let after = after.into_iter().flatten();
        let after = after.fold(Pixels::ZERO, |sum, one| sum + row::BETWEEN + one);
        row::AROUND + row::GLYPH + row::BETWEEN + label.max(detail.unwrap_or_default()) + after
    }
}

impl Menu<Action> {
    /// This menu and its submenus, each wide enough for its rows, up to [`MAX_WIDTH`] or
    /// what its owner asked for.
    pub(super) fn fitted(mut self, t: &Theme, cx: &App) -> Self {
        let text = WindowTextSystem::new(cx.text_system().clone());
        self.fit(&Ruler { text, t });
        self
    }

    fn fit(&mut self, ruler: &Ruler) {
        let mut widest = Pixels::ZERO;
        for entry in &mut self.entries {
            match entry {
                Entry::Item(item) => {
                    widest = widest.max(ruler.item(item));
                    if let Some(submenu) = &mut item.submenu {
                        submenu.fit(ruler);
                    }
                }
                Entry::Slider(one) => {
                    let words = |words: &SharedString, size| ruler.words(words, size);
                    widest = widest.max(slider::width(one, words, ruler.t));
                }
                Entry::Title(text, keys) => {
                    let keys = keys.as_ref().map_or(Pixels::ZERO, |keys| {
                        row::BETWEEN + ruler.words(keys, ruler.t.size.caption)
                    });
                    // In bold, which takes a little more.
                    let text = ruler.words(text, ruler.t.size.body) * 1.1;
                    widest = widest.max(row::AROUND + text + keys);
                }
                _ => {}
            }
        }
        self.width = self.width.max(f32::from(widest).min(MAX_WIDTH));
    }
}
