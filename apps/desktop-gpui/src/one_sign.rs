//! One calm sign for everything of yours that others see: a line at the top of the main area,
//! wherever you are in the app. It says what goes out and into which call, who watches, turns
//! your share's sound on and off, and stops one thing or all. A sound you share without a
//! picture is in the same line, with why the others hear nothing of it, if they don't. What there is to know besides is
//! behind its info button, with a Stop for each; a right-click on the line opens the same.
//! While only a picture is in the window (`watch_and_talk/over_picture.rs`), the sign is small
//! and lies in its corner.
//!
//! What asks or tells you something once stays a strip of its own: the question before a
//! terminal is shared, and why something ended.
//!
//! First as plain decisions ([`Sign`]), then the views.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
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
use crate::terminals::UNNOTICED;
use crate::theme::Theme;
use crate::ui::button::{danger_button, secondary_button};
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{ContextMenu, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::ui::tooltip::Tooltip;
use crate::watchers::Watchers;
use crate::watching::what_it_is;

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

    /// In the line, whole at any width: cut, one could be taken for another.
    fn short(self) -> &'static str {
        match self {
            YappSeen::Yes => "YAPP visible",
            YappSeen::Maybe => "YAPP may be visible",
            YappSeen::No => "YAPP hidden",
        }
    }

    /// In the menu and for a screen reader, with what that covers.
    fn whole(self) -> &'static str {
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
    /// Not yet, or not any more, in a sentence.
    Between(String),
}

/// What ends one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct End {
    pub of: Yours,
    /// In a menu, where there's one for each.
    pub words: String,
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
            ScreenShare::Stopping => (between("Stopping your share…".to_owned()), None),
            ScreenShare::Off | ScreenShare::Stopped(_) => return None,
        };
        let next = self.switching.map(|to| match to {
            ShareTarget::SystemPicker => {
                "Choose what to show instead in the system's picker, or cancel it there"
            }
            _ => "Switching to another screen or window…",
        });
        Some(Part {
            of: Yours::Screen(self.slot),
            kind: self.kind,
            stage,
            next,
            ends,
        })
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
            (Stage::Between(words), None)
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

    /// What its row in a menu says, beside another's.
    fn end(&self) -> Option<End> {
        self.ends?;
        let words = match (&self.stage, self.of) {
            (Stage::Between(_), _) => format!("Don't share {}", self.yours()),
            (
                Stage::Out {
                    name: Some(name), ..
                },
                Yours::Screen(_) | Yours::Sound,
            ) => format!("Stop sharing {name}"),
            (Stage::Out { .. }, _) => format!("Stop sharing {}", self.yours()),
        };
        Some(End { of: self.of, words })
    }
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
            Stage::Between(words) => between.push(words.clone()),
        }
    }
    let switches = switches(screens);
    let out = !names.is_empty();
    let sharing = out.then(|| format!("Sharing {} in {place}", listed(&names)));
    let line = sharing.into_iter().chain(between).collect::<Vec<_>>();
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
}

/// Which of the line's menus is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignMenuOf {
    /// All there is to know and do.
    All,
    /// Which of two shares to switch.
    Switch,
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
    }

    /// End `what` of yours, or call it off.
    fn end_yours(&mut self, what: Yours, cx: &mut Context<Self>) {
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
        let t = self.theme;
        let c = t.colors;
        let sound = self.your_sound_switch();
        let glyph = match sign.of {
            Yours::Screen(_) => Icon::Share,
            Yours::Terminal => Icon::Terminal,
            Yours::Sound => Icon::Sounds,
        };
        let line = SharedString::from(sign.line.clone());
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    // Gives way before what may not be as you think: who hears it.
                    .min_w(px(60.0))
                    .flex_shrink(1e4)
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(line.clone()),
            )
            .children(sign.trouble.map(|trouble| {
                div()
                    .id("sharing-trouble")
                    .debug_selector(|| "sharing-trouble".into())
                    .role(Role::Status)
                    .aria_label(trouble.short())
                    .min_w_0()
                    .flex_shrink(1e2)
                    .truncate()
                    .text_color(c.warning)
                    .child(trouble.short())
            }))
            .children(sign.yapp.map(|seen| {
                div()
                    .id("sharing-yapp")
                    .debug_selector(|| "sharing-yapp".into())
                    .role(Role::Status)
                    .aria_label(seen.whole())
                    .flex_none()
                    .text_color(match seen {
                        YappSeen::Yes | YappSeen::Maybe => c.warning,
                        YappSeen::No => c.soft,
                    })
                    .child(seen.short())
            }))
            .children(sign.may_hear.clone().map(|they| {
                div()
                    .debug_selector(|| "may-hear-it".into())
                    .min_w_0()
                    .truncate()
                    .text_color(c.warning)
                    .child(they)
            }))
            // Gives way to the rest: its menu says it whole.
            .children(sign.briefly.clone().map(|watching| {
                div()
                    .min_w_0()
                    .flex_shrink(1e6)
                    .truncate()
                    .text_color(c.soft)
                    .child(watching)
            }));
        let stop = sign.stop.map(|words| {
            danger_button("sharing-stop", words, &t)
                .debug_selector(|| "sharing-stop".into())
                .flex_none()
                .py(px(3.0))
                .on_click(cx.listener(|this, _, _, cx| this.stop_all_yours(cx)))
        });
        let bar = div()
            .id("sharing-bar")
            .debug_selector(|| "sharing-bar".into())
            .role(Role::Region)
            .aria_label(line)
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
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .py(px(6.0))
            .border_b_1()
            .border_color(c.line)
            .bg(c.accent_pill)
            .text_size(px(t.size.small))
            .child(icon(glyph, 16.0, c.accent))
            .child(words)
            .children(
                sound
                    .as_ref()
                    .map(|s| self.render_sound_switch("sharing-sound", s, cx)),
            )
            .children(self.render_switch(&sign, cx))
            .child(self.render_sign_info(&sign, sound.as_ref(), cx))
            .children(stop);
        Some(bar.into_any_element())
    }

    /// Ask which of your two shares is to show something else, under the line's button.
    pub(crate) fn ask_which_to_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_menu.keyed(SignMenuOf::Switch, window, cx);
        cx.notify();
    }

    /// Show something else in your share, where one could. With two it asks which.
    fn render_switch(&self, sign: &Sign, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let only = match &sign.switches[..] {
            [] => return None,
            [one] => Some(one.slot),
            _ => None,
        };
        let open = self.sign_menu.target() == Some(&SignMenuOf::Switch);
        let menu = (open && only.is_none()).then(|| {
            let rows = sign.switches.iter().map(switch_row);
            let menu = Menu::new("sharing-switch-menu", "Switch which?");
            self.render_menu_of_sign(rows.fold(menu, Menu::item), cx)
        });
        let button = secondary_button("sharing-switch", "Switch", &t)
            .debug_selector(|| "sharing-switch".into())
            .aria_label(match only {
                Some(_) => SWITCH,
                None => "Switch one of your shares to another screen or window…",
            })
            .tooltip(Tooltip::with_keys(
                "Show another screen or window. Who watches goes on watching.",
                Some(keys::SWITCH_SHARE.shown()),
                t,
            ))
            .py(px(3.0))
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
        Some(button.children(menu.flatten()).into_any_element())
    }

    /// The info button, and the menu it opens.
    fn render_sign_info(
        &self,
        sign: &Sign,
        sound: Option<&SoundSwitch>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let open = self.sign_menu.target() == Some(&SignMenuOf::All);
        let menu = open
            .then(|| self.render_sign_menu(sign, sound, cx))
            .flatten();
        div()
            .relative()
            .flex_none()
            .child(
                IconButton::new("sharing-info", Icon::Info, "About what you share")
                    .build(&t)
                    .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                        this.sign_menu
                            .button_clicked(SignMenuOf::All, click, window, cx);
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    fn render_sign_menu(
        &self,
        sign: &Sign,
        sound: Option<&SoundSwitch>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let muted = self.theme.colors.muted;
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
        let mut menu = Menu::new("sharing-menu", sign.line.clone()).width(MENU_WIDE);
        let notes = notes(sign, sound, [without, silent, unnoticed]);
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
        for End { of, words } in &sign.ends {
            let row = MenuItem::new(SignAction::Stop(*of), words.clone());
            menu = menu.item(row.icon(Icon::StopSharing).danger());
        }
        self.render_menu_of_sign(menu, cx)
    }

    fn render_menu_of_sign(
        &self,
        menu: Menu<SignAction>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sign_menu.render(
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

/// Room for the notes, which are sentences.
const MENU_WIDE: f32 = 300.0;

/// The row of a share that could show something else.
fn switch_row(share: &Switchable) -> MenuItem<SignAction> {
    MenuItem::new(SignAction::Switch(share.slot), share.words.clone()).icon(SWITCH_ICON)
}

pub(crate) type SignMenu = ContextMenu<SignMenuOf>;

#[cfg(test)]
pub(crate) mod shell_tests;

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
