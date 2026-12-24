//! What the person's shell is given, on every system.

/// Set in the shell, so that a terminal isn't shared inside a shared one.
pub const MARK: &str = "YAPP_TERM";

/// What was read from the person's own keyboard. Nothing else may be typed into their shell,
/// so nothing else can be made into this: only the keyboard thread of [`crate::system`] does.
pub struct LocalKeys<'a>(pub &'a [u8]);
