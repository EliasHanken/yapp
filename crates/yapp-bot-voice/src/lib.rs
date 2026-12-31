//! `yapp-bot-voice`: a YAPP bot that plays sound in a voice room
//! (docs/plans/2026-12-30-bots-that-speak.md). Music, radio, the sounds of a game, a short
//! notice: the bot sends one stereo sound, and each person presses Listen or doesn't.
//!
//! **It never hears the room.** The kit subscribes to nobody and has no option for it, the pass
//! the server gives wouldn't allow it, and the kit hands out nothing of what the media server
//! tells everyone connected.
//!
//! ```no_run
//! use yapp_bot::{Bot, Client};
//! use yapp_bot_voice::{Samples, Voice};
//!
//! # async fn run(tada: Samples) -> yapp_bot::Result<()> {
//! let client = Client::from_env()?;
//! let voice = Voice::new(&client);
//! let rooms = voice.clone();
//! Bot::new(client)
//!     .voice(&voice)
//!     .command("tada", move |i| {
//!         let (rooms, tada) = (rooms.clone(), tada.clone());
//!         async move {
//!             match rooms.join(i.channel_id()).await {
//!                 Ok(room) => {
//!                     room.playing("Tada!");
//!                     room.play(tada);
//!                     i.reply_private("Press Listen to hear it.").await
//!                 }
//!                 Err(e) => i.reply_private(e.to_string()).await,
//!             }
//!         }
//!     })
//!     .run()
//!     .await
//! # }
//! ```
//!
//! - [`Voice`]: the bot's rooms. [`Voice::join`] enters one, [`Voice::notice`] enters, plays a
//!   short sound and leaves.
//! - [`Room`]: play, pause, say what plays, and leave.
//! - [`Source`]: where sound comes from, 48 kHz stereo, 10 ms at a time. [`Samples`] is a sound
//!   in memory, [`pipe`] one that's read or made while it plays. Files aren't read here.
//!
//! **What it takes care of.** The sound goes out evenly, a little ahead of time. It waits while
//! nobody listens, and goes on where it was. If the connection is lost, or a server starts
//! again, the bot comes back by itself, and never has two places in a room. If the last person
//! leaves, it comes back once somebody is there, for five minutes unless you say otherwise
//! ([`Voice::waits_for_somebody`]); after that it's over. If it's sent out, or may not play there
//! any more, it's over: [`Room::ended`] says so.
//!
//! **Logs.** The pass for the media server is never in an error, a `Debug` or a log line of the
//! kit's, nor in what LiveKit's library writes at `info` or louder. At `debug` that one writes
//! what the media server sends: its whole answer to a connection (`JoinResponse`), with who is in
//! the room and the short-lived user names and passwords of its TURN servers, and the network
//! addresses of both sides. So keep `livekit` at `info` or quieter wherever others read the logs.
//! The WebSocket library writes whole requests at `trace`, the pass included: keep `tungstenite`
//! at `info` or quieter too, as `yapp-bot` says.
//!
//! Needs tokio, and the server's feature `bots.voice.v1`.

mod clock;
mod keeping;
mod livekit;
mod media;
mod player;
mod room;
mod server;
mod sound;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;
mod voice;

pub use player::Done;
pub use room::{Over, Playing, Room, State};
pub use sound::{
    CHANNELS, FRAME, FRAME_TIME, Fill, Frame, NotPlayed, PipeSource, PipeWriter, RATE, Samples,
    Source, pipe,
};
pub use voice::{JoinError, Voice};
