//! Pong, the first game for the Play box, and the shortest one to learn from: you against
//! the computer, first to five.
//!
//! - [`rules`] decide: where the ball is, who scored, who won. They run 30 times a second.
//! - [`screen`] draws, and moves your own paddle at once instead of waiting for the rules.
//! - [`say`] is what the two tell each other.
//!
//! All three are plain Rust. The last lines here tie them to `crates/box-game/wit/play.wit`.

pub mod rules;
pub mod say;
pub mod screen;

#[cfg(feature = "rules")]
#[allow(unsafe_code)] // What the macros write, to be called from outside.
mod rules_half;
#[cfg(feature = "screen")]
#[allow(unsafe_code)] // The same.
mod screen_half;

/// Pong's measures: the space every game has, and what's in it.
pub mod size {
    pub const WIDE: f32 = 640.0;
    pub const HIGH: f32 = 360.0;
    pub const BALL: f32 = 12.0;
    pub const PADDLE: f32 = 72.0;
    pub const THICK: f32 = 10.0;
    /// From a paddle's outer side to the edge.
    pub const MARGIN: f32 = 24.0;
    /// How fast your paddle goes, in a second.
    pub const SPEED: f32 = 320.0;
    /// Where a paddle's top can be.
    pub const LOWEST: f32 = HIGH - PADDLE;
}
