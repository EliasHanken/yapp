//! Who has which spot among the faces in the rail. Plain rules over ids: a face keeps its
//! spot, and somebody new has that of whoever has been quiet longest.

use yapp_client_core::left_at::Face;
use yapp_domain::ChannelId;

/// The most faces there are.
pub(super) const MOST: usize = 4;

/// Give `spots`, from the bottom up, to those in `may`, who talked last first. Whether
/// anything changed. Not to be called while a hand is on the rail.
pub(super) fn settle(spots: &mut Vec<Face>, may: &[ChannelId]) -> bool {
    let before = spots.clone();
    spots.truncate(MOST);
    let next = |spots: &[Face]| {
        let has_one = |c: &ChannelId| spots.iter().any(|face| face.channel == *c);
        may.iter().copied().find(|c| !has_one(c))
    };
    // Who's gone leaves the spot to the next in line, so that the others keep theirs.
    let mut at = 0;
    while at < spots.len() {
        if may.contains(&spots[at].channel) {
            at += 1;
            continue;
        }
        match next(spots) {
            Some(new) => spots[at] = Face::of(new),
            None => drop(spots.remove(at)),
        }
    }
    while spots.len() < MOST
        && let Some(new) = next(spots)
    {
        spots.push(Face::of(new));
    }
    let quiet = |c: ChannelId| may.iter().position(|one| *one == c);
    while let Some(new) = next(spots) {
        let others = spots.iter_mut().filter(|face| !face.kept);
        let quietest = others.max_by_key(|face| quiet(face.channel));
        match quietest {
            Some(face) if quiet(face.channel) > quiet(new) => *face = Face::of(new),
            _ => break,
        }
    }
    *spots != before
}

/// Which of `spots` show where only `room` fit. The first to go are those with nothing
/// `new`, the quietest first and the kept ones last; then those who wrote, likewise.
pub(super) fn fit(
    spots: &[Face],
    may: &[ChannelId],
    room: usize,
    new: impl Fn(ChannelId) -> bool,
) -> Vec<ChannelId> {
    let mut stay: Vec<&Face> = spots.iter().collect();
    stay.sort_by_key(|face| {
        let quiet = may.iter().position(|one| *one == face.channel);
        (!new(face.channel), !face.kept, quiet)
    });
    stay.truncate(room);
    let shown = spots.iter().filter(|face| stay.contains(face));
    shown.map(|face| face.channel).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people<const N: usize>() -> [ChannelId; N] {
        std::array::from_fn(|_| ChannelId::new())
    }

    fn who(spots: &[Face]) -> Vec<ChannelId> {
        spots.iter().map(|face| face.channel).collect()
    }

    fn settled(may: &[ChannelId]) -> Vec<Face> {
        let mut spots = Vec::new();
        settle(&mut spots, may);
        spots
    }

    #[test]
    fn at_first_the_four_who_talked_last_have_them_from_the_bottom_up() {
        let all: [_; 6] = people();
        assert_eq!(who(&settled(&all)), all[..4]);
        assert_eq!(who(&settled(&all[..2])), all[..2]);
        assert_eq!(settled(&[]), []);
    }

    #[test]
    fn a_face_keeps_its_spot_whoever_of_them_writes() {
        let [a, b, c, d] = people();
        let mut spots = settled(&[a, b, c, d]);
        assert!(!settle(&mut spots, &[d, b, a, c]));
        assert_eq!(who(&spots), [a, b, c, d]);
    }

    #[test]
    fn while_there_is_room_a_new_one_comes_on_top() {
        let [a, b, c] = people();
        let mut spots = settled(&[a, b]);
        assert!(settle(&mut spots, &[c, a, b]));
        assert_eq!(who(&spots), [a, b, c]);
    }

    #[test]
    fn somebody_new_has_the_spot_of_the_quietest() {
        let [a, b, c, d, e, f] = people();
        let mut spots = settled(&[a, b, c, d]);
        // b wrote last of the four, and c has been quiet longest.
        assert!(settle(&mut spots, &[e, b, a, d, c]));
        assert_eq!(who(&spots), [a, b, e, d]);
        // Two came meanwhile: a and d were the quietest then.
        let [g, h] = people();
        assert!(settle(&mut spots, &[g, h, e, b, a, d, c, f]));
        assert_eq!(who(&spots), [h, b, e, g]);
    }

    #[test]
    fn one_who_has_been_quiet_longer_than_all_of_them_gets_none() {
        let [a, b, c, d, e] = people();
        let mut spots = settled(&[a, b, c, d]);
        assert!(!settle(&mut spots, &[a, b, c, d, e]));
    }

    #[test]
    fn a_kept_one_stays_however_quiet() {
        let [a, b, c, d, e] = people();
        let mut spots = settled(&[a, b, c, d]);
        spots[3].kept = true;
        assert!(settle(&mut spots, &[e, a, b, c, d]));
        assert_eq!(who(&spots), [a, b, e, d]);
        assert!(spots[3].kept && !spots[2].kept);
        spots.iter_mut().for_each(|face| face.kept = true);
        assert!(!settle(&mut spots, &[c, e, a, b, d]), "all four are kept");
    }

    #[test]
    fn whose_conversation_is_gone_leaves_the_spot_to_the_next() {
        let [a, b, c, d, e] = people();
        let mut spots = settled(&[a, b, c, d]);
        spots[1].kept = true;
        assert!(settle(&mut spots, &[a, c, d, e]));
        assert_eq!(who(&spots), [a, e, c, d]);
        assert!(!spots[1].kept, "that was b's");
        assert!(settle(&mut spots, &[a, c, d]));
        assert_eq!(who(&spots), [a, c, d], "nobody is next");
    }

    #[test]
    fn with_less_room_those_who_wrote_go_last() {
        let [a, b, c, d] = people();
        let may = [a, b, c, d];
        let mut spots = settled(&may);
        let fits = |spots: &[Face], room| fit(spots, &may, room, |one| one == d);
        assert_eq!(fits(&spots, 4), may);
        assert_eq!(fits(&spots, 3), [a, b, d], "c is the quietest without news");
        assert_eq!(fits(&spots, 1), [d]);
        assert_eq!(fits(&spots, 0), []);
        spots[2].kept = true;
        assert_eq!(fits(&spots, 3), [a, c, d]);
    }
}
