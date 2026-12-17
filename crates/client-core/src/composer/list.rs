//! The keyboard model every list shares (#142): ↑ and ↓ move and wrap, Home and End
//! jump, Tab and Enter pick, Esc closes, and the pointer sets the highlight. The
//! highlight follows its item across a refresh of the results, and starts over when
//! the query changes.

/// A key a list takes while it's open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    Up,
    Down,
    Home,
    End,
    Tab,
    Enter,
    Escape,
}

/// What a key did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListOutcome {
    /// The highlight moved (or stayed, at the only item).
    Moved,
    /// Pick the item at this index.
    Pick(usize),
    /// Close the list.
    Close,
    /// Not for the list: whatever the key does without it (Enter with nothing
    /// highlighted sends, as the composer would).
    Unhandled,
}

/// Where the highlight starts when the list opens or its query changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// On the first item, so Enter takes the best match.
    First,
    /// Nowhere: the person must move to one first. For a choice the app must never make
    /// for them (#163: apps sharing a command name).
    Nothing,
}

/// The highlight over a list of items named by `K` (their keys).
#[derive(Debug, Clone)]
pub struct ListNav<K> {
    keys: Vec<K>,
    highlight: Option<usize>,
    /// Whether the person moved the highlight there (keys or pointer), rather than it
    /// starting there.
    chosen: bool,
    start: Start,
}

impl<K: PartialEq> ListNav<K> {
    pub fn new(keys: Vec<K>, start: Start) -> Self {
        let mut nav = ListNav {
            keys,
            highlight: None,
            chosen: false,
            start,
        };
        nav.start_over();
        nav
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The index highlighted, if any.
    pub fn highlighted(&self) -> Option<usize> {
        self.highlight
    }

    /// Whether the person moved the highlight to where it is (↑↓, Home, End or the
    /// pointer), rather than it starting there.
    pub fn chosen(&self) -> bool {
        self.chosen
    }

    /// Handle `key`.
    pub fn key(&mut self, key: ListKey) -> ListOutcome {
        let last = self.keys.len().checked_sub(1);
        let to = match (key, last, self.highlight) {
            (ListKey::Escape, ..) => return ListOutcome::Close,
            (ListKey::Tab | ListKey::Enter, _, Some(at)) => return ListOutcome::Pick(at),
            (ListKey::Tab | ListKey::Enter, _, None) | (_, None, _) => {
                return ListOutcome::Unhandled;
            }
            (ListKey::Home, Some(_), _) | (ListKey::Down, Some(_), None) => 0,
            (ListKey::End, Some(last), _) | (ListKey::Up, Some(last), None) => last,
            (ListKey::Down, Some(last), Some(at)) => {
                if at >= last {
                    0
                } else {
                    at + 1
                }
            }
            (ListKey::Up, Some(last), Some(at)) => at.checked_sub(1).unwrap_or(last),
        };
        self.highlight = Some(to);
        self.chosen = true;
        ListOutcome::Moved
    }

    /// The pointer is over the item at `index`.
    pub fn hover(&mut self, index: usize) {
        if index < self.keys.len() {
            self.highlight = Some(index);
            self.chosen = true;
        }
    }

    /// The results changed but the query didn't: the highlight stays on its item if it's
    /// still there, else starts over.
    pub fn refresh(&mut self, keys: Vec<K>) {
        let was = self.highlight.and_then(|at| self.keys.get(at));
        let now = was.and_then(|key| keys.iter().position(|k| k == key));
        self.keys = keys;
        match now {
            Some(at) => self.highlight = Some(at),
            None => self.start_over(),
        }
    }

    /// The query changed: new results, and the highlight starts over.
    pub fn reset(&mut self, keys: Vec<K>) {
        self.keys = keys;
        self.start_over();
    }

    fn start_over(&mut self) {
        self.chosen = false;
        self.highlight = match self.start {
            Start::First if !self.keys.is_empty() => Some(0),
            Start::First | Start::Nothing => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(n: u32) -> ListNav<u32> {
        ListNav::new((0..n).collect(), Start::First)
    }

    #[test]
    fn it_starts_on_the_first_item() {
        let list = nav(3);
        assert_eq!(list.highlighted(), Some(0));
        assert!(!list.chosen(), "not moved there by the person");
        assert_eq!(nav(0).highlighted(), None);
    }

    #[test]
    fn up_and_down_move_and_wrap() {
        let mut list = nav(3);
        assert_eq!(list.key(ListKey::Down), ListOutcome::Moved);
        assert_eq!(list.highlighted(), Some(1));
        assert!(list.chosen());
        list.key(ListKey::Down);
        list.key(ListKey::Down);
        assert_eq!(list.highlighted(), Some(0), "wraps past the end");
        list.key(ListKey::Up);
        assert_eq!(list.highlighted(), Some(2), "wraps past the start");
    }

    #[test]
    fn home_and_end_jump() {
        let mut list = nav(4);
        assert_eq!(list.key(ListKey::End), ListOutcome::Moved);
        assert_eq!(list.highlighted(), Some(3));
        list.key(ListKey::Home);
        assert_eq!(list.highlighted(), Some(0));
        assert!(list.chosen());
    }

    #[test]
    fn tab_and_enter_pick_and_escape_closes() {
        let mut list = nav(3);
        list.key(ListKey::Down);
        assert_eq!(list.key(ListKey::Enter), ListOutcome::Pick(1));
        assert_eq!(list.key(ListKey::Tab), ListOutcome::Pick(1));
        assert_eq!(list.key(ListKey::Escape), ListOutcome::Close);
    }

    #[test]
    fn an_empty_list_leaves_keys_alone() {
        let mut list = nav(0);
        for key in [ListKey::Up, ListKey::Down, ListKey::Home, ListKey::End] {
            assert_eq!(list.key(key), ListOutcome::Unhandled);
        }
        assert_eq!(list.key(ListKey::Enter), ListOutcome::Unhandled);
        assert_eq!(list.key(ListKey::Escape), ListOutcome::Close);
    }

    #[test]
    fn a_list_starting_on_nothing_waits_for_a_move() {
        let mut list = ListNav::new(vec![10, 20], Start::Nothing);
        assert_eq!(list.highlighted(), None);
        assert_eq!(list.key(ListKey::Enter), ListOutcome::Unhandled, "no guess");
        assert_eq!(list.key(ListKey::Tab), ListOutcome::Unhandled);
        list.key(ListKey::Down);
        assert_eq!(list.highlighted(), Some(0), "↓ goes to the first");
        let mut list = ListNav::new(vec![10, 20], Start::Nothing);
        list.key(ListKey::Up);
        assert_eq!(list.highlighted(), Some(1), "↑ goes to the last");
        assert_eq!(list.key(ListKey::Enter), ListOutcome::Pick(1));
    }

    #[test]
    fn the_pointer_sets_the_highlight() {
        let mut list = nav(3);
        list.hover(2);
        assert_eq!(list.highlighted(), Some(2));
        assert!(list.chosen());
        list.hover(7);
        assert_eq!(list.highlighted(), Some(2), "past the end is ignored");
    }

    #[test]
    fn the_highlight_follows_its_item_across_a_refresh() {
        let mut list = ListNav::new(vec![10, 20, 30], Start::First);
        list.key(ListKey::Down);
        list.refresh(vec![5, 10, 20, 30]);
        assert_eq!(list.highlighted(), Some(2), "still on 20");
        assert!(list.chosen());
        list.refresh(vec![5, 30]);
        assert_eq!(list.highlighted(), Some(0), "20 is gone: start over");
        assert!(!list.chosen());
        list.refresh(vec![]);
        assert_eq!(list.highlighted(), None);
    }

    #[test]
    fn a_new_query_starts_over() {
        let mut list = ListNav::new(vec![10, 20, 30], Start::First);
        list.key(ListKey::End);
        list.reset(vec![10, 20, 30]);
        assert_eq!(list.highlighted(), Some(0));
        assert!(!list.chosen());
    }
}
