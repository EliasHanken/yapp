//! The camera on Windows, through Media Foundation (camera plan, "Capture"; slice 4b).
//!
//! - [`choices`]: which of a camera's formats to open, and what Windows' error codes
//!   mean here.
//! - [`pictures`]: the camera's bytes (NV12 or YUY2) made into the I420 that is sent.
//! - `media_foundation`: Media Foundation itself, looked up at run time.
//! - `capture`: `WindowsCamera`, the [`super::CameraSource`].
//!
//! The first two are plain data and are tested on every platform; the others are built
//! on Windows only.

#[cfg(target_os = "windows")]
mod capture;
mod choices;
#[cfg(target_os = "windows")]
pub(crate) mod media_foundation;
mod pictures;

#[cfg(target_os = "windows")]
pub use capture::WindowsCamera;
