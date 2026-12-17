//! What a poll card says in words (#161): each option's share, and the line under it
//! ("12 votes · Ends in 2 h", or the final result). Pure, so every app says the same.

use time::{Duration, OffsetDateTime};
use yapp_domain::PollChoice;
use yapp_protocol::polls::PollDto;

/// An option's share of the people who voted, in whole percent. With many choices the
/// shares can add up to more than 100: each says how many of the voters picked it.
pub fn percent(votes: u32, voters: u32) -> u32 {
    if voters == 0 {
        return 0;
    }
    ((u64::from(votes) * 100 + u64::from(voters) / 2) / u64::from(voters)) as u32
}

/// The line under a poll at `now`: how many voted, then when it ends or that it's the
/// final result.
pub fn status_line(poll: &PollDto, now: OffsetDateTime) -> String {
    let n = poll.voters;
    let count = match (poll.choice, n) {
        (PollChoice::One, 1) => "1 vote".to_owned(),
        (PollChoice::One, n) => format!("{n} votes"),
        // `voters` counts people, whatever a newer kind of poll does with votes.
        (PollChoice::Many | PollChoice::Unknown, 1) => "1 person voted".to_owned(),
        (PollChoice::Many | PollChoice::Unknown, n) => format!("{n} people voted"),
    };
    if poll.is_closed_at(now) {
        return format!("{count} · Final result");
    }
    match poll.ends_at {
        Some(end) => format!("{count} · Ends in {}", left(end - now)),
        None => count,
    }
}

/// The line under a poll now.
pub fn status_line_now(poll: &PollDto) -> String {
    status_line(poll, OffsetDateTime::now_utc())
}

/// Whether a poll has ended by now (closed, or past its end).
pub fn closed_now(poll: &PollDto) -> bool {
    poll.is_closed_at(OffsetDateTime::now_utc())
}

/// How long is left, roughly: "2 h", "45 min", "3 days".
fn left(d: Duration) -> String {
    let minutes = d.whole_minutes();
    if minutes < 1 {
        "less than a minute".to_owned()
    } else if minutes < 60 {
        format!("{minutes} min")
    } else if d.whole_hours() < 24 {
        // Rounded, so a poll set for an hour says "1 h" for its first minutes.
        format!("{} h", (minutes + 30) / 60)
    } else {
        match (minutes + 720) / 1440 {
            1 => "1 day".to_owned(),
            days => format!("{days} days"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn poll(choice: PollChoice, voters: u32, ends_at: Option<OffsetDateTime>) -> PollDto {
        PollDto {
            options: Vec::new(),
            choice,
            ends_at,
            closed: false,
            voters,
            mine: None,
        }
    }

    #[test]
    fn a_share_is_of_the_people_who_voted() {
        assert_eq!(percent(0, 0), 0, "nobody voted yet");
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(2, 3), 67);
        assert_eq!(percent(3, 3), 100);
    }

    #[test]
    fn the_line_says_how_many_and_when_it_ends() {
        let now = datetime!(2026-12-16 12:00 UTC);
        let open = |voters, ends| status_line(&poll(PollChoice::One, voters, ends), now);
        assert_eq!(
            open(12, Some(now + Duration::hours(2))),
            "12 votes · Ends in 2 h"
        );
        assert_eq!(open(1, None), "1 vote");
        assert_eq!(
            open(0, Some(now + Duration::minutes(59))),
            "0 votes · Ends in 59 min"
        );
        assert_eq!(
            open(3, Some(now + Duration::days(7))),
            "3 votes · Ends in 7 days"
        );
        assert_eq!(
            open(3, Some(now + Duration::hours(23))),
            "3 votes · Ends in 23 h"
        );
        assert_eq!(
            open(3, Some(now + Duration::hours(25))),
            "3 votes · Ends in 1 day"
        );
        assert_eq!(
            open(3, Some(now + Duration::seconds(20))),
            "3 votes · Ends in less than a minute"
        );
        assert_eq!(open(4, Some(now)), "4 votes · Final result");
        let many = status_line(&poll(PollChoice::Many, 5, None), now);
        assert_eq!(many, "5 people voted");
        let mut closed = poll(PollChoice::One, 2, None);
        closed.closed = true;
        assert_eq!(status_line(&closed, now), "2 votes · Final result");
    }
}
