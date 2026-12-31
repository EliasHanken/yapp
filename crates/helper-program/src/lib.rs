//! The small programs beside the app that people start themselves, in a terminal: `yapp-panel`
//! in a place that lasts ([`copy`]), and how a line starts one in the shell they have
//! ([`line`]). The app starts `yapp-panel` too, and keeps it going while it's open ([`going`]).

pub mod copy;
pub mod going;
pub mod line;
pub mod talk;
mod walls;
