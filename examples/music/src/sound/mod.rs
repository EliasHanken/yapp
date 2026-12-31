//! Reads songs, and plays them into a [`pipe`](yapp_bot_voice::pipe) as they're heard.

mod mp3;
mod stretch;
mod wav;

use std::fs::{File, Metadata};
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::sync::oneshot;
use tokio::time::timeout;
use yapp_bot_voice::{NotPlayed, PipeSource, PipeWriter, pipe};

pub use mp3::Mp3;
use stretch::Stretch;
use wav::Wav;

/// How much of a song is read ahead.
const AHEAD: Duration = Duration::from_secs(1);
/// How long a file may take to open: it may be broken in a way that makes it long to look
/// through, or on another computer that's gone.
const OPENS_IN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// The rates a file may have.
const RATES: [u32; 13] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400,
    192_000,
];

/// Sound that's read bit by bit.
pub trait Reader {
    /// Samples a second.
    fn rate(&self) -> u32;
    /// How long all of it is, if that's known.
    fn length(&self) -> Option<Duration>;
    /// Adds the next samples to `to`: left and right in turn, from -1 to 1. No at the end.
    fn read(&mut self, to: &mut Vec<f32>) -> Result<bool>;
}

/// A song to play, and how long it is.
pub struct Opened {
    pub sound: PipeSource,
    pub length: Option<Duration>,
}

/// Opens the song in `path` and goes on reading it while it plays, on a thread for such work.
pub async fn open(path: &Path) -> Result<Opened> {
    let (mut to, sound) = pipe(AHEAD);
    let (tell, told) = oneshot::channel();
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut song = match read(&path) {
            Ok(song) => song,
            Err(e) => return drop(tell.send(Err(e))),
        };
        let _ = tell.send(Ok(song.length()));
        if let Err(e) = pump(song.as_mut(), &mut to) {
            tracing::warn!("{} is damaged: {e:#}", path.display());
        }
    });
    // Past it the thread ends by itself, once the system answers: nobody takes what it says.
    let length = timeout(OPENS_IN, told).await;
    let length = length.context("it takes too long to open")???;
    Ok(Opened { sound, length })
}

fn read(path: &Path) -> Result<Box<dyn Reader>> {
    // Looked at before it's opened: opening a pipe or a device waits, or does something.
    let ordinary = |is: std::io::Result<Metadata>| is.map(|is| is.is_file());
    ensure!(
        ordinary(std::fs::metadata(path))?,
        "that's no ordinary file"
    );
    let file = File::open(path)?;
    ensure!(ordinary(file.metadata())?, "that's no ordinary file");
    let file = BufReader::new(file);
    let kind = path.extension().map(|kind| kind.to_ascii_lowercase());
    match kind.as_ref().and_then(|kind| kind.to_str()) {
        Some("wav") => Ok(Box::new(Wav::new(file)?)),
        Some("mp3") => Ok(Box::new(Mp3::of_file(file)?)),
        _ => bail!("neither an MP3 nor a WAV file"),
    }
}

/// Plays all of `from` into `to`, as fast as it's heard. Whether it was heard to its end.
pub fn pump(from: &mut (impl Reader + ?Sized), to: &mut PipeWriter) -> Result<bool> {
    let mut stretch = Stretch::new(from.rate());
    let (mut read, mut samples) = (Vec::new(), Vec::new());
    loop {
        read.clear();
        samples.clear();
        let more = from.read(&mut read)?;
        stretch.push(&read, &mut samples);
        if !more {
            stretch.finish(&mut samples);
        }
        if let Err(NotPlayed) = to.blocking_write(&samples) {
            return Ok(false);
        }
        if !more {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_bot_voice::{FRAME, Fill, Source as _};

    use super::*;

    /// All of a sound, taken as fast as it comes.
    fn all(mut sound: PipeSource) -> Vec<i16> {
        let mut heard = Vec::new();
        loop {
            let mut frame = [0; FRAME];
            match sound.fill(&mut frame) {
                Fill::Full => heard.extend(frame),
                Fill::Late => std::thread::sleep(Duration::from_millis(1)),
                Fill::End => return heard,
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn only_an_ordinary_file_is_opened() {
        let name = format!("yapp-music-pipe-{}.wav", std::process::id());
        let path = std::env::temp_dir().join(name);
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        // Whoever opens it waits for somebody to write.
        let opened = tokio::time::timeout(Duration::from_secs(2), open(&path)).await;
        let frees = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path);
        let _ = std::fs::remove_file(&path);
        drop(frees);
        assert!(opened.expect("it said so at once").is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_doesnt_open_in_time_is_given_up() {
        let name = format!("yapp-music-slow-{}.mp3", std::process::id());
        let path = std::env::temp_dir().join(name);
        let slow = std::fs::File::create(&path).unwrap();
        slow.set_len(400_000_000).unwrap();
        let began = std::time::Instant::now();
        let opened = open(&path).await;
        let _ = std::fs::remove_file(&path);
        assert!(opened.is_err() && began.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_mp3_is_played_whole_with_its_length() {
        // Half a second of silence, then half a second of a tone.
        let samples = "../../crates/media-livekit/src/soundboard/samples/";
        for file in ["varying.mp3", "plain.mp3"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(samples);
            let song = open(&path.join(file)).await.unwrap();
            let length = song.length.unwrap().as_millis();
            assert!((950..1_150).contains(&length), "{file}: {length}");
            let heard = all(song.sound);
            let seconds = heard.len() as f32 / 96_000.0;
            assert!((0.95..1.2).contains(&seconds), "{file}: {seconds}");
            let loudest = |part: &[i16]| part.iter().map(|s| s.unsigned_abs()).max();
            assert!(loudest(&heard[..40_000]) < Some(300), "{file}");
            assert!(loudest(&heard[55_000..80_000]) > Some(3_000), "{file}");
        }
    }

    #[tokio::test]
    async fn what_is_no_song_is_said_at_once() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(open(&here.join("Cargo.toml")).await.is_err());
        assert!(open(&here.join("gone.mp3")).await.is_err());
    }
}
