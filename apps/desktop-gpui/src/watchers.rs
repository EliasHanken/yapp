//! Who watches something shared in your call: how many and who, under the pointer or while the
//! keys are on its tile. For a screen (#717) everyone in the call reads the same, and before
//! you open one it says that your name will show. Held for as long as they watch. Where the
//! server is from before this, nothing is said of a screen.
//!
//! That nobody watches is said only where it's known. An app from before this can't say
//! whether it watches, and just after a restart of the server someone who does may not be
//! back yet: then that comes first, before the names there are.

use gpui::{
    Anchor, AnyElement, App, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    anchored, deferred, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::ShareId;
use yapp_domain::{UserId, only_whats_drawn};
use yapp_protocol::http::UserDto;

use crate::calls::person_name;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::stage::{Detail, TileSize};
use crate::theme::Theme;
use crate::ui::tooltip::Tooltip;

/// Said before you open someone's share.
pub(crate) const YOUR_NAME_SHOWS: &str = "Everyone in the call sees that you watch.";
/// The same on the tile itself, where there's room.
pub(crate) const SHOWS_SHORT: &str = "Others see that you watch";

/// How you're named among those who watch.
pub(crate) const YOU: &str = "You";
/// Said where nobody watches.
const NOBODY: &str = "Nobody";
/// Said beside a tile's name where that isn't known.
const NOT_YET: &str = "Not known yet";
const NOT_FOR_ALL: &str = "Not known for all";
/// What nobody goes by here ([`name_of`]): what is said in place of a name, and what reads
/// the same.
const OURS: [&str; 13] = [
    NOBODY,
    "Nobody's watching",
    "Nobody's listening",
    "No one",
    "None",
    YOU,
    "Everyone",
    "Everybody",
    "Someone",
    "Somebody",
    NOT_YET,
    NOT_FOR_ALL,
    "Not known",
];

/// How far above the tile's lower edge the names are: over its label.
const OVER_THE_LABEL: f32 = 32.0;
/// Longer words than this go on to another line.
const WIDEST: f32 = 300.0;
/// How far from the window's edges they stay.
const MARGIN: Pixels = px(8.0);

/// What they do with what's shared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Doing {
    #[default]
    Watch,
    /// To only a sound (`listen_together.rs`).
    Listen,
}

impl Doing {
    fn word(self) -> &'static str {
        match self {
            Doing::Watch => "watch",
            Doing::Listen => "listen",
        }
    }
}

/// Those who watch one thing, or listen to it, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Watchers {
    /// You first, if you do.
    pub names: Vec<String>,
    /// Those whose apps are too old to say whether they watch: they may, unnamed.
    pub cant_say: Vec<String>,
    /// The server restarted a moment ago, and someone who watches may not be back to say so.
    pub coming_back: bool,
    pub doing: Doing,
}

impl Watchers {
    /// These, and everyone else would be known.
    pub(crate) fn named(names: Vec<String>) -> Watchers {
        Watchers {
            names,
            ..Watchers::default()
        }
    }

    /// Those who are named, and that more may be on their way back. `what` as in
    /// [`Self::words`], with a space before it.
    fn who(&self, what: &str) -> [Option<String>; 2] {
        let word = self.doing.word();
        let known = (!self.names.is_empty()).then(|| {
            let are = match &self.names[..] {
                [one] if one != YOU => "is",
                _ => "are",
            };
            format!(
                "{} {are} {word}ing{what}.",
                self.at_least(listed(&self.names))
            )
        });
        let not_yet = self.coming_back.then(|| match known {
            Some(_) => "Not known yet who else is.".to_owned(),
            None => format!("Not known yet who's {word}ing{what}."),
        });
        [known, not_yet]
    }

    /// Who may hear it without having pressed Listen, in few words: for a line with little
    /// room, before [`Self::briefly`].
    pub(crate) fn may_hear_it(&self) -> Option<String> {
        if self.doing != Doing::Listen {
            return None;
        }
        let who = match &self.cant_say[..] {
            [] => return None,
            [one, two, _, ..] => format!("{one}, {two} and {} more", self.cant_say.len() - 2),
            few => listed(few),
        };
        Some(format!("{who} may hear it too"))
    }

    /// Who listens, for beside [`Self::may_hear_it`], which says the rest.
    pub(crate) fn briefly(&self) -> Option<String> {
        if self.cant_say.is_empty() {
            return Some(self.words(None));
        }
        let who: Vec<String> = self.who("").into_iter().flatten().collect();
        (!who.is_empty()).then(|| who.join(" "))
    }

    /// Everyone by name, however many: you should know who sees it. Where you share more than
    /// one thing, `what` says which.
    pub(crate) fn words(&self, what: Option<&str>) -> String {
        let word = self.doing.word();
        // There is one thing to listen to.
        let what = what.filter(|_| self.doing == Doing::Watch);
        let what = what.map_or_else(String::new, |what| format!(" {what}"));
        let [known, not_yet] = self.who(&what);
        let too_old = match (&self.cant_say[..], &known, self.coming_back) {
            ([], ..) => None,
            (_, None, false) => Some(format!(
                "Not known for all: {} to say if they {word}{what}.{}",
                self.too_old("the"),
                self.they_may()
            )),
            _ => self.who_cant_say(),
        };
        let all: Vec<String> = [known, not_yet, too_old].into_iter().flatten().collect();
        match all.is_empty() {
            true => format!("{NOBODY}'s {word}ing{what} yet."),
            false => all.join(" "),
        }
    }

    /// Those whose apps are too old to say so, if there are any.
    pub(crate) fn who_cant_say(&self) -> Option<String> {
        let word = self.doing.word();
        let too_old = self.too_old("The");
        (!self.cant_say.is_empty())
            .then(|| format!("{too_old} to say if they {word}.{}", self.they_may()))
    }

    fn too_old(&self, the: &str) -> String {
        match &self.cant_say[..] {
            [one] => format!("{one}'s app is too old"),
            several => format!("{the} apps of {} are too old", listed(several)),
        }
    }

    /// Such an app may play a sound shared alone without anyone having pressed Listen.
    fn they_may(&self) -> &'static str {
        match self.doing {
            Doing::Watch => "",
            Doing::Listen => " They may hear it.",
        }
    }

    /// Whether someone may watch who isn't named.
    pub(crate) fn may_be_more(&self) -> bool {
        self.coming_back || !self.cant_say.is_empty()
    }

    /// `names`, and that there may be more, if so.
    fn at_least(&self, names: String) -> String {
        if !self.may_be_more() {
            return names;
        }
        match names
            .strip_prefix(YOU)
            .filter(|_| self.names.first().is_some_and(|name| name == YOU))
        {
            Some(rest) => format!("At least you{rest}"),
            None => format!("At least {names}"),
        }
    }

    /// Beside its name, with room for `detail`: by name where they fit, else how many.
    pub(crate) fn beside(&self, detail: Detail) -> Option<String> {
        Some(match (detail, &self.names[..]) {
            (Detail::Sign, _) => return None,
            // Someone may, so neither "nobody" nor a zero.
            (Detail::Label, []) if self.may_be_more() => "?".to_owned(),
            (Detail::Label, names) if self.may_be_more() => format!("{}+", names.len()),
            (Detail::Label, names) => names.len().to_string(),
            (Detail::All, []) if self.coming_back => NOT_YET.to_owned(),
            (Detail::All, []) if self.may_be_more() => NOT_FOR_ALL.to_owned(),
            (Detail::All, []) => format!("{NOBODY}'s {}ing", self.doing.word()),
            (Detail::All, [one, two, more @ ..]) if !more.is_empty() => {
                self.at_least(format!("{one}, {two} and {} more", more.len()))
            }
            (Detail::All, few) => self.at_least(listed(few)),
        })
    }
}

/// "Ada, Bo and Mira".
pub(crate) fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What `user` is called among those who watch: by their username if their name is one of
/// [`OURS`], which would make a false sentence of it.
pub(crate) fn name_of(user: Option<&UserDto>) -> String {
    let name = person_name(user);
    // However it's written: "NO-ONE" reads as "no one", and what isn't drawn doesn't count.
    let read = |words: &str| -> String {
        let drawn = only_whats_drawn(words);
        let letters = drawn.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let name_reads = read(&name);
    let taken = OURS.iter().any(|ours| read(ours) == name_reads);
    match user.filter(|_| taken) {
        // With its sign, as it may be the same word.
        Some(user) => format!("@{}", user.username),
        None => name,
    }
}

impl Shell {
    /// What `user` is called where it says who watches.
    pub(crate) fn name_of_watcher(&self, user: UserId) -> String {
        name_of(self.client.known_user(user).as_ref())
    }

    /// Who watches `share`; `None` where that isn't known.
    pub(crate) fn share_watched_by(&self, share: ShareId) -> Option<Watchers> {
        let watchers = self.client.share_watchers(share)?;
        Some(self.taking(share.user, watchers, Doing::Watch))
    }

    /// These `watchers` of what `user` shares, or those who listen to it, by name.
    pub(crate) fn taking(&self, user: UserId, mut watchers: Vec<UserId>, doing: Doing) -> Watchers {
        let me = self.client.user_id();
        watchers.sort_by_key(|watcher| *watcher != me);
        let name = |watcher: &UserId| match *watcher == me {
            true => YOU.to_owned(),
            false => self.name_of_watcher(*watcher),
        };
        let cant_say = self.client.cant_say_they_watch().into_iter();
        Watchers {
            names: watchers.iter().map(name).collect(),
            // They don't watch their own.
            cant_say: cant_say
                .filter(|other| *other != user)
                .map(|other| self.name_of_watcher(other))
                .collect(),
            coming_back: self.client.watchers_coming_back(),
            doing,
        }
    }
}

/// `watchers` beside the name of what they watch, with room for `detail`: all of them under
/// the pointer. Nothing where nobody is named for something that isn't `yours`.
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

/// `words` by the tile of `size` that this is put into, while the keys are on that (`tile`): over its
/// label, or above it where it has none. They lie over what's around the tile, so they're
/// whole however small it is.
pub(crate) fn render_while_it_has_keys(
    words: String,
    tile: Option<FocusHandle>,
    size: TileSize,
    t: &Theme,
) -> AnyElement {
    let up = match size.detail() {
        Detail::Sign => size.height + 4.0,
        Detail::Label | Detail::All => OVER_THE_LABEL,
    };
    div()
        .absolute()
        .left(Theme::space(2))
        .bottom(px(up))
        .child(WordsByKeys {
            words: words.into(),
            tile,
            theme: *t,
        })
        .into_any_element()
}

/// [`render_while_it_has_keys`]: that it's the keys is known only once there's a window.
#[derive(IntoElement)]
struct WordsByKeys {
    words: SharedString,
    /// What has the keys while they're on the tile.
    tile: Option<FocusHandle>,
    theme: Theme,
}

impl RenderOnce for WordsByKeys {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        // A press leaves the keys on the tile, and these would stay in the way.
        let on_it = self.tile.is_some_and(|tile| tile.is_focused(window));
        if !on_it || !window.last_input_was_keyboard() {
            return div().into_any_element();
        }
        let t = self.theme;
        let words = div()
            .debug_selector(|| "words-by-keys".into())
            .px(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .bg(t.colors.toast)
            .text_size(px(t.size.caption))
            .text_color(t.colors.toast_text)
            .child(self.words);
        let shown = div().max_w(px(WIDEST)).child(words);
        let by_the_tile = anchored()
            .anchor(Anchor::BottomLeft)
            .snap_to_window_with_margin(MARGIN)
            .child(shown);
        deferred(by_the_tile).with_priority(1).into_any_element()
    }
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
    fn whoever_may_hear_a_sound_unasked_is_said_to() {
        let words = |list: &[&str], cant_say: &[&str]| {
            Watchers {
                names: names(list),
                cant_say: names(cant_say),
                coming_back: false,
                doing: Doing::Listen,
            }
            .words(Some("a sound"))
        };
        assert_eq!(words(&[], &[]), "Nobody's listening yet.");
        assert_eq!(words(&["You", "Bo"], &[]), "You and Bo are listening.");
        assert_eq!(
            words(&["Bo"], &["Ida"]),
            "At least Bo is listening. Ida's app is too old to say if they listen. They may \
             hear it."
        );
        assert_eq!(
            words(&[], &["Ida", "Ola"]),
            "Not known for all: the apps of Ida and Ola are too old to say if they listen. \
             They may hear it."
        );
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

    fn with_old_apps(watching: &[&str], cant_say: &[&str]) -> Watchers {
        Watchers {
            cant_say: names(cant_say),
            ..Watchers::named(names(watching))
        }
    }

    fn just_restarted(watching: &[&str], cant_say: &[&str]) -> Watchers {
        Watchers {
            coming_back: true,
            ..with_old_apps(watching, cant_say)
        }
    }

    /// That it isn't all comes first: the rest can be cut off.
    #[test]
    fn whoever_cant_say_is_named_too_and_that_it_isnt_all_comes_first() {
        let words = |watching: &[&str], cant_say: &[&str], what| {
            with_old_apps(watching, cant_say).words(what)
        };
        assert_eq!(
            words(&[], &["Ida"], None),
            "Not known for all: Ida's app is too old to say if they watch."
        );
        assert_eq!(
            words(&[], &["Ida", "Ola"], Some("your screen")),
            "Not known for all: the apps of Ida and Ola are too old to say if they watch \
             your screen."
        );
        assert_eq!(
            words(&["Bob"], &["Ida"], Some("your screen")),
            "At least Bob is watching your screen. Ida's app is too old to say if they watch."
        );
        assert_eq!(
            words(&["You"], &["Ida"], None),
            "At least you are watching. Ida's app is too old to say if they watch."
        );
        assert_eq!(
            words(&["You", "Bob"], &["Ida", "Ola"], None),
            "At least you and Bob are watching. The apps of Ida and Ola are too old to say \
             if they watch."
        );
    }

    #[test]
    fn just_after_a_restart_it_isnt_known_who_else_watches() {
        let words = |watching: &[&str], cant_say: &[&str]| {
            just_restarted(watching, cant_say).words(Some("your screen"))
        };
        assert_eq!(words(&[], &[]), "Not known yet who's watching your screen.");
        assert_eq!(
            words(&["Bob"], &[]),
            "At least Bob is watching your screen. Not known yet who else is."
        );
        assert_eq!(
            words(&[], &["Ida"]),
            "Not known yet who's watching your screen. Ida's app is too old to say if they watch."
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
        let both = |maybe: Watchers| {
            [Detail::All, Detail::Label].map(|detail| maybe.beside(detail).expect("said"))
        };
        assert_eq!(
            both(with_old_apps(&[], &["Ida"])),
            ["Not known for all", "?"]
        );
        assert_eq!(both(just_restarted(&[], &["Ida"])), ["Not known yet", "?"]);
        assert_eq!(
            both(with_old_apps(&["Ada"], &["Ida"])),
            ["At least Ada", "1+"]
        );
        assert_eq!(
            both(with_old_apps(&["You"], &["Ida"])),
            ["At least you", "1+"]
        );
        assert_eq!(
            both(just_restarted(&all, &[])),
            ["At least Ada, Bo and 2 more", "4+"]
        );
    }
}
