//! A made-up month in a channel, to look at its scores without playing for weeks.

use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;
use yapp_bot::types::{ChannelId, MessageId, UserId};

use super::daily;
use super::desk::{CHANNELS, scores_key};
use super::game::{Outcome, Points};
use super::scores::{Channels, Scores};

/// What the bot keeps after `people` played in `channel` for the month up to `now`, the
/// month before included: each key and its value, for its storage. The first of them won
/// last month. The same every time.
pub fn a_month_of_games(
    channel: ChannelId,
    people: &[UserId],
    now: OffsetDateTime,
) -> Vec<(String, Value)> {
    let mut dice = fastrand::Rng::with_seed(24);
    let mut scores = Scores::new(now - time::Duration::days(45));
    let mut channels = Channels::default();
    for day in (0..45).rev() {
        let at = now - time::Duration::days(day);
        scores.turn(at);
        channels.played(channel, at);
        for _ in 0..dice.usize(0..3) {
            let mut playing = people.to_vec();
            // Whoever comes first in the list is a little better.
            let skill = |dice: &mut fastrand::Rng, i: usize| dice.usize(0..10) + 2 * i;
            let luck: Vec<usize> = (0..playing.len()).map(|i| skill(&mut dice, i)).collect();
            let mut order: Vec<usize> = (0..playing.len()).collect();
            order.sort_by_key(|i| luck[*i]);
            playing = order.into_iter().map(|i| playing[i]).collect();
            let won = |(who, points): (UserId, u32)| Points {
                who,
                points,
                won: points == 3,
            };
            let points = playing.into_iter().zip([3, 2, 1]).map(won).collect();
            scores.count(MessageId::new(), &Outcome { round: 1, points });
        }
    }
    let mut kept = vec![
        (scores_key(channel), value(&scores)),
        (CHANNELS.to_owned(), value(&channels)),
    ];
    kept.extend(daily::a_month(channel, people, now, &mut dice));
    kept
}

pub(super) fn value(kept: &impl Serialize) -> Value {
    serde_json::to_value(kept).unwrap_or_default()
}
