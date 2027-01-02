//! The list of pages: in folders, by day and by name, what's new in it, and New.

mod carrying;
mod in_text;
mod meanwhile;

use gpui::{ScrollDelta, ScrollEvent, TestAppContext, point, px, size};
use time::{Duration, OffsetDateTime};

use super::{Fx, RULES, gamers, with_raids};
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::{TIGHT, person};

impl Fx<'_> {
    /// `title` was changed by `who`, so long ago.
    fn changed(&mut self, title: &str, who: &str, ago: Duration) {
        let mut kept = self.kept.lock().unwrap();
        let mut docs = kept.docs.iter_mut().flatten();
        let doc = docs.find(|d| d.summary.title == title).expect(title);
        doc.summary.changed_by = Some(person(who));
        doc.summary.changed_at = OffsetDateTime::now_utc() - ago;
    }

    /// The server says that the list of Gamers changed, and it has come.
    fn hears_of_it(&mut self) {
        let asked = self.kept.lock().unwrap().lists_asked;
        self.others_changed_the_list();
        self.did(|kept| kept.lists_asked > asked);
        // Asked for isn't here yet: the answer may take a moment.
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            cx.update(|_, cx| page.read(cx).has_its_list())
        });
        assert!(came, "the list never came");
    }

    /// What's under each name of a group, by the start of its rows.
    fn under(&mut self, group: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let group = tree.labelled(group);
        let rows = tree.children_of(group).into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }

    /// The row the keys are on.
    fn at(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let on = tree.active.clone()?;
        let row = tree.nodes.iter().find(|n| n.key == on)?;
        row.label.clone()
    }

    fn is_new(&mut self, title: &'static str) -> bool {
        let dot: &'static str = format!("doc-new-{title}").leak();
        self.o.cx.debug_bounds(dot).is_some()
    }
}

#[gpui::test]
fn latest_has_all_pages_by_day_and_says_where_each_is(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.changed("House rules", "Tom", Duration::days(400));
    f.changed("Bosses", "Mo", Duration::minutes(3));
    f.changed("The first", "Ada", Duration::ZERO);
    f.click("open-docs");
    f.sees("TreeItem", "Raids. Folder, 1 inside");
    f.click("docs-latest");
    assert!(a11y_tree::tree(f.o.cx).with_role("Tree").is_empty());
    let named = f.named();
    let first = named
        .iter()
        .position(|n| n.starts_with("ListItem The first"));
    let second = named.iter().position(|n| n.starts_with("ListItem Bosses"));
    assert!(first < second, "{named:#?}");
    assert!(f.has("ListItem", "The first. Ada, just now, in Raids › Bosses"));
    assert!(!named.iter().any(|n| n.starts_with("ListItem Raids")));
    // The keys go through it as it stands, and it's remembered.
    f.keys("home enter");
    let client = f.shell(|s, _, _| s.client.clone());
    let ws = f.ws;
    let kept = run_jobs_until(&f.o.rt, f.o.cx, |_| client.docs_by_day(ws));
    assert!(kept, "it's written a moment later");
}

#[gpui::test]
fn the_list_gets_shorter_as_a_name_is_typed(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("cmd-f");
    f.types("bos");
    assert_eq!(f.under("1 page"), ["Bosses. Ada, just now, in Raids"]);
    f.keys("backspace backspace backspace");
    assert!(f.has("Group", "Gamers"), "all of it again");
    f.types("the z");
    assert!(f.has("Status", "No page is called “the z”."));
    f.keys("escape");
    assert!(f.has("Group", "Gamers"));
    // Where the keys were, and they're in the list.
    f.keys("home down right");
    assert!(f.rows()[0].starts_with("Bosses"), "{:#?}", f.rows());

    f.keys("cmd-f");
    f.types("r");
    assert_eq!(f.under("2 pages and 1 folder").len(), 3);
    f.keys("down down enter");
    f.sees("Paragraph", "It bites");
    f.keys("escape");
    assert!(f.has("Group", "Gamers"), "what was found is done with");
    assert_eq!(f.at().as_deref(), Some("The first. Ada, just now"));
}

#[gpui::test]
fn a_folder_thats_found_is_shown_open_in_its_place(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    f.keys("cmd-f");
    f.types("raids");
    f.keys("enter");
    assert_eq!(f.at().as_deref(), Some("Raids. Folder, 1 inside"));
    assert_eq!(f.rows().len(), 3, "{:#?}", f.rows());
}

#[gpui::test]
fn a_dot_says_that_someone_changed_it_since_you_read_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    assert!(!f.is_new("House rules"), "nobody wants one on everything");
    f.changed("The first", "Tom", Duration::ZERO);
    f.hears_of_it();
    f.sees("TreeItem", "Raids. Folder, 1 inside");
    assert!(f.is_new("Raids"), "it's in there");
    let raids = a11y_tree::tree(f.o.cx);
    let raids = raids
        .labelled("Raids. Folder, 1 inside")
        .description
        .clone();
    let raids = raids.expect("a word on it");
    assert!(
        raids.starts_with("Something in it changed since"),
        "{raids}"
    );
    f.click("doc-Raids");
    f.click("doc-arrow-Bosses");
    assert!(!f.is_new("Raids"), "it's shown itself");
    assert!(f.is_new("The first") && !f.is_new("Bosses"));
    f.click("doc-The first");
    f.sees("Paragraph", "It bites");
    // It goes on while you're in it.
    f.changed("The first", "Tom", Duration::ZERO);
    f.keys("escape");
    f.did(|kept| kept.lists_asked >= 3);
    f.sees("TreeItem", "The first. Tom, just now");
    assert!(!f.is_new("The first"));
    // Your own changes aren't news.
    let you = f.shell(|s, _, _| s.client.user());
    f.changed("Bosses", "Tom", Duration::ZERO);
    for doc in f.kept.lock().unwrap().docs.iter_mut().flatten() {
        if doc.summary.title == "Bosses" {
            doc.summary.changed_by = Some(you.clone());
        }
    }
    f.hears_of_it();
    assert!(!f.is_new("Bosses"));
}

#[gpui::test]
fn new_says_where_it_goes_and_can_go_elsewhere(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    assert!(f.has("Button", "New in Gamers"), "beside House rules");
    f.keys("down");
    assert!(f.has("Button", "New in Raids"), "in the folder");
    f.click("docs-new");
    assert!(f.has("Label", "In Raids, Gamers"), "{:#?}", f.named());
    f.click("menu: Somewhere else");
    f.click("menu: Gamers");
    assert!(f.has("Button", "New in Gamers"));
    assert!(f.has("Label", "In Gamers"), "the menu is there still");
    f.click("menu: Page");
    assert!(f.has("Heading", "New page in Gamers"));
    f.keys("escape down");
    // By the keys, without the menu.
    f.keys("up up down cmd-n");
    assert!(f.has("Heading", "New page in Raids"), "{:#?}", f.named());
    f.keys("escape cmd-shift-n");
    assert!(f.has("Dialog", "New folder in Raids"));
}

#[gpui::test]
fn f2_names_what_the_keys_are_on_for_those_who_may(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down f2");
    assert!(f.has("Dialog", "Rename the folder"), "{:#?}", f.named());
}

#[gpui::test]
fn a_member_makes_nothing_by_the_keys_either(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.at_docs();
    f.keys("f2 cmd-n cmd-shift-n");
    assert!(a11y_tree::tree(f.o.cx).with_role("Dialog").is_empty());
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

#[gpui::test]
fn with_no_pages_at_all_the_list_offers_a_blank_one(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.kept.lock().unwrap().docs.clear();
    f.click("open-docs");
    f.sees("Heading", "Nothing written yet");
    f.click("docs-blank");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
}

#[gpui::test]
fn someone_who_only_reads_is_told_who_writes(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.kept.lock().unwrap().docs.clear();
    f.click("open-docs");
    let came = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        cx.debug_bounds("docs-blank").is_none() && !a11y_tree::tree(cx).has("Group", "Gamers")
    });
    assert!(came, "{:#?}", f.named());
    assert!(!f.has("Heading", "Nothing written yet"));
}

#[gpui::test]
fn two_hundred_pages_draw_only_whats_in_sight(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    for n in 0..200 {
        f.kept.lock().unwrap().add(ws, &format!("Page {n}"), RULES);
    }
    (f.o.cx).simulate_resize(size(px(1200.0), px(600.0)));
    f.at_docs();
    let drawn = f.rows().len();
    assert!((15..40).contains(&drawn), "{drawn} rows");
    // The keys get to the last, and it's where it can be seen.
    f.keys("end");
    assert_eq!(f.at().as_deref(), Some("Page 199. Ada, just now"));
    let at = f.o.cx.debug_bounds("doc-Page 199").expect("drawn");
    assert!(at.bottom() <= px(600.0) && at.top() > px(400.0), "{at:?}");
    assert!(f.o.cx.debug_bounds("doc-House rules").is_none());
    f.keys("home");
    let at = f.o.cx.debug_bounds("doc-House rules").expect("drawn");
    assert!(at.top() < px(250.0), "{at:?}");
    // A menu whose row is scrolled away goes with it, and the keys are in the list again.
    f.keys("shift-f10");
    assert!(f.has("MenuItem", "Rename"));
    f.o.cx.simulate_event(ScrollEvent {
        position: point(px(900.0), px(550.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-3000.0))),
        ..ScrollEvent::default()
    });
    f.o.cx.run_until_parked();
    assert!(!f.has("MenuItem", "Rename"));
    f.keys("down");
    assert_eq!(f.at().as_deref(), Some("Page 0. Ada, just now"));
}

#[gpui::test]
fn a_narrow_list_keeps_the_name_who_is_there_and_when(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let wide = px(TIGHT);
    f.o.cx.simulate_resize(size(wide, px(500.0)));
    f.o.lay_sidebar_over();
    f.at_docs();
    for button in ["docs-new", "docs-find-button", "docs-latest-button"] {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert!(at.right() <= wide, "{button}: {at:?}");
    }
    assert!(f.o.cx.debug_bounds("docs-find").is_none());
    f.click("docs-find-button");
    f.types("bos");
    assert_eq!(f.under("1 page").len(), 1);
    f.keys("escape");
    assert!(f.o.cx.debug_bounds("docs-find").is_none());
    f.click("docs-latest-button");
    assert!(f.has("ListItem", "Bosses. Ada, just now, in Raids"));
}

#[gpui::test]
fn the_field_is_a_button_until_theres_room_for_its_words(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let high = px(500.0);
    f.at_docs();
    f.o.cx
        .simulate_resize(size(px(crate::NARROWEST_WINDOW), high));
    f.o.cx.run_until_parked();
    assert!(f.o.cx.debug_bounds("docs-find").is_none());
    f.click("docs-find-button");
    let field = f.o.cx.debug_bounds("docs-find").expect("the field");
    assert!(field.size.width > px(200.0), "{field:?}");
    f.keys("escape");
    let mut fields = Vec::new();
    for wide in (560..=1000).step_by(20) {
        f.o.cx.simulate_resize(size(px(wide as f32), high));
        f.o.cx.run_until_parked();
        fields.extend(f.o.cx.debug_bounds("docs-find").map(|at| at.size.width));
    }
    assert!(!fields.is_empty());
    assert!(fields.iter().all(|w| *w >= px(180.0)), "{fields:?}");
}

#[gpui::test]
fn the_names_a_page_is_only_for_follow_whats_set_elsewhere(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    f.at_docs();
    f.keys("shift-f10 up up enter");
    f.sees("RadioButton", "Everyone in the workspace");
    f.click("doc-access-see-some");
    f.click("doc-access-see-Raiders");
    f.click("doc-access-save");
    f.sees("TreeItem", "House rules. Ada, just now, only for Raiders");
    f.keys("escape");
    let mut kept = f.kept.lock().unwrap();
    let set = kept.access.as_mut().expect("it was set");
    set.roles.clear();
    set.people = vec![person("Tom").id, person("Mo").id];
    drop(kept);
    f.hears_of_it();
    f.sees("TreeItem", "House rules. Ada, just now, only for 2 people");
}

#[gpui::test]
fn a_closed_folder_says_the_newest_change_in_it(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.changed("Bosses", "Tom", Duration::minutes(5));
    f.changed("The first", "Mo", Duration::minutes(3));
    f.at_docs();
    let tree = a11y_tree::tree(f.o.cx);
    let raids = tree.labelled("Raids. Folder, 1 inside");
    assert_eq!(
        raids.description.as_deref(),
        Some("Last changed in it: The first, by Mo, 3 min ago.")
    );
}

#[gpui::test]
fn the_keys_bring_back_the_page_they_go_to_after_scrolling_away(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    for n in 0..100 {
        f.kept.lock().unwrap().add(ws, &format!("Page {n}"), RULES);
    }
    f.at_docs();
    f.keys("home");
    let wheel = |f: &mut Fx| {
        f.o.cx.simulate_event(ScrollEvent {
            position: point(px(900.0), px(550.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-2000.0))),
            ..ScrollEvent::default()
        });
        f.o.cx.run_until_parked();
        assert!(f.o.cx.debug_bounds("doc-House rules").is_none());
    };
    wheel(&mut f);
    f.keys("home");
    assert!(f.o.cx.debug_bounds("doc-House rules").is_some(), "home");
    wheel(&mut f);
    f.keys("tab");
    assert!(f.o.cx.debug_bounds("doc-House rules").is_none());
    f.keys("shift-tab");
    assert!(f.o.cx.debug_bounds("doc-House rules").is_some(), "tab");
}
