//! One calm sign for everything of yours that others see: a slim line at the top of the main
//! area, wherever you are in the app but where your own tiles say it already (`in_sight.rs`).
//! It says what goes out and into which call, how many watch, and what may not be as you think:
//! that others see YAPP, or don't hear your sound. Its icons turn your share's sound on and
//! off, switch what it shows, and stop it; with several they ask which. The rest is behind ⋯,
//! with who watches and a Stop for each; a right-click on the line opens the same, and a press
//! on what it names goes to the call.
//! While only a picture is in the window (`watch_and_talk/over_picture.rs`), the sign is small
//! and lies in its corner.
//!
//! What asks or tells you something once stays a strip of its own: the question before a
//! terminal is shared, and why something ended.
//!
//! First as plain decisions ([`Sign`]), then the views.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{
    AppInShare, OnlySound, ScreenShare, ShareId, ShareTarget, SoundOf, YourTerminal,
};
use yapp_protocol::share::{ShareKind, ShareSlot};

use crate::aside::words::listed;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::only_sound::{SOUND_RECORDING_SETTINGS, Trouble, the_sound_of};
use crate::screen_lock::TellsOfLocks;
use crate::share::{SWITCH, SWITCH_ICON};
use crate::share_sound::{SECOND_IS_SILENT, SoundSwitch, without_sound};
use crate::shell::Shell;
use crate::stage::{Brings, TileId};
use crate::terminals::UNNOTICED;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::ui::tooltip::Tooltip;
use crate::watchers::Watchers;
use crate::watching::what_it_is;

mod in_sight;

pub(crate) use in_sight::{InSight, LEAST, says_it_all};

/// Something of yours that others can see or hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Yours {
    Screen(ShareSlot),
    Terminal,
    /// Of a program, without a picture.
    Sound,
}

/// What is known of a screen or window you share.
pub(crate) struct YourScreen<'a> {
    pub slot: ShareSlot,
    pub share: &'a ScreenShare,
    /// What you picked in the app's own picker; the system's doesn't say.
    pub title: Option<&'a str>,
    /// What it is ([`crate::watching::kind_of_yours`]), as on its tile.
    pub kind: Option<ShareKind>,
    pub sound: Option<&'a SoundOf>,
    /// Who watches it, where that's known.
    pub watched_by: Option<Watchers>,
    /// Whether the app can close the system's picker (macOS: no).
    pub picker_closes: bool,
    /// Whether others can see YAPP in it, where there's something to say of that.
    pub app: Option<AppInShare>,
    /// Whether it could show something else now.
    pub may_switch: bool,
    /// What it's about to show instead.
    pub switching: Option<ShareTarget>,
}

/// Whether others can see YAPP in what you share. The first of these that goes for one of
/// your shares goes for all you share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum YappSeen {
    Yes,
    /// The desktop's picker on Linux doesn't say whether a whole screen was picked.
    Maybe,
    No,
}

impl YappSeen {
    fn of(app: AppInShare, target: ShareTarget, os: &str) -> YappSeen {
        match (app, target) {
            (AppInShare::LeftOut, _) => YappSeen::No,
            (AppInShare::Seen, ShareTarget::SystemPicker) if os == "linux" => YappSeen::Maybe,
            (AppInShare::Seen, _) => YappSeen::Yes,
        }
    }

    /// Whether it may not be as you think, and is said where you look.
    pub(crate) fn warns(self) -> bool {
        self != YappSeen::No
    }

    /// In the line, whole at any width: cut, one could be taken for another.
    pub(crate) fn short(self) -> &'static str {
        match self {
            YappSeen::Yes => "YAPP visible",
            YappSeen::Maybe => "YAPP may be visible",
            YappSeen::No => "YAPP hidden",
        }
    }

    /// In the menu and for a screen reader, with what that covers.
    pub(crate) fn whole(self) -> &'static str {
        match self {
            YappSeen::Yes => {
                "Others can see YAPP in what you share, with the chats and names in it."
            }
            YappSeen::Maybe => "If you share a whole screen, others can see YAPP on it.",
            YappSeen::No => {
                "Others can't see YAPP's own windows. Notifications and game windows still show."
            }
        }
    }
}

/// The sound you share without a picture, and who listens, where that's known.
pub(crate) struct YourSound<'a> {
    pub sound: &'a OnlySound,
    pub heard_by: Option<Watchers>,
}

impl YourSound<'_> {
    /// None at all.
    #[cfg(test)]
    const NONE: YourSound<'static> = YourSound {
        sound: &OnlySound::Off,
        heard_by: None,
    };
}

/// One thing of yours, on its way out, out, or on its way back.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    of: Yours,
    /// Of a screen or window: which it is.
    kind: Option<ShareKind>,
    stage: Stage,
    /// What is on its way in its place, in a sentence.
    next: Option<&'static str>,
    /// The word on the button that ends it, if you can now.
    ends: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    /// Others can see it. What it's called, and who does, by name, where that's known.
    Out {
        name: Option<String>,
        taken_by: Option<Watchers>,
    },
    /// Not yet, in a sentence.
    Between(String),
    /// Not for long any more, in a sentence.
    Ending(String),
}

/// How far one thing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum At {
    Coming,
    Out,
    Ending,
}

impl Stage {
    fn at(&self) -> At {
        match self {
            Stage::Out { .. } => At::Out,
            Stage::Between(_) => At::Coming,
            Stage::Ending(_) => At::Ending,
        }
    }
}

/// How many watch or listen, each counted once, and whether there may be more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HowMany {
    pub known: usize,
    pub maybe_more: bool,
}

impl HowMany {
    fn words(self) -> String {
        match (self.known, self.maybe_more) {
            (0, true) => "?".to_owned(),
            (known, true) => format!("{known}+"),
            (known, false) => known.to_string(),
        }
    }
}

/// What ends one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct End {
    pub of: Yours,
    /// In a menu, where there's one for each.
    pub words: String,
    /// What it's called, if that's known and it's out.
    pub name: Option<String>,
}

/// A share that could show something else now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Switchable {
    pub slot: ShareSlot,
    /// In a menu; beside another it says which.
    pub words: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sign {
    pub line: String,
    /// What the line names: the one thing that's out, or how many. `None` while nothing is.
    pub title: Option<String>,
    /// What is on its way in or out, in sentences.
    pub between: Option<String>,
    /// Everything of yours, and how far each is.
    pub parts: Vec<(Yours, At)>,
    /// How many watch and listen, where that's known.
    pub how_many: Option<HowMany>,
    /// Who watches and listens, where that's known.
    pub watching: Option<String>,
    /// Who may hear your sound unasked, in few words.
    pub may_hear: Option<String>,
    /// The rest of `watching`, for beside that.
    pub briefly: Option<String>,
    /// Why the others hear nothing of your sound.
    pub trouble: Option<Trouble>,
    /// Whether others can see YAPP in what you share.
    pub yapp: Option<YappSeen>,
    /// Whether others can see something now.
    pub out: bool,
    /// What it's of; of the first, when it's several.
    pub of: Yours,
    /// The words on its button, which ends all of [`Sign::ends`].
    pub stop: Option<&'static str>,
    pub ends: Vec<End>,
    pub switches: Vec<Switchable>,
}

impl YourScreen<'_> {
    /// A window by its title, a screen by its name; from the system's picker, the app whose
    /// sound could go along. `None`: only what it is, is known.
    fn name(&self) -> Option<String> {
        self.share.target()?;
        match (self.kind, self.title, self.sound) {
            (Some(ShareKind::Window), Some(title), _) => Some(format!("“{title}”")),
            (_, Some(title), _) => Some(title.to_owned()),
            (_, None, Some(SoundOf::App(Some(app)))) => Some(app.clone()),
            _ => None,
        }
    }

    fn yapp(&self) -> Option<YappSeen> {
        match *self.share {
            ScreenShare::On(target) => Some(YappSeen::of(self.app?, target, std::env::consts::OS)),
            _ => None,
        }
    }

    fn part(&self) -> Option<Part> {
        let between = |words: String| Stage::Between(words);
        let (stage, ends) = match *self.share {
            ScreenShare::On(_) => {
                let out = Stage::Out {
                    name: self.name(),
                    taken_by: self.watched_by.clone(),
                };
                (out, Some("Stop sharing"))
            }
            // A picker the app can't close (macOS's) is cancelled there, not here.
            ScreenShare::Starting(ShareTarget::SystemPicker) if !self.picker_closes => {
                let words = "Choose what to share in the system's picker, or cancel it there";
                (between(words.to_owned()), None)
            }
            ScreenShare::Starting(ShareTarget::SystemPicker) => {
                let words = "Choose what to share in the system's picker";
                (between(words.to_owned()), Some("Cancel"))
            }
            ScreenShare::Starting(_) => {
                let words = match self.name() {
                    Some(name) => format!("Starting to share {name}…"),
                    None => "Starting your share…".to_owned(),
                };
                (between(words), Some("Cancel"))
            }
            ScreenShare::Stopping => (Stage::Ending("Stopping your share…".to_owned()), None),
            ScreenShare::Off | ScreenShare::Stopped(_) => return None,
        };
        let next = self.switching.map(words_of_switch);
        Some(Part {
            of: Yours::Screen(self.slot),
            kind: self.kind,
            stage,
            next,
            ends,
        })
    }
}

/// That `to` is on its way in place of what a share shows.
fn words_of_switch(to: ShareTarget) -> &'static str {
    match to {
        ShareTarget::SystemPicker => {
            "Choose what to show instead in the system's picker, or cancel it there"
        }
        _ => "Switching to another screen or window…",
    }
}

/// Something a tile of yours says besides its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    /// It may not be as you think.
    pub warns: bool,
    pub short: &'static str,
    /// For a screen reader, and under the pointer.
    pub whole: String,
}

impl Said {
    pub(crate) fn render(&self, t: &Theme) -> AnyElement {
        let whole = SharedString::from(self.whole.clone());
        div()
            .id(self.short)
            .debug_selector(|| "said-on-tile".into())
            .role(Role::Status)
            .aria_label(whole.clone())
            .flex_none()
            .text_color(match self.warns {
                true => t.colors.warning,
                false => t.colors.muted,
            })
            .child(self.short)
            .tooltip(Tooltip::builder(whole, *t))
            .into_any_element()
    }
}

/// A row for each of your `screens` that could show something else. With two, by their names
/// where those tell them apart.
fn switches(screens: &[YourScreen<'_>]) -> Vec<Switchable> {
    let may: Vec<_> = screens.iter().filter(|screen| screen.may_switch).collect();
    let row = |screen: &YourScreen<'_>, words| Switchable {
        slot: screen.slot,
        words,
    };
    match may[..] {
        [one, two] => {
            let names = one.name().zip(two.name()).filter(|(one, two)| one != two);
            let words = match names {
                Some((one, two)) => [format!("Switch {one}…"), format!("Switch {two}…")],
                None => ["Switch the first share…", "Switch the second share…"].map(str::to_owned),
            };
            let [first, second] = words;
            vec![row(one, first), row(two, second)]
        }
        _ => (may.iter())
            .map(|screen| row(screen, SWITCH.to_owned()))
            .collect(),
    }
}

/// Your terminal, `watched_by` these. While it only asks, nothing of it is out: the question
/// stands by itself (`terminals.rs`).
fn terminal_part(yours: &YourTerminal, watched_by: Watchers) -> Option<Part> {
    let (stage, ends) = match yours {
        YourTerminal::Off | YourTerminal::Stopped(_) | YourTerminal::Asking => return None,
        YourTerminal::Starting => {
            let words = "Starting to share your terminal…".to_owned();
            (Stage::Between(words), Some("Cancel"))
        }
        YourTerminal::On { .. } => {
            let out = Stage::Out {
                name: Some("a terminal".to_owned()),
                taken_by: Some(watched_by),
            };
            (out, Some("Stop sharing"))
        }
        YourTerminal::Stopping => {
            let words = "Clearing your terminal from their screens…".to_owned();
            (Stage::Ending(words), None)
        }
    };
    Some(Part {
        of: Yours::Terminal,
        kind: None,
        stage,
        next: None,
        ends,
    })
}

impl YourSound<'_> {
    fn part(&self) -> Option<Part> {
        let what = the_sound_of(self.sound.of()?.name.as_deref());
        let (stage, ends) = match self.sound {
            OnlySound::On { .. } => {
                let out = Stage::Out {
                    name: Some(what),
                    taken_by: self.heard_by.clone(),
                };
                (out, "Stop sharing")
            }
            _ => (
                Stage::Between(format!("Starting to share {what}…")),
                "Cancel",
            ),
        };
        Some(Part {
            of: Yours::Sound,
            kind: None,
            stage,
            next: None,
            ends: Some(ends),
        })
    }
}

impl Part {
    /// "your terminal", as opposed to what else you share.
    fn yours(&self) -> String {
        match (self.of, self.kind) {
            (Yours::Screen(slot), Some(ShareKind::Screen | ShareKind::Window)) => {
                format!("your {}", what_it_is(self.kind, slot))
            }
            // The system's picker doesn't say which.
            (Yours::Screen(ShareSlot::First), _) => "your screen or window".to_owned(),
            (Yours::Screen(ShareSlot::Second), _) => "your second screen or window".to_owned(),
            (Yours::Terminal, _) => "your terminal".to_owned(),
            (Yours::Sound, _) => "a program's sound".to_owned(),
        }
    }

    /// What the line calls it alone.
    fn title(&self) -> String {
        match (&self.stage, self.of) {
            (
                Stage::Out {
                    name: Some(name), ..
                },
                Yours::Screen(_) | Yours::Sound,
            ) => capital(name.trim_matches(['“', '”'])),
            _ => capital(&self.yours()),
        }
    }

    /// What its row in a menu says, beside another's.
    fn end(&self) -> Option<End> {
        self.ends?;
        let words = match (&self.stage, self.of) {
            (Stage::Between(_) | Stage::Ending(_), _) => {
                format!("Don't share {}", self.yours())
            }
            (
                Stage::Out {
                    name: Some(name), ..
                },
                Yours::Screen(_) | Yours::Sound,
            ) => format!("Stop sharing {name}"),
            (Stage::Out { .. }, _) => format!("Stop sharing {}", self.yours()),
        };
        let name = match &self.stage {
            Stage::Out { name, .. } => name.clone(),
            Stage::Between(_) | Stage::Ending(_) => None,
        };
        Some(End {
            of: self.of,
            words,
            name,
        })
    }
}

/// `words` from a capital on.
fn capital(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters.as_str().chars()).collect()
}

/// The sign for all you share in `place`; `None` while others see nothing of yours and
/// nothing is on its way.
pub(crate) fn sign(
    screens: &[YourScreen<'_>],
    terminal: &YourTerminal,
    watched_by: Watchers,
    sound: &YourSound<'_>,
    place: &str,
) -> Option<Sign> {
    let parts: Vec<Part> = (screens.iter().filter_map(YourScreen::part))
        .chain(terminal_part(terminal, watched_by))
        .chain(sound.part())
        .collect();
    let several = parts.len() > 1;
    let mut names = Vec::new();
    let mut watching = Vec::new();
    let (mut may_hear, mut briefly) = (None, Vec::new());
    let mut between = Vec::new();
    for part in &parts {
        between.extend(part.next.map(str::to_owned));
        match &part.stage {
            Stage::Out { name, taken_by } => {
                names.push(name.clone().unwrap_or_else(|| part.yours()));
                let Some(by) = taken_by else {
                    continue;
                };
                let words = by.words(several.then(|| part.yours()).as_deref());
                match by.may_hear_it() {
                    Some(they) => {
                        may_hear = Some(they);
                        briefly.extend(by.briefly());
                    }
                    None => briefly.push(words.clone()),
                }
                watching.push(words);
            }
            Stage::Between(words) | Stage::Ending(words) => between.push(words.clone()),
        }
    }
    let is_out = |part: &&Part| part.stage.at() == At::Out;
    let title = match names.len() {
        0 => None,
        1 => parts.iter().find(is_out).map(Part::title),
        several => Some(format!("{several} shares")),
    };
    let switches = switches(screens);
    let out = !names.is_empty();
    let sharing = out.then(|| format!("Sharing {} in {place}", listed(&names)));
    let line = sharing.into_iter().chain(between.clone());
    let line = line.collect::<Vec<_>>();
    let ends: Vec<End> = parts.iter().filter_map(Part::end).collect();
    let stop = match &ends[..] {
        [] => None,
        [_] => parts.iter().find_map(|part| part.ends),
        // How many, so it doesn't promise your camera too.
        [_, _] => Some("Stop both"),
        [_, _, _] => Some("Stop all three"),
        _ => Some("Stop all four"),
    };
    let of = parts.first()?.of;
    Some(Sign {
        of,
        line: line.join(". "),
        title,
        between: (!between.is_empty()).then(|| between.join(". ")),
        parts: (parts.iter())
            .map(|part| (part.of, part.stage.at()))
            .collect(),
        how_many: None,
        watching: (!watching.is_empty()).then(|| watching.join(" ")),
        may_hear,
        briefly: (!briefly.is_empty()).then(|| briefly.join(" ")),
        trouble: Trouble::of(sound.sound),
        // Of all of them: seen in one, it's seen.
        yapp: screens.iter().filter_map(YourScreen::yapp).min(),
        out,
        stop,
        ends,
        switches,
    })
}

/// A row of the sign's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignAction {
    /// Send its sound along from now on, or not.
    Sound(bool),
    /// Where the system says who may record sound.
    Settings,
    Switch(ShareSlot),
    ShareAnother,
    Stop(Yours),
    StopAll,
}

/// Which of the line's menus is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignMenuOf {
    /// All there is to know and do.
    All,
    /// Which of two shares to switch.
    Switch,
    /// Which of several things to stop, or all.
    Stop,
}

/// What there is to know about what you share, in the menu, in this order.
fn notes(
    sign: &Sign,
    sound: Option<&SoundSwitch>,
    others: [Option<&'static str>; 3],
) -> Vec<String> {
    let sound = sound.and_then(|sound| sound.note.clone());
    let others = others.into_iter().flatten().map(str::to_owned);
    let trouble = sign.trouble.map(|trouble| trouble.whole().to_owned());
    let yapp = sign.yapp.map(|seen| seen.whole().to_owned());
    (trouble.into_iter())
        .chain(yapp)
        .chain(sign.watching.clone())
        .chain(sound)
        .chain(others)
        .collect()
}

impl Shell {
    /// The sign for what you share now.
    pub(crate) fn your_sign(&self) -> Option<Sign> {
        let place = (self.client.my_voice_channel()).map(|channel| self.call_name(channel));
        let terminal = self.client.your_terminal();
        let watchers = match &terminal {
            YourTerminal::On { watchers } => &watchers[..],
            _ => &[],
        };
        let sound = self.client.your_share_sound();
        let support = self.client.share_support();
        let me = self.client.user_id();
        let target = |slot| self.client.your_share(slot).target();
        let kind = |slot| self.your_kind(slot, target(slot)?);
        let first = YourScreen {
            slot: ShareSlot::First,
            share: &self.client.your_share(ShareSlot::First),
            title: target(ShareSlot::First).and_then(|of| self.your_share.name_of(of)),
            kind: kind(ShareSlot::First),
            sound: sound.as_ref().map(|sound| &sound.of),
            picker_closes: support.picker_closes,
            app: self.client.app_in_share(ShareSlot::First),
            may_switch: self.may_switch(ShareSlot::First),
            switching: self.client.switching_share(ShareSlot::First),
            watched_by: self.share_watched_by(me.into()),
        };
        let second = YourScreen {
            slot: ShareSlot::Second,
            share: &self.client.your_share(ShareSlot::Second),
            title: target(ShareSlot::Second).and_then(|of| self.your_second_share.name_of(of)),
            kind: kind(ShareSlot::Second),
            // It has none, so nothing is known by it.
            sound: None,
            picker_closes: support.picker_closes,
            watched_by: self.share_watched_by(ShareId::new(me, ShareSlot::Second)),
            app: self.client.app_in_share(ShareSlot::Second),
            may_switch: self.may_switch(ShareSlot::Second),
            switching: self.client.switching_share(ShareSlot::Second),
        };
        let alone = YourSound {
            sound: &self.client.only_sound(),
            heard_by: self.heard_by(self.client.user_id()),
        };
        let watched_by = watchers.iter().map(|u| self.name_of_watcher(*u)).collect();
        sign(
            &[first, second],
            &terminal,
            Watchers::named(watched_by),
            &alone,
            place.as_deref().unwrap_or("your call"),
        )
        .map(|sign| Sign {
            how_many: self.how_many_take(&sign),
            ..sign
        })
    }

    /// How many watch or listen to what's out of `sign`; `None` where nothing is known of it.
    fn how_many_take(&self, sign: &Sign) -> Option<HowMany> {
        let me = self.client.user_id();
        let out = sign.parts.iter().filter(|(_, at)| *at == At::Out);
        let mut who = HashSet::new();
        let (mut known, mut maybe_more) = (false, false);
        for (of, _) in out {
            let (watchers, by) = match of {
                Yours::Screen(slot) => {
                    let share = ShareId::new(me, *slot);
                    (
                        self.client.share_watchers(share),
                        self.share_watched_by(share),
                    )
                }
                Yours::Terminal => match self.client.your_terminal() {
                    YourTerminal::On { watchers } => (Some(watchers), None),
                    _ => (None, None),
                },
                Yours::Sound => {
                    let mut sounds = self.client.only_sounds().into_iter();
                    let sound = sounds.find(|sound| sound.user_id == me);
                    (sound.map(|sound| sound.listeners), self.heard_by(me))
                }
            };
            known |= watchers.is_some();
            who.extend(watchers.into_iter().flatten());
            maybe_more |= by.is_some_and(|by| by.may_be_more());
        }
        known.then_some(HowMany {
            known: who.len(),
            maybe_more,
        })
    }

    /// Whether others can see YAPP in your share in `slot`, where there's something to say of
    /// that.
    pub(crate) fn yapp_seen_in(&self, slot: ShareSlot) -> Option<YappSeen> {
        let ScreenShare::On(target) = self.client.your_share(slot) else {
            return None;
        };
        let app = self.client.app_in_share(slot)?;
        Some(YappSeen::of(app, target, std::env::consts::OS))
    }

    /// End `what` of yours, or call it off.
    pub(crate) fn end_yours(&mut self, what: Yours, cx: &mut Context<Self>) {
        match what {
            Yours::Screen(slot) => self.stop_share(slot, cx),
            Yours::Terminal => {
                self.client.stop_terminal();
                cx.notify();
            }
            Yours::Sound => self.stop_only_sound(cx),
        }
    }

    /// The sign's button: everything of yours that others see, or soon would.
    pub(crate) fn stop_all_yours(&mut self, cx: &mut Context<Self>) {
        for end in self.your_sign().into_iter().flat_map(|sign| sign.ends) {
            self.end_yours(end.of, cx);
        }
    }

    /// At the top of the main area, wherever you are.
    pub(crate) fn render_your_sign(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sign = self.your_sign()?;
        let c = self.theme.colors;
        let sound = self.your_sound_switch();
        let bar = div()
            .id("sharing-bar")
            .debug_selector(|| "sharing-bar".into())
            .role(Role::Region)
            .aria_label(SharedString::from(sign.line.clone()))
            .when_some(sign.watching.clone(), |d, w| d.aria_description(w))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, press, window, cx| {
                    cx.stop_propagation();
                    this.sign_menu
                        .right_clicked(SignMenuOf::All, press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.sign_menu.keyed(SignMenuOf::All, window, cx);
                cx.notify();
            }))
            .flex_none()
            .h(px(LINE_HIGH))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .border_b_1()
            .border_color(c.line)
            .text_size(px(self.theme.size.small))
            .child(self.render_sign_words(&sign, cx))
            .children(
                sound
                    .as_ref()
                    .map(|s| self.render_sound_switch("sharing-sound", s, cx)),
            )
            .children(self.render_switch(&sign, cx))
            .child(self.render_sign_more(&sign, sound.as_ref(), cx))
            .children(self.render_stop(&sign, cx));
        Some(bar.into_any_element())
    }

    /// What the line says, from the left: what's out and where, how many watch, what may not
    /// be as you think, and what's on its way.
    fn render_sign_words(&self, sign: &Sign, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let c = t.colors;
        let glyph = match (sign.of, sign.out) {
            (Yours::Screen(_), true) => Icon::Sharing,
            (Yours::Screen(_), false) => Icon::Share,
            (Yours::Terminal, true) => Icon::TerminalShared,
            (Yours::Terminal, false) => Icon::Terminal,
            (Yours::Sound, _) => Icon::Sounds,
        };
        let ink = if sign.out { c.accent } else { c.muted };
        let title = (sign.title.clone()).map(|title| self.render_sign_title(title, sign, cx));
        let many = sign.how_many.map(|many| {
            let glyph = match sign.of {
                Yours::Sound => Icon::Listening,
                _ => Icon::Show,
            };
            let who = sign.watching.clone().unwrap_or_default();
            div()
                .id("sharing-with")
                .debug_selector(|| "sharing-with".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .text_color(c.muted)
                .child(icon(glyph, 14.0, c.muted))
                .child(many.words())
                .tooltip(Tooltip::builder(who, t))
        });
        // What may not be as you think: in few words, and whole under the pointer.
        let warning = |id: &'static str, short: String, whole: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Status)
                .aria_label(SharedString::from(whole.clone()))
                .text_color(c.warning)
                .child(short)
                .tooltip(Tooltip::builder(whole, t))
        };
        let trouble = sign.trouble.map(|trouble| {
            let whole = trouble.short().to_owned();
            let short = trouble.brief().to_owned();
            warning("sharing-trouble", short, whole).flex_none()
        });
        let yapp = sign.yapp.filter(|seen| seen.warns()).map(|seen| {
            let (short, whole) = (seen.short().to_owned(), seen.whole().to_owned());
            warning("sharing-yapp", short, whole).flex_none()
        });
        let may_hear = sign.may_hear.clone().map(|they| {
            let whole = sign.watching.clone().unwrap_or_else(|| they.clone());
            warning("may-hear-it", they, whole).min_w_0().truncate()
        });
        let between = sign.between.clone().map(|words| {
            div()
                .min_w_0()
                .truncate()
                .text_color(if sign.out { c.muted } else { c.text })
                .child(words)
        });
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(
                div()
                    .min_w(px(TITLE_LEAST))
                    // Gives way before what may not be as you think.
                    .flex_shrink(1e4)
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .when(title.is_none(), |d| d.min_w_0().flex_none())
                    .child(icon(glyph, 16.0, ink).flex_none())
                    .children(title),
            )
            .children(many)
            .children(trouble)
            .children(yapp)
            .children(may_hear)
            .children(between)
    }

    /// "Sharing Notes in lounge": a press on it goes to the call, where that isn't open.
    fn render_sign_title(
        &self,
        title: String,
        sign: &Sign,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let call = self.client.my_voice_channel();
        let call = call.map(|call| self.call_name(call));
        // Rather the name alone than all of it cut.
        let wide = self.room_of_the_page() >= ROOM_FOR_ALL;
        let place = call.clone().filter(|_| wide);
        let one = sign.parts.iter().filter(|(_, at)| *at == At::Out).count() == 1;
        let quiet = |words: SharedString| div().flex_none().text_color(c.muted).child(words);
        let named = div()
            .id("sharing-what")
            .debug_selector(|| "sharing-what".into())
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            // "3 shares" says that already.
            .children((wide && one).then(|| quiet("Sharing".into())))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(title),
            )
            .children(place.map(|place| {
                quiet(format!("in {place}").into())
                    .flex_shrink(1e3)
                    .min_w_0()
                    .truncate()
            }));
        let back = call.filter(|_| !self.call_in_view());
        let Some(call) = back else {
            return named.tooltip(Tooltip::builder(sign.line.clone(), t));
        };
        let back = format!("Back to the call in {call}");
        named
            .role(Role::Button)
            .aria_label(SharedString::from(back.clone()))
            .map(reachable)
            .px(Theme::space(1))
            .mx(-Theme::space(1))
            .h(px(t.layout.icon_button))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .tooltip(Tooltip::builder(format!("{}. {back}.", sign.line), t))
            .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)))
    }

    /// What ends it: one thing at once, and of several it asks which. What only starts is
    /// called off, in a word.
    fn render_stop(&self, sign: &Sign, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let words = sign.stop?;
        if !sign.out {
            let cancel = secondary_button("sharing-stop", words, &t)
                .debug_selector(|| "sharing-stop".into())
                .flex_none()
                .py(px(3.0))
                .on_click(cx.listener(|this, _, _, cx| this.stop_all_yours(cx)));
            return Some(cancel.into_any_element());
        }
        let several = sign.ends.len() > 1;
        let button = match several {
            true => IconButton::new("sharing-stop", Icon::StopSharing, "Stop sharing…"),
            false => IconButton::new("sharing-stop", Icon::StopSharing, words),
        };
        let button = match &sign.ends[..] {
            [only] if matches!(only.of, Yours::Screen(_)) => button.shortcut(keys::SHARE.shown()),
            _ => button,
        };
        let button = button.tint(t.colors.danger).build(&t).on_click(cx.listener(
            move |this, click: &ClickEvent, window, cx| {
                match several {
                    true => {
                        let which = SignMenuOf::Stop;
                        this.sign_menu.button_clicked(which, click, window, cx)
                    }
                    false => this.stop_all_yours(cx),
                }
                cx.notify();
            },
        ));
        let open = several && self.sign_menu.target() == Some(&SignMenuOf::Stop);
        let menu = open.then(|| {
            let menu = Menu::new("sharing-stop-menu", "Stop which?");
            let menu = sign.ends.iter().map(stop_row).fold(menu, Menu::item);
            let all = MenuItem::new(SignAction::StopAll, words);
            let menu = menu.separator().item(all.icon(Icon::StopSharing).danger());
            self.render_menu_of_sign(menu, cx)
        });
        let button = div().relative().flex_none().child(button);
        Some(button.children(menu.flatten()).into_any_element())
    }

    /// Ask which of your two shares is to show something else: under the line's button, or
    /// where the line would be.
    pub(crate) fn ask_which_to_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_menu.keyed(SignMenuOf::Switch, window, cx);
        cx.notify();
    }

    fn render_which_to_switch(
        &self,
        sign: &Sign,
        edge: Edge,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = sign.switches.iter().map(switch_row);
        let menu = Menu::new("sharing-switch-menu", "Switch which?");
        self.render_menu_of_sign_along(edge, rows.fold(menu, Menu::item), cx)
    }

    /// Show something else in your share, where one could. With two it asks which.
    fn render_switch(&self, sign: &Sign, cx: &mut Context<Self>) -> Option<AnyElement> {
        let only = match &sign.switches[..] {
            [] => return None,
            [one] => Some(one.slot),
            _ => None,
        };
        let open = self.sign_menu.target() == Some(&SignMenuOf::Switch);
        let menu = (open && only.is_none())
            .then(|| self.render_which_to_switch(sign, Edge::Right, cx))
            .flatten();
        let label = match only {
            Some(_) => SWITCH,
            None => "Switch one of your shares to another screen or window…",
        };
        let button = IconButton::new("sharing-switch", SWITCH_ICON, label)
            .hint("Show another screen or window. Who watches goes on watching.")
            .shortcut(keys::SWITCH_SHARE.shown())
            .build(&self.theme)
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                match only {
                    Some(slot) => this.switch_share(slot, window, cx),
                    None => {
                        let which = SignMenuOf::Switch;
                        this.sign_menu.button_clicked(which, click, window, cx)
                    }
                }
                cx.notify();
            }));
        let button = div().relative().flex_none().child(button);
        Some(button.children(menu).into_any_element())
    }

    /// ⋯, and the menu it opens.
    fn render_sign_more(
        &self,
        sign: &Sign,
        sound: Option<&SoundSwitch>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.sign_menu.target() == Some(&SignMenuOf::All);
        let menu = open
            .then(|| self.render_sign_menu(sign, sound, cx))
            .flatten();
        div()
            .relative()
            .flex_none()
            .child(
                IconButton::new("sharing-more", Icon::More, "More about what you share")
                    .build(&self.theme)
                    .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                        this.sign_menu
                            .button_clicked(SignMenuOf::All, click, window, cx);
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    /// What your shares go without: the first its sound, the second any, and a terminal the
    /// news that this computer is locked.
    fn without(&self, cx: &App) -> [Option<&'static str>; 3] {
        let share = self.client.screen_share();
        let possible = self.client.share_support().system_audio;
        let its_sound = self.client.your_share_sound();
        let without = without_sound(possible, &share, its_sound.as_ref());
        let shared = matches!(self.client.your_terminal(), YourTerminal::On { .. });
        let unnoticed = (shared && !TellsOfLocks::now(cx)).then_some(UNNOTICED);
        let second = matches!(
            self.client.your_share(ShareSlot::Second),
            ScreenShare::On(_)
        );
        let silent = (possible && second).then_some(SECOND_IS_SILENT);
        [without, silent, unnoticed]
    }

    /// What there is to know about `tile`, if it's something you share: in its menu, as in the
    /// line's.
    pub(crate) fn notes_on(&self, tile: &Brings, cx: &App) -> Vec<String> {
        if !tile.yours {
            return Vec::new();
        }
        let [without, silent, unnoticed] = self.without(cx);
        let (seen, without) = match tile.id {
            TileId::Share(share) if share.slot.is_second() => {
                (self.yapp_seen_in(share.slot), silent)
            }
            TileId::Share(share) => (self.yapp_seen_in(share.slot), without),
            TileId::Terminal(_) => (None, unnoticed),
            TileId::Person(_) | TileId::Game(_) => return Vec::new(),
        };
        // The tile says "Your window", and this which.
        let what = match tile.id {
            TileId::Share(share) => self.your_sign().and_then(|sign| {
                let of = Yours::Screen(share.slot);
                let end = sign.ends.into_iter().find(|end| end.of == of)?;
                end.name.map(|name| format!("Sharing {name}."))
            }),
            _ => None,
        };
        let by = tile.watched_by.as_ref().map(|by| by.words(None));
        let sound = tile.sound.as_ref().and_then(|sound| sound.note.clone());
        (what.into_iter())
            .chain(seen.map(|seen| seen.whole().to_owned()))
            .chain(by)
            .chain(sound)
            .chain(without.map(str::to_owned))
            .collect()
    }

    /// What your share in `slot` says besides its name on its tile, as the line would: what may
    /// not be as you think, and that it's about to show something else.
    pub(crate) fn said_on_tile(&self, slot: ShareSlot, sound: Option<&SoundSwitch>) -> Vec<Said> {
        let yapp = self.yapp_seen_in(slot).filter(|seen| seen.warns());
        let yapp = yapp.map(|seen| Said {
            warns: true,
            short: seen.short(),
            whole: seen.whole().to_owned(),
        });
        let trouble = sound.and_then(SoundSwitch::trouble);
        let trouble = trouble.map(|(short, whole)| Said {
            warns: true,
            short,
            whole,
        });
        let next = self.client.switching_share(slot).map(|to| Said {
            warns: false,
            short: match to {
                ShareTarget::SystemPicker => "Pick what to show instead",
                _ => "Switching…",
            },
            whole: words_of_switch(to).to_owned(),
        });
        yapp.into_iter().chain(trouble).chain(next).collect()
    }

    fn render_sign_menu(
        &self,
        sign: &Sign,
        sound: Option<&SoundSwitch>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let muted = self.theme.colors.muted;
        let notes = notes(sign, sound, self.without(cx));
        let mut menu = Menu::new("sharing-menu", sign.line.clone()).width(MENU_WIDE);
        for note in &notes {
            menu = menu.note(note.clone(), muted);
        }
        if !notes.is_empty() {
            menu = menu.separator();
        }
        if let Some(sound) = sound {
            let row = MenuItem::new(SignAction::Sound(!sound.on), sound.in_menu())
                .icon(Icon::Voice)
                .checked(sound.on);
            menu = menu.item(row).separator();
        }
        if sign.trouble.is_some_and(Trouble::in_settings) && cfg!(target_os = "macos") {
            let row = MenuItem::new(SignAction::Settings, "Open System Settings…");
            menu = menu.item(row.icon(Icon::Settings)).separator();
        }
        for share in &sign.switches {
            menu = menu.item(switch_row(share));
        }
        let another = self.another_share();
        if let Some(another) = another {
            menu = menu.item(another.row(SignAction::ShareAnother));
        }
        if another.is_some() || !sign.switches.is_empty() {
            menu = menu.separator();
        }
        menu = sign.ends.iter().map(stop_row).fold(menu, Menu::item);
        self.render_menu_of_sign(menu, cx)
    }

    fn render_menu_of_sign(
        &self,
        menu: Menu<SignAction>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_menu_of_sign_along(Edge::Right, menu, cx)
    }

    fn render_menu_of_sign_along(
        &self,
        edge: Edge,
        menu: Menu<SignAction>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sign_menu.render_along(
            edge,
            menu,
            |this: &mut Self| &mut this.sign_menu,
            |this, event, window, cx| {
                this.sign_menu.close(window, cx);
                match event {
                    MenuEvent::Chose(SignAction::Sound(on)) => this.turn_share_sound(on, cx),
                    MenuEvent::Chose(SignAction::Settings) => cx.open_url(SOUND_RECORDING_SETTINGS),
                    MenuEvent::Chose(SignAction::Switch(slot)) => {
                        this.switch_share(slot, window, cx)
                    }
                    MenuEvent::Chose(SignAction::ShareAnother) => this.share_another(window, cx),
                    MenuEvent::Chose(SignAction::Stop(what)) => this.end_yours(what, cx),
                    MenuEvent::Chose(SignAction::StopAll) => this.stop_all_yours(cx),
                    _ => {}
                }
                cx.notify();
            },
            &self.theme,
            cx,
        )
    }

    /// Before each draw: the menu closes with the line it's of.
    pub(crate) fn settle_sign_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = match (self.sign_menu.target(), self.your_sign()) {
            (None, _) => false,
            (_, None) => true,
            (Some(SignMenuOf::Switch), Some(sign)) => sign.switches.len() < 2,
            (Some(SignMenuOf::Stop), Some(sign)) => sign.ends.len() < 2,
            (Some(SignMenuOf::All), _) => false,
        };
        if gone || (self.sign_menu.target().is_some() && self.picture_alone()) {
            self.sign_menu.dismiss();
        }
        self.sign_menu.settle(window, cx);
    }

    /// In the corner of a picture alone in the window: that you share, for as long as you do.
    /// It only tells; a press for it is in the bar that comes with the pointer.
    pub(crate) fn render_small_sign(&self) -> Option<AnyElement> {
        let sign = self.your_sign()?;
        let c = self.theme.colors;
        let words = match sign.out {
            true => "Sharing".to_owned(),
            false => sign.line.clone(),
        };
        let colour = match sign.trouble {
            Some(_) => c.warning,
            None => c.accent,
        };
        let trouble = sign.trouble.map(|trouble| format!(". {}", trouble.short()));
        let yapp = sign.yapp.map(|seen| format!(". {}", seen.whole()));
        let line = [Some(sign.line), yapp, trouble].into_iter().flatten();
        let line = SharedString::from(line.collect::<String>());
        Some(
            div()
                .id("small-sign")
                .debug_selector(|| "small-sign".into())
                .role(Role::Status)
                .aria_label(line.clone())
                .tooltip(crate::ui::tooltip::Tooltip::builder(line, self.theme))
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .px(Theme::space(1))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(icon(Icon::Sharing, 14.0, colour))
                .child(words)
                .into_any_element(),
        )
    }
}

/// How high the line is: as the headers beside and under it.
const LINE_HIGH: f32 = crate::theme::LAYOUT.header_height;
/// What the line's name keeps, with its icon.
const TITLE_LEAST: f32 = 72.0;
/// The page's width from which the line has all its words.
const ROOM_FOR_ALL: f32 = 520.0;

/// Room for the notes, which are sentences.
const MENU_WIDE: f32 = 300.0;

/// The row of a share that could show something else.
fn switch_row(share: &Switchable) -> MenuItem<SignAction> {
    MenuItem::new(SignAction::Switch(share.slot), share.words.clone()).icon(SWITCH_ICON)
}

/// The row that stops one thing.
fn stop_row(End { of, words, .. }: &End) -> MenuItem<SignAction> {
    let row = MenuItem::new(SignAction::Stop(*of), words.clone());
    row.icon(Icon::StopSharing).danger()
}

pub(crate) type SignMenu = ContextMenu<SignMenuOf>;

#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod in_sight_tests;

#[cfg(test)]
mod tests {
    use crate::watchers::Doing;
    use yapp_client_core::call::{ProgramSound, ShareStop, TerminalStop};

    use super::*;
    use crate::watching::kind_of_yours;

    const WINDOW: ShareTarget = ShareTarget::Window(7);
    const PICKED: ShareTarget = ShareTarget::SystemPicker;

    fn on() -> YourTerminal {
        YourTerminal::On { watchers: vec![] }
    }

    fn screen(share: &ScreenShare) -> YourScreen<'_> {
        YourScreen {
            slot: ShareSlot::First,
            share,
            title: None,
            sound: None,
            kind: share.target().and_then(ShareTarget::kind),
            picker_closes: true,
            watched_by: None,
            app: None,
            may_switch: false,
            switching: None,
        }
    }

    /// The sign for `share` alone.
    fn only(screen: YourScreen<'_>) -> Option<Sign> {
        sign(
            &[screen],
            &YourTerminal::Off,
            Watchers::default(),
            &YourSound::NONE,
            "lounge",
        )
    }

    fn words(sign: &Sign) -> Vec<&str> {
        sign.ends.iter().map(|end| end.words.as_str()).collect()
    }

    #[test]
    fn it_names_what_you_picked_or_whose_window_it_is() {
        let line = |target, title, sound: Option<SoundOf>| {
            let share = ScreenShare::On(target);
            let of = YourScreen {
                title,
                kind: kind_of_yours(target, sound.as_ref(), false),
                sound: sound.as_ref(),
                ..screen(&share)
            };
            only(of).expect("a sign").line
        };
        let java = || Some(SoundOf::App(Some("java".into())));
        assert_eq!(
            line(WINDOW, Some("Notes"), java()),
            "Sharing “Notes” in lounge"
        );
        assert_eq!(
            line(ShareTarget::Screen(1), Some("Screen 1"), None),
            "Sharing Screen 1 in lounge"
        );
        assert_eq!(line(PICKED, None, java()), "Sharing java in lounge");
        let computer = Some(SoundOf::Computer);
        assert_eq!(
            line(PICKED, None, computer),
            "Sharing your screen in lounge"
        );
        assert_eq!(
            line(PICKED, None, None),
            "Sharing your screen or window in lounge",
            "the system's picker doesn't say what was picked"
        );
        let share = ScreenShare::On(PICKED);
        let silent = YourScreen {
            kind: kind_of_yours(PICKED, None, true),
            ..screen(&share)
        };
        let silent = only(silent).expect("a sign").line;
        assert_eq!(
            silent, "Sharing your window in lounge",
            "a screen has a sound"
        );
    }

    #[test]
    fn two_to_switch_are_told_apart_by_name_or_by_their_order() {
        let (window, picked) = (ScreenShare::On(WINDOW), ScreenShare::On(PICKED));
        let rows = |first: Option<&str>, second: Option<&str>| {
            let of = |slot, share, title| YourScreen {
                slot,
                title,
                may_switch: true,
                ..screen(share)
            };
            let both = [
                of(ShareSlot::First, &window, first),
                of(ShareSlot::Second, &window, second),
            ];
            switches(&both)
                .into_iter()
                .map(|row| row.words)
                .collect::<Vec<_>>()
        };
        let named = ["Switch “Notes”…", "Switch “Budget”…"];
        assert_eq!(rows(Some("Notes"), Some("Budget")), named);
        let in_order = ["Switch the first share…", "Switch the second share…"];
        assert_eq!(rows(Some("Notes"), Some("Notes")), in_order, "alike");
        assert_eq!(rows(None, None), in_order);
        assert_eq!(rows(Some("Notes"), None), in_order);
        let alone = YourScreen {
            may_switch: true,
            ..screen(&picked)
        };
        assert_eq!(switches(&[alone])[0].words, "Switch what you share…");
    }

    #[test]
    fn what_the_line_says_of_yapp_is_short() {
        let said = [YappSeen::Yes, YappSeen::Maybe, YappSeen::No].map(YappSeen::short);
        assert_eq!(said, ["YAPP visible", "YAPP may be visible", "YAPP hidden"]);
    }

    #[test]
    fn it_says_whether_others_can_see_yapp_once_they_see_anything() {
        let seen = |share: ScreenShare, app| {
            let of = YourScreen {
                app,
                ..screen(&share)
            };
            only(of).and_then(|sign| sign.yapp)
        };
        let on = ScreenShare::On(ShareTarget::Screen(1));
        assert_eq!(
            seen(on.clone(), Some(AppInShare::Seen)),
            Some(YappSeen::Yes)
        );
        assert_eq!(seen(on, Some(AppInShare::LeftOut)), Some(YappSeen::No));
        assert_eq!(seen(ScreenShare::On(WINDOW), None), None);
        let starts = ScreenShare::Starting(ShareTarget::Screen(1));
        assert_eq!(seen(starts, Some(AppInShare::Seen)), None);

        let of = |app, os| YappSeen::of(app, PICKED, os);
        assert_eq!(of(AppInShare::Seen, "linux"), YappSeen::Maybe);
        assert_eq!(of(AppInShare::Seen, "macos"), YappSeen::Yes);
    }

    #[test]
    fn yapp_in_only_the_second_of_two_shares_is_seen() {
        let (one, two) = (
            ScreenShare::On(ShareTarget::Screen(1)),
            ScreenShare::On(ShareTarget::Screen(2)),
        );
        let both = |first, second| {
            let first = YourScreen {
                app: first,
                ..screen(&one)
            };
            let second = YourScreen {
                slot: ShareSlot::Second,
                app: second,
                ..screen(&two)
            };
            let (none, off) = (Watchers::default(), &YourTerminal::Off);
            let both = sign(&[first, second], off, none, &YourSound::NONE, "lounge");
            both.expect("a sign").yapp
        };
        let (seen, left_out) = (Some(AppInShare::Seen), Some(AppInShare::LeftOut));
        assert_eq!(both(left_out, seen), Some(YappSeen::Yes));
        assert_eq!(both(seen, left_out), Some(YappSeen::Yes));
        assert_eq!(both(None, seen), Some(YappSeen::Yes), "beside a window");
        assert_eq!(both(None, left_out), Some(YappSeen::No));
        assert_eq!(both(left_out, left_out), Some(YappSeen::No));
        assert_eq!(both(None, None), None);
    }

    #[test]
    fn one_line_for_all_you_share_and_one_press_for_all_of_it() {
        let share = ScreenShare::On(WINDOW);
        let notes = || YourScreen {
            title: Some("Notes"),
            ..screen(&share)
        };
        let both = sign(
            &[notes()],
            &on(),
            Watchers::named(vec!["Mira".into()]),
            &YourSound::NONE,
            "lounge",
        )
        .expect("a sign");
        assert_eq!(both.line, "Sharing “Notes” and a terminal in lounge");
        assert_eq!(both.stop, Some("Stop both"));
        assert_eq!(
            words(&both),
            ["Stop sharing “Notes”", "Stop sharing your terminal"]
        );
        assert_eq!(
            both.watching.as_deref(),
            Some("Mira is watching your terminal."),
            "a server from before that is known for a screen"
        );
        let of = YourScreen {
            watched_by: Some(Watchers::named(vec!["Ada".into()])),
            ..notes()
        };
        let both = sign(
            &[of],
            &on(),
            Watchers::default(),
            &YourSound::NONE,
            "lounge",
        )
        .expect("a sign");
        assert_eq!(
            both.watching.as_deref(),
            Some("Ada is watching your window. Nobody's watching your terminal yet.")
        );
        let terminal = sign(
            &[screen(&ScreenShare::Off)],
            &on(),
            Watchers::default(),
            &YourSound::NONE,
            "lounge",
        );
        let terminal = terminal.expect("a sign");
        assert_eq!(terminal.line, "Sharing a terminal in lounge");
        assert_eq!(terminal.watching.as_deref(), Some("Nobody's watching yet."));
        assert_eq!(terminal.stop, Some("Stop sharing"));
    }

    #[test]
    fn two_screens_are_told_apart_and_stop_one_by_one() {
        let (first, second) = (ScreenShare::On(WINDOW), ScreenShare::On(PICKED));
        let watched = |by: &str| Some(Watchers::named(vec![by.to_owned()]));
        let both = sign(
            &[
                YourScreen {
                    title: Some("Notes"),
                    watched_by: watched("Ada"),
                    ..screen(&first)
                },
                YourScreen {
                    slot: ShareSlot::Second,
                    watched_by: watched("Bo"),
                    ..screen(&second)
                },
            ],
            &YourTerminal::Off,
            Watchers::default(),
            &YourSound::NONE,
            "lounge",
        )
        .expect("a sign");
        assert_eq!(
            both.line,
            "Sharing “Notes” and your second screen or window in lounge"
        );
        assert_eq!(
            both.watching.as_deref(),
            Some("Ada is watching your window. Bo is watching your second screen or window.")
        );
        assert_eq!(both.stop, Some("Stop both"));
        let ends: Vec<_> = (both.ends.iter())
            .map(|end| (end.of, end.words.as_str()))
            .collect();
        assert_eq!(
            ends,
            [
                (Yours::Screen(ShareSlot::First), "Stop sharing “Notes”"),
                (
                    Yours::Screen(ShareSlot::Second),
                    "Stop sharing your second screen or window"
                ),
            ]
        );
    }

    fn player(on: bool) -> OnlySound {
        let of = ProgramSound::new(7, "Player");
        match on {
            true => OnlySound::On {
                of,
                silenced: false,
                unheard: None,
            },
            false => OnlySound::Starting(of),
        }
    }

    #[test]
    fn a_sound_alone_is_in_the_same_line_with_who_listens() {
        let share = ScreenShare::On(WINDOW);
        let shown = |share: &ScreenShare, terminal: &YourTerminal, sound: &OnlySound| {
            let sound = YourSound {
                sound,
                heard_by: Some(Watchers {
                    names: vec!["Bo".into(), "Mira".into()],
                    doing: Doing::Listen,
                    ..Watchers::default()
                }),
            };
            let of = YourScreen {
                title: Some("Notes"),
                ..screen(share)
            };
            sign(&[of], terminal, Watchers::default(), &sound, "lounge").expect("a sign")
        };
        let (none, off) = (&ScreenShare::Off, &YourTerminal::Off);
        let alone = shown(none, off, &player(true));
        assert_eq!(alone.line, "Sharing the sound of Player in lounge");
        assert_eq!(alone.of, Yours::Sound);
        assert_eq!(alone.stop, Some("Stop sharing"));
        assert_eq!(
            alone.watching.as_deref(),
            Some("Bo and Mira are listening.")
        );

        let starts = shown(none, off, &player(false));
        assert_eq!(starts.line, "Starting to share the sound of Player…");
        assert_eq!((starts.stop, starts.out), (Some("Cancel"), false));
        assert_eq!(starts.watching, None);

        let both = shown(&share, off, &player(true));
        assert_eq!(
            both.line,
            "Sharing “Notes” and the sound of Player in lounge"
        );
        assert_eq!(both.stop, Some("Stop both"));
        assert_eq!(
            words(&both),
            ["Stop sharing “Notes”", "Stop sharing the sound of Player"]
        );

        let all = shown(&share, &on(), &player(true));
        assert_eq!(
            all.line,
            "Sharing “Notes”, a terminal and the sound of Player in lounge"
        );
        assert_eq!(all.stop, Some("Stop all three"));
        assert_eq!(all.ends.len(), 3);
    }

    #[test]
    fn whatever_is_out_is_said_and_can_be_stopped_whatever_the_other_does() {
        let screens = [
            ScreenShare::Off,
            ScreenShare::Starting(PICKED),
            ScreenShare::Starting(WINDOW),
            ScreenShare::On(WINDOW),
            ScreenShare::Stopping,
            ScreenShare::Stopped(ShareStop::SourceClosed),
        ];
        let terminals = [
            YourTerminal::Off,
            YourTerminal::Asking,
            YourTerminal::Starting,
            on(),
            YourTerminal::Stopping,
            YourTerminal::Stopped(TerminalStop::You),
        ];
        for share in &screens {
            for terminal in &terminals {
                for picker_closes in [true, false] {
                    let of = YourScreen {
                        picker_closes,
                        ..screen(share)
                    };
                    let shown = sign(
                        &[of],
                        terminal,
                        Watchers::default(),
                        &YourSound::NONE,
                        "lounge",
                    );
                    let out = [
                        (
                            Yours::Screen(ShareSlot::First),
                            matches!(share, ScreenShare::On(_)),
                        ),
                        (Yours::Terminal, matches!(terminal, YourTerminal::On { .. })),
                    ];
                    for (what, _) in out.into_iter().filter(|(_, out)| *out) {
                        let shown = shown.as_ref().expect("a sign");
                        assert!(shown.out && shown.stop.is_some(), "{share:?} {terminal:?}");
                        assert!(shown.ends.iter().any(|end| end.of == what), "{shown:?}");
                    }
                    let nothing = out.iter().all(|(_, out)| !out);
                    assert!(!nothing || shown.is_none_or(|sign| !sign.out));
                }
            }
        }
    }

    #[test]
    fn what_is_on_its_way_says_so_and_can_be_called_off() {
        let says = |share: ScreenShare, picker_closes| {
            let of = YourScreen {
                title: Some("Notes"),
                picker_closes,
                ..screen(&share)
            };
            only(of).map(|sign| (sign.line, sign.stop))
        };
        let line = |line: &str, stop| Some((line.to_owned(), stop));
        assert_eq!(
            says(ScreenShare::Starting(PICKED), true),
            line(
                "Choose what to share in the system's picker",
                Some("Cancel")
            ),
            "a picker the app can close"
        );
        assert_eq!(
            says(ScreenShare::Starting(PICKED), false),
            line(
                "Choose what to share in the system's picker, or cancel it there",
                None
            ),
            "macOS's picker stays until answered: no Cancel here that can't close it"
        );
        assert_eq!(
            says(ScreenShare::Starting(WINDOW), false),
            line("Starting to share “Notes”…", Some("Cancel"))
        );
        assert_eq!(
            says(ScreenShare::Stopping, true),
            line("Stopping your share…", None)
        );
        assert_eq!(says(ScreenShare::Off, true), None);
        assert_eq!(says(ScreenShare::Stopped(ShareStop::You), true), None);

        let waits = ScreenShare::Starting(WINDOW);
        let beside = sign(
            &[screen(&waits)],
            &on(),
            Watchers::default(),
            &YourSound::NONE,
            "lounge",
        )
        .expect("a sign");
        assert_eq!(
            beside.line,
            "Sharing a terminal in lounge. Starting your share…"
        );
        assert_eq!(beside.stop, Some("Stop both"));
        assert_eq!(
            words(&beside),
            ["Don't share your window", "Stop sharing your terminal"]
        );
    }
}
