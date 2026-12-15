//! The microphone and speakers for the test, through cpal: outside a call nothing else
//! has them open (a call's own come from LiveKit's device module, which offers no way
//! to listen without joining a room). Streams stay on the thread that opened them:
//! cpal's can't move between threads on every platform.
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
    /// Its frames a second.
    pub rate: u32,
    /// Whether it's the device asked for (`false`: that one wasn't found by name, and
    /// this is the system default).
    pub as_asked: bool,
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

/// Opens the microphone named `name` (the default when it's `None` or not found) and
/// hands each block it hears to `heard`, as interleaved frames of its channel count.
pub fn open_input<F>(name: Option<&str>, heard: F) -> Result<Stream, String>
where
    F: FnMut(&[f32], usize) + Send + 'static,
{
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
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let broken = Arc::new(AtomicBool::new(false));
    let stream = for_format!(format, build_input(&device, &config, &broken, heard))?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Stream {
        _stream: stream,
        broken,
        rate: config.sample_rate,
        as_asked,
    })
}

/// Opens the speakers named `name` (the default when it's `None` or not found), and
/// plays what the filler `make_fill` makes for their rate gives for each block:
/// interleaved frames of their channel count.
pub fn open_output<F>(
    name: Option<&str>,
    make_fill: impl FnOnce(u32) -> F,
) -> Result<Stream, String>
where
    F: FnMut(&mut [f32], usize) + Send + 'static,
{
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
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let fill = make_fill(config.sample_rate);
    let broken = Arc::new(AtomicBool::new(false));
    let stream = for_format!(format, build_output(&device, &config, &broken, fill))?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Stream {
        _stream: stream,
        broken,
        rate: config.sample_rate,
        as_asked,
    })
}

fn build_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    broken: &Arc<AtomicBool>,
    mut heard: impl FnMut(&[f32], usize) + Send + 'static,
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
        .map_err(|e| e.to_string())
}

fn build_output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    broken: &Arc<AtomicBool>,
    mut fill: impl FnMut(&mut [f32], usize) + Send + 'static,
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
