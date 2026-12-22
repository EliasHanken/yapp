//! Tab and ⇧Tab in the main window: from control to control, as they do in a dialog
//! (`form::trap_focus`, which keeps them to itself). A message box takes them first: Tab
//! for its suggestions, ⇧Tab to go to the messages.

use gpui::{App, Context, KeyBinding, Window, actions};

use crate::shell::Shell;

actions!(yapp_shell_tabs, [NextControl, PreviousControl]);

pub fn bind_keys(cx: &mut App) {
    let shell = Some("Shell");
    cx.bind_keys([
        KeyBinding::new("tab", NextControl, shell),
        KeyBinding::new("shift-tab", PreviousControl, shell),
    ]);
}

impl Shell {
    /// Move the keys to the next control, or the one before. Not from a dialog that
    /// doesn't take Tab itself: they'd go to what it covers.
    pub(crate) fn step_control(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match forward {
            _ if self.has_modal() => {}
            true => window.focus_next(cx),
            false => window.focus_prev(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable as _, TestAppContext};
    use yapp_domain::Role;

    use crate::a11y_tree;
    use crate::shell_fixture::{Opened, open, workspace};

    fn focused(o: &mut Opened<'_>) -> Option<String> {
        let tree = a11y_tree::tree(o.cx);
        let on = tree.focus?;
        let node = tree.nodes.into_iter().find(|n| n.key == on)?;
        node.label
    }

    #[gpui::test]
    fn tab_walks_from_the_message_box_round_the_window(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        let mut walked = Vec::new();
        for _ in 0..60 {
            o.cx.simulate_keystrokes("tab");
            walked.extend(focused(&mut o));
            if o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window)) {
                break;
            }
        }
        for control in ["New channel", "Details panel"] {
            assert!(walked.iter().any(|l| l == control), "{control}: {walked:?}");
        }
        assert!(walked.len() < 60, "and back to the message box");
    }

    #[gpui::test]
    fn tab_under_a_dialog_goes_nowhere(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.new_channel(window, cx));
        let before = focused(&mut o);
        o.shell(|s, window, cx| s.step_control(true, window, cx));
        assert_eq!(focused(&mut o), before);
    }
}
