//! The keys in the lists of people, reports, held messages, bans and the log: they stay in
//! sight as the page scrolls along, and what's done with one entry isn't done with the next.

use time::OffsetDateTime;
use yapp_domain::{ChannelId, HeldMessageId, WordFilterEntryId};
use yapp_protocol::http::{AuditAction, AuditEntryDto};
use yapp_protocol::peace::{
    FilterAction, HeldForReviewDto, TimeoutDto, WordFilterEntryDto, WordFilterResponse,
};

use super::*;
use crate::ui::in_view::place_of_focused;

/// More of each than a low window shows.
const MANY: usize = 12;

fn people(count: usize) -> Vec<MemberDto> {
    let people = (0..count).map(|i| {
        let mut one = member(Role::Member);
        one.user.display_name = format!("Person {i}");
        one
    });
    people.collect()
}

/// Every list with [`MANY`] in it, in #staff.
fn fill(run: &mut RunPanel, cx: &mut Context<RunPanel>) {
    let at = OffsetDateTime::UNIX_EPOCH;
    // What was asked for as it opened is answered by this.
    run._tasks.clear();
    let everyone = people(MANY * 2);
    let users = || everyone.iter().take(MANY).map(|m| m.user.clone());
    run.target.private_channel = Some((ChannelId::new(), "staff".into()));
    run.channel_members = Some(Remote::Loaded(users().collect()));
    let timeouts = users().map(|user| TimeoutDto {
        user,
        until: at,
        reason: String::new(),
    });
    run.peace.timeouts = Some(Remote::Loaded(timeouts.collect()));
    let held = users().map(|author| {
        let held = HeldForReviewDto {
            id: HeldMessageId::new(),
            channel_id: ChannelId::new(),
            author,
            body: "oh heck".into(),
            thread_root: None,
            matched: "heck".into(),
            held_at: at,
        };
        (held, "#general".to_owned())
    });
    run.peace.held = Some(Remote::Loaded(held.collect()));
    let words = (0..MANY).map(|i| WordFilterEntryDto {
        id: WordFilterEntryId::new(),
        pattern: format!("heck{i}"),
        action: FilterAction::Hold,
        created_at: at,
    });
    run.peace.filter = Some(Remote::Loaded(WordFilterResponse {
        entries: words.collect(),
        note: String::new(),
    }));
    let bans = users().map(|user| BanDto {
        user,
        banned_by: None,
        reason: String::new(),
        at,
    });
    run.bans = Some(Remote::Loaded(bans.collect()));
    let log = (0..MANY).map(|i| AuditEntryDto {
        id: i as i64,
        action: AuditAction::LockdownStarted,
        actor: None,
        target: None,
        detail: String::new(),
        at,
    });
    run.log = Some(Remote::Loaded(AuditLogResponse {
        entries: log.collect(),
        has_more: true,
    }));
    let reports = users().map(|user| {
        let mut report = reports::tests::message_group(false);
        report.target = Some(user);
        report
    });
    run.reports = Some(Remote::Loaded(reports.collect()));
    run.pretend_members(everyone, cx);
}

const LISTS: [RunPage; 5] = [
    RunPage::People,
    RunPage::Reports,
    RunPage::Held,
    RunPage::Bans,
    RunPage::Log,
];

#[gpui::test]
fn the_page_scrolls_along_with_the_keys(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    p.view.update(p.cx, fill);
    let mut wrong = Vec::new();
    for tab in LISTS {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        let view = p.view.clone();
        p.cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        let scroll = p.view.read_with(p.cx, |p, _| p.frame.scroll.clone());
        let mut on_page = 0;
        // Round it once: from Close, past what's on it, to the field over the list.
        for _ in 0..200 {
            p.cx.simulate_keystrokes("tab");
            p.cx.run_until_parked();
            let on = p.focused().expect("something has the keys");
            match on.label.as_deref() {
                Some("Close (Esc)") => continue,
                Some("Find a page") => break,
                _ => on_page += 1,
            }
            // A list of people is one stop, and the arrows go through it.
            let mut in_a_list = false;
            for key in ["end", "up", "home"] {
                let hidden = |p: &RunPanel, window: &Window| p.lists.hidden(window);
                let hidden = p.cx.update(|window, cx| hidden(view.read(cx), window));
                let Some(hidden) = hidden else { break };
                in_a_list = true;
                if hidden {
                    wrong.push(format!("{tab:?}: {:?}, before {key}", on.label));
                }
                p.cx.simulate_keystrokes(key);
                p.cx.run_until_parked();
            }
            if in_a_list {
                continue;
            }
            let area = scroll.bounds();
            let at = p.cx.update(|window, cx| place_of_focused(window, cx));
            if !at.is_some_and(|at| at.top() >= area.top() && at.bottom() <= area.bottom()) {
                wrong.push(format!("{tab:?}: {:?} at {at:?}", on.label));
            }
        }
        assert!(on_page > 0, "{tab:?} has something to press");
    }
    wrong.dedup();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The first of a list is gone, as after it was dealt with.
fn drop_first<T>(list: &mut Option<Remote<Vec<T>>>) {
    let Some(Remote::Loaded(list)) = list else {
        panic!("filled in");
    };
    list.remove(0);
}

/// A second Enter would do the same to someone else, and most of these don't ask.
#[gpui::test]
fn the_next_in_a_list_doesnt_get_the_keys_of_the_one_that_went(cx: &mut TestAppContext) {
    type Goes = fn(&mut RunPanel);
    let ways: [(RunPage, &str, Goes); 8] = [
        (RunPage::Reports, "Dismiss the report about Person 0", |p| {
            drop_first(&mut p.reports)
        }),
        (RunPage::Held, "Release Person 0's message", |p| {
            drop_first(&mut p.peace.held)
        }),
        (RunPage::Held, "Delete Person 0's message", |p| {
            drop_first(&mut p.peace.held)
        }),
        (RunPage::Held, "Remove “heck0”", |p| {
            let Some(Remote::Loaded(filter)) = &mut p.peace.filter else {
                panic!("filled in");
            };
            filter.entries.remove(0);
        }),
        (RunPage::Bans, "Unban Person 0", |p| drop_first(&mut p.bans)),
        (RunPage::People, "Lift Person 0's time-out", |p| {
            drop_first(&mut p.peace.timeouts)
        }),
        (RunPage::People, "Remove Person 0 from #staff", |p| {
            drop_first(&mut p.channel_members)
        }),
        // The first who isn't in the channel joins it.
        (RunPage::People, "Add Person 12 to #staff", |p| {
            let Remote::Loaded(all) = &p.members else {
                panic!("filled in");
            };
            let joins = all[MANY].user.clone();
            let Some(Remote::Loaded(inside)) = &mut p.channel_members else {
                panic!("filled in");
            };
            inside.push(joins);
        }),
    ];
    let mut o = shell(cx, Role::Owner);
    let run = o.shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx));
    let run = run.expect("yours");
    for (tab, label, goes) in ways {
        run.update(o.cx, |p, cx| {
            fill(p, cx);
            p.select_tab(tab, cx);
        });
        o.cx.update(|window, cx| window.focus(&run.focus_handle(cx), cx));
        if label.starts_with("Add ") {
            o.tab_to("Add from the workspace");
            o.cx.simulate_keystrokes("home");
        }
        o.tab_to(label);
        run.update(o.cx, |p, cx| {
            goes(p);
            cx.notify();
        });
        o.cx.run_until_parked();
        let page = run.read_with(o.cx, |p, _| p.frame.page.clone());
        let kept = o.cx.update(|window, cx| page.contains_focused(window, cx));
        assert!(kept, "{label}: Tab goes on from the page");
        let tree = a11y_tree::tree(o.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        let on = on.and_then(|n| n.label.as_deref());
        let (does, _) = label.split_once(' ').expect("whom it's about");
        // The list they were in is a fine place for them.
        let next = on.is_some_and(|on| on.starts_with(does) && on != "Add from the workspace");
        assert!(!next, "{label}: the keys are on {on:?}");
    }
}

/// A screen reader's list of buttons has only their names, not the row each is in.
#[gpui::test]
fn no_two_buttons_in_the_lists_have_the_same_name(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.view.update(p.cx, fill);
    let mut twice = Vec::new();
    for tab in LISTS {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        p.cx.run_until_parked();
        let tree = a11y_tree::tree(p.cx);
        let buttons = tree.with_role("Button").into_iter();
        let mut names: Vec<_> = buttons.filter_map(|n| n.label.clone()).collect();
        names.sort();
        let same = names.windows(2).filter(|two| two[0] == two[1]);
        twice.extend(same.map(|two| format!("{tab:?}: {}", two[0])));
    }
    twice.dedup();
    assert!(twice.is_empty(), "{twice:#?}");
}
