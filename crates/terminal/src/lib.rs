//! What a shared terminal is made of once it leaves the terminal
//! (docs/plans/2026-12-22-terminal-sharing.md):
//!
//! - [`wire`]: updates, as rows of text with colours. An escape sequence has no place in
//!   them.
//! - [`View`]: a viewer's copy of the screen, built from updates it doesn't trust.
//! - [`local`]: the channel between `yapp-term`, which reads the terminal, and the app,
//!   which carries its updates into the call. This user only.

#[cfg(unix)]
pub mod local;
mod view;
#[cfg(unix)]
mod viewers;
pub mod wire;

pub use view::{Past, State, Took, View};
