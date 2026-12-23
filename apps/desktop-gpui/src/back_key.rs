//! The key that goes back: ⌘[ (Ctrl+[), and one that every keyboard has. On a Norwegian one
//! `[` needs ⌥ or AltGr, so that key alone is never ours. macOS moves ⌘[ to a key you can
//! press, ⌘Ø there, and so does this. Windows and Linux go back with Alt+←, whatever the
//! keyboard. macOS doesn't: ⌥← is for moving by a word.

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

/// Do `back` in `context` on its keys, also once another keyboard layout is chosen.
pub(crate) fn bind(back: impl Action + Clone, context: &'static str, cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-[", back.clone(), Some(context)),
        KeyBinding::new("ctrl-[", back.clone(), Some(context)),
    ]);
    let bind_here = move |cx: &mut App| bind_to(&here(cx), &back, context, cx);
    bind_here(cx);
    cx.on_keyboard_layout_change(bind_here).detach();
}

/// The keyboard says which `key` it is, so one that can't be read is left out.
pub(crate) fn bind_to(key: &str, back: &dyn Action, context: &'static str, cx: &mut App) {
    let context = KeyBindingContextPredicate::parse(context).expect("a context");
    match KeyBinding::load(
        key,
        back.boxed_clone(),
        Some(context.into()),
        false,
        None,
        cx,
    ) {
        Ok(key) => cx.bind_keys([key]),
        Err(e) => log::warn!("the key that goes back: {e}"),
    }
}

/// The key to show for it: one there is on the keyboard in use.
pub(crate) fn here(cx: &App) -> String {
    let moved = cx.keyboard_mapper().get_key_equivalents();
    let moved = moved.and_then(|keys| keys.get(&'[').copied());
    on_keyboard(cfg!(target_os = "macos"), moved)
}

/// `moved` is where macOS (`mac`) puts what's on `[`, if it moves it.
fn on_keyboard(mac: bool, moved: Option<char>) -> String {
    match mac {
        true => format!("cmd-{}", moved.unwrap_or('[')),
        false => "alt-left".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_a_key_the_keyboard_has() {
        assert_eq!(on_keyboard(true, None), "cmd-[");
        assert_eq!(on_keyboard(true, Some('ø')), "cmd-ø");
        assert_eq!(on_keyboard(false, None), "alt-left");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_norwegian_mac_shows_it_as_its_menus_do() {
        let shown = crate::ui::shortcut::label(&on_keyboard(true, Some('ø')));
        assert_eq!(shown, "⌘Ø");
    }
}
