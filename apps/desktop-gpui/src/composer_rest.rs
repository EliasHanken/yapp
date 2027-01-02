//! When a message box you wrote in goes back to its one-line rest: when you go to another
//! channel, or walk off with Tab. Not when a press takes the keys from it, or a screen
//! reader does. The box is taller while it's open, so the messages above it would move
//! under the pointer, and a button pressed there wouldn't be under it any more when the
//! mouse button comes up: the press would do nothing.

use gpui::{App, Context, Focusable as _, Window};

use crate::composer::ComposeTarget;
use crate::shell::Shell;

impl Shell {
    /// Whether `target`'s text, or one of the tools around it, has the keys.
    pub(crate) fn keys_are_in(&self, target: ComposeTarget, window: &Window, cx: &App) -> bool {
        let around = match target {
            ComposeTarget::Channel => &self.composer_focus,
            ComposeTarget::Thread => &self.thread_composer_focus,
        };
        self.composer(target)
            .is_some_and(|c| c.input.focus_handle(cx).is_focused(window))
            || around.contains_focused(window, cx)
    }

    /// Before drawing: the box that has the keys opens, and stays open from now on.
    pub(crate) fn keep_open_what_you_write_in(&mut self, window: &Window, cx: &mut Context<Self>) {
        for target in [ComposeTarget::Channel, ComposeTarget::Thread] {
            if self.keys_are_in(target, window, cx)
                && let Some(composer) = self.composer_mut(target)
            {
                composer.stays_open = true;
            }
        }
    }

    /// You're going elsewhere: a box without the keys rests, unless something is in it.
    pub(crate) fn let_boxes_rest(&mut self) {
        for target in [ComposeTarget::Channel, ComposeTarget::Thread] {
            if let Some(composer) = self.composer_mut(target) {
                composer.stays_open = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Focusable as _, Modifiers, MouseButton, Pixels, TestAppContext, point, px};
    use yapp_domain::{ReactionEmoji, Role};
    use yapp_protocol::http::{MessageDto, ReactionDto, WorkspaceDto};
    use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto};

    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{Opened, message, open, person, workspace};

    const BUTTON: &str = "component-in";
    const REACTION: &str = "reaction-0";
    /// The lowest message's words, which are a link.
    const LINK: &str = "text-1";
    /// The other message's words, which aren't.
    const WORDS: &str = "text-0";

    fn home() -> WorkspaceDto {
        workspace("Home", Role::Member, &["general", "plans"])
    }

    /// A few words, and under them a bot's message that's a link, with a button and a
    /// reaction.
    fn said(home: &WorkspaceDto) -> Vec<MessageDto> {
        let channel = home.channels[0].id;
        let words = message(channel, 1, &person("Ann"), "Lunch, anyone?");
        let mut card = message(channel, 2, &person("Mira"), "[menu](https://menu.example)");
        card.author.bot = true;
        card.components = vec![ComponentDto::Button(ButtonDto {
            custom_id: "in".into(),
            label: "In".into(),
            style: ButtonStyle::Primary,
        })];
        card.reactions = Some(vec![ReactionDto {
            emoji: ReactionEmoji::parse("👍").expect("an emoji"),
            count: 1,
            me: false,
        }]);
        vec![words, card]
    }

    /// #general, with the caret in its empty message box.
    fn writing(cx: &mut TestAppContext) -> Opened<'_> {
        let home = home();
        let messages = said(&home);
        let mut o = open(cx, vec![home], messages);
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        o
    }

    fn bounds(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
        o.cx.debug_bounds(what).expect(what)
    }

    /// Press `what` as a hand does: down, a frame, up. It must be where it was when
    /// the button comes up.
    fn press(o: &mut Opened<'_>, what: &'static str) {
        let before = bounds(o, what);
        let at = before.origin + point(px(8.0), before.size.height / 2.0);
        o.cx.simulate_mouse_move(at, None, Modifiers::none());
        o.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        o.cx.run_until_parked();
        assert_eq!(bounds(o, what), before, "{what} stays put");
        o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        o.cx.run_until_parked();
    }

    /// Whether the press on `what` did something. Nothing connects, so the reaction waits, and
    /// what the button sends fails and that's said; the link asks before it goes where it goes.
    fn counted(o: &mut Opened<'_>, what: &str) -> bool {
        o.until(|s| match what {
            REACTION => s.client.changes_waiting().is_ok_and(|n| n == 1),
            _ => s.composer_notice.is_some() || s.confirming.is_some(),
        })
    }

    #[gpui::test]
    fn pressing_something_while_you_write_moves_nothing(cx: &mut TestAppContext) {
        let mut o = writing(cx);
        for what in [REACTION, BUTTON, LINK, WORDS] {
            o.shell(|s, window, cx| {
                s.drop_problem();
                s.focus_composer(window, cx);
                cx.notify();
            });
            press(&mut o, what);
            assert!(
                what == WORDS || counted(&mut o, what),
                "the press on {what} counts"
            );
            if [REACTION, BUTTON].contains(&what) {
                let writing = o.shell(|s, window, cx| {
                    let caret = s.composer.input.focus_handle(cx);
                    caret.is_focused(window)
                });
                assert!(writing, "after {what} you write on");
            }
        }
    }

    /// A screen reader puts the keys on a button before it presses it.
    #[gpui::test]
    fn a_button_that_gets_the_keys_first_stays_put_too(cx: &mut TestAppContext) {
        let mut o = writing(cx);
        let before = bounds(&mut o, BUTTON);
        o.shell(|s, window, cx| window.focus(&s.list_focus, cx));
        assert_eq!(bounds(&mut o, BUTTON), before);
        press(&mut o, BUTTON);
        assert!(counted(&mut o, BUTTON));
    }

    #[gpui::test]
    fn a_threads_box_stays_as_it_was_too(cx: &mut TestAppContext) {
        let mut o = writing(cx);
        o.shell(|s, window, cx| {
            let root = s.list.as_mut().and_then(|l| l.row(0)).expect("a message");
            s.open_thread(&root, window, cx);
            s.focus_composer_of(ComposeTarget::Thread, window, cx);
        });
        let before = bounds(&mut o, "thread-composer-box");
        press(&mut o, WORDS);
        assert_eq!(bounds(&mut o, "thread-composer-box"), before);
    }

    #[gpui::test]
    fn it_rests_in_the_next_channel_and_when_you_tab_away(cx: &mut TestAppContext) {
        let mut o = writing(cx);
        // Its tools are there while you write.
        let has_tools = |o: &mut Opened<'_>| o.cx.debug_bounds("composer-emoji").is_some();
        assert!(has_tools(&mut o));
        o.shell(|s, window, cx| window.focus(&s.list_focus, cx));
        o.shell(|s, _, cx| s.select_channel(s.workspaces[0].channels[1].id, cx));
        assert!(!has_tools(&mut o));

        o.shell(|s, window, cx| s.focus_composer(window, cx));
        assert!(has_tools(&mut o));
        for _ in 0..20 {
            o.cx.simulate_keystrokes("tab");
            let inside = o.shell(|s, window, cx| {
                s.composer.input.focus_handle(cx).is_focused(window)
                    || s.composer_focus.contains_focused(window, cx)
            });
            if !inside {
                break;
            }
        }
        assert!(!has_tools(&mut o));
    }
}
