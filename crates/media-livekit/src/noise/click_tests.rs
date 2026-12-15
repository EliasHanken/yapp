//! Key clicks: how much of each one Strong takes out, in pauses and over speech, and
//! what that costs the speech. Synthetic clicks (short broadband bursts, a press and a
//! softer release, about seven keys a second) over the speech fixture
//! (tests/fixtures/keyboard-clean.wav), so each click's own energy is known exactly.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ops::Range;

use super::dfn3::{Dfn3, Tuning};
use super::gate::GateSettings;
use super::rnnoise::Rnnoise;
use super::tests::{db, fixture, run, score, si_sdr};
use super::{FRAME, Suppressor};

/// Same numbers every run: a tiny xorshift, seeded.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in -1..1.
    fn signed(&mut self) -> f64 {
        self.next() * 2.0 - 1.0
    }
}

/// Clicks over `len` samples: their audio, and where each starts.
pub(super) struct Clicks {
    pub audio: Vec<f32>,
    pub onsets: Vec<usize>,
}

/// A keyboard: each key a press (a 4 ms burst of noise, high-passed, decaying with a
/// 0.8 ms time constant, its peak at `peak`) and its release 80 to 120 ms later, at
/// half the amplitude. A key every 100 to 200 ms.
pub(super) fn keyboard(len: usize, peak: f32, seed: u64) -> Clicks {
    let mut rng = Rng(seed);
    let mut audio = vec![0.0f32; len];
    let mut onsets = vec![];
    let mut at = 2_400;
    while at + 4_800 < len {
        let release = at + 3_840 + (rng.next() * 1_920.0) as usize;
        for (start, gain) in [(at, 1.0), (release, 0.5)] {
            burst(&mut audio[start..], peak * gain, &mut rng);
            onsets.push(start);
        }
        at += 4_800 + (rng.next() * 4_800.0) as usize;
    }
    Clicks { audio, onsets }
}

/// One click into the start of `out`.
fn burst(out: &mut [f32], peak: f32, rng: &mut Rng) {
    let (len, tau) = (192usize, 38.4f64); // 4 ms, 0.8 ms at 48 kHz
    let mut last = 0.0;
    let mut shaped = vec![0.0f64; len];
    for (n, s) in shaped.iter_mut().enumerate() {
        let white = rng.signed();
        // First difference: a gentle high-pass, as a key's click has little bass.
        *s = (white - last) * (-(n as f64) / tau).exp();
        last = white;
    }
    let loudest = shaped.iter().fold(0.0f64, |m, s| m.max(s.abs()));
    for (o, s) in out.iter_mut().zip(shaped) {
        *o += (s / loudest * f64::from(peak)) as f32;
    }
}

fn energy(x: &[f32], r: Range<usize>) -> f64 {
    x[r.start.min(x.len())..r.end.min(x.len())]
        .iter()
        .map(|s| f64::from(*s).powi(2))
        .sum()
}

fn peak(x: &[f32], r: Range<usize>) -> f32 {
    x[r.start.min(x.len())..r.end.min(x.len())]
        .iter()
        .fold(0.0f32, |m, s| m.max(s.abs()))
}

/// `output` moved earlier by `delay`, padded with silence.
fn aligned(output: &[f32], delay: usize) -> Vec<f32> {
    let mut x = output[delay..].to_vec();
    x.resize(output.len(), 0.0);
    x
}

/// The clean speech over a microphone's own noise floor (white, -55 dBFS), so pauses
/// aren't digital silence: DFN3 takes clicks over silence out completely, which no real
/// microphone gives it.
pub(super) fn speech_over_a_noise_floor() -> (Vec<f32>, Vec<f32>) {
    let clean = fixture("keyboard-clean.wav");
    let mut rng = Rng(11);
    // Uniform in -a..a has RMS a/sqrt(3).
    let a = 32_768.0 * 10f64.powf(-55.0 / 20.0) * 3f64.sqrt();
    let floored = clean
        .iter()
        .map(|s| s + (rng.signed() * a) as f32)
        .collect();
    (clean, floored)
}

/// What a suppressor did to the clicks and the speech.
#[derive(Debug)]
pub(super) struct ClickScores {
    /// Each click's energy in, over what of it came out, in dB: the median and the
    /// least, for clicks where no one speaks and clicks over speech.
    pub pause_median: f64,
    pub pause_least: f64,
    pub speech_median: f64,
    pub speech_least: f64,
    /// The loudest sample left of any click where no one speaks, in dBFS.
    pub pause_loudest_dbfs: f64,
    /// SI-SDR of the speech alone, processed, against the clean speech.
    pub speech_si_sdr: f64,
    /// The speech's level processed against clean, where it talks, in dB.
    pub speech_level: f64,
    /// The speech alone, processed (aligned), for comparing suppressors.
    pub speech_out: Vec<f32>,
}

/// Runs a fresh suppressor from `make` on `input` (the speech over its noise floor) with
/// the clicks, and on `input` alone, and scores what the clicks left and what happened
/// to the speech (`clean`).
pub(super) fn score_clicks(
    make: &mut dyn FnMut() -> Box<dyn Suppressor>,
    clean: &[f32],
    input: &[f32],
    clicks: &Clicks,
) -> ClickScores {
    let mixed: Vec<f32> = input
        .iter()
        .zip(&clicks.audio)
        .map(|(s, c)| s + c)
        .collect();
    let mut with = make();
    let delay = with.delay();
    let out_mixed = aligned(&run(with.as_mut(), &mixed), delay);
    let out_clean = aligned(&run(make().as_mut(), input), delay);
    // What the clicks changed in the output.
    let residual: Vec<f32> = out_mixed
        .iter()
        .zip(&out_clean)
        .map(|(m, c)| m - c)
        .collect();

    let (mut pause, mut speech, mut loudest) = (vec![], vec![], 0.0f32);
    for &at in &clicks.onsets {
        // The click and what the 20 ms window smears it into.
        let window = at.saturating_sub(480)..at + 960;
        let removed =
            db(energy(&clicks.audio, window.clone()) / energy(&residual, window.clone()).max(1e-3));
        if talking(clean, window.clone()) {
            speech.push(removed);
        } else {
            pause.push(removed);
            loudest = loudest.max(peak(&residual, window));
        }
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let least = |v: &[f64]| v.iter().copied().fold(f64::MAX, f64::min);
    let words = talking_frames(clean);
    let level = |x: &[f32]| words.iter().map(|r| energy(x, r.clone())).sum::<f64>();
    ClickScores {
        pause_least: least(&pause),
        pause_median: median(&mut pause),
        speech_least: least(&speech),
        speech_median: median(&mut speech),
        pause_loudest_dbfs: 20.0 * (f64::from(loudest.max(1.0)) / 32_768.0).log10(),
        speech_si_sdr: si_sdr(&out_clean, clean),
        speech_level: db(level(&out_clean) / level(clean)),
        speech_out: out_clean,
    }
}

/// Whether the clean speech is louder than -40 dBFS over `r`: someone speaks there.
fn talking(clean: &[f32], r: Range<usize>) -> bool {
    let n = r.len() as f64;
    db(energy(clean, r) / n / 32_768f64.powi(2)) > -40.0
}

/// The 10 ms frames where someone speaks.
fn talking_frames(clean: &[f32]) -> Vec<Range<usize>> {
    (0..clean.len() / FRAME)
        .map(|k| k * FRAME..(k + 1) * FRAME)
        .filter(|r| talking(clean, r.clone()))
        .collect()
}

/// How far `out` is from `before` where someone speaks: their energy there over that of
/// the difference, in dB. Higher is less changed.
pub(super) fn speech_unchanged(out: &[f32], before: &[f32], clean: &[f32]) -> f64 {
    let words = talking_frames(clean);
    let diff: Vec<f32> = out.iter().zip(before).map(|(a, b)| a - b).collect();
    let sum = |x: &[f32]| words.iter().map(|r| energy(x, r.clone())).sum::<f64>();
    db(sum(before) / sum(&diff).max(1e-3))
}

fn dfn3(tuning: Tuning) -> Box<dyn FnMut() -> Box<dyn Suppressor>> {
    Box::new(move || Box::new(Dfn3::load_tuned(tuning).unwrap()) as Box<dyn Suppressor>)
}

/// Strong's options, side by side: for docs/research/noise-suppression.md. Run with
/// `cargo test -p yapp-media-livekit --lib what_takes_key_clicks_out -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement; run by hand"]
fn what_takes_key_clicks_out() {
    let (clean, input) = speech_over_a_noise_floor();
    let clicks = keyboard(clean.len(), 16_000.0, 7);
    let noisy = fixture("keyboard-noisy.wav");
    let gate = |threshold_db, hold, depth_db| {
        Some(GateSettings {
            threshold_db,
            hold,
            depth_db,
        })
    };
    let mut rows: Vec<(String, Box<dyn FnMut() -> Box<dyn Suppressor>>)> = vec![
        ("DFN3 (Strong today)".into(), dfn3(Tuning::STRONG)),
        (
            "RNNoise".into(),
            Box::new(|| Box::new(Rnnoise::new()) as Box<dyn Suppressor>),
        ),
    ];
    for beta in [0.02f32, 0.1] {
        rows.push((
            format!("post-filter {beta}"),
            dfn3(Tuning {
                post_filter_beta: beta,
                ..Tuning::STRONG
            }),
        ));
    }
    for (t, hold, depth) in [
        (5.0, 20, 20.0),
        (5.0, 20, 30.0),
        (0.0, 20, 20.0),
        (10.0, 20, 20.0),
        (5.0, 10, 20.0),
        (5.0, 40, 20.0),
    ] {
        rows.push((
            format!("gate {t} dB, hold {} ms, {depth} dB", hold * 10),
            dfn3(Tuning {
                gate: gate(t, hold, depth),
                ..Tuning::STRONG
            }),
        ));
    }
    rows.push((
        "post-filter 0.02 + gate 5 dB, 200 ms, 20 dB".into(),
        dfn3(Tuning {
            post_filter_beta: 0.02,
            gate: gate(5.0, 20, 20.0),
            ..Tuning::STRONG
        }),
    ));
    eprintln!(
        "| | clicks, no one speaking: removed median / least, loudest left | clicks over speech: median / least | speech SI-SDR, level | speech unchanged vs today | keyboard fixture: removed, SI-SDR |"
    );
    let mut today: Option<Vec<f32>> = None;
    for (name, make) in &mut rows {
        let s = score_clicks(make.as_mut(), &clean, &input, &clicks);
        let real = score(&run(make().as_mut(), &noisy));
        let unchanged = today.as_ref().map_or("".into(), |t| {
            format!("{:.1} dB", speech_unchanged(&s.speech_out, t, &clean))
        });
        eprintln!(
            "| {name} | {:.1} / {:.1} dB, {:.1} dBFS | {:.1} / {:.1} dB | {:.1} dB, {:+.2} dB | {unchanged} | {:.1} dB, {:.1} dB |",
            s.pause_median,
            s.pause_least,
            s.pause_loudest_dbfs,
            s.speech_median,
            s.speech_least,
            s.speech_si_sdr,
            s.speech_level,
            real.noise_removed,
            real.si_sdr
        );
        if today.is_none() {
            today = Some(s.speech_out);
        }
    }
}

/// The same options on the noise suppression spike's mix set (96 clips: VoiceBank
/// speech at 5 dB SNR over real keyboards, babble, fans and streets; see
/// docs/research/noise-suppression.md, section 2), which isn't in the repository. Run
/// with `YAPP_NOISE_MIX_SET=~/.cache/yapp/noise-suppression/sets/mix cargo test -p
/// yapp-media-livekit --lib on_the_mix_set -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement on audio outside the repository; run by hand"]
fn on_the_mix_set() {
    let dir =
        std::path::PathBuf::from(std::env::var("YAPP_NOISE_MIX_SET").expect("YAPP_NOISE_MIX_SET"));
    let read = |path: std::path::PathBuf| -> Vec<f32> {
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_rate, 48_000);
        let x: Vec<f32> = reader
            .samples::<i16>()
            .map(|s| f32::from(s.unwrap()))
            .collect();
        x[..x.len() / FRAME * FRAME].to_vec()
    };
    let variants: Vec<(&str, Tuning)> = vec![
        ("Strong today", Tuning::STRONG),
        (
            "post-filter 0.02",
            Tuning {
                post_filter_beta: 0.02,
                ..Tuning::STRONG
            },
        ),
        (
            "post-filter 0.05",
            Tuning {
                post_filter_beta: 0.05,
                ..Tuning::STRONG
            },
        ),
        (
            "post-filter 0.1",
            Tuning {
                post_filter_beta: 0.1,
                ..Tuning::STRONG
            },
        ),
        (
            "gate 0 dB, 200 ms, 20 dB",
            Tuning {
                gate: Some(GateSettings {
                    threshold_db: 0.0,
                    hold: 20,
                    depth_db: 20.0,
                }),
                ..Tuning::STRONG
            },
        ),
    ];
    let mut names: Vec<String> = std::fs::read_dir(dir.join("noisy"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    eprintln!(
        "| | noise | noise removed in pauses, mean | SI-SDR, mean | speech alone (-55 dBFS floor): SI-SDR, mean |"
    );
    for (variant, tuning) in &variants {
        for noise in ["keyboard", "babble", "fan", "street"] {
            let (mut removed, mut sdr, mut alone, mut n) = (0.0, 0.0, 0.0, 0.0);
            for name in names.iter().filter(|n| n.starts_with(noise)) {
                let noisy = read(dir.join("noisy").join(name));
                let clean = read(dir.join("clean").join(name));
                let mut model = Dfn3::load_tuned(*tuning).unwrap();
                let delay = model.delay();
                let out = aligned(&run(&mut model, &noisy), delay);
                let quiet = [14_400..48_000, clean.len() - 19_200..clean.len()];
                removed += db(super::tests::power(&noisy, &quiet)
                    / super::tests::power(&out, &quiet).max(1e-6));
                sdr += si_sdr(&out, &clean);
                let mut rng = Rng(3);
                let a = 32_768.0 * 10f64.powf(-55.0 / 20.0) * 3f64.sqrt();
                let floored: Vec<f32> = clean
                    .iter()
                    .map(|s| s + (rng.signed() * a) as f32)
                    .collect();
                let out = aligned(
                    &run(&mut Dfn3::load_tuned(*tuning).unwrap(), &floored),
                    delay,
                );
                alone += si_sdr(&out, &clean);
                n += 1.0;
            }
            eprintln!(
                "| {variant} | {noise} | {:.1} dB | {:.1} dB | {:.1} dB |",
                removed / n,
                sdr / n,
                alone / n
            );
        }
    }
}
