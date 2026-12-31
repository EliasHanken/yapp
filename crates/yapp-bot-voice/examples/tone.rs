//! Plays two quiet tones in a voice room for ten seconds: a low one on the left, a higher one on
//! the right.
//!
//! ```text
//! YAPP_SERVER=https://chat.example.org YAPP_BOT_TOKEN_FILE=token \
//!     cargo run -p yapp-bot-voice --example tone -- <the voice room's id>
//! ```
//!
//! The bot's app needs the scope `voice:speak`, an admin has to let it play in the room, and
//! somebody has to be there and press Listen.

use std::f64::consts::TAU;
use std::time::Duration;

use yapp_bot::types::ChannelId;
use yapp_bot::{Bot, Client};
use yapp_bot_voice::{CHANNELS, Fill, Frame, RATE, Source, State, Voice};

/// A tone for each ear, made while it plays.
struct Tones {
    left: f64,
    right: f64,
    /// How many samples each ear had.
    at: u32,
    until: u32,
}

impl Source for Tones {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        if self.at >= self.until {
            return Fill::End;
        }
        for both in frame.as_chunks_mut::<CHANNELS>().0 {
            let turns = TAU * f64::from(self.at) / f64::from(RATE);
            both[0] = ((turns * self.left).sin() * 3000.0) as i16;
            both[1] = ((turns * self.right).sin() * 3000.0) as i16;
            self.at += 1;
        }
        Fill::Full
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Never quieter than `info` for the WebSocket library: at `trace` it writes passes.
    tracing_subscriber::fmt().init();
    let channel: ChannelId = (std::env::args().nth(1))
        .ok_or("say which voice room: its id")?
        .parse()?;
    let client = Client::from_env()?;
    let voice = Voice::new(&client);
    let bot = Bot::new(client).voice(&voice);
    tokio::select! {
        ended = bot.run() => Ok(ended?),
        played = play(&voice, channel) => played,
    }
}

async fn play(voice: &Voice, channel: ChannelId) -> Result<(), Box<dyn std::error::Error>> {
    let room = voice.join(channel).await?;
    room.playing("Two tones");
    let tones = Tones {
        left: 220.0,
        right: 330.0,
        at: 0,
        until: 10 * RATE,
    };
    let playing = room.play(tones);
    println!("In the room. Press Listen to hear it.");
    let listens = room.until(|state| state == State::In { listened: true });
    match tokio::time::timeout(Duration::from_secs(60), listens).await {
        Ok(_) => println!("The tones ended: {:?}", playing.await),
        Err(_) => println!("Nobody pressed Listen for a minute."),
    }
    room.leave().await;
    Ok(())
}
