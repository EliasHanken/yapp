//! The spike's command line. See docs/research/noise-suppression.md for how it is run.
//!
//!   ns list
//!   ns process <candidate> <in_dir> <out_dir>    process every WAV, print timing as JSON
//!                                                (NS_SPIKE_CONTINUE=1: one state across files)
//!   ns bench <candidate> <wav> <runs>           model set-up time, then per-frame timing
//!   ns pipeline <ns> <mic.wav> <render.wav> <out.wav> [<before_agc.wav>]
//!                                                APM (HPF + AEC3) -> <ns> -> APM (AGC2)

use std::path::{Path, PathBuf};
use std::time::Instant;

use ns_spike::{FRAME, candidate, read_wav, write_wav};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["list"] => println!("{}", ns_spike::CANDIDATES.join(" ")),
        ["process", name, input, output] => process(name, Path::new(input), Path::new(output)),
        ["bench", name, wav, runs] => bench(name, Path::new(wav), runs.parse().expect("runs")),
        #[cfg(feature = "apm")]
        ["pipeline", name, mic, render, out, rest @ ..] if rest.len() <= 1 => pipeline::run(
            name,
            Path::new(mic),
            Path::new(render),
            Path::new(out),
            rest.first().map(Path::new),
        ),
        _ => {
            eprintln!(
                "usage: ns list | process <candidate> <in_dir> <out_dir> | pipeline <ns> <mic> <render> <out>"
            );
            std::process::exit(2);
        }
    }
}

/// Each WAV in `input`, through a fresh suppressor per file, frame by frame.
fn process(name: &str, input: &Path, output: &Path) {
    std::fs::create_dir_all(output).expect("output dir");
    let mut files: Vec<PathBuf> = std::fs::read_dir(input)
        .expect("input dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "wav"))
        .collect();
    files.sort();
    let mut times = Timings::default();
    // NS_SPIKE_CONTINUE=1 keeps one suppressor across the files, as in a call that goes
    // on (libDF's own CLI does this too); by default each file starts it fresh.
    let carry_on = std::env::var("NS_SPIKE_CONTINUE").is_ok_and(|v| v == "1");
    let mut kept = candidate(name).unwrap_or_else(|| panic!("no candidate {name}"));
    for file in &files {
        let mut fresh = (!carry_on).then(|| candidate(name).expect("candidate"));
        let ns = fresh.as_mut().unwrap_or(&mut kept);
        let noisy = read_wav(file);
        let mut enhanced = vec![0.0; noisy.len() / FRAME * FRAME];
        for (inp, out) in noisy
            .chunks_exact(FRAME)
            .zip(enhanced.chunks_exact_mut(FRAME))
        {
            let start = Instant::now();
            ns.process(inp, out);
            times.push(start);
        }
        write_wav(&output.join(file.file_name().expect("name")), &enhanced);
    }
    println!(
        r#"{{"candidate":"{name}","files":{},{}}}"#,
        files.len(),
        times.json()
    );
}

/// One suppressor over one long file, `runs` times: what a call costs once it runs.
fn bench(name: &str, wav: &Path, runs: usize) {
    let noisy = read_wav(wav);
    let mut out = vec![0.0; FRAME];
    for _ in 0..runs {
        let start = Instant::now();
        let mut ns = candidate(name).unwrap_or_else(|| panic!("no candidate {name}"));
        let setup_ms = start.elapsed().as_secs_f64() * 1e3;
        let mut times = Timings::default();
        for frame in noisy.chunks_exact(FRAME) {
            let start = Instant::now();
            ns.process(frame, &mut out);
            times.push(start);
        }
        println!(
            r#"{{"candidate":"{name}","setup_ms":{setup_ms:.1},{}}}"#,
            times.json()
        );
    }
}

/// Per-frame processing times.
#[derive(Default)]
struct Timings(Vec<f64>);

impl Timings {
    fn push(&mut self, start: Instant) {
        self.0.push(start.elapsed().as_secs_f64() * 1e6);
    }

    /// Mean, p50, p99 and max in µs per 10 ms frame; the first 100 frames are warm-up.
    fn json(&self) -> String {
        let mut t: Vec<f64> = self.0.iter().skip(100).copied().collect();
        t.sort_by(f64::total_cmp);
        let at = |q: f64| t[((t.len() - 1) as f64 * q) as usize];
        let mean = t.iter().sum::<f64>() / t.len() as f64;
        format!(
            r#""frames":{},"mean_us":{mean:.1},"p50_us":{:.1},"p99_us":{:.1},"max_us":{:.1},"core_pct":{:.2}"#,
            t.len(),
            at(0.5),
            at(0.99),
            at(1.0),
            mean / 10_000.0 * 100.0
        )
    }
}

#[cfg(feature = "apm")]
mod pipeline {
    use super::*;
    use libwebrtc::native::apm::AudioProcessingModule;
    use ns_spike::{RATE, to_f32, to_i16};

    /// The capture chain proposed for YAPP, on files instead of devices: echo
    /// cancellation first (it needs the signal the ML model would otherwise distort),
    /// then ML noise suppression, then automatic gain.
    /// `before_agc`, if given, gets the signal before the gain stage too: levels compare
    /// there.
    pub fn run(name: &str, mic: &Path, render: &Path, out: &Path, before_agc: Option<&Path>) {
        let mic = read_wav(mic);
        let render = read_wav(render);
        // echo canceller, gain controller, high-pass filter, noise suppression
        // NS_SPIKE_HPF=0 leaves the high-pass filter out, to see what it does.
        let hpf = std::env::var("NS_SPIKE_HPF").map_or(true, |v| v != "0");
        let mut aec = AudioProcessingModule::new(true, false, hpf, false);
        let mut agc = AudioProcessingModule::new(false, true, false, false);
        let mut ns = candidate(name).unwrap_or_else(|| panic!("no candidate {name}"));
        let (mut t_aec, mut t_ns, mut t_agc) =
            (Timings::default(), Timings::default(), Timings::default());
        let mut pcm = vec![0_i16; FRAME];
        let mut far = vec![0_i16; FRAME];
        let mut a = vec![0.0_f32; FRAME];
        let mut b = vec![0.0_f32; FRAME];
        let mut result = Vec::with_capacity(mic.len());
        let mut unscaled = Vec::with_capacity(mic.len());
        for (i, near) in mic.chunks_exact(FRAME).enumerate() {
            // What the speakers play goes in first, as it would from the playout thread.
            let played = render
                .get(i * FRAME..(i + 1) * FRAME)
                .unwrap_or(&[0.0; FRAME]);
            to_i16(played, &mut far);
            let start = Instant::now();
            aec.process_reverse_stream(&mut far, RATE as i32, 1)
                .expect("render");
            // The files are aligned; with devices this is their buffering. AEC3 also
            // estimates the delay itself.
            aec.set_stream_delay_ms(0).expect("delay");
            to_i16(near, &mut pcm);
            aec.process_stream(&mut pcm, RATE as i32, 1)
                .expect("capture");
            t_aec.push(start);
            to_f32(&pcm, &mut a);
            let start = Instant::now();
            ns.process(&a, &mut b);
            t_ns.push(start);
            unscaled.extend_from_slice(&b);
            to_i16(&b, &mut pcm);
            let start = Instant::now();
            agc.process_stream(&mut pcm, RATE as i32, 1).expect("agc");
            t_agc.push(start);
            to_f32(&pcm, &mut a);
            result.extend_from_slice(&a);
        }
        write_wav(out, &result);
        if let Some(path) = before_agc {
            write_wav(path, &unscaled);
        }
        println!(
            r#"{{"ns":"{name}","aec":{{{}}},"ns_t":{{{}}},"agc":{{{}}}}}"#,
            t_aec.json(),
            t_ns.json(),
            t_agc.json()
        );
    }
}
