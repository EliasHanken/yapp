//! Quick capture's shortcut, on the Sharing page: on or off, and its keys
//! (`quick_capture::shortcut` keeps and registers them).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, KeyDownEvent,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Subscription, div,
    prelude::FluentBuilder as _, px,
};

use super::check::Check;
use super::{SettingsPanel, helper_text, section};
use crate::form;
use crate::quick_capture;
use crate::settings::find::QUICK_CAPTURE;
use crate::theme::Theme;
use crate::ui::problem::problem;

/// What the group remembers while Settings is open.
#[derive(Default)]
pub(super) struct CaptureSection {
    /// Waiting for the new keys.
    picking: bool,
    /// Why the last keys pressed can't be used.
    refused: Option<String>,
    /// The shortcut may be turned off elsewhere, or fail.
    _sub: Option<Subscription>,
}

/// What the switch does, on macOS (`mac`) or elsewhere, where nobody is asked.
fn detail(mac: bool) -> &'static str {
    match mac {
        true => {
            "Drag over a part of the screen and pick a chat, without opening YAPP. macOS asks \
             once to let YAPP record your screen."
        }
        false => "Drag over a part of the screen and pick a chat, without opening YAPP.",
    }
}

impl CaptureSection {
    pub(super) fn new(cx: &mut Context<SettingsPanel>) -> Self {
        CaptureSection {
            _sub: quick_capture::current(cx).map(|q| cx.observe(&q, |_, _, cx| cx.notify())),
            ..CaptureSection::default()
        }
    }
}

impl SettingsPanel {
    /// Wait for the shortcut's new keys.
    pub(super) fn start_picking_capture_keys(&mut self, cx: &mut Context<Self>) {
        self.capture.picking = true;
        self.capture.refused = None;
        cx.notify();
    }

    pub(super) fn picks_capture_keys(&self) -> bool {
        self.capture.picking
    }

    /// Escape while waiting for keys: stop waiting. Whether it was.
    pub(super) fn stop_picking_capture_keys(&mut self, cx: &mut Context<Self>) -> bool {
        self.capture.refused = None;
        let was = std::mem::take(&mut self.capture.picking);
        if was {
            cx.notify();
        }
        was
    }

    /// While waiting for the shortcut's keys: take the ones pressed, so they don't reach
    /// the rest of the window. Ones that can't be used are said, and it waits on.
    pub(super) fn pick_capture_keys(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.capture.picking {
            return;
        }
        cx.stop_propagation();
        if ev.keystroke.key == "escape" {
            self.stop_picking_capture_keys(cx);
            return;
        }
        let Some(current) = quick_capture::current(cx) else {
            return;
        };
        let picked = current.update(cx, |q, cx| q.pick_keys(&ev.keystroke, cx));
        self.capture.picking = picked.is_err();
        self.capture.refused = picked.err();
        cx.notify();
    }

    /// The group; `None` where there's no such shortcut.
    pub(super) fn render_quick_capture(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let current = quick_capture::current(cx)?;
        let (on, keys, trouble, suggestion) = {
            let q = current.read(cx);
            (
                q.shortcut_on(),
                q.shortcut_label(),
                q.shortcut_trouble().map(str::to_owned),
                q.other_suggestion(),
            )
        };
        let trouble = self.capture.refused.clone().or(trouble);
        let hint = match (on, &trouble) {
            (true, None) => format!("Press {keys} now to try it. Works while YAPP is running."),
            _ => "Works while YAPP is running, its window closed too.".to_owned(),
        };
        let shown = match self.capture.picking {
            true => "Press the new keys… (Escape cancels)".to_owned(),
            false => keys,
        };
        let toggle = self.check_row(
            Check {
                id: "capture-shortcut",
                label: "A shortcut in every app",
                detail: detail(cfg!(target_os = "macos")),
                checked: on,
                enabled: true,
            },
            |_, on, cx| {
                if let Some(current) = quick_capture::current(cx) {
                    current.update(cx, |q, cx| q.turn_shortcut(on, cx));
                }
            },
            cx,
        );
        let row = div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(div().text_color(c.muted).child("Keys"))
            .child(
                div()
                    .id("capture-keys")
                    .role(Role::Status)
                    .aria_label(format!("Keys: {shown}"))
                    .child(shown),
            )
            .child(
                form::link("capture-keys-change", "Change", c.accent_text, &t)
                    .aria_label("Change the shortcut's keys")
                    .focusable()
                    .on_click(cx.listener(|this, _, _, cx| this.start_picking_capture_keys(cx))),
            )
            .when_some(suggestion, |d, suggestion| {
                let words = format!("Use {suggestion}");
                d.child(
                    form::link("capture-keys-reset", words, c.muted, &t)
                        .focusable()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stop_picking_capture_keys(cx);
                            if let Some(current) = quick_capture::current(cx) {
                                current.update(cx, |q, cx| q.use_suggested_keys(cx));
                            }
                        })),
                )
            });
        let group = section(&t, QUICK_CAPTURE)
            .child(toggle)
            .child(row)
            .children(trouble.map(|why| problem(why, &t).text_size(px(t.size.small))))
            .child(helper_text(hint, &t));
        Some(group.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_mac_is_said_to_ask_about_the_screen() {
        assert!(detail(true).contains("macOS asks once"));
        assert!(!detail(false).contains("macOS"));
    }
}
