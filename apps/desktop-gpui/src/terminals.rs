//! Terminals in your call, inside the shell: the question before you share yours, and why it
//! isn't shared any more (that it is, `one_sign.rs` says all the while); then all terminals,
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
//! desktops on Linux), the question says so, and the sign's menu.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Window, div, px,
};
use yapp_client_core::call::{TerminalStop, YourTerminal};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::ended_unseen::Shown;
use crate::errors;
use crate::escape::Layer;
use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
use crate::screen_lock::TellsOfLocks;
use crate::shell::{CloseTopmost, Shell};
use crate::stage::TileId;
use crate::terminal_screen::{Place, TerminalScreen, TerminalScreenEvent};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::problem::alert;
use crate::ui::steady::Steady;

/// What the question before your terminal is shared says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Question {
    pub title: String,
    pub detail: String,
}

/// Said to whoever shares, or is about to, where a lock could go unnoticed.
pub(crate) const UNNOTICED: &str =
    "YAPP can't tell when this screen is locked. Stop sharing before you leave.";

/// The question while your terminal asks to be shared in `place`, where `others` people are
/// besides you. `told`: the app is told when the screen locks, which ends it.
pub(crate) fn question(place: &str, others: usize, told: bool) -> Question {
    let mut detail = "Everyone in the call can open it and sees what appears here, including keys \
                      and tokens. YAPP hides the keys and passwords it recognises, and misses \
                      others, especially in split panes and editors. Stopping can't undo what \
                      people saw."
        .to_owned();
    if !told {
        detail = format!("{detail} {UNNOTICED}");
    }
    Question {
        title: match others {
            0 => format!("Share this terminal in {place}?"),
            1 => format!("Share this terminal with the other person in {place}?"),
            n => format!("Share this terminal with the {n} others in {place}?"),
        },
        detail,
    }
}

/// How wide the strip's words are before its buttons go below them.
const WORDS_WIDE: f32 = 240.0;
/// What of the window's height is left to the buttons and the chat at least, by words that
/// scroll if there are more of them.
const BESIDE_WORDS: f32 = 140.0;

/// Everyone who watches, by name, however many: you should know who sees it.
pub(crate) fn watched_by(names: &[String]) -> String {
    who_watches(names, None)
}

/// The same of `what`, where you share more than that.
pub(crate) fn who_watches(names: &[String], what: Option<&str>) -> String {
    let what = what.map_or_else(String::new, |what| format!(" {what}"));
    match names {
        [] => format!("Nobody's watching{what} yet."),
        [one] => format!("{one} is watching{what}."),
        [first @ .., last] => format!("{} and {last} are watching{what}.", first.join(", ")),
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

/// Everyone in `people`'s call who shares a terminal, but you: what yours does is known
/// here, before the server says so.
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
    /// The strip's Share, which comes up by itself.
    share: Steady,
    /// Those you watch, by whose they are.
    screens: HashMap<UserId, (Entity<TerminalScreen>, Subscription)>,
    /// Whose fills the main area, instead of what else could ([`Shell::enlarged_share`]).
    pub(crate) opened: Option<UserId>,
    /// You hid your own from your stage. Others see it all the same.
    hidden: bool,
    /// Around the one that was opened last: whether the keys are in it.
    pub(crate) keys: Option<FocusHandle>,
}

impl Terminals {
    /// `hidden`: whether your own was hidden from you last, on this device.
    pub(crate) fn new(hidden: bool) -> Terminals {
        Terminals {
            hidden,
            ..Terminals::default()
        }
    }
}

impl Shell {
    /// Your terminal got further, or its watchers changed.
    pub(crate) fn your_terminal_changed(&mut self) {
        self.forget_unwatched_terminals();
        let now = self.client.your_terminal();
        // Why, is said once it has ended, and by what it was before this.
        if now == self.terminals.yours || now == YourTerminal::Stopping {
            return;
        }
        let before = std::mem::replace(&mut self.terminals.yours, now);
        let now = &self.terminals.yours;
        let unseen = &mut self.ended_unseen;
        if matches!(now, YourTerminal::Off | YourTerminal::Asking) {
            unseen.never_was(Shown::Terminal);
        }
        match now {
            YourTerminal::Stopped(_) if unseen.ended(Shown::Terminal) => self.terminals.note = None,
            YourTerminal::Stopped(_) | YourTerminal::Off => {
                if let Some(note) = stop_note(&before, now) {
                    self.terminals.note = Some(note);
                }
            }
            _ => {
                self.terminals.note = None;
                unseen.on_again(Shown::Terminal);
            }
        }
    }

    /// The app went `away` from your sight: your terminal isn't shared any more, if it was,
    /// and you read why when you're back. A closed window leaves your terminal in front of
    /// you, so that doesn't end it. The question ends too: a yes just before may still be on
    /// its way.
    pub(crate) fn terminal_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        let shared = matches!(
            self.client.your_terminal(),
            YourTerminal::Asking | YourTerminal::Starting | YourTerminal::On { .. }
        );
        if away == PutAway::WindowClosed || !shared {
            return;
        }
        // The news of it may not have been here yet.
        self.your_terminal_changed();
        self.ended_unseen.ending(Shown::Terminal, away);
        self.client.stop_terminal();
        cx.notify();
    }

    /// At the top of the main area, wherever you are: the question before your terminal
    /// is shared, or why it no longer is.
    pub(crate) fn render_terminal_question(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let yours = self.client.your_terminal();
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
        if yours != YourTerminal::Asking {
            let note = self.terminals.note.clone()?;
            return Some(self.render_note_bar("terminal-note-bar", note, cx, |this| {
                this.terminals.note = None
            }));
        }
        let asked = question(place, others, TellsOfLocks::now(cx));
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
                    .child(asked.title.clone()),
            )
            .child(div().text_color(c.soft).child(asked.detail.clone()));
        let refuse = secondary_button("terminal-stop", "Don't share", &t)
            .debug_selector(|| "terminal-stop".to_owned())
            .flex_none()
            .on_click(cx.listener(|this, _, _, cx| {
                this.client.stop_terminal();
                cx.notify();
            }));
        let share = primary_button("terminal-share", "Share", true, &t)
            .debug_selector(|| "terminal-share".to_owned())
            .flex_none()
            .on_click(cx.listener(|this, click, _, cx| {
                if this.terminals.share.meant(click) {
                    this.client.share_terminal();
                    cx.notify();
                }
            }));
        let share = match covered {
            true => share,
            false => self.terminals.share.watch(share),
        };
        let bar = alert(asked.title)
            .debug_selector(|| "your-terminal".to_owned())
            .aria_description(asked.detail)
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
                            .child(refuse)
                            .child(share),
                    ),
            );
        Some(bar.into_any_element())
    }

    /// Whose terminals have a tile on the stage of `people`'s call, which is yours: your own
    /// first, for as long as others can see it.
    pub(crate) fn terminal_tiles_in(&self, people: &[VoiceStateDto]) -> Vec<UserId> {
        let me = self.client.user_id();
        let yours = self.shares_a_terminal().then_some(me);
        yours.into_iter().chain(sharers(people, me)).collect()
    }

    /// Whether others can see a terminal of yours now.
    fn shares_a_terminal(&self) -> bool {
        matches!(self.client.your_terminal(), YourTerminal::On { .. })
    }

    /// Whether `user`'s terminal is drawn for you: you watch it, or it's yours and you
    /// haven't hidden it.
    pub(crate) fn has_open_terminal(&self, user: UserId) -> bool {
        match user == self.client.user_id() {
            true => self.shares_a_terminal() && !self.terminals.hidden,
            false => self.client.watched_terminals().contains(&user),
        }
    }

    /// Hide your own terminal from yourself, or show it again (from its grey tile); kept on
    /// this device. What others see of it is as it was.
    pub(crate) fn hide_your_terminal(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.terminals.hidden = hidden;
        self.client.hide_your_terminal(hidden);
        self.forget_unwatched_terminals();
        cx.notify();
    }

    /// Whose terminal fills the main area now: one you opened, in the open conversation's
    /// call, while you're in it and watch it.
    pub(crate) fn opened_terminal_here(&self) -> Option<UserId> {
        let user = self.terminals.opened?;
        let here = self.channel.is_some() && self.client.voice_here() == self.channel;
        (here && self.has_open_terminal(user)).then_some(user)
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

    /// Watch `user`'s terminal on its tile. Whether you do now: it may have ended just now.
    pub(crate) fn watch_terminal(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if user != self.client.user_id() && !self.has_open_terminal(user) {
            if self.no_terminal_while_trying_out() {
                return false;
            }
            self.terminals.screens.remove(&user);
            self.client.watch_terminal(user);
        }
        self.has_open_terminal(user)
    }

    /// Watch `user`'s terminal, or go back to it, filling the main area: it's there to be
    /// read. The keys go to it, and come back to where they were (`escape.rs`).
    pub(crate) fn open_terminal(
        &mut self,
        user: UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.watch_terminal(user, cx) {
            return;
        }
        self.terminals.opened = Some(user);
        self.large_press = Default::default();
        // One thing fills the main area at a time.
        self.enlarged_share = None;
        self.enlarged_camera = None;
        self.keep_for_later(window.focused(cx), cx);
        let screen = self.terminal_screen(user, cx).read(cx);
        let (focus, around) = (screen.focus.clone(), screen.around.clone());
        self.terminals.keys = Some(around);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn close_terminal(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.client.unwatch_terminal(user);
        self.forget_unwatched_terminals();
        cx.notify();
    }

    /// Let go of terminals no longer watched, whoever ended that. One of them doesn't fill
    /// the main area by itself when it's watched again.
    pub(crate) fn forget_unwatched_terminals(&mut self) {
        let mut screens = std::mem::take(&mut self.terminals.screens);
        screens.retain(|user, _| self.has_open_terminal(*user));
        self.terminals.screens = screens;
        if (self.terminals.opened).is_some_and(|user| !self.has_open_terminal(user)) {
            self.terminals.opened = None;
        }
    }

    /// `user`'s terminal has something new to show.
    pub(crate) fn terminal_screen_came(&mut self, user: UserId, cx: &mut Context<Self>) {
        match self.has_open_terminal(user) {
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
            TerminalScreenEvent::Pressed(count) => this.large_pressed_in_a_row(*count, cx),
            TerminalScreenEvent::OnlyScreen => this.toggle_only_picture(cx),
            TerminalScreenEvent::PutAway if user == this.client.user_id() => {
                this.hide_your_terminal(true, cx)
            }
            TerminalScreenEvent::PutAway => this.close_terminal(user, cx),
            TerminalScreenEvent::StopSharing => {
                this.client.stop_terminal();
                cx.notify();
            }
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
        let view = div().id("terminal-and-its-menu");
        let view = match self.brings(TileId::Terminal(user)) {
            Some(tile) => self.large_with_menu(view, &tile, cx),
            None => view,
        };
        view.flex_1()
            .min_h_0()
            // What's being written beside it stays, as on a message (#270).
            .on_action(cx.listener(|this, _: &CloseTopmost, window, cx| {
                this.escape_outside_composer(window, cx);
            }))
            .child(Kept(screen))
            .into_any_element()
    }

    /// `user`'s terminal as its tile shows it: small, but to be read.
    pub(crate) fn render_small_terminal(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let screen = self.terminal_screen(user, cx);
        screen.update(cx, |screen, _| screen.drawn_in(Place::Tile));
        Kept(screen).into_any_element()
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
        let asks = |others| question("Game night", others, true);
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
        let detail = three.detail;
        assert!(detail.contains("including keys and tokens"));
        for promise in ["protected", "safe", "secure"] {
            assert!(!detail.contains(promise), "{detail}");
        }
    }

    #[test]
    fn while_it_is_shared_everyone_who_watches_is_named() {
        assert_eq!(watched_by(&[]), "Nobody's watching yet.");
        let detail = |list: &[&str]| watched_by(&names(list));
        assert_eq!(detail(&["Bob"]), "Bob is watching.");
        assert_eq!(
            detail(&["Bob", "Ida", "Ola", "Per"]),
            "Bob, Ida, Ola and Per are watching."
        );
    }

    #[test]
    fn where_a_lock_could_go_unnoticed_thats_said_before_you_share() {
        let says = |told| question("lounge", 1, told).detail.contains(UNNOTICED);
        assert!(says(false) && !says(true));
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
