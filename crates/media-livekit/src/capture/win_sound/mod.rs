//! The sound of what's shared on Windows, from WASAPI's process loopback: the program whose
//! window is shared, or that was picked to share only its sound (#715), with all it started (a
//! browser plays from a program of its own), or for a whole screen everything this computer
//! plays but us and what we started. Never what this
//! app plays: that's the call, and others would hear themselves.
//!
//! - [`programs`]: whose sound can be shared at all. Plain data, tested on every platform.
//! - [`builds`]: which Windows can, and
//! - [`hearing`]: whether anything comes of it. Plain data too.
//! - `sessions`: which programs have opened a sound, and
//! - `capture`: the capturing itself, both built on Windows only.
//!
//! Windows before 10 version 2004 has no such capture, so no share has a sound there. From
//! then on it's there, though Microsoft promises it only from build 20348: where it doesn't
//! start, the share goes on without sound and says so.
//!
//! What it captures was measured on one real PC with a made-up player, and not heard by anyone
//! yet: GitHub's Windows has no sound card.

mod builds;
#[cfg(target_os = "windows")]
mod capture;
mod hearing;
mod programs;
#[cfg(target_os = "windows")]
mod sessions;

#[cfg(target_os = "windows")]
pub(super) use capture::{program_sound, programs, remember_what_started_us, sound_of, supported};
