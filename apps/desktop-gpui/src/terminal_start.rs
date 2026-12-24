//! "Share a terminal", beside "Share your screen" in a call: gets `yapp-term` going, which
//! then asks to be shared as ever (`terminals.rs`). Nothing is shared from here.
//!
//! On macOS the system opens a new window of the person's own terminal with it. Linux has
//! no such way that works everywhere, so there it's a line to copy. Windows has no
//! `yapp-term`, and so no button: people there watch.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable,
    Global, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::YourTerminal;

use crate::call_button;
use crate::form;
use crate::icons::Icon;
use crate::rich_text::MONO;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::icon_button::icon_button;

/// What the button and the action in the palette are called.
pub(crate) const LABEL: &str = "Share a terminal";

const MISSING: &str = "YAPP can't share a terminal: yapp-term, which belongs beside the app, \
                       is missing. Download YAPP again to get it back.";

const DIALOG_WIDTH: f32 = 420.0;

/// How this app gets `yapp-term` going. Where it isn't set, as in a test that doesn't ask
/// for it, nothing is offered.
#[derive(Clone)]
pub(crate) struct TerminalStart {
    /// This program, links followed: `yapp-term` is looked for beside it and nowhere else.
    pub app: PathBuf,
    /// The AppImage this program runs from.
    pub appimage: Option<PathBuf>,
    /// The data folder, if this app was given one of its own (`YAPP_DATA_DIR`).
    pub data: Option<PathBuf>,
    pub how: How,
}

/// Opens the helper in a new terminal window; `false` if the system wouldn't.
type Open = Rc<dyn Fn(&TerminalStart, &Path) -> bool>;

#[derive(Clone)]
pub(crate) enum How {
    Opens(Open),
    /// The person runs a line in their terminal.
    Told,
}

impl Global for TerminalStart {}

/// Offer it from now on, where this system has `yapp-term`.
pub(crate) fn install(cx: &mut App) {
    let how = if cfg!(target_os = "macos") {
        How::Opens(Rc::new(system::open))
    } else if cfg!(unix) {
        How::Told
    } else {
        return;
    };
    let app = match std::env::current_exe().and_then(|app| app.canonicalize()) {
        Ok(app) => app,
        Err(e) => return log::warn!("sharing a terminal isn't offered: {e}"),
    };
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    // An app started from another AppImage, a terminal say, has that one's variables.
    let ours = var("APPDIR").is_some_and(|mounted| app.starts_with(mounted));
    cx.set_global(TerminalStart {
        appimage: var("APPIMAGE").filter(|_| ours),
        data: var("YAPP_DATA_DIR"),
        app,
        how,
    });
}

/// Whether to offer it in the call you're in.
pub(crate) fn offered(client: &ClientHandle, cx: &App) -> bool {
    cx.has_global::<TerminalStart>() && client.may_start_terminal()
}

/// Whether it's in the call's bar: also before the call is connected, when it can't be used.
pub(crate) fn in_bar(client: &ClientHandle, cx: &App) -> bool {
    cx.has_global::<TerminalStart>() && client.may_start_terminal_once_up()
}

impl TerminalStart {
    /// `yapp-term` as it came with this app, if it's there.
    fn helper(&self) -> Option<PathBuf> {
        let helper = self.app.with_file_name("yapp-term");
        let there = std::fs::symlink_metadata(&helper).is_ok_and(|about| about.is_file());
        there.then_some(helper)
    }

    /// The line that starts `helper` in any terminal.
    fn command(&self, helper: &Path) -> String {
        let data = (self.data.as_ref())
            .map(|data| format!("YAPP_DATA_DIR={} ", quoted(&data.to_string_lossy())));
        let run = match &self.appimage {
            // The helper's own path is gone once the app quits, and another next time.
            Some(image) => format!("{} yapp-term", quoted(&image.to_string_lossy())),
            None => quoted(&helper.to_string_lossy()),
        };
        data.unwrap_or_default() + &run
    }
}

/// `word` as one word for a shell, whatever is in it.
fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::Path;

    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    use super::TerminalStart;

    /// As a double click in Finder does: the system starts the program people chose for
    /// their terminal, with `helper` in a new window. No permission is needed for it.
    pub(super) fn open(start: &TerminalStart, helper: &Path) -> bool {
        let Some(path) = helper.to_str() else {
            return false;
        };
        // What is opened gets nothing of this app's environment.
        if let Some(data) = &start.data
            && let Err(e) = yapp_terminal::opened::leave_word(helper, data)
        {
            log::warn!("couldn't tell yapp-term which app opens it: {e}");
            return false;
        }
        let file = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSWorkspace::sharedWorkspace().openURL(&file)
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::path::Path;

    use super::TerminalStart;

    /// Never asked for here.
    pub(super) fn open(_: &TerminalStart, _: &Path) -> bool {
        false
    }
}

impl Shell {
    /// Whether one of yours asks, is shared or is being stopped.
    pub(crate) fn terminal_runs(&self) -> bool {
        let yours = self.client.your_terminal();
        !matches!(yours, YourTerminal::Off | YourTerminal::Stopped(_))
    }

    /// The button in the call's bar while one of yours runs: it stops it. At rest it's in
    /// More.
    pub(crate) fn render_terminal_button(
        &self,
        words: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        call_button::terminal(&self.client.your_terminal())
            .words(words)
            .build("stage-terminal", None, &self.theme)
            .debug_selector(|| "stage-terminal".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.client.stop_terminal();
                cx.notify();
            }))
    }

    /// Get `yapp-term` going, or say how to.
    pub(crate) fn start_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !offered(&self.client, cx) {
            return;
        }
        if self.no_terminal_while_trying_out() {
            return cx.notify();
        }
        let start = cx.global::<TerminalStart>().clone();
        self.terminals.note = None;
        match (start.helper(), &start.how) {
            (None, _) => self.terminals.note = Some(MISSING.to_owned()),
            (Some(helper), How::Opens(open)) => {
                if !open(&start, &helper) {
                    let command = start.command(&helper);
                    self.terminals.note = Some(format!(
                        "Couldn't open a terminal. Open one yourself and run: {command}"
                    ));
                }
            }
            (Some(helper), How::Told) => {
                self.open_terminal_dialog(start.command(&helper), window, cx)
            }
        }
        cx.notify();
    }

    pub(crate) fn open_terminal_dialog(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        let dialog = cx.new(|cx| StartDialog {
            theme,
            command,
            copied: false,
            focus: cx.focus_handle(),
        });
        let sub = cx.subscribe_in(&dialog, window, |this, _, _: &Dismiss, window, cx| {
            this.close_modal(window, cx)
        });
        self.open_modal(ModalKind::StartTerminal, dialog, sub, window, cx);
    }

    /// `yapp-term` asks now, or your call ended: the dialog that says how to start it goes,
    /// so the question is there to be seen.
    pub(crate) fn terminal_dialog_follows_call(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.modal_view::<StartDialog>(ModalKind::StartTerminal)
            && !self.client.may_start_terminal()
        {
            dialog.update(cx, |_, cx| cx.emit(Dismiss));
        }
    }
}

/// The line to run in a terminal, to copy.
struct StartDialog {
    theme: Theme,
    command: String,
    copied: bool,
    focus: FocusHandle,
}

struct Dismiss;

impl EventEmitter<Dismiss> for StartDialog {}

impl Focusable for StartDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for StartDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let copy = if self.copied { "Copied" } else { "Copy" };
        form::trap_focus(div().id("start-terminal"), &self.focus)
            .role(Role::Dialog)
            .aria_label(LABEL)
            .w(px(DIALOG_WIDTH))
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
                LABEL,
                Some(
                    "Run this in a terminal. YAPP then asks you, and nobody sees anything \
                     before you say yes."
                        .into(),
                ),
                icon_button("start-terminal-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismiss))),
                &t,
            ))
            .child(
                div()
                    .id("start-terminal-command")
                    .debug_selector(|| "start-terminal-command".into())
                    .role(Role::Code)
                    .aria_label(self.command.clone())
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.hover)
                    .font_family(MONO)
                    .child(self.command.clone()),
            )
            .child(
                div().flex().justify_end().child(
                    primary_button("start-terminal-copy", copy, true, &t)
                        .debug_selector(|| "start-terminal-copy".into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let command = this.command.clone();
                            cx.write_to_clipboard(ClipboardItem::new_string(command));
                            this.copied = true;
                            cx.notify();
                        })),
                ),
            )
    }
}

// `yapp-term` isn't on Windows.
#[cfg(all(test, unix))]
mod shell_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn start(app: &str) -> TerminalStart {
        TerminalStart {
            app: app.into(),
            appimage: None,
            data: None,
            how: How::Told,
        }
    }

    fn command(start: &TerminalStart) -> String {
        start.command(&start.app.with_file_name("yapp-term"))
    }

    #[test]
    fn from_the_archive_its_the_helper_beside_the_app() {
        assert_eq!(
            command(&start("/home/ola/yapp-0.0.4/yapp")),
            "/home/ola/yapp-0.0.4/yapp-term"
        );
        assert_eq!(
            command(&start("/home/ola/My apps/it's $HOME/yapp")),
            r"'/home/ola/My apps/it'\''s $HOME/yapp-term'"
        );
    }

    #[test]
    fn from_an_appimage_its_the_image_and_not_where_its_mounted() {
        let mut start = start("/tmp/.mount_YAPPx1/usr/bin/yapp");
        start.appimage = Some("/home/ola/Downloads/YAPP-0.0.4-linux-x86_64.AppImage".into());
        assert_eq!(
            command(&start),
            "/home/ola/Downloads/YAPP-0.0.4-linux-x86_64.AppImage yapp-term"
        );
        start.appimage = Some("/home/ola/YAPP (1).AppImage".into());
        assert_eq!(command(&start), "'/home/ola/YAPP (1).AppImage' yapp-term");
    }

    #[test]
    fn an_app_with_a_data_folder_of_its_own_is_named_too() {
        let mut start = start("/opt/yapp/yapp");
        start.data = Some("/tmp/two words".into());
        assert_eq!(
            command(&start),
            "YAPP_DATA_DIR='/tmp/two words' /opt/yapp/yapp-term"
        );
    }

    /// `sh` itself reads the line back as one word.
    #[test]
    fn a_shell_takes_whats_quoted_as_it_was() {
        for word in ["a b", "it's", "$(id)`id`\\\"", "~/x", "-n;&|*?", "ü\nü", ""] {
            let said = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf %s {}", quoted(word)))
                .output()
                .expect("sh");
            assert_eq!(String::from_utf8_lossy(&said.stdout), word);
        }
    }
}
