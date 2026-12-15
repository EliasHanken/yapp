//! Noise suppressors behind one interface, so the same 10 ms frames go through each.
//!
//! Audio here is 48 kHz mono `f32` in [-1, 1], in frames of 480 samples (10 ms): the
//! frame LiveKit's `NativeAudioSource::capture_frame` takes and Opus encodes.

use std::path::Path;

pub const RATE: u32 = 48_000;
pub const FRAME: usize = (RATE / 100) as usize;

/// One noise suppressor, fed one 10 ms frame at a time.
pub trait Suppressor {
    /// Suppresses noise in `input` into `output`; both are `FRAME` samples long.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
}

/// The candidates by name, as the command line spells them.
pub const CANDIDATES: &[&str] = &[
    "none",
    #[cfg(feature = "apm")]
    "webrtc-ns",
    #[cfg(feature = "apm")]
    "webrtc-bypass",
    #[cfg(feature = "rnnoise")]
    "rnnoise",
    #[cfg(feature = "dfn")]
    "dfn3",
    #[cfg(feature = "dfn")]
    "dfn3-skip",
    #[cfg(feature = "dfn")]
    "dfn3-12db",
    #[cfg(feature = "dfn")]
    "dfn3-24db",
];

pub fn candidate(name: &str) -> Option<Box<dyn Suppressor>> {
    Some(match name {
        "none" => Box::new(Passthrough),
        #[cfg(feature = "apm")]
        "webrtc-ns" => Box::new(apm::WebrtcNs::new(true)),
        #[cfg(feature = "apm")]
        "webrtc-bypass" => Box::new(apm::WebrtcNs::new(false)),
        #[cfg(feature = "rnnoise")]
        "rnnoise" => Box::new(rnnoise::Rnnoise::new()),
        #[cfg(feature = "dfn")]
        "dfn3" => Box::new(dfn::Dfn3::new(None, true)),
        #[cfg(feature = "dfn")]
        "dfn3-skip" => Box::new(dfn::Dfn3::new(None, false)),
        #[cfg(feature = "dfn")]
        "dfn3-12db" => Box::new(dfn::Dfn3::new(Some(12.0), true)),
        #[cfg(feature = "dfn")]
        "dfn3-24db" => Box::new(dfn::Dfn3::new(Some(24.0), true)),
        _ => return None,
    })
}

struct Passthrough;

impl Suppressor for Passthrough {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        output.copy_from_slice(input);
    }
}

#[cfg(feature = "rnnoise")]
pub mod rnnoise {
    use nnnoiseless::DenoiseState;

    /// RNNoise (Valin 2018) in pure Rust, with the weights it ships.
    pub struct Rnnoise(Box<DenoiseState<'static>>);

    impl Rnnoise {
        pub fn new() -> Self {
            Self(DenoiseState::new())
        }
    }

    impl super::Suppressor for Rnnoise {
        fn process(&mut self, input: &[f32], output: &mut [f32]) {
            // RNNoise works on i16-scaled floats.
            let scaled: Vec<f32> = input.iter().map(|s| s * 32_768.0).collect();
            self.0.process_frame(output, &scaled);
            for s in output.iter_mut() {
                *s /= 32_768.0;
            }
        }
    }
}

#[cfg(feature = "dfn")]
pub mod dfn {
    use df::tract::{DfParams, DfTract, RuntimeParams};
    use ndarray::{ArrayView2, ArrayViewMut2};

    /// DeepFilterNet3 through tract, with its model compiled into the binary.
    pub struct Dfn3(DfTract);

    impl Dfn3 {
        /// `atten_lim_db`: the most it may take away, in dB; `None` for no limit.
        ///
        /// `every_frame`: run the whole model on every frame, as DeepFilterNet's own
        /// Python does. Otherwise libDF's defaults pick per frame from its SNR estimate:
        /// below -10 dB the frame is zeroed, above 30 dB it passes untouched, above 20 dB
        /// the second stage is skipped. In v0.5.6 that zeroing cost ~1 PESQ on
        /// VoiceBank-DEMAND here (later fixed upstream: 9524a0f, only after 5 frames).
        pub fn new(atten_lim_db: Option<f32>, every_frame: bool) -> Self {
            let mut runtime =
                RuntimeParams::default_with_ch(1).with_atten_lim(atten_lim_db.unwrap_or(100.0));
            if every_frame {
                runtime = runtime.with_thresholds(-100.0, 100.0, 100.0);
            }
            let model = DfTract::new(DfParams::default(), &runtime).expect("DFN3 model loads");
            assert_eq!(model.hop_size, super::FRAME, "DFN3 hops 10 ms at 48 kHz");
            assert_eq!(model.sr, super::RATE as usize);
            Self(model)
        }
    }

    impl super::Suppressor for Dfn3 {
        fn process(&mut self, input: &[f32], output: &mut [f32]) {
            let noisy = ArrayView2::from_shape((1, input.len()), input).expect("one channel");
            let enhanced =
                ArrayViewMut2::from_shape((1, output.len()), output).expect("one channel");
            self.0
                .process(noisy, enhanced)
                .expect("DFN3 processes a frame");
        }
    }
}

#[cfg(feature = "apm")]
pub mod apm {
    use libwebrtc::native::apm::AudioProcessingModule;

    /// What YAPP runs today: WebRTC's classic noise suppressor (APM, default level), alone.
    /// Without it (`ns: false`), the APM with nothing on: what its framing alone does.
    pub struct WebrtcNs {
        apm: AudioProcessingModule,
        buf: Vec<i16>,
    }

    impl WebrtcNs {
        pub fn new(ns: bool) -> Self {
            Self {
                apm: AudioProcessingModule::new(false, false, false, ns),
                buf: vec![0; super::FRAME],
            }
        }
    }

    impl super::Suppressor for WebrtcNs {
        fn process(&mut self, input: &[f32], output: &mut [f32]) {
            super::to_i16(input, &mut self.buf);
            self.apm
                .process_stream(&mut self.buf, super::RATE as i32, 1)
                .expect("APM processes a frame");
            super::to_f32(&self.buf, output);
        }
    }
}

pub fn to_i16(from: &[f32], to: &mut [i16]) {
    for (t, f) in to.iter_mut().zip(from) {
        *t = (f * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
    }
}

pub fn to_f32(from: &[i16], to: &mut [f32]) {
    for (t, f) in to.iter_mut().zip(from) {
        *t = f32::from(*f) / 32_768.0;
    }
}

/// Reads a 48 kHz mono WAV (16-bit or float) as `f32`.
pub fn read_wav(path: &Path) -> Vec<f32> {
    let mut reader =
        hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let spec = reader.spec();
    assert_eq!(spec.sample_rate, RATE, "{}: 48 kHz only", path.display());
    assert_eq!(spec.channels, 1, "{}: mono only", path.display());
    match spec.sample_format {
        hound::SampleFormat::Int => {
            let scale = (1_i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.expect("sample") as f32 / scale)
                .collect()
        }
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| s.expect("sample"))
            .collect(),
    }
}

/// Writes 48 kHz mono 16-bit PCM.
pub fn write_wav(path: &Path, samples: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create wav");
    let mut pcm = vec![0_i16; samples.len()];
    to_i16(samples, &mut pcm);
    for s in pcm {
        writer.write_sample(s).expect("write sample");
    }
    writer.finalize().expect("finish wav");
}
