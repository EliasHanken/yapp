//! Who watches a screen shared in your call (#717): how many on the share, and by name under
//! the pointer or while the keys are on its tile. Everyone in the call reads the same, and
//! before you open one it says that your name will show. Held for as long as they watch.
//! Where the server is from before this, nothing here is said.

use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::UserId;

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::stage::{Detail, TileSize};
use crate::terminals::{YOU, watched_by};
use crate::theme::Theme;
use crate::ui::tooltip::Tooltip;
use crate::watching::ShareTile;

/// Said before you open someone's share.
pub(crate) const YOUR_NAME_SHOWS: &str = "Everyone in the call sees that you watch.";
/// The same on the tile itself, where there's room.
const SHOWS_SHORT: &str = "Others see that you watch";

/// How far above the tile's lower edge the names are: over its label.
const OVER_THE_LABEL: f32 = 32.0;

/// Those whose apps can't say whether they watch: they may, unnamed. `None` without any.
fn cant_say(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => format!("{one}'s app is too old to say if they watch."),
        [first @ .., last] => format!(
            "The apps of {} and {last} are too old to say if they watch.",
            first.join(", ")
        ),
    })
}

impl Shell {
    /// Who watches `user`'s share, by name, you first; `None` where that isn't known.
    pub(crate) fn share_watched_by(&self, user: UserId) -> Option<Vec<String>> {
        let me = self.client.user_id();
        let mut watchers = self.client.share_watchers(user)?;
        watchers.sort_by_key(|watcher| *watcher != me);
        let name = |watcher: &UserId| match *watcher == me {
            true => YOU.to_owned(),
            false => self.name_in_call(*watcher),
        };
        Some(watchers.iter().map(name).collect())
    }

    /// All there is to say about who watches `user`'s share, in words: also whose app can't
    /// say it.
    pub(crate) fn share_watching_words(&self, user: UserId) -> Option<String> {
        let watched = watched_by(&self.share_watched_by(user)?);
        let mut silent = self.client.cant_say_they_watch();
        // They don't watch their own.
        silent.retain(|other| *other != user);
        let silent: Vec<String> = silent.iter().map(|u| self.name_in_call(*u)).collect();
        Some(match cant_say(&silent) {
            Some(silent) => format!("{watched} {silent}"),
            None => watched,
        })
    }

    /// What is to be known of `tile` before you open it, or while it's open.
    fn words_on(&self, tile: ShareTile) -> Option<String> {
        if tile.blocked {
            return None;
        }
        let watched = self.share_watching_words(tile.user);
        let opens = !tile.yours && !tile.watching && self.client.says_who_watches();
        match opens {
            true => Some(match watched {
                Some(watched) => format!("{YOUR_NAME_SHOWS} {watched}"),
                None => YOUR_NAME_SHOWS.to_owned(),
            }),
            false => watched,
        }
    }

    /// `drawn`, the tile of `tile`, saying who watches: to a screen reader when it comes to
    /// it, and written over its label while the keys are on it.
    pub(crate) fn with_watchers(
        &self,
        drawn: Stateful<Div>,
        tile: ShareTile,
        size: TileSize,
    ) -> Stateful<Div> {
        let Some(words) = self.words_on(tile) else {
            return drawn;
        };
        let t = self.theme;
        let c = t.colors;
        let names = (size.detail() != Detail::Sign).then(|| {
            div()
                .id("watchers-by-keys")
                // Only so that it knows of the keys on the tile around it.
                .focusable()
                .tab_stop(false)
                .absolute()
                .left(Theme::space(2))
                .right(Theme::space(2))
                .bottom(px(OVER_THE_LABEL))
                .px(Theme::space(2))
                .py(px(3.0))
                .rounded(px(t.radius.sm))
                .bg(c.toast)
                .text_size(px(t.size.caption))
                .text_color(c.toast_text)
                .child(
                    div()
                        .debug_selector(|| "watchers-by-keys".into())
                        .child(words.clone()),
                )
                .invisible()
                .in_focus(|s| s.visible())
        });
        // An open one has buttons with hints of their own: its sign has the names.
        let closed = !tile.watching && !tile.yours;
        drawn
            .aria_description(SharedString::from(words.clone()))
            .when(closed, |d| d.tooltip(Tooltip::builder(words, t)))
            .children(names)
    }

    /// Under Watch, that your name will show.
    pub(crate) fn render_your_name_shows(&self) -> Option<Div> {
        let t = self.theme;
        self.client.says_who_watches().then(|| {
            div()
                .debug_selector(|| "your-name-shows".into())
                .text_size(px(t.size.caption))
                .text_color(t.colors.muted)
                .child(SHOWS_SHORT)
        })
    }

    /// How many watch `user`'s share, for its label or its bar (`place`); who, under the
    /// pointer. Nothing while nobody does.
    pub(crate) fn render_watchers(&self, place: &'static str, user: UserId) -> Option<AnyElement> {
        let t = self.theme;
        let many = self.client.share_watchers(user)?.len();
        let words = self.share_watching_words(user).filter(|_| many > 0)?;
        let sign = div()
            .id(SharedString::from(format!("watchers-{place}-{user}")))
            .debug_selector(|| "watchers".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::NORMAL)
            .text_color(t.colors.muted)
            .child(icon(Icon::Show, 12.0, t.colors.muted))
            .child(many.to_string())
            .tooltip(Tooltip::builder(words, t));
        Some(sign.into_any_element())
    }
}

#[cfg(test)]
mod shell_tests;
