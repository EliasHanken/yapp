//! The game with no window and no GPU of its own: each frame's draw list goes down a
//! pipe, for the app to paint (`embed-host --mode drawlist`). A third way to show a game,
//! next to the pop-out window and the copied frames.
//!
//! ```text
//! yapp-play-spike drawlist [--sprites 2000] [--seconds 10] [--fps 60] [--pulley]
//! ```
//!
//! A frame on the pipe: sequence (u64, counting in twos), when it was produced
//! (nanoseconds since 1970, u64), the number of sprites (u32), four bytes of padding,
//! then 20 bytes per sprite (x, y, w, h as f32, colour as u32), all little-endian.
//! Results go to stderr.

use std::io::Write as _;
use std::time::{Duration, Instant};

use crate::common::{Json, ms_since, number, stats};
use crate::engine::{self, Game};
use crate::{chosen_options, now_ns};

pub fn run() -> Result<(), String> {
    let sprites: u32 = number("--sprites", 2_000);
    let seconds: f64 = number("--seconds", 10.0);
    let fps: f64 = number("--fps", 60.0);
    let options = chosen_options();
    let (mut game, _) = Game::load(&options)?;
    game.init(sprites)?;

    let mut out = std::io::stdout().lock();
    let mut frame = Vec::with_capacity(24 + sprites as usize * 20);
    let (mut guest_us, mut hand_over_ms) = (Vec::new(), Vec::new());
    let tick = Duration::from_secs_f64(1.0 / fps);
    let begun = Instant::now();
    let mut sequence: u64 = 0;
    while begun.elapsed().as_secs_f64() < seconds {
        let produced_ns = now_ns() as u64;
        let frame_begun = Instant::now();
        game.frame(1.0 / 60.0, 1)?;
        guest_us.push(ms_since(frame_begun) * 1000.0);

        let hand_over_begun = Instant::now();
        let list = &game.draws().sprites;
        sequence += 2;
        frame.clear();
        frame.extend_from_slice(&sequence.to_le_bytes());
        frame.extend_from_slice(&produced_ns.to_le_bytes());
        frame.extend_from_slice(&(list.len() as u32).to_le_bytes());
        frame.extend_from_slice(&[0; 4]);
        for sprite in list {
            for value in [sprite.x, sprite.y, sprite.w, sprite.h] {
                frame.extend_from_slice(&value.to_le_bytes());
            }
            frame.extend_from_slice(&sprite.colour.to_le_bytes());
        }
        // The reader going away ends the run, as a closed pipe ends a game.
        if out.write_all(&frame).and_then(|()| out.flush()).is_err() {
            break;
        }
        hand_over_ms.push(ms_since(hand_over_begun));

        // Keep to the frame rate: sleep most of the wait, spin the last millisecond.
        let next = begun + tick.mul_f64(guest_us.len() as f64);
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            if wait > Duration::from_millis(2) {
                std::thread::sleep(wait - Duration::from_millis(1));
            }
            while Instant::now() < next {
                std::hint::spin_loop();
            }
        }
    }
    eprintln!(
        "{}",
        Json::new("drawlist")
            .str("config", &options.name(engine::ENGINE))
            .int("sprites", sprites.into())
            .int("frame_bytes", frame.len() as u64)
            .int("frames", guest_us.len() as u64)
            .num(
                "frames_per_second",
                guest_us.len() as f64 / begun.elapsed().as_secs_f64()
            )
            .stats("guest_us", &stats(&guest_us))
            .stats("hand_over_ms", &stats(&hand_over_ms))
            .into_string()
    );
    Ok(())
}
