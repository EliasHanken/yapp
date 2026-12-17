//! "Save your recovery codes" (beta slice 4): the codes, shown once after signing up or
//! making new ones, with Copy and Save as file…, and "I saved them" to go on. The codes
//! are held only while this is shown: going on drops them, and they're never logged.

use std::path::{Path, PathBuf};

use gpui::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::RecoveryCodes;

use crate::theme::Theme;
use crate::ui::button;

/// "I saved them": the codes are gone from here.
pub struct CodesSaved;

/// The codes while they're shown; `finish` drops them.
pub(crate) struct HeldCodes(Option<RecoveryCodes>);

impl HeldCodes {
    pub(crate) fn new(codes: RecoveryCodes) -> HeldCodes {
        HeldCodes(Some(codes))
    }

    pub(crate) fn shown(&self) -> &[String] {
        self.0.as_ref().map_or(&[], |c| c.shown())
    }

    /// The codes one per line, to copy or save; none once finished.
    pub(crate) fn text(&self) -> Option<String> {
        self.0.as_ref().map(RecoveryCodes::as_text)
    }

    pub(crate) fn finish(&mut self) {
        self.0 = None;
    }
}

pub struct RecoverySheet {
    theme: Theme,
    codes: HeldCodes,
    /// What Copy or Save did.
    note: Option<Result<String, String>>,
    focus: FocusHandle,
}

impl EventEmitter<CodesSaved> for RecoverySheet {}

impl Focusable for RecoverySheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RecoverySheet {
    pub fn new(codes: RecoveryCodes, theme: Theme, cx: &mut Context<Self>) -> RecoverySheet {
        RecoverySheet {
            theme,
            codes: HeldCodes::new(codes),
            note: None,
            focus: cx.focus_handle(),
        }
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
        let target = cx.prompt_for_new_path(&dir, Some("YAPP recovery codes.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = target.await else {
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
        self.codes.finish();
        cx.emit(CodesSaved);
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let note = self.note.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        div()
            .id("recovery-codes")
            .track_focus(&self.focus)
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
            .child(div().text_color(c.muted).child(
                "If you forget your password, one of these lets you set a new one. Each works \
                 once. Keep them somewhere safe: YAPP shows them only now.",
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
                div().flex().child(
                    button::primary_button("recovery-done", "I saved them", true, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.done(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes() -> RecoveryCodes {
        RecoveryCodes::new(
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
        held.finish();
        assert!(held.shown().is_empty());
        assert_eq!(held.text(), None, "nothing left to copy or save");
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
