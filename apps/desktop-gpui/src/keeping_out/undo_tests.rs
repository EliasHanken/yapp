//! Undo after keeping someone out or letting them back in, against a server on this
//! computer: it brings back what held when the change was made, which the menu may not
//! have known. Everything is chosen by keyboard, from the menus themselves.

use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use time::{Duration, OffsetDateTime};
use yapp_domain::{ChannelKind, Level, Role};
use yapp_protocol::channel_bans::{ChannelBanDto, ChannelBansResponse, KeepOutRequest};
use yapp_protocol::http::{ListWorkspacesResponse, UserDto};

use super::shell_tests::{above_bob, choose_by_key};
use crate::form::testing::{Asked, client_served, run_jobs_until};
use crate::rooms::shell_tests::{Opened, channel, two_workspaces};
use crate::running::RunPage;

const KEEP_OUT: &str = "Keep out of #plans…";
const LET_BACK: &str = "Let back into #plans";
const CHANGE: &str = "Change how long…";

/// What the server has of `plans`, and was asked to change.
#[derive(Default)]
struct Plans {
    ban: Option<ChannelBanDto>,
    /// Who is kept out can't be read now.
    unreadable: bool,
    changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq)]
enum Change {
    KeptOut(KeepOutRequest),
    LetBack,
}

impl Plans {
    fn answer(&mut self, asked: &Asked) -> (u16, String) {
        let about_bans = asked.path.contains("/bans");
        match asked.method.as_str() {
            "GET" if about_bans && !self.unreadable => {
                let bans = self.ban.iter().cloned().collect();
                let said = serde_json::to_string(&ChannelBansResponse { bans });
                (200, said.unwrap())
            }
            "GET" => (500, "{}".into()),
            "PUT" => {
                let asks = serde_json::from_str(&asked.body).unwrap();
                self.changes.push(Change::KeptOut(asks));
                (204, String::new())
            }
            _ => {
                self.changes.push(Change::LetBack);
                (204, String::new())
            }
        }
    }
}

/// Bob in `plans`, below you, on that server.
struct There<'a> {
    o: Opened<'a>,
    list: ListWorkspacesResponse,
    bob: UserDto,
    plans: Arc<Mutex<Plans>>,
}

fn there(cx: &mut TestAppContext) -> There<'_> {
    cx.update(crate::keys::bind_keys);
    let plans = Arc::<Mutex<Plans>>::default();
    let at = plans.clone();
    let served = client_served(move |asked| {
        let said = at.lock().unwrap().answer(&asked);
        async move { said }
    });
    let (mut o, list) = Opened::with(cx, served, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    });
    let bob = above_bob(&mut o, &list, Role::Moderator, true);
    There {
        o,
        list,
        bob,
        plans,
    }
}

impl There<'_> {
    /// Someone keeps Bob out of it from now on, for `days` or without end.
    fn is_kept_out(&self, days: Option<i64>, reason: &str) {
        let until = days.map(|days| OffsetDateTime::now_utc() + Duration::days(days));
        let mut ban = super::known::tests::a_ban(&self.bob, until);
        ban.reason = reason.into();
        self.plans.lock().unwrap().ban = Some(ban);
    }

    fn is_let_back(&self) {
        self.plans.lock().unwrap().ban = None;
    }

    fn can_be_read(&self, can: bool) {
        self.plans.lock().unwrap().unreadable = !can;
    }

    /// Choose `label` in Bob's menu, once it knows what the server says.
    fn choose(&mut self, label: &str) {
        self.choose_after(label, |_| {});
    }

    /// [`Self::choose`], with `meanwhile` happening while the menu is open.
    fn choose_after(&mut self, label: &str, meanwhile: impl FnOnce(&Self)) {
        let (shell, bob) = (self.o.shell.clone(), self.bob.clone());
        let ws = self.list.workspaces[1].id;
        (self.o.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.toasts = Default::default();
                s.open_card_more(bob.clone(), Default::default(), None, window, cx);
                s.member_roles
                    .arrived_for_tests(ws, &[(bob.id, Level::Member)]);
            })
        });
        self.pick(label, meanwhile);
    }

    /// The same in the menu of his row on the People page.
    fn choose_on_page(&mut self, label: &str) {
        let (shell, user) = (self.o.shell.clone(), self.bob.clone());
        let page = (self.o.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.toasts = Default::default();
                if s.has_full_page() {
                    s.close_modal(window, cx);
                }
                s.open_run(1, RunPage::People, window, cx)
            })
        });
        let page = page.expect("open");
        // Everyone can't be read on this server.
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            page.read_with(cx, |p, _| p.has_failed_to_load())
        });
        assert!(came);
        (self.o.cx)
            .update(|window, cx| page.update(cx, |p, cx| p.open_menu_for_tests(user, window, cx)));
        self.pick(label, |_| {});
    }

    fn pick(&mut self, label: &str, meanwhile: impl FnOnce(&Self)) {
        let there = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            crate::a11y_tree::tree(cx).has("MenuItem", label)
        });
        assert!(there, "no {label}");
        meanwhile(self);
        choose_by_key(&mut self.o, label);
        let shell = self.o.shell.clone();
        let asks = (self.o.cx).update(|_, cx| shell.read(cx).has_dialog());
        assert_eq!(asks, label != LET_BACK, "{label}: a dialog");
    }

    /// Return in the dialog about how long.
    fn confirm(&mut self) {
        self.o.cx.simulate_keystrokes("enter");
    }

    /// Wait for the toast about it: what it says, and whether it has Undo.
    fn told(&mut self) -> (String, bool) {
        let shell = self.o.shell.clone();
        let mut said = None;
        run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            said = cx.update(|_, cx| shell.read(cx).toasts.showing());
            said.is_some()
        });
        let (text, undo) = said.expect("a toast");
        let keys = (self.o.cx).update(|window, cx| {
            let run = shell.read(cx).run_panel();
            run.is_none_or(|run| run.read(cx).has_the_keys(window, cx))
        });
        assert!(keys, "the keys stay on the page");
        let on_page = (self.o.cx).update(|_, cx| shell.read(cx).has_full_page());
        assert!(on_page || self.o.writing(), "or in the message box");
        (text.to_string(), undo)
    }

    /// Press Undo: what it says then, and what the server was asked for by that.
    fn undo(&mut self) -> (String, Change) {
        let before = self.plans.lock().unwrap().changes.len();
        let shell = self.o.shell.clone();
        (self.o.cx).update(|window, cx| shell.update(cx, |s, cx| s.undo_toast(window, cx)));
        let (said, again) = self.told();
        assert!(!again, "Undo of an Undo");
        let changes = self.plans.lock().unwrap().changes.clone();
        assert_eq!(changes.len(), before + 1);
        (said, changes[before].clone())
    }
}

/// Kept out for `minutes`, or without end, for this `reason`.
fn kept_out(minutes: Option<u32>, reason: &str) -> Change {
    let reason = reason.into();
    Change::KeptOut(KeepOutRequest { minutes, reason })
}

const DAY: u32 = 24 * 60;
const KEPT_OUT: &str = "Bob is kept out of #plans";
const BACK: &str = "Bob can read #plans again";

#[gpui::test]
fn someone_who_wasnt_kept_out_is_let_back_in(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.choose(KEEP_OUT);
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), true));
    assert_eq!(t.undo(), (BACK.into(), Change::LetBack));
}

/// The list came late, or not at all: the menu still offered to keep them out.
#[gpui::test]
fn someone_kept_out_already_stays_kept_out_as_before(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.is_kept_out(Some(7), "spam");
    t.can_be_read(false);
    t.choose(KEEP_OUT);
    t.can_be_read(true);
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), true));
    let (said, asked) = t.undo();
    assert_eq!(said, format!("{KEPT_OUT} as before"));
    assert_eq!(asked, kept_out(Some(7 * DAY), "spam"));
}

#[gpui::test]
fn what_someone_else_lifted_meanwhile_isnt_put_back(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.is_kept_out(Some(7), "spam");
    t.choose(LET_BACK);
    // It was still there then, so this is the plain case.
    assert_eq!(t.told(), (BACK.into(), true));
    assert_eq!(t.undo().1, kept_out(Some(7 * DAY), "spam"));

    t.choose(CHANGE);
    t.is_let_back();
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), true));
    assert_eq!(t.undo(), (BACK.into(), Change::LetBack));

    t.is_kept_out(None, "");
    t.choose_after(LET_BACK, |t| t.is_let_back());
    assert_eq!(t.told(), (BACK.into(), false), "nothing to put back");
}

#[gpui::test]
fn what_someone_else_changed_meanwhile_is_what_comes_back(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.is_kept_out(Some(1), "spam");
    t.choose_after(LET_BACK, |t| t.is_kept_out(None, "again"));
    assert_eq!(t.told(), (BACK.into(), true));
    assert_eq!(t.undo().1, kept_out(None, "again"));

    t.is_kept_out(Some(1), "spam");
    t.choose(CHANGE);
    t.is_kept_out(Some(7), "again");
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), true));
    assert_eq!(t.undo().1, kept_out(Some(7 * DAY), "again"));
}

/// It's done all the same, but nobody can say what Undo would bring back.
#[gpui::test]
fn without_knowing_what_held_there_is_no_undo(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.choose(KEEP_OUT);
    t.can_be_read(false);
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), false));
    t.can_be_read(true);
    t.is_kept_out(Some(1), "spam");
    t.choose_after(LET_BACK, |t| t.can_be_read(false));
    assert_eq!(t.told(), (BACK.into(), false));
    let changes = t.plans.lock().unwrap().changes.clone();
    assert_eq!(changes[1..], [Change::LetBack]);
}

/// The same from their row on the People page, which gives way to the toast.
#[gpui::test]
fn their_row_on_the_people_page_does_the_same(cx: &mut TestAppContext) {
    let mut t = there(cx);
    t.is_kept_out(Some(7), "spam");
    t.choose_on_page(LET_BACK);
    assert_eq!(t.told(), (BACK.into(), true));
    assert_eq!(t.undo().1, kept_out(Some(7 * DAY), "spam"));
    t.choose_on_page(CHANGE);
    t.confirm();
    assert_eq!(t.told(), (KEPT_OUT.into(), true));
    assert_eq!(t.undo().1, kept_out(Some(7 * DAY), "spam"));
}
