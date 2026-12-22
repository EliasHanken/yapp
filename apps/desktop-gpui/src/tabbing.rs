//! Tab and ⇧Tab in the main window: from control to control, as they do in a dialog
//! (`form::trap_focus`, which keeps them to itself). A message box takes them first: Tab
//! for its suggestions, ⇧Tab to go to the messages.

use gpui::{App, Context, KeyBinding, Window, actions};

use crate::escape::Layer;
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
    /// Move the keys to the next control, or the one before, but never to what's covered:
    /// under a dialog they stay (it takes Tab itself), under the image viewer they go
    /// back into it.
    pub(crate) fn step_control(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match forward {
            _ if self.has_modal() || self.confirming.is_some() => {}
            _ if self.step_in_image_viewer(forward, window, cx) => {}
            true => window.focus_next(cx),
            false => window.focus_prev(cx),
        }
    }

    /// What had the keys is gone from the window: a button that did its job, a row whose
    /// people left. They go to what held it, or to the window itself, so Tab, ⌘K and
    /// push-to-talk still work. Not to the message box, where a second Enter would send
    /// what's written there.
    pub(crate) fn keep_the_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open(Layer::EnlargedShare, cx) {
            // Something enlarged covers it: given back when that closes (`return_keys`).
            self.keys_before_enlarged = window.focused(cx);
            window.focus(&self.focus, cx);
            return;
        }
        let held_it = window.focus_lost_restore_target(cx);
        window.focus(&held_it.unwrap_or_else(|| self.focus.clone()), cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{FocusHandle, Focusable as _, TestAppContext};
    use yapp_domain::Role;

    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::gallery::testing::image;
    use crate::shell_fixture::{COVERS, Opened, message, open, person, workspace};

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

    /// Where Tab (or `key`) goes in `presses`, from where the keys are now.
    fn walk(o: &mut Opened<'_>, key: &'static str, presses: usize) -> Vec<FocusHandle> {
        (0..presses)
            .filter_map(|_| {
                o.cx.simulate_keystrokes(key);
                o.cx.update(|window, cx| window.focused(cx))
            })
            .collect()
    }

    #[gpui::test]
    fn tab_never_leaves_what_covers_the_window(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        let behind = walk(&mut o, "tab", 60);
        for (name, cover) in COVERS {
            o.shell(cover);
            for key in ["tab", "shift-tab"] {
                let stops = walk(&mut o, key, 60);
                assert!(!stops.iter().any(|f| behind.contains(f)), "{key} in {name}");
            }
            o.shell(|s, window, cx| s.escape(window, cx));
        }
    }

    /// As after the control that had the keys went away.
    #[gpui::test]
    fn tab_goes_back_into_the_image_viewer(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Owner, &["general"])],
            vec![],
        );
        o.shell(|s, window, cx| {
            s.open_image_viewer(image("cat.png"), window, cx);
            s.focus_composer(window, cx);
        });
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Download…"));
    }

    #[gpui::test]
    fn the_viewer_keeps_the_keys_when_its_button_goes(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let mut sent = message(home.channels[0].id, 1, &person("Mira"), "two");
        sent.attachments = vec![image("cat.png"), image("dog.png")];
        let first = sent.attachments[0].clone();
        let mut o = open(cx, vec![home], vec![sent]);
        o.shell(|s, window, cx| s.open_image_viewer(first, window, cx));
        while focused(&mut o).as_deref() != Some("Next image") {
            o.cx.simulate_keystrokes("tab");
        }
        o.press("enter");
        a11y_tree::tree(o.cx).labelled("Image: dog.png");
        o.cx.simulate_keystrokes("left");
        a11y_tree::tree(o.cx).labelled("Image: cat.png");
    }

    #[gpui::test]
    fn tab_goes_on_from_the_edit_box(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let sent = message(home.channels[0].id, 1, &person("Mira"), "helo");
        let mut o = open(cx, vec![home], vec![sent]);
        o.shell(|s, window, cx| {
            let row = s.list.as_mut().unwrap().row(0).unwrap().clone();
            s.start_edit(ComposeTarget::Channel, &row, window, cx);
        });
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Add or swap the GIF"));
        o.cx.simulate_keystrokes("shift-tab");
        assert_eq!(focused(&mut o).as_deref(), Some("Edit message"));
    }
}
