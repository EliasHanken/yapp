//! What a menu does with keys, apart from drawing it: which entry is highlighted.
//! Down and Up move through the entries that can be chosen (skipping separators,
//! notes and disabled items) and wrap round at the ends, as menus do; Home and End
//! jump to the first and last; Enter chooses the highlighted one.

/// The highlight. `choosable` says, for each entry in order, whether it can be chosen;
/// the menu passes it each time, since its entries are rebuilt with every draw.
#[derive(Debug, Default)]
pub struct MenuModel {
    highlighted: Option<usize>,
}

impl MenuModel {
    /// The entry the keys (or the pointer) are on.
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    /// Down (`1`) or Up (`-1`): the next entry that can be chosen, wrapping round. With
    /// nothing highlighted yet, Down starts at the first and Up at the last.
    pub fn step(&mut self, by: isize, choosable: &[bool]) {
        let n = choosable.len() as isize;
        if n == 0 {
            return;
        }
        let by = by.signum();
        let start = match self.highlighted {
            Some(i) => i as isize,
            // One step from just outside either end lands on it.
            None if by > 0 => -1,
            None => n,
        };
        self.highlighted = (1..=n)
            .map(|k| (start + by * k).rem_euclid(n) as usize)
            .find(|&i| choosable[i]);
    }

    /// Home: the first entry that can be chosen.
    pub fn first(&mut self, choosable: &[bool]) {
        self.highlighted = choosable.iter().position(|&c| c);
    }

    /// The first entry that can be chosen from entry `from` on; the first of all if
    /// there's none.
    pub fn first_from(&mut self, from: usize, choosable: &[bool]) {
        let later = (from..choosable.len()).find(|&i| choosable[i]);
        match later {
            Some(i) => self.highlighted = Some(i),
            None => self.first(choosable),
        }
    }

    /// Light entry `index`, or none.
    pub fn light(&mut self, index: Option<usize>) {
        self.highlighted = index;
    }

    /// End: the last entry that can be chosen.
    pub fn last(&mut self, choosable: &[bool]) {
        self.highlighted = choosable.iter().rposition(|&c| c);
    }

    /// The pointer is over entry `index`.
    pub fn hover(&mut self, index: usize, choosable: &[bool]) {
        if choosable.get(index).copied().unwrap_or(false) {
            self.highlighted = Some(index);
        }
    }

    /// Enter: the highlighted entry, if it can (still) be chosen.
    pub fn choose(&self, choosable: &[bool]) -> Option<usize> {
        self.highlighted
            .filter(|&i| choosable.get(i).copied().unwrap_or(false))
    }

    /// The menu closed: it opens with nothing highlighted next time.
    pub fn reset(&mut self) {
        self.highlighted = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Item, separator, item, disabled item, item.
    const MENU: [bool; 5] = [true, false, true, false, true];

    #[test]
    fn down_starts_at_the_first_and_skips_what_cannot_be_chosen() {
        let mut m = MenuModel::default();
        m.step(1, &MENU);
        assert_eq!(m.highlighted(), Some(0));
        m.step(1, &MENU);
        assert_eq!(m.highlighted(), Some(2));
        m.step(1, &MENU);
        assert_eq!(m.highlighted(), Some(4));
    }

    #[test]
    fn up_starts_at_the_last_and_both_ways_wrap_round() {
        let mut m = MenuModel::default();
        m.step(-1, &MENU);
        assert_eq!(m.highlighted(), Some(4));
        m.step(1, &MENU);
        assert_eq!(
            m.highlighted(),
            Some(0),
            "down from the last wraps to the first"
        );
        m.step(-1, &MENU);
        assert_eq!(
            m.highlighted(),
            Some(4),
            "up from the first wraps to the last"
        );
    }

    #[test]
    fn home_and_end_jump_to_the_ends() {
        let mut m = MenuModel::default();
        m.last(&[false, true, true, false]);
        assert_eq!(m.highlighted(), Some(2));
        m.first(&[false, true, true, false]);
        assert_eq!(m.highlighted(), Some(1));
    }

    #[test]
    fn the_first_from_an_entry_on_is_the_first_of_all_when_none_follows() {
        let mut m = MenuModel::default();
        m.first_from(2, &MENU);
        assert_eq!(m.highlighted(), Some(2));
        m.first_from(2, &[true, false, false]);
        assert_eq!(m.highlighted(), Some(0));
    }

    #[test]
    fn enter_chooses_the_highlighted_entry_only_while_it_can_be_chosen() {
        let mut m = MenuModel::default();
        assert_eq!(m.choose(&MENU), None, "nothing highlighted");
        m.hover(2, &MENU);
        assert_eq!(m.choose(&MENU), Some(2));
        // The same entry became disabled (the connection dropped).
        assert_eq!(m.choose(&[true, false, false, false, true]), None);
    }

    #[test]
    fn the_pointer_does_not_highlight_a_separator_or_a_disabled_item() {
        let mut m = MenuModel::default();
        m.hover(1, &MENU);
        assert_eq!(m.highlighted(), None);
        m.hover(4, &MENU);
        m.hover(3, &MENU);
        assert_eq!(m.highlighted(), Some(4));
        m.hover(9, &MENU);
        assert_eq!(m.highlighted(), Some(4));
    }

    #[test]
    fn a_menu_with_nothing_to_choose_highlights_nothing() {
        let mut m = MenuModel::default();
        m.step(1, &[false, false]);
        assert_eq!(m.highlighted(), None);
        m.step(1, &[]);
        assert_eq!(m.highlighted(), None);
    }

    #[test]
    fn closing_forgets_the_highlight() {
        let mut m = MenuModel::default();
        m.step(1, &MENU);
        m.reset();
        assert_eq!(m.highlighted(), None);
    }
}
