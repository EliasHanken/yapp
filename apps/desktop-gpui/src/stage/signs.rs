//! The small signs after the name on a tile: which there are, always in one order, and
//! which of them stay where there's less room.

use super::tile_size::{Detail, TileSize};
use crate::call_delay::ConnectionSign;
use crate::icons::Icon;

/// One sign, in the order they stand in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sign {
    /// Being called.
    ComingIn,
    /// Turned the call down.
    Declined,
    /// The call rang out.
    NoAnswer,
    /// Muted or deafened.
    Cut(Icon),
    /// Not as loud as usual for you.
    Volume,
    /// Talking aside, to you or others.
    Aside,
    /// Speaking to a bot, and not to the call.
    Asking,
    /// Showing a screen or a terminal.
    Sharing(Icon),
    /// Sharing the sound of a program.
    Sound,
    /// The connection, while it isn't good.
    Connection(ConnectionSign),
}

impl Sign {
    /// How long it stays as a tile gets narrower: the lowest goes last.
    fn goes(self) -> u8 {
        match self {
            // Who talks aside is never kept from anyone.
            Sign::ComingIn | Sign::Declined | Sign::NoAnswer | Sign::Aside | Sign::Asking => 0,
            Sign::Cut(_) => 1,
            Sign::Connection(ConnectionSign::Weak) => 3,
            Sign::Connection(_) => 2,
            Sign::Volume => 4,
            Sign::Sharing(_) => 5,
            Sign::Sound => 6,
        }
    }
}

/// How many signs a tile has room for.
fn room(size: TileSize) -> usize {
    match size.detail() {
        Detail::Sign => 1,
        _ if size.width < 130.0 => 1,
        _ if size.width < 200.0 => 2,
        _ => usize::MAX,
    }
}

/// Those of `signs` (in their order) a tile of `size` shows.
pub(crate) fn fitting(signs: Vec<Sign>, size: TileSize) -> Vec<Sign> {
    let mut by_weight = signs.clone();
    by_weight.sort_by_key(|sign| sign.goes());
    by_weight.truncate(room(size));
    let stays = |sign: &Sign| by_weight.contains(sign);
    signs.into_iter().filter(stays).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUTED: Sign = Sign::Cut(Icon::Muted);
    const SHARING: Sign = Sign::Sharing(Icon::Share);
    const WEAK: Sign = Sign::Connection(ConnectionSign::Weak);
    const POOR: Sign = Sign::Connection(ConnectionSign::Poor);

    fn on(width: f32, signs: &[Sign]) -> Vec<Sign> {
        let height = width * 9.0 / 16.0;
        fitting(signs.to_vec(), TileSize { width, height })
    }

    #[test]
    fn a_wide_tile_has_all_and_a_narrow_one_what_matters_most() {
        let all = [MUTED, Sign::Volume, SHARING, POOR];
        assert_eq!(on(210.0, &all), all);
        assert_eq!(on(150.0, &all), [MUTED, POOR], "in their order still");
        assert_eq!(on(120.0, &all), [MUTED]);
        assert_eq!(on(70.0, &all), [MUTED], "no name, one sign");
        assert_eq!(on(70.0, &[SHARING, WEAK]), [WEAK]);
        assert_eq!(on(70.0, &[Sign::Sound]), [Sign::Sound]);
        assert_eq!(on(150.0, &[MUTED, SHARING, Sign::Sound]), [MUTED, SHARING]);
        let aside = [MUTED, Sign::Aside, POOR];
        assert_eq!(on(210.0, &aside), aside);
        assert_eq!(on(150.0, &aside), [MUTED, Sign::Aside]);
        assert_eq!(on(70.0, &aside), [Sign::Aside], "it outlasts all others");
        assert_eq!(on(70.0, &[Sign::ComingIn]), [Sign::ComingIn]);
        assert_eq!(on(70.0, &[]), []);
    }
}
