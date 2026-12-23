//! The message requests by keyboard: ↑ ↓ go through them, Enter or → opens one. ←, Escape
//! and the back key leave it again, as the shell does, with the keys on the one you came
//! from.

use gpui::{App, Context, FocusHandle, KeyBinding, Window, actions};
use yapp_domain::ChannelId;

use super::page::RequestsPage;

actions!(requests, [Previous, Next, Open, Leave]);

pub(super) const KEY_CONTEXT: &str = "Requests";

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", Previous, context),
        KeyBinding::new("down", Next, context),
        KeyBinding::new("right", Open, context),
        KeyBinding::new("left", Leave, context),
    ]);
}

/// Where the keys go once the page is drawn anew: what had them went with the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keys {
    Page,
    Row(ChannelId),
    /// The row that took this place, once its own is answered, if they were on the page:
    /// you may be typing somewhere else.
    After(usize),
}

impl RequestsPage {
    /// Where the request `id` was last in the list.
    pub(super) fn place_of(&self, id: ChannelId) -> usize {
        let place = self.rows.iter().position(|(listed, _)| *listed == id);
        place.unwrap_or_default()
    }

    pub(super) fn row(&self, id: ChannelId) -> Option<&FocusHandle> {
        (self.rows.iter().find(|(listed, _)| *listed == id)).map(|(_, row)| row)
    }

    /// Each row in the list is one the keys can go to. The keys on one that goes are left
    /// to the next.
    pub(super) fn keep_rows(&mut self, window: &Window, cx: &App) {
        let gone = |id: ChannelId| self.requests.iter().all(|r| r.id != id);
        let left = self
            .with_keys(window, cx)
            .filter(|at| gone(self.rows[*at].0));
        self.keys_to = self.keys_to.or(left.map(Keys::After));
        let rows = self.requests.iter().map(|r| {
            let row = self.row(r.id).cloned();
            (
                r.id,
                row.unwrap_or_else(|| cx.focus_handle().tab_stop(true)),
            )
        });
        self.rows = rows.collect();
    }

    /// The next request, or the one before, from the one with the keys (or an answer in
    /// it); the first if none has them.
    pub(super) fn step(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let to = match (self.with_keys(window, cx), on) {
            (None, _) => 0,
            (Some(at), true) => (at + 1).min(self.rows.len() - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        if let Some((_, row)) = self.rows.get(to) {
            window.focus(row, cx);
        }
    }

    pub(super) fn open_row_with_keys(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(at) = self.with_keys(window, cx) {
            self.open(self.rows[at].0, true, cx);
        }
    }

    /// Which row has the keys.
    fn with_keys(&self, window: &Window, cx: &App) -> Option<usize> {
        let mut rows = self.rows.iter();
        rows.position(|(_, row)| row.contains_focused(window, cx))
    }

    /// Give the keys to what should have them by now, if anything.
    pub(super) fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = match self.keys_to.take() {
            None => return,
            Some(Keys::After(_)) if !self.focus.contains_focused(window, cx) => return,
            Some(Keys::Page) => None,
            Some(Keys::Row(id)) => self.row(id),
            Some(Keys::After(at)) => {
                let at = at.min(self.rows.len().saturating_sub(1));
                self.rows.get(at).map(|(_, row)| row)
            }
        };
        window.focus(row.unwrap_or(&self.focus), cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Entity, Focusable as _, Modifiers, MouseButton, NavigationDirection, TestAppContext,
    };

    use super::*;
    use crate::a11y_tree;
    use crate::back_key;
    use crate::composer::ComposeTarget;
    use crate::dm_requests::RequestsEvent;
    use crate::dm_requests::tests::{person, request};
    use crate::shell_fixture::{self, Opened, workspace};

    /// The requests page in the shell, with one from each of Mira, Tom and Ida.
    fn requests(cx: &mut TestAppContext) -> Opened<'_> {
        cx.update(bind_keys);
        let home = workspace("Home", yapp_domain::Role::Member, &["general"]);
        let mut o = shell_fixture::open(cx, vec![home], vec![]);
        o.shell(|s, window, cx| s.open_requests(window, cx));
        fill(&mut o);
        o
    }

    fn fill(o: &mut Opened<'_>) {
        let mut me = person("Me");
        me.id = o.shell(|s, _, _| s.client.user_id());
        let from = ["Mira", "Tom", "Ida"].map(|name| request(&me, &[&person(name)], "hi"));
        on_page(o, |p, _| p.requests = from.into());
    }

    /// Do `f` to the page, then draw it.
    fn on_page<R>(o: &mut Opened<'_>, f: impl FnOnce(&mut RequestsPage, &mut Window) -> R) -> R {
        o.shell(|s, window, cx| {
            let page: &Entity<RequestsPage> = &s.requests.as_ref().expect("open").page;
            page.update(cx, |p, cx| {
                cx.notify();
                f(p, window)
            })
        })
    }

    fn reading(o: &mut Opened<'_>) -> bool {
        o.shell(|s, _, cx| s.reading_request(cx))
    }

    /// What has the keys, as a screen reader names it.
    fn has_keys(o: &mut Opened<'_>) -> String {
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone()).unwrap_or_default()
    }

    #[gpui::test]
    fn the_keys_go_through_the_list_into_one_and_back_to_it(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        o.cx.simulate_keystrokes("down");
        assert!(has_keys(&mut o).starts_with("Request from Mira"));
        // From an answer in it, too, and no further than the last.
        o.cx.simulate_keystrokes("tab");
        assert_eq!(has_keys(&mut o), "Accept");
        o.cx.simulate_keystrokes("down");
        assert!(has_keys(&mut o).starts_with("Request from Tom"));
        o.cx.simulate_keystrokes("down down up");
        assert!(has_keys(&mut o).starts_with("Request from Tom"));

        // As on a Norwegian Mac, which this may not be.
        (o.cx).update(|_, cx| back_key::bind_to("cmd-ø", "Shell", cx));
        let here = o.cx.update(|_, cx| back_key::here(cx));
        for back in ["left", "escape", "cmd-[", "cmd-ø", &here] {
            o.cx.simulate_keystrokes("right");
            assert!(reading(&mut o), "{back}");
            o.cx.simulate_keystrokes("tab");
            assert_eq!(has_keys(&mut o), "Back to Requests", "the first there");
            o.cx.simulate_keystrokes(back);
            assert!(!reading(&mut o), "{back}");
            assert!(has_keys(&mut o).starts_with("Request from Tom"), "{back}");
        }
        assert!(o.shell(|s, _, _| s.requests_open()), "their list stays");
    }

    #[gpui::test]
    fn a_press_on_the_way_back_or_the_mouses_back_button_goes_back(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        o.cx.simulate_keystrokes("down right");
        let back = o.cx.debug_bounds("requests-back").expect("the way back");
        o.cx.simulate_click(back.center(), Modifiers::none());
        assert!(!reading(&mut o));
        assert!(has_keys(&mut o).starts_with("Request from Mira"));

        o.cx.simulate_keystrokes("right");
        let button = MouseButton::Navigate(NavigationDirection::Back);
        (o.cx).simulate_mouse_down(back.center(), button, Modifiers::none());
        assert!(!reading(&mut o));

        // One opened by a press has the keys, wherever they were.
        o.tab_to("Channel general");
        let row = o.cx.debug_bounds("request-1").expect("the second");
        o.cx.simulate_click(row.center(), Modifiers::none());
        assert!(reading(&mut o));
        assert!(on_page(&mut o, |p, window| p.focus.is_focused(window)));
    }

    #[gpui::test]
    fn the_next_one_has_the_keys_when_one_goes(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        // Answered in the list.
        o.cx.simulate_keystrokes("down down tab");
        on_page(&mut o, |p, _| p.requests.remove(1));
        assert!(has_keys(&mut o).starts_with("Request from Ida"));
        // The last: the one before it.
        on_page(&mut o, |p, _| p.requests.remove(1));
        assert!(has_keys(&mut o).starts_with("Request from Mira"));
        // And none are left: the page, so Tab goes on from there.
        on_page(&mut o, |p, _| p.requests.clear());
        let on_it = on_page(&mut o, |p, window| p.focus.is_focused(window));
        assert!(on_it);
    }

    /// Answered on another device while you write somewhere else.
    #[gpui::test]
    fn the_keys_stay_where_you_have_them_when_one_goes(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        o.cx.simulate_keystrokes("down right");
        // In the sidebar.
        o.tab_to("Channel general");
        o.shell(|s, _, cx| s.requests_changed(cx));
        assert!(!reading(&mut o));
        assert_eq!(has_keys(&mut o), "Channel general");
    }

    #[gpui::test]
    fn after_accepting_you_can_write_to_them_at_once(cx: &mut TestAppContext) {
        for elsewhere in [false, true] {
            let mut o = requests(cx);
            o.cx.simulate_keystrokes("down");
            if elsewhere {
                o.tab_to("Channel general");
            }
            o.shell(|s, _, cx| {
                let channel = s.workspaces[0].channels[0].id;
                let page = s.requests.as_ref().expect("open").page.clone();
                page.update(cx, |_, cx| cx.emit(RequestsEvent::Accepted(channel)));
            });
            let writing = o.shell(|s, window, cx| {
                assert!(!s.requests_open());
                let composer = s.composer(ComposeTarget::Channel).expect("a message box");
                composer.input.focus_handle(cx).is_focused(window)
            });
            assert_eq!(writing, !elsewhere);
        }
    }

    #[gpui::test]
    fn one_opened_from_activity_goes_back_there(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        let client = o.shell(|s, _, _| s.client.clone());
        o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
            .expect("an empty list kept");
        for back in ["cmd-[", "escape", "the header"] {
            o.shell(|s, window, cx| {
                s.open_activity(window, cx);
                s.keeping_activity(cx, |s, cx| s.open_requests(window, cx));
            });
            fill(&mut o);
            o.shell(|s, _, cx| {
                let page = &s.requests.as_ref().expect("open").page;
                let first = page.read(cx).requests[0].id;
                s.read_request(first, cx);
            });
            assert!(reading(&mut o), "{back}");
            match back {
                // Their list is a press away all the same.
                "the header" => {
                    let at = o.cx.debug_bounds("requests-back").expect("the way back");
                    o.cx.simulate_click(at.center(), Modifiers::none());
                    assert!(o.shell(|s, _, _| s.requests_open()));
                    assert!(!reading(&mut o));
                    o.cx.simulate_keystrokes("cmd-[");
                }
                key => o.cx.simulate_keystrokes(key),
            }
            assert!(o.shell(|s, _, _| s.activity_open()), "{back}");
        }
    }
}
