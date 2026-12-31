//! How a poll looks with a vote of yours on its way (#161), shown before the server answers
//! ([`crate::at_once`]).

use yapp_domain::PollOptionId;
use yapp_protocol::polls::PollDto;

/// `held` as shown while your picks are on their way to be `picks`: the counts move from
/// your held picks to these, and they're yours.
pub fn shown(held: &PollDto, picks: Option<&[PollOptionId]>) -> PollDto {
    let Some(picks) = picks else {
        return held.clone();
    };
    let before = held.mine.as_deref().unwrap_or_default();
    let options = held
        .options
        .iter()
        .map(|o| {
            let was = u32::from(before.contains(&o.id));
            let now = u32::from(picks.contains(&o.id));
            let mut o = o.clone();
            o.votes = (o.votes.saturating_sub(was)).saturating_add(now);
            o
        })
        .collect();
    let voted = |p: &[PollOptionId]| u32::from(!p.is_empty());
    PollDto {
        options,
        voters: held
            .voters
            .saturating_sub(voted(before))
            .saturating_add(voted(picks)),
        mine: Some(picks.to_vec()),
        ..held.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::PollChoice;
    use yapp_protocol::polls::PollOptionDto;

    fn poll(votes: [u32; 3], mine: Vec<PollOptionId>, ids: &[PollOptionId; 3]) -> PollDto {
        PollDto {
            options: ids
                .iter()
                .zip(votes)
                .map(|(id, votes)| PollOptionDto {
                    id: *id,
                    text: "o".into(),
                    votes,
                })
                .collect(),
            choice: PollChoice::One,
            ends_at: None,
            closed: false,
            voters: votes.iter().sum(),
            mine: Some(mine),
        }
    }

    fn counts(p: &PollDto) -> Vec<u32> {
        p.options.iter().map(|o| o.votes).collect()
    }

    #[test]
    fn a_vote_on_its_way_moves_your_count_at_once() {
        let ids = [
            PollOptionId::new(),
            PollOptionId::new(),
            PollOptionId::new(),
        ];
        let held = poll([2, 1, 0], vec![ids[0]], &ids);
        let moving = shown(&held, Some(&[ids[2]]));
        assert_eq!(counts(&moving), [1, 1, 1]);
        assert_eq!(
            (moving.voters, moving.mine.clone()),
            (3, Some(vec![ids[2]]))
        );
        let taken_back = shown(&held, Some(&[]));
        assert_eq!((counts(&taken_back), taken_back.voters), (vec![1, 1, 0], 2));
        assert_eq!(shown(&held, None), held, "nothing on its way: as held");
    }
}
