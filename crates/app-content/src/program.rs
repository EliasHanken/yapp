//! What the program behind a panel may take: `yapp-panel run` holds it to this, and the
//! [guide](crate::guide) says so to whoever writes one.

use std::time::Duration;

/// How often it may run by itself: the least and the most, as `panel.toml` writes them.
pub const EVERY: [(&str, Duration); 2] = [
    ("10s", Duration::from_secs(10)),
    ("1d", Duration::from_secs(24 * 60 * 60)),
];

/// For an answer when it's time, when it was just added, and in a check. For a bot that answers
/// also for each message: everyone else waits meanwhile.
pub const TIME: Duration = Duration::from_secs(30);

/// For a panel's answer to a press, from the moment it was pressed. The server takes one for two
/// minutes: the rest is for sending it.
pub const PRESS: Duration = Duration::from_secs(105);
