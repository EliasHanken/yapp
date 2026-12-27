//! A key combination that works anywhere on the computer while the app runs
//! (docs/plans/2026-12-22-quick-capture.md).
//!
//! [`GlobalKeys`] is the port: [`platform`] gives this system's (macOS and Windows) and
//! [`FakeKeys`] stands in for it in tests, which must never take a key from the person
//! at the computer. It says only that the keys were pressed: no other key is seen, and
//! no permission is needed.
//!
//! Which combinations may be taken is decided here too ([`Combination::allowed`]), the
//! same way for every system.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;

mod layout;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "windows")]
mod win;
pub use layout::Layout;

/// A system whose rules for combinations differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    MacOs,
    Windows,
    Other,
}

impl System {
    /// The one this was built for.
    pub fn this() -> System {
        if cfg!(target_os = "macos") {
            System::MacOs
        } else if cfg!(target_os = "windows") {
            System::Windows
        } else {
            System::Other
        }
    }
}

/// Keys held while another is pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// ⌘, or the Windows key.
    pub command: bool,
    pub control: bool,
    /// ⌥, or Alt.
    pub alt: bool,
    pub shift: bool,
}

impl Modifiers {
    fn count(self) -> usize {
        [self.command, self.control, self.alt, self.shift]
            .into_iter()
            .filter(|held| *held)
            .count()
    }
}

/// A key and what's held with it. The key is named as GPUI names it: what it types on
/// its own ("2", "a"), or "f5", "space". Written, and read, as `cmd-shift-2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combination {
    pub modifiers: Modifiers,
    pub key: String,
}

impl fmt::Display for Combination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        for (held, name) in [
            (m.control, "ctrl-"),
            (m.alt, "alt-"),
            (m.command, "cmd-"),
            (m.shift, "shift-"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// It isn't written as a combination is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} isn't a key combination")]
pub struct NotACombination(String);

impl FromStr for Combination {
    type Err = NotACombination;

    fn from_str(text: &str) -> Result<Self, NotACombination> {
        let wrong = || NotACombination(text.to_owned());
        let mut modifiers = Modifiers::default();
        let mut rest = text;
        // A key that is itself "-" comes last, with nothing after it.
        while let Some((name, after)) = rest.split_once('-').filter(|(_, after)| !after.is_empty())
        {
            let held = match name {
                "cmd" => &mut modifiers.command,
                "ctrl" => &mut modifiers.control,
                "alt" => &mut modifiers.alt,
                "shift" => &mut modifiers.shift,
                _ => return Err(wrong()),
            };
            *held = true;
            rest = after;
        }
        if rest.is_empty() || (rest.len() > 1 && rest.contains('-')) {
            return Err(wrong());
        }
        Ok(Combination {
            modifiers,
            key: rest.to_lowercase(),
        })
    }
}

/// Why a combination can't be the shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// Too easy to press by accident, or in every other app's way.
    #[error("Use ⌘ or Ctrl with at least one more of Shift, Alt or the other.")]
    TooPlain,
    /// The same where there's no ⌘ and Ctrl+Alt is refused: one way is left.
    #[error("Use Ctrl and Shift with another key.")]
    NotCtrlShift,
    /// ⌃⌥ is what VoiceOver listens to.
    #[error("VoiceOver uses ⌃⌥. Pick other keys.")]
    VoiceOver,
    /// Ctrl+Alt is AltGr, which types characters.
    #[error("Ctrl+Alt types characters on many keyboards. Pick other keys.")]
    AltGr,
    /// The system keeps it for itself.
    #[error("Your computer uses these keys itself. Pick others.")]
    TheSystems,
}

impl Combination {
    /// Whether it may be the shortcut on `system`: ⌘ or Ctrl and one more modifier, and
    /// none that would get in the way of the system, a screen reader or typing.
    pub fn allowed(&self, system: System) -> Result<(), Refused> {
        let m = self.modifiers;
        if system != System::MacOs && m.command {
            return Err(Refused::TheSystems);
        }
        if !(m.command || m.control) || m.count() < 2 {
            return Err(match system {
                System::MacOs => Refused::TooPlain,
                System::Windows | System::Other => Refused::NotCtrlShift,
            });
        }
        match system {
            System::MacOs if m.control && m.alt => Err(Refused::VoiceOver),
            System::MacOs if self.macos_has() => Err(Refused::TheSystems),
            System::Windows | System::Other if m.control && m.alt => Err(Refused::AltGr),
            // The debugger's.
            System::Windows if self.key == "f12" => Err(Refused::TheSystems),
            _ => Ok(()),
        }
    }

    /// Whether macOS does something with these anywhere (support.apple.com/102650). What
    /// only the Finder or some apps use isn't here.
    fn macos_has(&self) -> bool {
        let m = self.modifiers;
        let another = m.control || m.alt;
        m.command
            && match self.key.as_str() {
                // Lock the screen, log out, quit.
                "q" => true,
                // Screenshots.
                "3" | "4" | "5" | "6" => m.shift,
                // Emoji, and a Finder search; look a word up, and the Dock.
                "space" | "d" => another,
                // Full screen.
                "f" => m.control,
                // Accessibility.
                "f5" => m.alt,
                _ => false,
            }
    }
}

/// The system didn't take a combination.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegisterError {
    /// Another app has it.
    #[error("Another app uses these keys. Pick others.")]
    Taken,
    /// This keyboard has no such key.
    #[error("This keyboard has no key for that. Pick other keys.")]
    NoSuchKey,
    #[error("These keys couldn't be set up ({0}).")]
    Failed(String),
}

/// Keeps a combination; dropped, it goes back to the other apps.
pub struct Registered(#[allow(dead_code)] Box<dyn std::any::Any>);

impl Registered {
    /// Kept as long as `keeper` is.
    pub fn new(keeper: impl std::any::Any) -> Self {
        Registered(Box::new(keeper))
    }
}

impl fmt::Debug for Registered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Registered")
    }
}

/// Called at a press, on whichever thread the system tells us: it should only pass the
/// word on, and never wait for the main thread.
pub type Pressed = Arc<dyn Fn() + Send + Sync>;

/// Takes key combinations from the whole system. Used on the main thread only.
pub trait GlobalKeys: fmt::Debug {
    /// Call `pressed` whenever `combination` is pressed, in whatever app, until the
    /// answer is dropped.
    fn register(
        &self,
        combination: &Combination,
        pressed: Pressed,
    ) -> Result<Registered, RegisterError>;

    /// The keyboard's layout now.
    fn layout(&self) -> Layout;
}

/// This system's; `None` where there are none yet (Linux).
pub fn platform() -> Option<Rc<dyn GlobalKeys>> {
    #[cfg(target_os = "macos")]
    return Some(Rc::new(mac::HotKeys));
    #[cfg(target_os = "windows")]
    return Some(Rc::new(win::HotKeys::default()));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

/// Nobody's keys: tests press them with [`FakeKeys::press`]. Clones are the same.
#[derive(Clone, Default)]
pub struct FakeKeys(Rc<RefCell<Fake>>);

#[derive(Default)]
struct Fake {
    registered: Vec<Taken>,
    next: u64,
    refuses: Option<RegisterError>,
}

/// One combination [`FakeKeys`] gave out.
struct Taken {
    id: u64,
    combination: Combination,
    pressed: Pressed,
}

impl fmt::Debug for FakeKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FakeKeys({:?})", self.registered())
    }
}

impl FakeKeys {
    /// The combinations taken now.
    pub fn registered(&self) -> Vec<String> {
        (self.0.borrow().registered.iter())
            .map(|taken| taken.combination.to_string())
            .collect()
    }

    /// Refuse every combination from now on with `error`; `None` to take them again.
    pub fn refuse_with(&self, error: Option<RegisterError>) {
        self.0.borrow_mut().refuses = error;
    }

    /// Press `keys`: whether anyone heard.
    pub fn press(&self, keys: &str) -> bool {
        let heard: Vec<_> = (self.0.borrow().registered.iter())
            .filter(|taken| taken.combination.to_string() == keys)
            .map(|taken| taken.pressed.clone())
            .collect();
        heard.iter().for_each(|pressed| pressed());
        !heard.is_empty()
    }
}

/// Gives a fake combination back when dropped.
struct FakeGuard {
    keys: FakeKeys,
    id: u64,
}

impl Drop for FakeGuard {
    fn drop(&mut self) {
        let id = self.id;
        self.keys
            .0
            .borrow_mut()
            .registered
            .retain(|taken| taken.id != id);
    }
}

impl GlobalKeys for FakeKeys {
    fn register(
        &self,
        combination: &Combination,
        pressed: Pressed,
    ) -> Result<Registered, RegisterError> {
        let mut fake = self.0.borrow_mut();
        if let Some(error) = &fake.refuses {
            return Err(error.clone());
        }
        fake.next += 1;
        let id = fake.next;
        fake.registered.push(Taken {
            id,
            combination: combination.clone(),
            pressed,
        });
        Ok(Registered::new(FakeGuard {
            keys: self.clone(),
            id,
        }))
    }

    fn layout(&self) -> Layout {
        Layout::us()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn keys(text: &str) -> Combination {
        text.parse().unwrap()
    }

    #[test]
    fn a_combination_reads_back_as_it_was_written() {
        for text in ["cmd-shift-2", "ctrl-alt-cmd-shift-f5", "ctrl-shift--", "a"] {
            assert_eq!(keys(text).to_string(), text);
        }
        assert_eq!(keys("shift-cmd-A").to_string(), "cmd-shift-a");
        for text in ["", "cmd-", "win-shift-2"] {
            assert!(text.parse::<Combination>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_shortcut_needs_command_or_control_and_one_more() {
        for system in [System::MacOs, System::Windows, System::Other] {
            // Off macOS there's no ⌘ to offer, and Ctrl+Alt is refused: one way is left.
            let why = match system {
                System::MacOs => Refused::TooPlain,
                System::Windows | System::Other => Refused::NotCtrlShift,
            };
            for text in ["a", "shift-a", "alt-shift-a", "ctrl-a", "f5"] {
                let refused = keys(text).allowed(system);
                assert_eq!(refused, Err(why), "{text} on {system:?}");
            }
            assert_eq!(keys("ctrl-shift-2").allowed(system), Ok(()));
        }
        assert_eq!(keys("cmd-shift-2").allowed(System::MacOs), Ok(()));
        assert_eq!(keys("ctrl-cmd-2").allowed(System::MacOs), Ok(()));
    }

    #[test]
    fn keys_the_system_a_screen_reader_or_typing_needs_are_refused() {
        let refused = |text, system| keys(text).allowed(system).unwrap_err();
        assert_eq!(refused("ctrl-alt-a", System::MacOs), Refused::VoiceOver);
        assert_eq!(refused("cmd-shift-4", System::MacOs), Refused::TheSystems);
        // Apple's list (support.apple.com/102650): lock, log out, the emoji picker, a
        // Finder search, look up, the Dock, full screen, accessibility.
        for text in [
            "ctrl-cmd-q",
            "cmd-shift-q",
            "alt-cmd-shift-q",
            "ctrl-cmd-shift-4",
            "ctrl-cmd-space",
            "alt-cmd-space",
            "ctrl-cmd-d",
            "alt-cmd-d",
            "ctrl-cmd-f",
            "alt-cmd-f5",
        ] {
            assert_eq!(
                keys(text).allowed(System::MacOs),
                Err(Refused::TheSystems),
                "{text}"
            );
        }
        for text in ["cmd-shift-d", "cmd-shift-space", "cmd-shift-f5"] {
            assert_eq!(keys(text).allowed(System::MacOs), Ok(()), "{text}");
        }
        assert_eq!(refused("ctrl-alt-a", System::Windows), Refused::AltGr);
        assert_eq!(refused("cmd-shift-2", System::Windows), Refused::TheSystems);
        assert_eq!(
            refused("ctrl-shift-f12", System::Windows),
            Refused::TheSystems
        );
    }

    #[test]
    fn a_fake_key_is_heard_until_its_dropped() {
        let fake = FakeKeys::default();
        let (presses, heard) = mpsc::channel();
        let pressed: Pressed = Arc::new(move || {
            let _ = presses.send(());
        });
        let kept = fake.register(&keys("cmd-shift-2"), pressed.clone());
        assert!(fake.press("cmd-shift-2"));
        assert!(!fake.press("cmd-shift-3"));
        assert_eq!(heard.try_iter().count(), 1);
        drop(kept);
        assert!(!fake.press("cmd-shift-2"));
        fake.refuse_with(Some(RegisterError::Taken));
        let refused = fake.register(&keys("cmd-shift-2"), pressed);
        assert_eq!(refused.unwrap_err(), RegisterError::Taken);
        assert!(fake.registered().is_empty());
    }
}
