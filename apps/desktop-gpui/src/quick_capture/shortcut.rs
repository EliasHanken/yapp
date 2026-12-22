//! The shortcut that starts a capture from any app: off until it's turned on in
//! Settings › Sharing (or when offered after a first capture), and taken only while
//! you're signed in.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Entity, Keystroke, Task};
use tokio::sync::mpsc;
use yapp_global_keys::{Combination, Modifiers, Registered, System};

use super::status::State;
use super::{Current, QuickCapture};
use crate::ui::shortcut;

/// The keys until you pick others: on macOS beside the system's own screenshots, ⇧⌘3 to
/// 5.
const SUGGESTED: &str = if cfg!(target_os = "macos") {
    "cmd-shift-2"
} else {
    "ctrl-shift-2"
};

/// The shortcut as it stands.
pub(super) struct Shortcut {
    /// Ours as long as this is here.
    registered: Option<Registered>,
    /// Why it's on but doesn't work.
    trouble: Option<String>,
    /// Pressed, from the system's own callback.
    presses: mpsc::UnboundedSender<()>,
    _heard: Task<()>,
}

impl Shortcut {
    pub(super) fn new(cx: &mut Context<QuickCapture>) -> Self {
        let (presses, mut heard) = mpsc::unbounded_channel();
        Shortcut {
            registered: None,
            trouble: None,
            presses,
            _heard: cx.spawn(async move |this, cx| {
                while heard.recv().await.is_some() {
                    if this
                        .update(cx, |q, cx| q.press(Duration::ZERO, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            }),
        }
    }

    /// The keys go back to other apps.
    pub(super) fn give_back(&mut self) {
        self.registered = None;
    }
}

/// Quick capture, for its settings: `None` while there is none, or no shortcut for it.
pub(crate) fn current(cx: &App) -> Option<Entity<QuickCapture>> {
    let Current(current) = cx.try_global::<Current>()?;
    (current.read(cx).ports.keys.is_some()).then(|| current.clone())
}

impl QuickCapture {
    pub(crate) fn shortcut_on(&self) -> bool {
        self.prefs.shortcut
    }

    /// Why the shortcut is on but doesn't work.
    pub(crate) fn shortcut_trouble(&self) -> Option<&str> {
        self.shortcut.trouble.as_deref()
    }

    /// The shortcut's keys in words, "⇧⌘2", whether it's on or not.
    pub(crate) fn shortcut_label(&self) -> String {
        shortcut::label(&self.keys().to_string())
    }

    /// The suggested keys in words, if others were picked.
    pub(crate) fn other_suggestion(&self) -> Option<String> {
        self.prefs.keys.as_ref().map(|_| shortcut::label(SUGGESTED))
    }

    fn keys(&self) -> Combination {
        let picked = self.prefs.keys.as_deref().and_then(|k| k.parse().ok());
        picked.unwrap_or_else(suggested)
    }

    /// Turn the shortcut on or off. Turning it on is one of the two times macOS may be
    /// asked to let us see the screen; if it was asked before and we may not, that's said
    /// now, not at the first press.
    pub(crate) fn turn_shortcut(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.shortcut = on;
        self.prefs.offered = true;
        self.keep_prefs();
        self.register_shortcut(cx);
        let idle = matches!(self.stage, super::Stage::Idle);
        if !on || !idle || self.ports.stills.permitted() {
            return;
        }
        if self.prefs.asked {
            self.refused(cx);
        } else {
            self.take_when_allowed = false;
            self.notice(super::About::Asking, cx);
        }
    }

    /// Back to the suggested keys.
    pub(crate) fn use_suggested_keys(&mut self, cx: &mut Context<Self>) {
        self.prefs.keys = None;
        self.keep_prefs();
        self.register_shortcut(cx);
    }

    /// Use the keys just pressed, or say why not.
    pub(crate) fn pick_keys(
        &mut self,
        pressed: &Keystroke,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(keys) = &self.ports.keys else {
            return Ok(());
        };
        let held = Modifiers {
            command: pressed.modifiers.platform,
            control: pressed.modifiers.control,
            alt: pressed.modifiers.alt,
            shift: pressed.modifiers.shift,
        };
        let picked = (keys.layout().pressed(held, &pressed.key))
            .ok_or("That key can't be used. Pick another.")?;
        picked
            .allowed(System::this())
            .map_err(|refused| refused.to_string())?;
        self.prefs.keys = (picked != suggested()).then(|| picked.to_string());
        self.keep_prefs();
        self.register_shortcut(cx);
        Ok(())
    }

    /// Take the keys if the shortcut is on, and give back the ones taken before.
    pub(super) fn register_shortcut(&mut self, cx: &mut Context<Self>) {
        self.shortcut.give_back();
        self.shortcut.trouble = None;
        if self.prefs.shortcut
            && let Some(system) = &self.ports.keys
        {
            let presses = self.shortcut.presses.clone();
            // Only passes it on: the system calls this in the middle of its own work.
            let pressed = Rc::new(move || {
                let _ = presses.send(());
            });
            match system.register(&self.keys(), pressed) {
                Ok(registered) => self.shortcut.registered = Some(registered),
                Err(e) => {
                    log::warn!("the quick capture shortcut isn't available: {e}");
                    self.shortcut.trouble = Some(e.to_string());
                }
            }
        }
        cx.notify();
    }

    /// What to say after a capture was sent, instead of nothing: the shortcut, once, to
    /// someone who has it off.
    pub(super) fn offer(&mut self) -> Option<State> {
        if self.prefs.offered || self.prefs.shortcut || self.ports.keys.is_none() {
            return None;
        }
        self.prefs.offered = true;
        self.keep_prefs();
        Some(State::Offer(self.shortcut_label()))
    }
}

/// [`SUGGESTED`], read.
fn suggested() -> Combination {
    SUGGESTED.parse().unwrap_or(Combination {
        modifiers: Modifiers::default(),
        key: String::new(),
    })
}
