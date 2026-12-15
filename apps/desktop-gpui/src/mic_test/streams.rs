//! The microphone and speakers for the test, through cpal: outside a call nothing else
//! has them open (a call's own come from LiveKit's device module, which offers no way
//! to listen without joining a room). Streams stay on the thread that opened them:
//! cpal's can't move between threads on every platform.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, SampleFormat, SizedSample};

/// An open stream, and whether it has failed for good (unplugged, taken away).
pub struct Stream {
    _stream: cpal::Stream,
    broken: Arc<AtomicBool>,
    /// Its frames a second.
    pub rate: u32,
    /// Whether it's the device asked for (`false`: that one wasn't found, and this is
    /// the system default).
    pub as_asked: bool,
}

impl Stream {
    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

/// Opens the microphone named `name` (the default when it's `None` or not found) and
/// hands each block it hears to `heard`, as interleaved frames of its channel count.
pub fn open_input(
    name: Option<&str>,
    mut heard: impl FnMut(&[f32], usize) + Send + 'static,
) -> Result<Stream, String> {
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
    let channels = usize::from(config.channels);
    let broken = Arc::new(AtomicBool::new(false));
    let mut scratch: Vec<f32> = Vec::new();
    let mut on_data = move |data: &[f32]| heard(data, channels);
    let stream = match format {
        SampleFormat::F32 => build_input::<f32>(&device, &config, &broken, move |d| on_data(d)),
        SampleFormat::I16 => build_input::<i16>(&device, &config, &broken, move |d: &[i16]| {
            convert(d, &mut scratch);
            on_data(&scratch)
        }),
        SampleFormat::I32 => build_input::<i32>(&device, &config, &broken, move |d: &[i32]| {
            convert(d, &mut scratch);
            on_data(&scratch)
        }),
        other => Err(format!("unsupported sample format {other}")),
    }?;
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
    let stream = match format {
        SampleFormat::F32 => build_output::<f32>(&device, &config, &broken, fill),
        SampleFormat::I16 => build_output::<i16>(&device, &config, &broken, fill),
        SampleFormat::I32 => build_output::<i32>(&device, &config, &broken, fill),
        other => Err(format!("unsupported sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Stream {
        _stream: stream,
        broken,
        rate: config.sample_rate,
        as_asked,
    })
}

fn convert<T>(data: &[T], out: &mut Vec<f32>)
where
    T: SizedSample,
    f32: FromSample<T>,
{
    out.clear();
    out.extend(data.iter().map(|s| s.to_sample::<f32>()));
}

fn build_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    broken: &Arc<AtomicBool>,
    mut on_data: impl FnMut(&[T]) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
{
    let broken = Arc::clone(broken);
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], _| on_data(data),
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
    let channels = usize::from(config.channels);
    let broken = Arc::clone(broken);
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |out: &mut [T], _| {
                scratch.resize(out.len(), 0.0);
                fill(&mut scratch, channels);
                for (o, s) in out.iter_mut().zip(&scratch) {
                    *o = T::from_sample(*s);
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
