//! The sound of what's shared on Windows, from WASAPI's process loopback: the program whose
//! window is shared, with all it started (a browser plays from a program of its own), or for
//! a whole screen everything this computer plays but us and what we started. Never what this
//! app plays: that's the call, and others would hear themselves.
//!
//! - [`programs`]: whose sound can be shared at all. Plain data, tested on every platform.
//! - [`builds`]: which Windows can. Plain data too.
//! - `capture`: the capturing itself, built on Windows only.
//!
//! Windows before 10 version 2004 has no such capture, so no share has a sound there. From
//! then on it's there, though Microsoft promises it only from build 20348: where it doesn't
//! start, the share goes on without sound and says so.
//!
//! What it captures hasn't been heard yet on a real PC: GitHub's Windows has no sound card.

mod builds;
#[cfg(target_os = "windows")]
mod capture;
mod programs;

#[cfg(target_os = "windows")]
pub(super) use capture::{remember_what_started_us, sound_of, supported};
