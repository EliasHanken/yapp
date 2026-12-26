//! Who watches something shared in your call: how many and who, under the pointer or while the
//! keys are on its tile. For a screen (#717) everyone in the call reads the same, and before
//! you open one it says that your name will show. Held for as long as they watch. Where the
//! server is from before this, nothing is said of a screen.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::UserId;

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::stage::Detail;
use crate::theme::Theme;
use crate::ui::tooltip::Tooltip;

/// Said before you open someone's share.
pub(crate) const YOUR_NAME_SHOWS: &str = "Everyone in the call sees that you watch.";
/// The same on the tile itself, where there's room.
pub(crate) const SHOWS_SHORT: &str = "Others see that you watch";

/// How you're named among those who watch.
const YOU: &str = "You";

/// How far above the tile's lower edge the names are: over its label.
const OVER_THE_LABEL: f32 = 32.0;

/// Those who watch one thing, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Watchers {
    /// You first, if you do.
    pub names: Vec<String>,
    /// Those whose apps are too old to say whether they watch: they may, unnamed.
    pub cant_say: Vec<String>,
}

impl Watchers {
    /// These, and everyone else would be known.
    pub(crate) fn named(names: Vec<String>) -> Watchers {
        Watchers {
            names,
            cant_say: Vec::new(),
        }
    }

    /// Everyone by name, however many: you should know who sees it. Where you share more than
    /// one thing, `what` says which.
    pub(crate) fn words(&self, what: Option<&str>) -> String {
        let what = what.map_or_else(String::new, |what| format!(" {what}"));
        let watch = match &self.names[..] {
            [] => format!("Nobody's watching{what} yet."),
            [you] if you == YOU => format!("You are watching{what}."),
            [one] => format!("{one} is watching{what}."),
            [first @ .., last] => {
                format!("{} and {last} are watching{what}.", first.join(", "))
            }
        };
        match &self.cant_say[..] {
            [] => watch,
            [one] => format!("{watch} {one}'s app is too old to say if they watch."),
            [first @ .., last] => format!(
                "{watch} The apps of {} and {last} are too old to say if they watch.",
                first.join(", ")
            ),
        }
    }

    /// Beside its name, with room for `detail`: by name where they fit, else how many.
    pub(crate) fn beside(&self, detail: Detail) -> Option<String> {
        Some(match (detail, &self.names[..]) {
            (Detail::Sign, _) => return None,
            // Someone may, so neither "nobody" nor a zero.
            (Detail::Label, []) if !self.cant_say.is_empty() => "?".to_owned(),
            (Detail::All, []) if !self.cant_say.is_empty() => "Not known for all".to_owned(),
            (Detail::Label, names) => names.len().to_string(),
            (Detail::All, []) => "Nobody's watching".to_owned(),
            (Detail::All, [one]) => one.clone(),
            (Detail::All, [one, two]) => format!("{one} and {two}"),
            (Detail::All, [one, two, more @ ..]) => {
                format!("{one}, {two} and {} more", more.len())
            }
        })
    }
}

impl Shell {
    /// Who watches `user`'s screen; `None` where that isn't known.
    pub(crate) fn share_watched_by(&self, user: UserId) -> Option<Watchers> {
        let me = self.client.user_id();
        let mut watchers = self.client.share_watchers(user)?;
        watchers.sort_by_key(|watcher| *watcher != me);
        let name = |watcher: &UserId| match *watcher == me {
            true => YOU.to_owned(),
            false => self.name_in_call(*watcher),
        };
        let cant_say = self.client.cant_say_they_watch().into_iter();
        Some(Watchers {
            names: watchers.iter().map(name).collect(),
            // They don't watch their own.
            cant_say: cant_say
                .filter(|other| *other != user)
                .map(|other| self.name_in_call(other))
                .collect(),
        })
    }
}

/// `watchers` beside the name of what they watch, with room for `detail`: all of them under
/// the pointer. Nothing where nobody watches something that isn't `yours`.
pub(crate) fn render_beside(
    watchers: &Watchers,
    yours: bool,
    detail: Detail,
    t: &Theme,
) -> Option<AnyElement> {
    if watchers.names.is_empty() && !yours {
        return None;
    }
    let muted = t.colors.muted;
    let sign = div()
        .id("watched-by")
        .debug_selector(|| "watched-by".into())
        // How many is a figure: whole, and the name gives way.
        .map(|d| match detail {
            Detail::Label => d.flex_none(),
            _ => d.min_w_0(),
        })
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(muted)
        .child(icon(Icon::Show, 12.0, muted))
        .child(
            div()
                .when(detail != Detail::Label, |d| d.min_w_0().truncate())
                .child(watchers.beside(detail)?),
        )
        .tooltip(Tooltip::builder(watchers.words(None), *t));
    Some(sign.into_any_element())
}

/// `words` over the label of the tile this is put into, while the keys are on that.
pub(crate) fn render_while_it_has_keys(words: String, t: &Theme) -> AnyElement {
    let c = t.colors;
    let words = div()
        .debug_selector(|| "words-by-keys".into())
        .child(SharedString::from(words));
    div()
        .id("words-by-keys")
        // Only so that it knows of the keys on the tile around it.
        .focusable()
        .tab_stop(false)
        .absolute()
        .left(Theme::space(2))
        .right(Theme::space(2))
        .bottom(px(OVER_THE_LABEL))
        .flex()
        .child(
            div()
                .max_w_full()
                .px(Theme::space(2))
                .py(px(3.0))
                .rounded(px(t.radius.sm))
                .bg(c.toast)
                .text_size(px(t.size.caption))
                .text_color(c.toast_text)
                .child(words),
        )
        .invisible()
        .in_focus(|s| s.visible())
        .into_any_element()
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn everyone_who_watches_is_named() {
        let words = |list: &[&str]| Watchers::named(names(list)).words(None);
        assert_eq!(words(&[]), "Nobody's watching yet.");
        assert_eq!(words(&["Bob"]), "Bob is watching.");
        assert_eq!(words(&["You"]), "You are watching.");
        assert_eq!(
            words(&["Bob", "Ida", "Ola", "Per"]),
            "Bob, Ida, Ola and Per are watching."
        );
        let of = Watchers::named(names(&["Bob"])).words(Some("your screen"));
        assert_eq!(of, "Bob is watching your screen.");
    }

    #[test]
    fn whoever_cant_say_is_named_too() {
        let words = |list: &[&str]| {
            let cant_say = names(list);
            let names = names(&["Bob"]);
            Watchers { names, cant_say }.words(None)
        };
        assert_eq!(
            words(&["Ida"]),
            "Bob is watching. Ida's app is too old to say if they watch."
        );
        assert_eq!(
            words(&["Ida", "Ola"]),
            "Bob is watching. The apps of Ida and Ola are too old to say if they watch."
        );
    }

    #[test]
    fn beside_a_name_they_are_said_as_far_as_there_is_room() {
        let all = ["Ada", "Bo", "Mira", "Tom"];
        let said = |n, detail| Watchers::named(names(&all[..n])).beside(detail);
        assert_eq!(said(0, Detail::All).as_deref(), Some("Nobody's watching"));
        assert_eq!(said(1, Detail::All).as_deref(), Some("Ada"));
        assert_eq!(said(2, Detail::All).as_deref(), Some("Ada and Bo"));
        assert_eq!(said(4, Detail::All).as_deref(), Some("Ada, Bo and 2 more"));
        assert_eq!(said(4, Detail::Label).as_deref(), Some("4"));
        assert_eq!(said(4, Detail::Sign), None);

        // Someone may watch unnamed: that isn't nobody.
        let maybe = Watchers {
            names: Vec::new(),
            cant_say: names(&["Ida"]),
        };
        assert_eq!(
            maybe.beside(Detail::All).as_deref(),
            Some("Not known for all")
        );
        assert_eq!(maybe.beside(Detail::Label).as_deref(), Some("?"));
    }
}
