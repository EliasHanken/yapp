//! The microphone and speakers for the test, through cpal: outside a call nothing else
//! has them open (a call's own come from LiveKit's device module, which offers no way
//! to listen without joining a room).
//!
//! The callbacks run on the system's audio thread: they never lock or allocate. Each
//! converts to `f32` through a buffer made when the stream is, a block at a time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, I24, SampleFormat, SizedSample, U24};

/// Frames converted at a time; a bigger block from the system goes in several.
const BLOCK_FRAMES: usize = 1024;

/// An open stream, and whether it has failed for good (unplugged, taken away).
pub struct Stream {
    _stream: cpal::Stream,
    broken: Arc<AtomicBool>,
}

impl Stream {
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

/// Builds the stream for the device's sample format, as `build` does for one type.
macro_rules! for_format {
    ($format:expr, $build:ident ( $($arg:expr),* )) => {
        match $format {
            SampleFormat::F32 => $build::<f32>($($arg),*),
            SampleFormat::F64 => $build::<f64>($($arg),*),
            SampleFormat::I8 => $build::<i8>($($arg),*),
            SampleFormat::I16 => $build::<i16>($($arg),*),
            SampleFormat::I24 => $build::<I24>($($arg),*),
            SampleFormat::I32 => $build::<i32>($($arg),*),
            SampleFormat::U8 => $build::<u8>($($arg),*),
            SampleFormat::U16 => $build::<u16>($($arg),*),
            SampleFormat::U24 => $build::<U24>($($arg),*),
            SampleFormat::U32 => $build::<u32>($($arg),*),
            other => Err(format!("unsupported sample format {other}")),
        }
    };
}

/// Hears a microphone's blocks, and fills those for the speakers. Boxed: opening a device takes
/// 70 KB of code for its ten sample formats, and that way it's in the app once, not for each
/// that opens one (docs/research/app-size.md). It costs one call by pointer a block.
type Heard = Box<dyn FnMut(&[f32], usize) + Send>;
type Fill = Box<dyn FnMut(&mut [f32], usize) + Send>;

/// A microphone or speakers picked, not yet open: what rate they'll run at is known.
pub struct Picked {
    device: cpal::Device,
    config: cpal::StreamConfig,
    format: SampleFormat,
    /// The device's name.
    pub name: String,
    /// Its frames a second.
    pub rate: u32,
    /// Whether it's the device asked for (`false`: that one wasn't found by name, and
    /// this is the system default).
    pub as_asked: bool,
}

/// What to say when the system doesn't let the app use the microphone on `os`
/// (`std::env::consts::OS`), and where that is changed: as [`crate::camera::denied`].
pub fn denied(os: &str) -> &'static str {
    match os {
        "macos" => {
            "YAPP may not use your microphone. Allow it in System Settings › Privacy & \
             Security › Microphone."
        }
        "windows" => {
            "Windows doesn't let desktop apps use your microphone. Turn it on in Settings › \
             Privacy & security › Microphone."
        }
        _ => "YAPP may not use your microphone. Allow it in your system's privacy settings.",
    }
}

/// Why the microphone didn't open.
fn no_input(e: &cpal::Error) -> String {
    match is_refusal(e.kind(), &e.to_string()) {
        true => denied(std::env::consts::OS).to_owned(),
        false => e.to_string(),
    }
}

/// Whether the system's privacy settings are why. On Windows cpal knows no kind for it,
/// and has only what the system said: `E_ACCESSDENIED`, by its number.
fn is_refusal(kind: cpal::ErrorKind, said: &str) -> bool {
    kind == cpal::ErrorKind::PermissionDenied || said.contains("(os error -2147024891)")
}

/// The rate both sides of the test run at when they can: the rate the noise suppressors
/// work at, and one rate for both, so nothing has to be converted.
const PREFERRED_RATE: u32 = 48_000;

/// The microphone named `name` (the default when it's `None` or not found).
pub fn input(name: Option<&str>) -> Result<Picked, String> {
    // A view test that opens Settings › Voice gets this far (the meter starts): tests
    // never open a real microphone or speakers on the machine running them.
    if cfg!(test) {
        return Err("tests don't open audio devices".to_owned());
    }
    let host = cpal::default_host();
    let named = name.and_then(|name| {
        host.input_devices()
            .ok()?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
    });
    let as_asked = name.is_none() || named.is_some();
    let device = named
        .or_else(|| host.default_input_device())
        .ok_or("there's no microphone")?;
    let default = device.default_input_config().map_err(|e| no_input(&e))?;
    let config = match device.supported_input_configs() {
        Ok(ranges) => prefer_48k(default, ranges),
        Err(_) => default,
    };
    Ok(picked(device, config, as_asked))
}

/// The speakers named `name` (the default when it's `None` or not found).
pub fn output(name: Option<&str>) -> Result<Picked, String> {
    // A view test that opens Settings › Voice gets this far (the meter starts): tests
    // never open a real microphone or speakers on the machine running them.
    if cfg!(test) {
        return Err("tests don't open audio devices".to_owned());
    }
    let host = cpal::default_host();
    let named = name.and_then(|name| {
        host.output_devices()
            .ok()?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
    });
    let as_asked = name.is_none() || named.is_some();
    let device = named
        .or_else(|| host.default_output_device())
        .ok_or("there are no speakers")?;
    let default = device.default_output_config().map_err(|e| e.to_string())?;
    let config = match device.supported_output_configs() {
        Ok(ranges) => prefer_48k(default, ranges),
        Err(_) => default,
    };
    Ok(picked(device, config, as_asked))
}

/// The device's own configuration, at [`PREFERRED_RATE`] if it offers that with the same
/// channels and sample format.
fn prefer_48k(
    default: cpal::SupportedStreamConfig,
    mut ranges: impl Iterator<Item = cpal::SupportedStreamConfigRange>,
) -> cpal::SupportedStreamConfig {
    if default.sample_rate() == PREFERRED_RATE {
        return default;
    }
    ranges
        .find(|r| {
            r.channels() == default.channels()
                && r.sample_format() == default.sample_format()
                && (r.min_sample_rate()..=r.max_sample_rate()).contains(&PREFERRED_RATE)
        })
        .map_or(default, |r| r.with_sample_rate(PREFERRED_RATE))
}

fn picked(device: cpal::Device, config: cpal::SupportedStreamConfig, as_asked: bool) -> Picked {
    let name = device
        .description()
        .map(|d| d.name().to_owned())
        .unwrap_or_default();
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    Picked {
        device,
        rate: config.sample_rate,
        config,
        format,
        name,
        as_asked,
    }
}

impl Picked {
    /// Opens it as a microphone, handing each block it hears to `heard`, as interleaved
    /// frames of its channel count.
    pub fn open_input(
        &self,
        heard: impl FnMut(&[f32], usize) + Send + 'static,
    ) -> Result<Stream, String> {
        self.input_to(Box::new(heard))
    }

    fn input_to(&self, heard: Heard) -> Result<Stream, String> {
        let broken = Arc::new(AtomicBool::new(false));
        let stream = for_format!(
            self.format,
            build_input(&self.device, &self.config, &broken, heard)
        )?;
        stream.play().map_err(|e| no_input(&e))?;
        Ok(Stream {
            _stream: stream,
            broken,
        })
    }

    /// Opens it as speakers, playing what `fill` gives for each block: interleaved
    /// frames of their channel count.
    pub fn open_output(
        &self,
        fill: impl FnMut(&mut [f32], usize) + Send + 'static,
    ) -> Result<Stream, String> {
        self.output_from(Box::new(fill))
    }

    fn output_from(&self, fill: Fill) -> Result<Stream, String> {
        let broken = Arc::new(AtomicBool::new(false));
        let stream = for_format!(
            self.format,
            build_output(&self.device, &self.config, &broken, fill)
        )?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Stream {
            _stream: stream,
            broken,
        })
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    broken: &Arc<AtomicBool>,
    mut heard: Heard,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let block = BLOCK_FRAMES * channels;
    let mut scratch = vec![0.0_f32; block];
    let broken = Arc::clone(broken);
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], _| {
                for part in data.chunks(block) {
                    let out = &mut scratch[..part.len()];
                    for (o, s) in out.iter_mut().zip(part) {
                        *o = s.to_sample::<f32>();
                    }
                    heard(out, channels);
                }
            },
            move |e: cpal::Error| fail(&broken, &e),
            None,
        )
        .map_err(|e| no_input(&e))
}

fn build_output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    broken: &Arc<AtomicBool>,
    mut fill: Fill,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let block = BLOCK_FRAMES * channels;
    let mut scratch = vec![0.0_f32; block];
    let broken = Arc::clone(broken);
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |out: &mut [T], _| {
                for part in out.chunks_mut(block) {
                    let samples = &mut scratch[..part.len()];
                    fill(samples, channels);
                    for (o, s) in part.iter_mut().zip(samples.iter()) {
                        *o = T::from_sample(*s);
                    }
                }
            },
            move |e: cpal::Error| fail(&broken, &e),
            None,
        )
        .map_err(|e| e.to_string())
}

/// A stream's error: glitches and the default moving are passing; anything else means
/// the stream is done.
fn fail(broken: &AtomicBool, e: &cpal::Error) {
    let passing = matches!(
        e.kind(),
        cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied
    );
    if !passing {
        log::warn!("mic test: stream failed: {e}");
        broken.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_no_from_the_system_is_told_from_other_failures() {
        use cpal::ErrorKind::{BackendError, DeviceBusy, PermissionDenied};
        assert!(is_refusal(PermissionDenied, "unauthorized"));
        // In whatever language Windows speaks.
        assert!(is_refusal(
            BackendError,
            "Ingen tilgang. (os error -2147024891)"
        ));
        assert!(!is_refusal(BackendError, "The parameter is incorrect."));
        assert!(!is_refusal(DeviceBusy, "busy"));
    }
}

#[cfg(test)]
mod no_devices_in_tests {
    #[test]
    fn tests_never_open_a_microphone_or_speakers() {
        assert!(super::input(None).is_err());
        assert!(super::output(None).is_err());
    }
}
