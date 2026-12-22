//! Terminals in your call, inside the shell: the question before you share yours, the bar
//! that says all the while that you do and who watches, and Stop; then others' terminals,
//! as tiles on the stage and one of them filling the main area. The screen itself is
//! `terminal_screen.rs`'s.
//!
//! You share a terminal of your own by running `yapp-term` in it. The question then comes
//! up by itself while you may be typing, so it's a strip that takes no keys and not a
//! dialog: an Enter meant for a message can't share a terminal.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{TerminalStop, YourTerminal};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::terminal_screen::{Place, TerminalScreen, TerminalScreenEvent, terminal_name};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::watching::SHARE_TILE_WIDTH;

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

/// The strip while your terminal asks or is shared in `place`, where `others` people are
/// besides you, and `watching` are the names of who sees it.
pub(crate) fn strip(
    terminal: &YourTerminal,
    place: &str,
    others: usize,
    watching: &[String],
) -> Option<Strip> {
    Some(match terminal {
        YourTerminal::Off | YourTerminal::Stopped(_) => return None,
        YourTerminal::Asking => Strip {
            title: match others {
                0 => format!("Share this terminal in {place}?"),
                1 => format!("Share this terminal with the other person in {place}?"),
                n => format!("Share this terminal with the {n} others in {place}?"),
            },
            detail: Some(
                "Everyone in the call can open it and sees what appears here, including keys \
                 and tokens. YAPP hides the keys and passwords it recognises, and misses \
                 others, especially in split panes and editors. Stopping can't undo what \
                 people saw."
                    .to_owned(),
            ),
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
            detail: Some(watched_by(watching)),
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
        TerminalStop::NotAllowed => "You can't share a terminal in this call.".to_owned(),
        TerminalStop::Failed(why) => match before {
            YourTerminal::On { .. } => format!("Your terminal stopped being shared: {why}"),
            _ => format!("Couldn't share your terminal: {why}"),
        },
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
    /// Why yours isn't shared any more, until you close it or share again.
    note: Option<String>,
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
        let before = std::mem::replace(&mut self.terminals.yours, now);
        let now = &self.terminals.yours;
        if before == *now {
            return;
        }
        match stop_note(&before, now) {
            Some(note) => self.terminals.note = Some(note),
            None if !matches!(now, YourTerminal::Stopped(_) | YourTerminal::Off) => {
                self.terminals.note = None
            }
            None => {}
        }
    }

    /// At the top of the main area, wherever you are: the question, or that your terminal
    /// is shared and with whom, or why it no longer is.
    pub(crate) fn render_your_terminal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        let Some(strip) = strip(&yours, place, others, &watching) else {
            let note = self.terminals.note.clone()?;
            return Some(self.render_note_bar("terminal-note-bar", note, cx, |this| {
                this.terminals.note = None
            }));
        };
        let words = div()
            .flex_1()
            .min_w_0()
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
            button.flex_none().on_click(cx.listener(|this, _, _, cx| {
                this.client.stop_terminal();
                cx.notify();
            }))
        });
        let share = strip.asks.then(|| {
            primary_button("terminal-share", "Share", true, &t)
                .flex_none()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.client.share_terminal();
                    cx.notify();
                }))
        });
        let bar = div()
            .id("your-terminal")
            .debug_selector(|| "your-terminal".to_owned())
            .role(if strip.asks {
                Role::Alert
            } else {
                Role::Region
            })
            .aria_label(strip.title)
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
            .child(words)
            .children(stop)
            .children(share);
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

    /// Watch `user`'s terminal, or go back to it, filling the main area: it's there to be
    /// read. The keys go to it, and come back to where they were (`escape.rs`).
    fn open_terminal(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.client.watched_terminals().contains(&user) {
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
                    screen.update(cx, |_, cx| cx.notify());
                }
            }
            false => {
                self.forget_unwatched_terminals();
                cx.notify();
            }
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
        screen.update(cx, |screen, _| screen.drawn_in(Place::Open));
        div().flex_1().min_h_0().child(screen).into_any_element()
    }

    /// `user`'s terminal on the stage: whose it is, and Watch; once watched, a small
    /// picture of it, which opens it, and Stop watching.
    pub(crate) fn render_terminal_tile(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let title = terminal_name(&self.name_in_call(user));
        let watched = self.client.watched_terminals().contains(&user);
        let inside = match watched {
            true => {
                let screen = self.terminal_screen(user, cx);
                screen.update(cx, |screen, _| screen.drawn_in(Place::Tile));
                screen.into_any_element()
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
            .w(px(SHARE_TILE_WIDTH))
            .h(px(SHARE_TILE_WIDTH * 9.0 / 16.0))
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
                    .max_w(px(SHARE_TILE_WIDTH - 16.0))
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
        let asks = |others| strip(&YourTerminal::Asking, "Game night", others, &[]).unwrap();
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
            strip(&on, "lounge", 5, names).unwrap()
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
    fn only_asking_offers_to_share() {
        for state in [
            YourTerminal::Starting,
            YourTerminal::On { watchers: vec![] },
            YourTerminal::Stopping,
        ] {
            assert!(!strip(&state, "lounge", 1, &[]).unwrap().asks, "{state:?}");
        }
        assert_eq!(strip(&YourTerminal::Off, "lounge", 1, &[]), None);
        let stopped = YourTerminal::Stopped(TerminalStop::You);
        assert_eq!(strip(&stopped, "lounge", 1, &[]), None);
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
