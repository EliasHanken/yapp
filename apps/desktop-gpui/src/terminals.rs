//! Terminals in your call, inside the shell: the question before you share yours, the bar
//! that says all the while that you do and who watches, and Stop; then others' terminals,
//! as tiles on the stage and one of them filling the main area. The screen itself is
//! `terminal_screen.rs`'s.
//!
//! You share a terminal of your own by running `yapp-term` in it. The question then comes
//! up by itself while you may be typing, so it's a strip that takes no keys and not a
//! dialog: an Enter meant for a message can't share a terminal, nor can a click meant for
//! what was there before the strip ([`Steady`]).
//!
//! It ends when the screen locks, the computer sleeps or someone else's session takes over:
//! you'd no longer see what the others see. Where the app may not be told of a lock (some
//! desktops on Linux), the strip says so.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{TerminalStop, YourTerminal};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::errors;
use crate::escape::Layer;
use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
use crate::screen_lock::TellsOfLocks;
use crate::shell::{CloseTopmost, Shell};
use crate::stage::TileSize;
use crate::terminal_screen::{Place, TerminalScreen, TerminalScreenEvent, terminal_name};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::alert;
use crate::ui::steady::Steady;

/// What the strip about your own terminal says, and its buttons.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Strip {
    pub title: String,
    pub detail: Option<String>,
    /// Asks: Share is offered. Otherwise nothing can be shared from here.
    pub asks: bool,
    /// The button that says no, or stops it.
    pub stop: Option<&'static str>,
}

/// Said to whoever shares, or is about to, where a lock could go unnoticed.
const UNNOTICED: &str =
    "YAPP can't tell when this screen is locked. Stop sharing before you leave.";

/// The strip while your terminal asks or is shared in `place`, where `others` people are
/// besides you, and `watching` are the names of who sees it. `told`: the app is told when
/// the screen locks, which ends it.
pub(crate) fn strip(
    terminal: &YourTerminal,
    place: &str,
    others: usize,
    watching: &[String],
    told: bool,
) -> Option<Strip> {
    let and_unnoticed = |detail: String| match told {
        true => detail,
        false => format!("{detail} {UNNOTICED}"),
    };
    Some(match terminal {
        YourTerminal::Off | YourTerminal::Stopped(_) => return None,
        YourTerminal::Asking => Strip {
            title: match others {
                0 => format!("Share this terminal in {place}?"),
                1 => format!("Share this terminal with the other person in {place}?"),
                n => format!("Share this terminal with the {n} others in {place}?"),
            },
            detail: Some(and_unnoticed(
                "Everyone in the call can open it and sees what appears here, including keys \
                 and tokens. YAPP hides the keys and passwords it recognises, and misses \
                 others, especially in split panes and editors. Stopping can't undo what \
                 people saw."
                    .to_owned(),
            )),
            asks: true,
            stop: Some("Don't share"),
        },
        YourTerminal::Starting => Strip {
            title: "Starting to share your terminal…".to_owned(),
            detail: None,
            asks: false,
            stop: Some("Cancel"),
        },
        YourTerminal::On { .. } => Strip {
            title: format!("You're sharing a terminal in {place}"),
            detail: Some(and_unnoticed(watched_by(watching))),
            asks: false,
            stop: Some("Stop sharing"),
        },
        YourTerminal::Stopping => Strip {
            title: "Clearing your terminal from their screens…".to_owned(),
            detail: None,
            asks: false,
            stop: None,
        },
    })
}

/// How wide the strip's words are before its buttons go below them.
const WORDS_WIDE: f32 = 240.0;
/// What of the window's height is left to the buttons and the chat at least, by words that
/// scroll if there are more of them.
const BESIDE_WORDS: f32 = 140.0;

/// Everyone who watches, by name, however many: you should know who sees it.
fn watched_by(names: &[String]) -> String {
    match names {
        [] => "Nobody's watching yet.".to_owned(),
        [one] => format!("{one} is watching."),
        [first @ .., last] => format!("{} and {last} are watching.", first.join(", ")),
    }
}

/// What to tell you when your terminal went from `before` to `now`: why it isn't shared any
/// more, unless you ended it yourself.
pub(crate) fn stop_note(before: &YourTerminal, now: &YourTerminal) -> Option<String> {
    let YourTerminal::Stopped(stop) = now else {
        return None;
    };
    Some(match stop {
        TerminalStop::You | TerminalStop::ShellEnded | TerminalStop::Left => return None,
        TerminalStop::ServerLost => "Your terminal stopped being shared when the connection \
                                     dropped. To share it again, exit it and run yapp-term."
            .to_owned(),
        TerminalStop::TakenAway => "Your terminal stopped being shared: the server ended it, as \
                                    it does with a time-out. To share it again, exit it and \
                                    run yapp-term."
            .to_owned(),
        TerminalStop::NotAllowed => crate::call_refusals::NO_TERMINAL.to_owned(),
        TerminalStop::Failed(why) => match before {
            YourTerminal::On { .. } => format!("Your terminal stopped being shared: {why}"),
            _ => format!("Couldn't share your terminal: {why}"),
        },
    })
}

/// Why your terminal isn't shared any more after the app went `away`, if it ends then. A
/// closed window leaves your terminal in front of you, so that doesn't end it.
fn put_away_note(away: PutAway) -> Option<&'static str> {
    Some(match away {
        PutAway::WindowClosed | PutAway::ByTheClock => return None,
        PutAway::ScreenLocked => {
            "Your terminal stopped being shared when the screen locked. To share it again, exit \
             it and run yapp-term."
        }
        PutAway::Asleep => {
            "Your terminal stopped being shared when the computer or its screen went to sleep. \
             To share it again, exit it and run yapp-term."
        }
        PutAway::SwitchedUser => {
            "Your terminal stopped being shared when you switched users or disconnected. To \
             share it again, exit it and run yapp-term."
        }
    })
}

/// Everyone in `people`'s call who shares a terminal, but you: yours has the strip.
fn sharers(people: &[VoiceStateDto], me: UserId) -> Vec<UserId> {
    let shares = |seat: &&VoiceStateDto| seat.terminal.is_some() && seat.user_id != me;
    people.iter().filter(shares).map(|s| s.user_id).collect()
}

/// What the shell keeps about terminals.
#[derive(Default)]
pub(crate) struct Terminals {
    /// Yours as last seen, to tell what changed.
    yours: YourTerminal,
    /// Why yours isn't shared any more or couldn't be started, until you close it or share
    /// again.
    pub(crate) note: Option<String>,
    /// Why you're about to read that it isn't, once it has ended ([`put_away_note`]).
    put_away: Option<&'static str>,
    /// The strip's Share, which comes up by itself.
    share: Steady,
    /// Those you watch, by whose they are.
    screens: HashMap<UserId, (Entity<TerminalScreen>, Subscription)>,
    /// Whose fills the main area, instead of what else could ([`Shell::enlarged_share`]).
    pub(crate) opened: Option<UserId>,
    /// Around the one that was opened last: whether the keys are in it.
    pub(crate) keys: Option<FocusHandle>,
}

impl Shell {
    /// Your terminal got further, or its watchers changed.
    pub(crate) fn your_terminal_changed(&mut self) {
        let now = self.client.your_terminal();
        // Why, is said once it has ended, and by what it was before this.
        if now == self.terminals.yours || now == YourTerminal::Stopping {
            return;
        }
        let before = std::mem::replace(&mut self.terminals.yours, now);
        let now = &self.terminals.yours;
        let away = match now {
            YourTerminal::Stopped(_) => self.terminals.put_away.take(),
            YourTerminal::Off | YourTerminal::Asking => {
                self.terminals.put_away = None;
                None
            }
            _ => None,
        };
        match away.map(str::to_owned).or_else(|| stop_note(&before, now)) {
            Some(note) => self.terminals.note = Some(note),
            None if !matches!(now, YourTerminal::Stopped(_) | YourTerminal::Off) => {
                self.terminals.note = None
            }
            None => {}
        }
    }

    /// The app went `away` from your sight: your terminal isn't shared any more, if it was,
    /// and you read why when you're back. The question ends too: a yes just before may still
    /// be on its way.
    pub(crate) fn terminal_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        let shared = matches!(
            self.client.your_terminal(),
            YourTerminal::Asking | YourTerminal::Starting | YourTerminal::On { .. }
        );
        let Some(why) = put_away_note(away).filter(|_| shared) else {
            return;
        };
        // The news of it may not have been here yet.
        self.your_terminal_changed();
        self.terminals.put_away = Some(why);
        self.client.stop_terminal();
        cx.notify();
    }

    /// At the top of the main area, wherever you are: the question, or that your terminal
    /// is shared and with whom, or why it no longer is.
    pub(crate) fn render_your_terminal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let yours = self.client.your_terminal();
        let watching: Vec<String> = match &yours {
            YourTerminal::On { watchers } => {
                watchers.iter().map(|u| self.name_in_call(*u)).collect()
            }
            _ => Vec::new(),
        };
        let room = self.client.voice_here();
        let place = room.map(|room| self.call_name(room));
        let others = room.map_or(0, |room| self.client.voice_in(room).len().saturating_sub(1));
        let place = place.as_deref().unwrap_or("your call");
        // Under a dialog Share isn't seen: it turns up when that closes.
        let covered = [Layer::Panel, Layer::Confirm, Layer::ImageViewer]
            .into_iter()
            .any(|layer| self.is_open(layer, cx));
        if covered || yours != YourTerminal::Asking {
            self.terminals.share.gone();
        }
        let told = TellsOfLocks::now(cx);
        let Some(strip) = strip(&yours, place, others, &watching, told) else {
            let note = self.terminals.note.clone()?;
            return Some(self.render_note_bar("terminal-note-bar", note, cx, |this| {
                this.terminals.note = None
            }));
        };
        let words = div()
            .id("your-terminal-words")
            .flex_basis(px(WORDS_WIDE))
            .flex_grow_1()
            .flex_shrink_1()
            .min_w_0()
            .max_h(window.viewport_size().height - px(BESIDE_WORDS))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(strip.title.clone()),
            )
            .children(
                strip
                    .detail
                    .clone()
                    .map(|detail| div().text_color(c.soft).child(detail)),
            );
        let stop = strip.stop.map(|label| {
            let button = match strip.asks {
                true => secondary_button("terminal-stop", label, &t),
                false => danger_button("terminal-stop", label, &t),
            };
            let button = button.debug_selector(|| "terminal-stop".to_owned());
            button.flex_none().on_click(cx.listener(|this, _, _, cx| {
                this.client.stop_terminal();
                cx.notify();
            }))
        });
        let share = strip.asks.then(|| {
            let button = primary_button("terminal-share", "Share", true, &t)
                .debug_selector(|| "terminal-share".to_owned())
                .flex_none()
                .on_click(cx.listener(|this, click, _, cx| {
                    if this.terminals.share.meant(click) {
                        this.client.share_terminal();
                        cx.notify();
                    }
                }));
            match covered {
                true => button,
                false => self.terminals.share.watch(button),
            }
        });
        let bar = match strip.asks {
            true => alert(strip.title),
            false => (div().id("your-terminal"))
                .role(Role::Region)
                .aria_label(strip.title),
        };
        let bar = bar
            .debug_selector(|| "your-terminal".to_owned())
            .when_some(strip.detail, |d, detail| d.aria_description(detail))
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .py(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .bg(c.accent_pill)
            .text_size(px(t.size.small))
            .child(icon(Icon::Terminal, 16.0, c.accent))
            .child(
                // The buttons go below the words where there isn't room for both.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(words)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(Theme::space(2))
                            .ml_auto()
                            .children(stop)
                            .children(share),
                    ),
            );
        Some(bar.into_any_element())
    }

    /// Whose terminals have a tile on the stage of `people`'s call, which is yours.
    pub(crate) fn terminal_tiles_in(&self, people: &[VoiceStateDto]) -> Vec<UserId> {
        sharers(people, self.client.user_id())
    }

    /// Whose terminal fills the main area now: one you opened, in the open conversation's
    /// call, while you're in it and watch it.
    pub(crate) fn opened_terminal_here(&self) -> Option<UserId> {
        let user = self.terminals.opened?;
        let here = self.channel.is_some() && self.client.voice_here() == self.channel;
        (here && self.client.watched_terminals().contains(&user)).then_some(user)
    }

    /// Whether you try out a role, and so may begin nothing with terminals: that's said.
    pub(crate) fn no_terminal_while_trying_out(&mut self) -> bool {
        let why = self.client.ensure_not_trying_out().err();
        let why = why.map(|e| errors::user_message(&e, "the server"));
        let refused = why.is_some();
        if refused {
            self.terminals.note = why;
        }
        refused
    }

    /// Watch `user`'s terminal, or go back to it, filling the main area: it's there to be
    /// read. The keys go to it, and come back to where they were (`escape.rs`).
    fn open_terminal(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.client.watched_terminals().contains(&user) {
            if self.no_terminal_while_trying_out() {
                return cx.notify();
            }
            self.terminals.screens.remove(&user);
            self.client.watch_terminal(user);
            if !self.client.watched_terminals().contains(&user) {
                // It ended just now.
                return cx.notify();
            }
        }
        self.terminals.opened = Some(user);
        // One thing fills the main area at a time.
        self.enlarged_share = None;
        self.enlarged_camera = None;
        self.keys_before_enlarged = window.focused(cx);
        let screen = self.terminal_screen(user, cx).read(cx);
        let (focus, around) = (screen.focus.clone(), screen.around.clone());
        self.terminals.keys = Some(around);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_terminal(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.client.unwatch_terminal(user);
        self.forget_unwatched_terminals();
        cx.notify();
    }

    /// Let go of terminals no longer watched, whoever ended that. One of them doesn't fill
    /// the main area by itself when it's watched again.
    pub(crate) fn forget_unwatched_terminals(&mut self) {
        let watched = self.client.watched_terminals();
        self.terminals
            .screens
            .retain(|user, _| watched.contains(user));
        if self
            .terminals
            .opened
            .is_some_and(|user| !watched.contains(&user))
        {
            self.terminals.opened = None;
        }
    }

    /// `user`'s terminal has something new to show.
    pub(crate) fn terminal_screen_came(&mut self, user: UserId, cx: &mut Context<Self>) {
        match self.client.watched_terminals().contains(&user) {
            // It draws itself; the shell around it stays as it is.
            true => {
                if let Some((screen, _)) = self.terminals.screens.get(&user) {
                    screen.update(cx, |screen, cx| screen.came(cx));
                }
            }
            false => {
                self.forget_unwatched_terminals();
                cx.notify();
            }
        }
    }

    /// They keep what they drew until they change.
    pub(crate) fn retheme_terminals(&self, cx: &mut Context<Self>) {
        for (screen, _) in self.terminals.screens.values() {
            screen.update(cx, |_, cx| cx.notify());
        }
    }

    fn terminal_screen(&mut self, user: UserId, cx: &mut Context<Self>) -> Entity<TerminalScreen> {
        if let Some((screen, _)) = self.terminals.screens.get(&user) {
            return screen.clone();
        }
        let (client, name) = (self.client.clone(), self.name_in_call(user));
        let screen = cx.new(|cx| TerminalScreen::new(client, user, name, cx));
        let sub = cx.subscribe(&screen, move |this, _, event, cx| match event {
            TerminalScreenEvent::Back => {
                this.terminals.opened = None;
                cx.notify();
            }
            TerminalScreenEvent::OnlyScreen => this.toggle_only_picture(cx),
            TerminalScreenEvent::StopWatching => this.close_terminal(user, cx),
        });
        self.terminals.screens.insert(user, (screen.clone(), sub));
        screen
    }

    /// `user`'s terminal filling the main area.
    pub(crate) fn render_opened_terminal(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let screen = self.terminal_screen(user, cx);
        let place = match self.picture_alone() {
            true => Place::Alone,
            false => Place::Open,
        };
        screen.update(cx, |screen, _| screen.drawn_in(place));
        div()
            .flex_1()
            .min_h_0()
            // What's being written beside it stays, as on a message (#270).
            .on_action(cx.listener(|this, _: &CloseTopmost, window, cx| {
                this.escape_outside_composer(window, cx);
            }))
            .child(Kept(screen))
            .into_any_element()
    }

    /// `user`'s terminal on the stage: whose it is, and Watch; once watched, a small
    /// picture of it, which opens it, and Stop watching.
    pub(crate) fn render_terminal_tile(
        &mut self,
        user: UserId,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (width, height) = size.terminal();
        let title = terminal_name(&self.name_in_call(user));
        let watched = self.client.watched_terminals().contains(&user);
        let inside = match watched {
            true => {
                let screen = self.terminal_screen(user, cx);
                screen.update(cx, |screen, _| screen.drawn_in(Place::Tile));
                Kept(screen).into_any_element()
            }
            false => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(Theme::space(2))
                .child(icon(Icon::Terminal, 28.0, c.muted))
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.text)
                        .child("Watch"),
                )
                .into_any_element(),
        };
        let does = if watched { "open" } else { "watch" };
        let stop = icon_button(
            SharedString::from(format!("terminal-stop-watching-{user}")),
            Icon::StopWatching,
            "Stop watching",
            &t,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.close_terminal(user, cx)
        }));
        div()
            .id(SharedString::from(format!("terminal-{user}")))
            .debug_selector(|| format!("terminal-{user}"))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{title}, {does}")))
            .map(reachable)
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.rail)
            .border_1()
            .border_color(c.line)
            .hover(|s| s.border_color(c.accent))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.open_terminal(user, window, cx)))
            .child(inside)
            .when(watched, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(Theme::space(1))
                        .right(Theme::space(1))
                        .rounded(px(t.radius.sm))
                        .bg(c.bg.opacity(0.85))
                        .child(stop),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(Theme::space(1))
                    .bottom(Theme::space(1))
                    .max_w(px(width - 16.0))
                    .px(Theme::space(2))
                    .py(px(2.0))
                    .rounded(px(t.radius.sm))
                    .bg(c.bg.opacity(0.85))
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .truncate()
                    .child(title),
            )
            .into_any_element()
    }
}

/// A screen that is drawn again only when it changed or has another place, and not with
/// everything else that moves in the window. For a screen reader it's drawn every time, as
/// in [`crate::sections::place`].
#[derive(IntoElement)]
struct Kept(Entity<TerminalScreen>);

impl RenderOnce for Kept {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        match window.is_a11y_active() {
            true => self.0.into_any_element(),
            false => self
                .0
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn the_question_says_who_could_see_it_and_what() {
        let asks = |others| strip(&YourTerminal::Asking, "Game night", others, &[], true).unwrap();
        assert_eq!(asks(0).title, "Share this terminal in Game night?");
        assert_eq!(
            asks(1).title,
            "Share this terminal with the other person in Game night?"
        );
        let three = asks(3);
        assert_eq!(
            three.title,
            "Share this terminal with the 3 others in Game night?"
        );
        assert!(three.asks);
        assert_eq!(three.stop, Some("Don't share"));
        let detail = three.detail.unwrap();
        assert!(detail.contains("including keys and tokens"));
        for promise in ["protected", "safe", "secure"] {
            assert!(!detail.contains(promise), "{detail}");
        }
    }

    #[test]
    fn while_it_is_shared_everyone_who_watches_is_named() {
        let on = |names: &[String]| {
            let on = YourTerminal::On { watchers: vec![] };
            strip(&on, "lounge", 5, names, true).unwrap()
        };
        let nobody = on(&[]);
        assert_eq!(nobody.title, "You're sharing a terminal in lounge");
        assert_eq!(nobody.detail.as_deref(), Some("Nobody's watching yet."));
        assert_eq!(nobody.stop, Some("Stop sharing"));
        assert!(!nobody.asks);
        let detail = |list: &[&str]| on(&names(list)).detail.unwrap();
        assert_eq!(detail(&["Bob"]), "Bob is watching.");
        assert_eq!(
            detail(&["Bob", "Ida", "Ola", "Per"]),
            "Bob, Ida, Ola and Per are watching."
        );
    }

    #[test]
    fn where_a_lock_could_go_unnoticed_thats_said_before_and_while_you_share() {
        for state in [YourTerminal::Asking, YourTerminal::On { watchers: vec![] }] {
            let says = |told| {
                let strip = strip(&state, "lounge", 1, &[], told).unwrap();
                strip
                    .detail
                    .unwrap()
                    .contains("Stop sharing before you leave.")
            };
            assert!(says(false), "{state:?}");
            assert!(!says(true), "{state:?}");
        }
    }

    #[test]
    fn only_asking_offers_to_share() {
        for state in [
            YourTerminal::Starting,
            YourTerminal::On { watchers: vec![] },
            YourTerminal::Stopping,
        ] {
            assert!(
                !strip(&state, "lounge", 1, &[], true).unwrap().asks,
                "{state:?}"
            );
        }
        assert_eq!(strip(&YourTerminal::Off, "lounge", 1, &[], false), None);
        let stopped = YourTerminal::Stopped(TerminalStop::You);
        assert_eq!(strip(&stopped, "lounge", 1, &[], false), None);
    }

    #[test]
    fn why_it_stopped_is_said_unless_you_did_it() {
        let on = YourTerminal::On { watchers: vec![] };
        let note = |before: &YourTerminal, stop| stop_note(before, &YourTerminal::Stopped(stop));
        for yours in [
            TerminalStop::You,
            TerminalStop::ShellEnded,
            TerminalStop::Left,
        ] {
            assert_eq!(note(&on, yours), None);
        }
        assert!(
            note(&on, TerminalStop::ServerLost)
                .unwrap()
                .contains("run yapp-term")
        );
        assert!(
            note(&on, TerminalStop::TakenAway)
                .unwrap()
                .contains("the server ended it")
        );
        let failed = || TerminalStop::Failed("the server didn't answer".into());
        assert_eq!(
            note(&YourTerminal::Starting, failed()).as_deref(),
            Some("Couldn't share your terminal: the server didn't answer")
        );
        assert_eq!(
            note(&on, failed()).as_deref(),
            Some("Your terminal stopped being shared: the server didn't answer")
        );
        assert_eq!(stop_note(&YourTerminal::Off, &on), None);
    }
}
