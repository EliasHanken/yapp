//! "YAPP closed unexpectedly" (beta slice 8): after a crash, the waiting reports are
//! offered once, with exactly what would be sent. Send sends them, Don't send (and
//! Escape) deletes them, and "Always send crash reports" is the same setting as the
//! switch in Settings › Privacy. Nothing is sent before the person says so.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_crash::store::{Consent, Pending};

use crate::form;
use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::check_box::check_row;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::scrollbar::Scrolls as _;

/// What the person chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashSheetEvent {
    /// Send the waiting reports; with `always`, from now on without asking.
    Send { always: bool },
    /// Delete them.
    DontSend,
}

/// The choice to keep on this device after the sheet: "Always send" is the switch's
/// `always`; otherwise the choice stays as it was (asking).
pub fn consent_after(event: CrashSheetEvent) -> Option<Consent> {
    match event {
        CrashSheetEvent::Send { always: true } => Some(Consent::Always),
        CrashSheetEvent::Send { always: false } | CrashSheetEvent::DontSend => None,
    }
}

/// What the sheet says a report holds.
pub const WHATS_IN_A_REPORT: &str = "A crash report helps us fix this. It holds the app \
     version, your system, and where in YAPP it stopped. No messages, names or addresses.";

/// The exact text that is sent for `reports`, one after another.
pub fn sent_text(reports: &[Pending]) -> String {
    reports
        .iter()
        .map(|p| String::from_utf8_lossy(&p.bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct CrashSheet {
    theme: Theme,
    reports: Vec<Pending>,
    /// "See what's sent" is open.
    showing: bool,
    always: bool,
    focus: FocusHandle,
}

impl EventEmitter<CrashSheetEvent> for CrashSheet {}

impl CrashSheet {
    pub fn new(theme: Theme, reports: Vec<Pending>, cx: &mut Context<Self>) -> CrashSheet {
        CrashSheet {
            theme,
            reports,
            showing: false,
            always: false,
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for CrashSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CrashSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = "YAPP closed unexpectedly".into();
        let count = self.reports.len();
        let see = if self.showing {
            "Hide what's sent"
        } else {
            "See what's sent"
        };
        let send: SharedString = if count > 1 {
            format!("Send {count} reports").into()
        } else {
            "Send".into()
        };
        form::trap_focus(div().id("crash-sheet"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(520.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some(WHATS_IN_A_REPORT.into()),
                icon_button("crash-close", Icon::Close, "Don't send (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CrashSheetEvent::DontSend))),
                &t,
            ))
            .child(
                div().child(
                    button::secondary_button("crash-see", see, &t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.showing = !this.showing;
                            cx.notify();
                        },
                    )),
                ),
            )
            .when(self.showing, |d| {
                d.child(
                    div()
                        .id("crash-sent-text")
                        .role(Role::Document)
                        .aria_label("What's sent")
                        .max_h(px(260.0))
                        .p(Theme::space(3))
                        .rounded(px(t.radius.sm))
                        .bg(c.hover)
                        .font_family("monospace")
                        .text_size(px(t.size.caption))
                        .whitespace_normal()
                        .child(sent_text(&self.reports))
                        .scrolls(&t),
                )
            })
            .child(
                check_row("crash-always", "Always send crash reports", self.always, &t).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.always = !this.always;
                        cx.notify();
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("crash-dont-send", "Don't send", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(CrashSheetEvent::DontSend)),
                        ),
                    )
                    .child(
                        button::primary_button("crash-send", send, true, &t).on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.emit(CrashSheetEvent::Send {
                                    always: this.always,
                                });
                            },
                        )),
                    ),
            )
            .child(
                note(
                    "Reports go only to this server. Change this in Settings › Privacy.",
                    &t,
                )
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::NORMAL),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn where_reports_go_is_there_for_a_screen_reader(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| CrashSheet::new(Theme::load(true), vec![], cx));
        let tree = crate::a11y_tree::tree(cx);
        tree.explains(&["Reports go only to this server. Change this in Settings › Privacy."]);
    }
}
