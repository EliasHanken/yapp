//! YAPP's demo bot (M3 slice 7), on the `yapp-bot` SDK:
//!
//! - **`/roll [dice]`** rolls for everyone to see (`/roll 2d6`), with **Roll again** and
//!   **Only me** buttons under the result ([`roll`]).
//! - **`/remind who when [what]`** posts a reminder for someone when it's due, its
//!   options typed and checked by the server ([`remind`]).
//! - **`/standup`** posts a message whose card shows who has checked in today, a progress
//!   bar and a **Check in** button, and keeps the same in a live widget in the channel's
//!   Details panel ([`standup`], [`board`]).
//!
//! Its manifest is `yapp-app.toml` beside this crate. [`bot`] wires the handlers, so the
//! end-to-end test runs the very bot `main` runs.

pub mod board;
pub mod dice;
pub mod remind;
pub mod roll;
pub mod standup;

use time::OffsetDateTime;
use yapp_bot::{Bot, Client};

/// The demo bot on `client`, its handlers wired.
pub fn bot(client: Client) -> Bot {
    bot_with_clock(client, OffsetDateTime::now_utc)
}

/// [`bot`], whose standups take their day from `now`: a test holds it still, or moves it
/// past midnight.
pub fn bot_with_clock(
    client: Client,
    now: impl Fn() -> OffsetDateTime + Clone + Send + Sync + 'static,
) -> Bot {
    let at_check_in = now.clone();
    let boards = standup::Shared::default();
    let for_check_in = boards.clone();
    let reminders = remind::Waiting::default();
    Bot::new(client)
        .command("roll", roll::command)
        .command("remind", move |i| remind::command(reminders.clone(), i))
        .button(roll::AGAIN, roll::again)
        .button(roll::ONLY_ME, roll::only_me)
        .command("standup", move |i| {
            standup::command(boards.clone(), now(), i)
        })
        .button(board::CHECK_IN, move |i| {
            standup::check_in(for_check_in.clone(), at_check_in(), i)
        })
}
