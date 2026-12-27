//! What a dropdown does with keys and the pointer, apart from drawing it: whether its
//! list is open, which option is highlighted, and what a key or a click picks. Follows
//! the WAI-ARIA "select-only combobox": focus stays on the button, the arrows move the
//! highlight, Enter or Space picks, Escape closes without picking, and typing jumps to
//! the option that starts with what was typed (a channel's `#` needn't be).

use std::time::{Duration, Instant};

use gpui::{Pixels, Point, SharedString};

use crate::icons::Icon;
use crate::popover::PopoverToggle;

/// Letters typed within this of each other make one search ("mac" for "MacBook").
const TYPE_AHEAD: Duration = Duration::from_secs(1);

/// One option of a dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropdownOption {
    pub label: SharedString,
    /// Drawn before the label.
    pub sign: Option<Icon>,
    /// A second line under the label, such as why it can't be picked now.
    pub detail: Option<SharedString>,
    /// An option that can't be picked is shown, but skipped by the keys.
    pub enabled: bool,
}

impl DropdownOption {
    pub fn new(label: impl Into<SharedString>) -> Self {
        DropdownOption {
            label: label.into(),
            sign: None,
            detail: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Default)]
pub struct DropdownModel {
    options: Vec<DropdownOption>,
    selected: Option<usize>,
    toggle: PopoverToggle,
    highlighted: Option<usize>,
    typed: String,
    typed_at: Option<Instant>,
}

impl DropdownModel {
    pub fn options(&self) -> &[DropdownOption] {
        &self.options
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_option(&self) -> Option<&DropdownOption> {
        self.selected.and_then(|i| self.options.get(i))
    }

    pub fn is_open(&self) -> bool {
        self.toggle.is_open()
    }

    /// The option the keys are on, while open.
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted.filter(|_| self.is_open())
    }

    /// New options (the devices changed); the highlight stays on one that's there.
    pub fn set_options(&mut self, options: Vec<DropdownOption>, selected: Option<usize>) {
        self.selected = selected.filter(|i| *i < options.len());
        self.options = options;
        self.highlighted = self
            .highlighted
            .map(|i| i.min(self.options.len().saturating_sub(1)))
            .filter(|i| self.can_pick(*i));
    }

    /// The button was clicked; `pressed_at` is where (`None` from the keyboard).
    pub fn clicked(&mut self, pressed_at: Option<Point<Pixels>>) {
        let was_open = self.is_open();
        self.toggle.clicked(pressed_at);
        if self.is_open() && !was_open {
            self.highlight_pick();
        }
    }

    /// A press outside the list, going down at `at`.
    pub fn pressed_outside(&mut self, at: Option<Point<Pixels>>) {
        self.toggle.pressed_outside(at);
    }

    /// Up (`-1`) or Down (`1`): opens a closed list on the current pick, or moves the
    /// highlight to the next option that can be picked, stopping at the ends.
    pub fn step(&mut self, by: isize) {
        if self.open() {
            return;
        }
        let Some(from) = self.highlighted else {
            return self.first();
        };
        let mut i = from as isize;
        loop {
            i += by.signum();
            if i < 0 || i as usize >= self.options.len() {
                return;
            }
            if self.can_pick(i as usize) {
                self.highlighted = Some(i as usize);
                return;
            }
        }
    }

    /// Home: opens the list on the first option that can be picked.
    pub fn first(&mut self) {
        self.open();
        self.highlighted = (0..self.options.len()).find(|i| self.can_pick(*i));
    }

    /// End: opens the list on the last option that can be picked.
    pub fn last(&mut self) {
        self.open();
        self.highlighted = (0..self.options.len()).rev().find(|i| self.can_pick(*i));
    }

    /// Enter or Space: picks the highlighted option and closes, or opens a closed list.
    /// Returns the option picked, if it's a change.
    pub fn confirm(&mut self) -> Option<usize> {
        if self.open() {
            return None;
        }
        match self.highlighted {
            Some(i) => self.pick(i),
            None => {
                self.close();
                None
            }
        }
    }

    /// The pointer is over option `index`.
    pub fn hover(&mut self, index: usize) {
        if self.can_pick(index) {
            self.highlighted = Some(index);
        }
    }

    /// Option `index` was clicked. Returns it if it's a change.
    pub fn pick(&mut self, index: usize) -> Option<usize> {
        if !self.can_pick(index) {
            return None;
        }
        self.close();
        let changed = self.selected != Some(index);
        self.selected = Some(index);
        changed.then_some(index)
    }

    /// Escape: closes the list. Returns whether it was open (if not, Escape is for
    /// someone else, such as the dialog around it).
    pub fn escape(&mut self) -> bool {
        let was_open = self.is_open();
        self.close();
        was_open
    }

    /// A letter typed `now`: opens the list on the next option starting with what was
    /// typed in the last moment. Typing the same letter again goes through the options
    /// starting with it.
    pub fn type_char(&mut self, ch: char, now: Instant) {
        self.open();
        let fresh = self
            .typed_at
            .is_none_or(|at| now.saturating_duration_since(at) > TYPE_AHEAD);
        if fresh {
            self.typed.clear();
        }
        self.typed_at = Some(now);
        self.typed.extend(ch.to_lowercase());
        // One letter (or the same one again): look from the next option, so repeating it
        // goes round. A longer search may still match where it is.
        let mut letters = self.typed.chars();
        let first = letters.next();
        let repeated = letters.all(|c| Some(c) == first);
        let search = if repeated {
            first.map(String::from).unwrap_or_default()
        } else {
            self.typed.clone()
        };
        let n = self.options.len();
        let start = self
            .highlighted
            .map_or(0, |i| if repeated { i + 1 } else { i });
        let found = (0..n).map(|k| (start + k) % n).find(|&i| {
            let label = self.options[i].label.to_lowercase();
            self.can_pick(i) && label.trim_start_matches('#').starts_with(&search)
        });
        if found.is_some() {
            self.highlighted = found;
        }
    }

    /// Opens a closed list on the current pick. Returns whether it was closed.
    fn open(&mut self) -> bool {
        if self.is_open() {
            return false;
        }
        self.toggle.clicked(None);
        self.highlight_pick();
        true
    }

    fn close(&mut self) {
        self.toggle.close();
        self.highlighted = None;
    }

    /// Highlights the current pick, or the first option that can be picked.
    fn highlight_pick(&mut self) {
        self.highlighted = match self.selected.filter(|i| self.can_pick(*i)) {
            Some(i) => Some(i),
            None => (0..self.options.len()).find(|i| self.can_pick(*i)),
        };
    }

    fn can_pick(&self, index: usize) -> bool {
        self.options.get(index).is_some_and(|o| o.enabled)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    fn model(labels: &[&str], selected: Option<usize>) -> DropdownModel {
        let mut m = DropdownModel::default();
        m.set_options(
            labels.iter().map(|l| DropdownOption::new(*l)).collect(),
            selected,
        );
        m
    }

    fn disabled(label: &str) -> DropdownOption {
        DropdownOption {
            enabled: false,
            ..DropdownOption::new(label.to_owned())
        }
    }

    const MICS: [&str; 4] = [
        "System default (MacBook Pro Microphone)",
        "iPhone Microphone",
        "MacBook Pro Microphone",
        "Teams Audio",
    ];

    #[test]
    fn it_starts_closed_on_the_current_pick() {
        let m = model(&MICS, Some(2));
        assert!(!m.is_open());
        assert_eq!(m.selected(), Some(2));
        assert_eq!(m.highlighted(), None, "nothing highlighted while closed");
        assert_eq!(
            m.selected_option().map(|o| o.label.as_ref()),
            Some("MacBook Pro Microphone")
        );
    }

    #[test]
    fn the_arrows_open_it_on_the_current_pick_then_move() {
        let mut m = model(&MICS, Some(1));
        m.step(1);
        assert!(m.is_open());
        assert_eq!(m.highlighted(), Some(1), "opening doesn't move yet");
        m.step(1);
        assert_eq!(m.highlighted(), Some(2));
        m.step(-1);
        m.step(-1);
        assert_eq!(m.highlighted(), Some(0));
    }

    #[test]
    fn the_arrows_stop_at_the_ends() {
        let mut m = model(&MICS, Some(0));
        m.step(-1);
        m.step(-1);
        assert_eq!(m.highlighted(), Some(0));
        m.last();
        m.step(1);
        assert_eq!(m.highlighted(), Some(3));
    }

    #[test]
    fn home_and_end_open_it_at_either_end() {
        let mut m = model(&MICS, Some(1));
        m.last();
        assert!(m.is_open());
        assert_eq!(m.highlighted(), Some(3));
        m.first();
        assert_eq!(m.highlighted(), Some(0));
    }

    #[test]
    fn options_that_cant_be_picked_are_skipped() {
        let mut m = DropdownModel::default();
        m.set_options(
            vec![
                DropdownOption::new("System default"),
                disabled("USB Headset"),
                DropdownOption::new("MacBook Pro Microphone"),
            ],
            Some(0),
        );
        m.step(1);
        m.step(1);
        assert_eq!(m.highlighted(), Some(2), "over the one that's gone");
        m.hover(1);
        assert_eq!(m.highlighted(), Some(2), "hovering it doesn't highlight it");
        assert_eq!(m.pick(1), None, "nor can it be clicked");
        assert!(m.is_open());
    }

    #[test]
    fn enter_picks_the_highlighted_option_and_closes() {
        let mut m = model(&MICS, Some(0));
        assert_eq!(m.confirm(), None, "Enter on a closed list opens it");
        assert!(m.is_open());
        m.step(1);
        assert_eq!(m.confirm(), Some(1));
        assert!(!m.is_open());
        assert_eq!(m.selected(), Some(1));
    }

    #[test]
    fn picking_the_current_option_closes_without_a_change() {
        let mut m = model(&MICS, Some(2));
        m.step(1);
        assert_eq!(m.confirm(), None);
        assert!(!m.is_open());
        m.clicked(None);
        assert_eq!(m.pick(2), None);
        assert!(!m.is_open());
    }

    #[test]
    fn escape_closes_without_picking_and_only_when_open() {
        let mut m = model(&MICS, Some(0));
        assert!(!m.escape(), "closed: Escape is for the dialog");
        m.step(1);
        m.step(1);
        assert!(m.escape());
        assert!(!m.is_open());
        assert_eq!(m.selected(), Some(0), "nothing picked");
    }

    #[test]
    fn a_click_picks_and_closes() {
        let mut m = model(&MICS, Some(0));
        m.clicked(Some(point(px(5.), px(5.))));
        assert!(m.is_open());
        m.hover(3);
        assert_eq!(m.highlighted(), Some(3), "the pointer highlights too");
        assert_eq!(m.pick(3), Some(3));
        assert!(!m.is_open());
        assert_eq!(m.selected(), Some(3));
    }

    #[test]
    fn a_press_outside_closes_it_and_the_buttons_own_press_doesnt_reopen_it() {
        let mut m = model(&MICS, Some(0));
        let at = point(px(5.), px(5.));
        m.clicked(Some(at));
        m.pressed_outside(Some(at));
        m.clicked(Some(at));
        assert!(!m.is_open());
    }

    #[test]
    fn typing_jumps_to_the_option_starting_with_it() {
        let t0 = Instant::now();
        let mut m = model(&MICS, Some(0));
        m.type_char('t', t0);
        assert!(m.is_open());
        assert_eq!(m.highlighted(), Some(3));
        m.type_char('M', t0 + Duration::from_secs(5));
        assert_eq!(m.highlighted(), Some(2), "any case");
    }

    #[test]
    fn letters_typed_quickly_make_one_search_and_a_repeated_letter_cycles() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut m = DropdownModel::default();
        m.set_options(
            ["Studio Display", "System default", "Speakers"]
                .map(DropdownOption::new)
                .to_vec(),
            Some(1),
        );
        m.type_char('s', ms(0));
        assert_eq!(m.highlighted(), Some(2), "the next one after the current");
        m.type_char('s', ms(100));
        assert_eq!(m.highlighted(), Some(0), "again: round to the first");
        m.type_char('y', ms(5_000));
        assert_eq!(m.highlighted(), Some(0), "nothing starts with y: stays");
        m.type_char('s', ms(10_000));
        m.type_char('y', ms(10_100));
        assert_eq!(m.highlighted(), Some(1), "\"sy\" is the system default");
    }

    #[test]
    fn a_channel_is_found_by_its_name_without_the_hash() {
        let mut m = model(&["#general", "#random"], Some(0));
        m.type_char('r', Instant::now());
        assert_eq!(m.highlighted(), Some(1));
    }

    #[test]
    fn new_options_keep_the_highlight_on_one_thats_there() {
        let mut m = model(&MICS, Some(0));
        m.last();
        m.set_options(
            ["System default", "MacBook Pro Microphone"]
                .map(DropdownOption::new)
                .to_vec(),
            Some(0),
        );
        assert!(m.is_open());
        assert_eq!(m.highlighted(), Some(1));
        m.set_options(Vec::new(), None);
        assert_eq!(m.highlighted(), None);
        assert_eq!(m.confirm(), None, "nothing to pick");
    }
}
