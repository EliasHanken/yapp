//! "Save your recovery codes" (beta slice 4): the codes, shown once after signing up or
//! making new ones, with Copy and Save as file…, and "I saved them" to go on, which tells
//! the server they're saved: only then do they work, and the old ones end. The codes are
//! held only while this is shown: going on drops them, and they're never logged.

use std::path::{Path, PathBuf};

use gpui::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientError, ClientHandle, RecoveryCodes};
use yapp_domain::RecoveryBatchId;

use crate::errors;
use crate::file_dialog;
use crate::form;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note;
use crate::ui::problem::outcome;

/// The sheet is done, and the codes are gone from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodesDone {
    /// Saved and confirmed: they work, and the account's earlier ones ended.
    Saved,
    /// They waited too long or newer ones replaced them: they'll never work, and the
    /// account's earlier codes (if any) still do.
    Expired,
    /// "Later": not confirmed, so they won't work; the app asks again next time.
    Later,
}

/// The codes while they're shown; dropped once the server has its answer.
pub(crate) struct HeldCodes {
    codes: Option<RecoveryCodes>,
    batch: RecoveryBatchId,
}

impl HeldCodes {
    pub(crate) fn new(codes: RecoveryCodes) -> HeldCodes {
        HeldCodes {
            batch: codes.batch(),
            codes: Some(codes),
        }
    }

    pub(crate) fn shown(&self) -> &[String] {
        self.codes.as_ref().map_or(&[], |c| c.shown())
    }

    /// The codes one per line, to copy or save; none once finished.
    pub(crate) fn text(&self) -> Option<String> {
        self.codes.as_ref().map(RecoveryCodes::as_text)
    }

    pub(crate) fn batch(&self) -> RecoveryBatchId {
        self.batch
    }

    /// "Later": the codes are dropped unconfirmed.
    pub(crate) fn put_off(&mut self) -> CodesDone {
        self.codes = None;
        CodesDone::Later
    }

    /// What confirming them came to: done (and the codes dropped), or `None` to show the
    /// codes still and let the person try again.
    pub(crate) fn confirmed(&mut self, result: Result<(), ClientError>) -> Option<CodesDone> {
        let done = match result {
            Ok(()) => CodesDone::Saved,
            Err(ClientError::RecoveryCodesExpired) => CodesDone::Expired,
            Err(_) => return None,
        };
        self.codes = None;
        Some(done)
    }
}

pub struct RecoverySheet {
    rt: crate::job::Jobs,
    client: ClientHandle,
    theme: Theme,
    codes: HeldCodes,
    /// "I saved them" is on its way to the server.
    confirming: bool,
    /// Offers "Later" (where the app asks again next launch: after sign-up, and in the
    /// step that asks), so a confirm that keeps failing isn't a dead end.
    later: bool,
    /// What Copy or Save did.
    note: Option<Result<String, String>>,
    focus: FocusHandle,
}

impl EventEmitter<CodesDone> for RecoverySheet {}

impl Focusable for RecoverySheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RecoverySheet {
    /// `client` is the account the codes are for; it confirms them.
    pub fn new(
        codes: RecoveryCodes,
        client: ClientHandle,
        rt: crate::job::Jobs,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> RecoverySheet {
        RecoverySheet {
            rt,
            client,
            theme,
            codes: HeldCodes::new(codes),
            confirming: false,
            later: false,
            note: None,
            focus: cx.focus_handle(),
        }
    }

    /// Offer "Later" too.
    pub fn with_later(mut self) -> RecoverySheet {
        self.later = true;
        self
    }

    fn later(&mut self, cx: &mut Context<Self>) {
        if self.confirming {
            return;
        }
        let done = self.codes.put_off();
        cx.emit(done);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.codes.text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.note = Some(Ok(
                "Copied. Paste them somewhere safe, such as a password manager.".into(),
            ));
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let dir = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let target = file_dialog::save_as(&dir, "YAPP recovery codes.txt", cx);
        cx.spawn(async move |this, cx| {
            let Some(dest) = target.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(text) = this.codes.text() else {
                    return;
                };
                this.note = Some(match write_private(&dest, &text) {
                    Ok(()) => Ok(format!("Saved to {}.", dest.display())),
                    Err(e) => Err(format!("Not saved: {e}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        if self.confirming {
            return;
        }
        self.confirming = true;
        self.note = None;
        let (client, batch) = (self.client.clone(), self.codes.batch());
        let job = self
            .rt
            .spawn(async move { client.confirm_recovery_codes(batch).await });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                this.confirming = false;
                let problem = result
                    .as_ref()
                    .err()
                    .map(|e| errors::user_message(e, "the server"));
                match this.codes.confirmed(result) {
                    Some(done) => cx.emit(done),
                    None => {
                        this.note = Some(Err(format!(
                            "Couldn't tell the server they're saved, so they don't work yet. \
                             {} Try again.",
                            problem.unwrap_or_default()
                        )))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Write `text` to `path`, readable only by you where the system has such permissions.
///
/// The codes go into a fresh file in the same folder (made 0600 on Unix), which then
/// replaces `path`: an existing file is never written into, so its permissions can't
/// leak to the codes, and a failed save leaves no half-written file.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

impl Render for RecoverySheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let codes = self.codes.shown().iter().enumerate().map(|(i, code)| {
            div()
                .id(("recovery-code", i))
                .role(Role::ListItem)
                .aria_label(code.clone())
                .font_family(crate::rich_text::MONO)
                .child(code.clone())
        });
        let note = self.note.clone().map(|r| outcome(r, &t));
        div()
            .id("recovery-codes")
            // Alone on the screen when it offers "Later"; in Settings, Tab is the page's.
            // No Escape: a slip would lose the codes.
            .map(|d| match self.later {
                true => form::trap_focus(d, &self.focus),
                false => d.track_focus(&self.focus),
            })
            .role(Role::Group)
            .aria_label("Your recovery codes")
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Save your recovery codes"),
            )
            .child(note::note(
                "If you forget your password, one of these lets you set a new one. Each works \
                 once. Keep them somewhere safe: YAPP shows them only now.",
                &t,
            ))
            .child(
                div()
                    .id("recovery-code-list")
                    .role(Role::List)
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .p(Theme::space(3))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.line)
                    .children(codes),
            )
            .children(note)
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("recovery-copy", "Copy", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                    .child(
                        button::secondary_button("recovery-save", "Save as file…", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(
                        button::primary_button(
                            "recovery-done",
                            if self.confirming {
                                "Saving…"
                            } else {
                                "I saved them"
                            },
                            !self.confirming,
                            &t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.done(cx))),
                    )
                    .when(self.later, |d| {
                        d.child(
                            button::secondary_button("recovery-later", "Later", &t)
                                .on_click(cx.listener(|this, _, _, cx| this.later(cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes() -> RecoveryCodes {
        RecoveryCodes::new(
            RecoveryBatchId::new(),
            (0..10)
                .map(|i| format!("yapp_r_AAAA-BBBB-CCCC-000{i}"))
                .collect(),
        )
    }

    #[test]
    fn recovery_codes_are_shown_once_and_dropped() {
        let mut held = HeldCodes::new(codes());
        assert_eq!(held.shown().len(), 10);
        assert_eq!(held.text().unwrap().lines().count(), 10);
        assert_eq!(held.confirmed(Ok(())), Some(CodesDone::Saved));
        assert!(held.shown().is_empty());
        assert_eq!(held.text(), None, "nothing left to copy or save");
    }

    #[test]
    fn codes_put_off_are_dropped() {
        // Offline at sign-up, say: "Later" goes on, and the app asks again next time.
        let mut held = HeldCodes::new(codes());
        assert_eq!(held.put_off(), CodesDone::Later);
        assert!(held.shown().is_empty());
        assert_eq!(held.text(), None);
    }

    #[test]
    fn codes_that_waited_too_long_are_dropped_and_said() {
        let mut held = HeldCodes::new(codes());
        let done = held.confirmed(Err(ClientError::RecoveryCodesExpired));
        assert_eq!(done, Some(CodesDone::Expired));
        assert!(held.shown().is_empty(), "they'll never work");
    }

    #[test]
    fn codes_stay_shown_when_confirming_fails_otherwise() {
        // Offline, say: the person may have saved them, and can try again.
        let mut held = HeldCodes::new(codes());
        let batch = held.batch();
        assert_eq!(held.confirmed(Err(ClientError::Closed)), None);
        assert_eq!(held.shown().len(), 10);
        assert_eq!(held.batch(), batch);
    }

    #[test]
    fn a_saved_file_is_yours_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.txt");
        write_private(&path, "yapp_r_AAAA\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "yapp_r_AAAA\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    /// Saving over a file others can read must not keep its permissions: the mode of an
    /// open only applies to a file it creates.
    #[cfg(unix)]
    #[test]
    fn saving_over_a_readable_file_leaves_it_yours_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("codes.txt");
        std::fs::write(&path, "an older, longer file than the codes\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "yapp_r_AAAA\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "yapp_r_AAAA\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file is left behind");
    }
}
