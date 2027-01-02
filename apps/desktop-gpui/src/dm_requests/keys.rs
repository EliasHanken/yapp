//! The message requests by keyboard: ↑ ↓ go through them, Enter or → opens one. ←, Escape
//! and the back key leave it again, as the shell does, with the keys on the one you came
//! from.

use gpui::{App, Context, FocusHandle, Window, actions};
use yapp_domain::ChannelId;

use super::page::RequestsPage;
use crate::ui::keys_to::{self, KeysTo};

actions!(requests, [Previous, Next, Open]);

pub(crate) const KEY_CONTEXT: &str = "Requests";
/// Besides, while one is being read.
pub(crate) const READING: &str = "ReadingRequest";

/// A row for the keys to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Row(ChannelId),
    /// The row that took this place, once its own is answered.
    At(usize),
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
        self.keys_to = self
            .keys_to
            .or(left.map(|at| KeysTo::place(Place::At(at)).if_there()));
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
        let Some(to) = self.keys_to.take() else {
            return;
        };
        let find = |place| match place {
            Place::Row(id) => self.row(id).cloned(),
            Place::At(at) => {
                let row = self.rows.get(at).or(self.rows.last());
                row.map(|(_, row)| row.clone())
            }
        };
        keys_to::hand(to, &self.focus, find, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        Entity, Focusable as _, Modifiers, MouseButton, NavigationDirection, TestAppContext,
    };

    use yapp_protocol::dm_requests::DmRequestDto;

    use super::super::page::Answer;
    use super::*;
    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::dm_requests::RequestsEvent;
    use crate::dm_requests::tests::{person, request};
    use crate::shell_fixture::{self, Opened, workspace};

    /// The requests page in the shell, with one from each of Mira, Tom and Ida.
    fn requests(cx: &mut TestAppContext) -> Opened<'_> {
        cx.update(crate::keys::bind_keys);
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
        assert_eq!(has_keys(&mut o), "Accept the request from Mira");
        o.cx.simulate_keystrokes("down");
        assert!(has_keys(&mut o).starts_with("Request from Tom"));
        o.cx.simulate_keystrokes("down down up");
        assert!(has_keys(&mut o).starts_with("Request from Tom"));

        // As on a Norwegian Mac, which this may not be.
        (o.cx).update(|_, cx| crate::keys::BACK.bind("cmd-ø", cx));
        let here = o.cx.update(|_, cx| crate::keys::BACK.here(cx));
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
    fn a_long_list_scrolls_along_with_the_keys(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        let mut me = person("Me");
        me.id = o.shell(|s, _, _| s.client.user_id());
        let from = (0..30).map(|i| request(&me, &[&person(&format!("P{i:02}"))], "hi"));
        let from: Vec<_> = from.collect();
        on_page(&mut o, |p, _| p.requests = from);
        o.cx.simulate_keystrokes("down");
        for (key, rows) in [("down", 1..30), ("up", 0..29)] {
            let rows: Vec<_> = match key {
                "up" => rows.rev().collect(),
                _ => rows.collect(),
            };
            for at in rows {
                o.cx.simulate_keystrokes(key);
                o.cx.run_until_parked();
                assert!(has_keys(&mut o).starts_with(&format!("Request from P{at:02}")));
                let list = o.cx.debug_bounds("requests").unwrap();
                let row = o.cx.debug_bounds(format!("request-{at}").leak()).unwrap();
                let seen = row.top() >= list.top() && row.bottom() <= list.bottom();
                assert!(seen, "{key} to {at}: {row:?} in {list:?}");
            }
        }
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

    /// Whether the requests are put away, and the message box has the keys.
    fn writing(o: &mut Opened<'_>) -> bool {
        o.shell(|s, window, cx| {
            assert!(!s.requests_open());
            let composer = s.composer(ComposeTarget::Channel).expect("a message box");
            composer.input.focus_handle(cx).is_focused(window)
        })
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
            assert_eq!(writing(&mut o), !elsewhere);
        }
    }

    /// Another request comes in above the one whose Accept has the keys.
    #[gpui::test]
    fn enter_answers_the_one_you_were_on(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        o.cx.simulate_keystrokes("down tab");
        assert_eq!(has_keys(&mut o), "Accept the request from Mira");
        let answered: Rc<RefCell<Vec<ChannelId>>> = Rc::default();
        let log = answered.clone();
        o.shell(|s, _, cx| {
            let page = &s.requests.as_ref().expect("open").page;
            cx.observe(page, move |_, page, cx| {
                let on_its_way = page.read(cx).answering;
                log.borrow_mut().extend(on_its_way.map(|(id, _)| id));
            })
            .detach();
        });
        let mira = on_page(&mut o, |p, _| {
            let mira = p.requests[0].clone();
            let me = mira.members.last().expect("you").clone();
            p.requests.insert(0, request(&me, &[&person("Per")], "hei"));
            mira.id
        });
        assert_eq!(has_keys(&mut o), "Accept the request from Mira");
        o.press("enter");
        assert_eq!(answered.borrow().first(), Some(&mira));
    }

    /// The three requests, as the server has them; the shell has heard of them.
    fn listed_by_the_server(o: &mut Opened<'_>) -> Vec<DmRequestDto> {
        let list = on_page(o, |p, _| std::mem::take(&mut p.requests));
        o.shell(|s, _, _| s.client.pretend_dm_requests(list.clone()));
        let n = list.len();
        assert!(o.until(|s| s.client.dm_requests().len() == n));
        o.run_jobs();
        list
    }

    /// Your answer to `id` goes as it does: the server's new list is heard first, then
    /// that it's done.
    fn answered(o: &mut Opened<'_>, id: ChannelId, answer: Answer) {
        on_page(o, |p, _| p.answering = Some((id, answer)));
        let mut left = o.shell(|s, _, _| s.client.dm_requests());
        left.retain(|r| r.id != id);
        o.shell(|s, _, _| s.client.pretend_dm_requests(left));
        o.run_jobs();
        o.shell(|s, _, cx| {
            let page = s.requests.as_ref().expect("open").page.clone();
            page.update(cx, |p, cx| p.answered(id, answer, Ok(()), cx));
        });
    }

    #[gpui::test]
    fn the_keys_last_until_the_answer_is_there(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        let list = listed_by_the_server(&mut o);
        // Read, then ignored with its button.
        o.cx.simulate_keystrokes("down down right");
        o.tab_to("Ignore the request from Tom");
        answered(&mut o, list[1].id, Answer::Ignore);
        assert!(!reading(&mut o));
        assert!(has_keys(&mut o).starts_with("Request from Ida"));
        // Ignored in the list.
        o.cx.simulate_keystrokes("up tab tab");
        assert_eq!(has_keys(&mut o), "Ignore the request from Mira");
        answered(&mut o, list[0].id, Answer::Ignore);
        assert!(has_keys(&mut o).starts_with("Request from Ida"));
        // Read, then accepted.
        o.cx.simulate_keystrokes("right");
        o.tab_to("Accept the request from Ida");
        answered(&mut o, list[2].id, Answer::Accept);
        assert!(writing(&mut o));
    }

    /// An answer that fails once you've gone somewhere else.
    #[gpui::test]
    fn a_failed_answer_is_said_wherever_you_are(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        o.shell(|s, _, cx| {
            let page = s.requests.as_ref().expect("open").page.clone();
            page.update(cx, |p, cx| {
                let first = p.requests[0].id;
                p.open(first, true, cx);
                p.answer(first, Answer::Ignore, cx);
            });
            let general = s.workspaces[0].channels[0].id;
            s.select_channel(general, cx);
        });
        assert!(o.until(|s| s.toasts.showing().is_some()), "nothing said");
        let said = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
        assert!(said.unwrap().starts_with("Couldn't ignore it: "));
    }

    /// Their list, as a friend request in For you opens it.
    #[gpui::test]
    fn the_list_opened_from_activity_goes_back_there(cx: &mut TestAppContext) {
        let mut o = requests(cx);
        let client = o.shell(|s, _, _| s.client.clone());
        o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
            .expect("an empty list kept");
        o.cx.simulate_keystrokes("escape");
        assert!(o.shell(|s, _, _| s.requests_open()), "nothing is before it");
        for back in ["cmd-[", "escape"] {
            o.shell(|s, window, cx| {
                s.open_activity(window, cx);
                s.keeping_activity(cx, |s, cx| s.open_requests(window, cx));
            });
            fill(&mut o);
            o.cx.simulate_keystrokes("down right");
            assert!(reading(&mut o), "{back}");
            o.cx.simulate_keystrokes(back);
            let still = o.shell(|s, _, _| s.requests_open() && !s.activity_open());
            assert!(still && !reading(&mut o), "{back}: to the list first");
            o.cx.simulate_keystrokes(back);
            assert!(o.shell(|s, _, _| s.activity_open()), "{back}");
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
