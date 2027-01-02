//! The bin's page: what was deleted, and having it back.

use time::Duration;

use super::*;

const RULES_ROW: &str = "House rules. Page. Deleted by Ada, just now. Goes back to the top of \
                         Gamers. Gone for good in 30 days";
const RAIDS_ROW: &str = "Raids. Folder. Deleted by Ada, just now, with 2 others in it. Goes back \
                         to the top of Gamers. Gone for good in 30 days";

const EMPTY: &str = "The bin is empty. What’s deleted stays here for 30 days. Then it’s gone for \
                     good.";

/// Gamers, where Raids with all that's in it was deleted, and then House rules.
fn two_deleted(cx: &mut TestAppContext, may_write: bool) -> Fx<'_> {
    let f = with_raids(cx, may_write);
    let mut kept = f.kept.lock().unwrap();
    let raids = kept.docs.split_off(1);
    let rules = kept.docs.split_off(0);
    let (raids_id, rules_id) = (raids[0][0].summary.id, rules[0][0].summary.id);
    kept.put_in(raids_id, raids);
    kept.put_in(rules_id, rules);
    kept.add(f.ws, "Welcome", "Hello");
    drop(kept);
    f
}

impl Fx<'_> {
    /// The bin, opened from the list.
    fn at_bin(&mut self) {
        self.click("open-docs");
        self.sees("TreeItem", "Welcome. Ada, just now");
        self.click("docs-bin");
        self.sees("Heading", "Bin");
    }

    /// The rows of the bin, as a screen reader is told them.
    fn binned(&mut self) -> Vec<String> {
        let nodes = a11y_tree::tree(self.o.cx).nodes.into_iter();
        let rows = nodes.filter(|n| n.role == "ListItem");
        let rows = rows.filter_map(|n| n.label);
        // Channels are list items too.
        rows.filter(|row| row.contains("Deleted by")).collect()
    }

    fn ids_in_bin(&self) -> Vec<DocId> {
        let kept = self.kept.lock().unwrap();
        kept.bin.iter().map(|(told, _)| told.doc.id).collect()
    }
}

#[gpui::test]
fn the_bin_says_what_was_deleted_by_whom_and_how_long_its_kept(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RULES_ROW);
    assert_eq!(f.binned(), [RULES_ROW, RAIDS_ROW]);
    assert!(f.has("Button", "Restore Raids"));
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
}

#[gpui::test]
fn whats_restored_is_back_where_it_was_with_whats_in_it(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.click("bin-restore-Raids");
    f.is_told("Raids is back at the top of Gamers.");
    f.gone("ListItem", RAIDS_ROW);
    assert_eq!(f.binned(), [RULES_ROW]);
    f.keys("escape");
    f.sees("TreeItem", "Raids. Folder, 1 inside");
    // The keys are on it.
    f.keys("right");
    assert!(f.has("TreeItem", "Bosses. Ada, just now, 1 inside"));
}

#[gpui::test]
fn the_keys_walk_the_bin_and_enter_restores(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.keys("down enter");
    f.gone("ListItem", RAIDS_ROW);
    assert_eq!(f.binned(), [RULES_ROW], "the second was restored");
    // They go on to what's left.
    f.keys("enter");
    f.sees("Note", EMPTY);
    assert!(f.ids_in_bin().is_empty());
}

#[gpui::test]
fn a_row_that_comes_above_doesnt_move_the_keys_to_another(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    let mut kept = f.kept.lock().unwrap();
    let welcome = kept.docs.split_off(0);
    let id = welcome[0][0].summary.id;
    kept.put_in(id, welcome);
    drop(kept);
    f.others_changed_the_list();
    f.sees("Button", "Restore Welcome");
    assert_eq!(f.binned().len(), 3);
    f.keys("enter");
    f.is_told("House rules is back at the top of Gamers.");
}

#[gpui::test]
fn whats_place_is_gone_says_where_it_comes_back_and_for_whom(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    let mut kept = f.kept.lock().unwrap();
    kept.add(f.ws, "Welcome", "Hello");
    let first = kept.docs.remove(3);
    let id = first[0].summary.id;
    kept.put_in(id, vec![first]);
    drop(kept);
    f.at_bin();
    let goes_back = "The first. Page. Deleted by Ada, just now. Goes back into Raids › Bosses. \
                     Gone for good in 30 days";
    f.sees("ListItem", goes_back);
    // Now what it was in is deleted too.
    let mut kept = f.kept.lock().unwrap();
    let bosses = kept.docs.remove(2);
    let id = bosses[0].summary.id;
    kept.put_in(id, vec![bosses]);
    drop(kept);
    f.others_changed_the_list();
    f.sees(
        "ListItem",
        "The first. Page. Deleted by Ada, just now. It can’t go back to where it was: it comes \
         back at the top of Gamers, for the owner and admins only. Gone for good in 30 days",
    );
    f.click("bin-restore-The first");
    f.is_told(
        "The first is back at the top of Gamers. Only the owner and admins see it until one of \
         them opens it to others.",
    );
    f.click("bin-restore-Bosses");
    f.is_told("Bosses is back in Raids.");
}

#[gpui::test]
fn what_someone_else_restored_first_is_no_trouble(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    // Nobody told this app yet.
    f.kept.lock().unwrap().take_out(1);
    f.click("bin-restore-Raids");
    f.is_told("Someone else already restored Raids.");
    f.gone("ListItem", RAIDS_ROW);
    assert!(a11y_tree::tree(f.o.cx).with_role("Alert").is_empty());
}

#[gpui::test]
fn whats_gone_for_good_meanwhile_says_so(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.kept.lock().unwrap().bin.remove(1);
    f.click("bin-restore-Raids");
    f.sees(
        "Alert",
        "Raids isn’t in the bin any more, so it can’t be restored.",
    );
    f.gone("ListItem", RAIDS_ROW);
}

#[gpui::test]
fn whats_being_restored_cant_be_pressed_again(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.slow();
    f.click("bin-restore-Raids");
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.labelled("Restoring Raids").disabled);
    assert!(!tree.labelled("Restore House rules").disabled);
}

/// Raids is being restored when you go to Work, and the answer comes after that.
fn left_while_restoring(cx: &mut TestAppContext, meanwhile: impl FnOnce(&mut Fx)) -> Fx<'_> {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    meanwhile(&mut f);
    f.kept.lock().unwrap().slow = Some(tokio::sync::watch::channel(()).0);
    f.click("bin-restore-Raids");
    f.goes_to(0);
    f
}

#[gpui::test]
fn whats_gone_for_good_says_so_once_youre_elsewhere(cx: &mut TestAppContext) {
    let mut f = left_while_restoring(cx, |f| {
        f.kept.lock().unwrap().bin.remove(1);
    });
    f.kept.lock().unwrap().slow = None;
    f.is_told("Raids isn’t in the bin any more, so it can’t be restored.");
}

#[gpui::test]
fn whats_restored_says_where_it_is_once_youre_elsewhere(cx: &mut TestAppContext) {
    let mut f = left_while_restoring(cx, |_| {});
    f.click("open-docs");
    f.kept.lock().unwrap().slow = None;
    f.is_told("Raids is back at the top of Gamers.");
    f.sees("Heading", "Nothing written yet");
    assert!(f.has("Button", "New in Work"), "{:#?}", f.named());
}

#[gpui::test]
fn the_bin_follows_what_others_delete_and_restore(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.kept.lock().unwrap().take_out(1);
    f.others_changed_the_list();
    f.gone("ListItem", RAIDS_ROW);
    assert_eq!(f.binned(), [RULES_ROW]);
}

#[gpui::test]
fn an_empty_bin_says_what_it_is_for(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.kept.lock().unwrap().bin.clear();
    f.at_bin();
    f.sees("Note", EMPTY);
    let tree = a11y_tree::tree(f.o.cx);
    assert_eq!(tree.times_said("Then it’s gone for good."), 1);
    assert!(f.binned().is_empty());
}

#[gpui::test]
fn a_member_reads_that_its_what_they_deleted(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.kept.lock().unwrap().only_writes = true;
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    assert!(f.has(
        "Note",
        "What you delete stays here for 30 days. Then it’s gone for good."
    ));
}

#[gpui::test]
fn whoever_may_change_nothing_isnt_shown_the_bin(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, false);
    f.click("open-docs");
    f.sees("TreeItem", "Welcome. Ada, just now");
    assert!(!f.has("Button", "Bin"));
    // One page they may change is enough: they may have deleted something in it.
    let mut kept = f.kept.lock().unwrap();
    kept.docs[0][0].summary.may_change = Some(true);
    drop(kept);
    f.others_changed_the_list();
    f.sees("Button", "Bin");
}

#[gpui::test]
fn losing_the_right_while_in_the_bin_takes_whats_in_it_away(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.kept.lock().unwrap().may_write = false;
    // Before the app was told: the server refuses, and it's asked anew what there is.
    f.click("bin-restore-Raids");
    f.sees("Alert", "You don't have permission to do that.");
    f.sees(
        "Note",
        "There’s nothing here you can restore. Those who may change docs find here what they \
         deleted.",
    );
    assert_eq!(f.ids_in_bin().len(), 2);
    f.keys("escape");
    assert!(!f.has("Button", "Bin"));
}

#[gpui::test]
fn a_bin_that_couldnt_be_loaded_is_tried_again(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.kept.lock().unwrap().bin_broken = true;
    f.at_bin();
    let failed = run_jobs_until(&f.o.rt, f.o.cx, |cx| cx.debug_bounds("bin-retry").is_some());
    assert!(failed, "{:#?}", f.named());
    f.kept.lock().unwrap().bin_broken = false;
    f.click("bin-retry");
    f.sees("ListItem", RAIDS_ROW);
    // By itself, too, once the connection is back.
    f.keys("escape");
    f.kept.lock().unwrap().bin_broken = true;
    f.click("docs-bin");
    let failed = run_jobs_until(&f.o.rt, f.o.cx, |cx| cx.debug_bounds("bin-retry").is_some());
    assert!(failed, "{:#?}", f.named());
    f.kept.lock().unwrap().bin_broken = false;
    f.shell(|s, _, cx| s.docs_changed(cx));
    f.sees("ListItem", RAIDS_ROW);
    // What's there stays when it can't be asked for again, and it says that it may be old.
    f.kept.lock().unwrap().bin_broken = true;
    f.others_changed_the_list();
    let old = run_jobs_until(&f.o.rt, f.o.cx, |cx| cx.debug_bounds("bin-retry").is_some());
    assert!(old, "{:#?}", f.named());
    assert_eq!(f.binned().len(), 2);
    f.kept.lock().unwrap().bin_broken = false;
    f.click("bin-retry");
    let new = run_jobs_until(&f.o.rt, f.o.cx, |cx| cx.debug_bounds("bin-retry").is_none());
    assert!(new, "{:#?}", f.named());
}

#[gpui::test]
fn a_restore_the_server_doesnt_answer_leaves_the_doc_in_the_bin(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    f.kept.lock().unwrap().slow = Some(tokio::sync::watch::channel(()).0);
    f.click("bin-restore-Raids");
    assert!(f.has("Button", "Restoring Raids"), "{:#?}", f.named());
    f.click("bin-restore-House rules");
    f.is_told("House rules isn’t restored: the last change isn’t done yet.");
    f.kept.lock().unwrap().slow = None;
    f.gone("ListItem", RAIDS_ROW);
    assert_eq!(f.ids_in_bin().len(), 1);
}

#[gpui::test]
fn a_long_name_fits_the_narrowest_window(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    let long = "Everything_about_the_raid_".repeat(4)[..80].to_owned();
    let mut kept = f.kept.lock().unwrap();
    kept.bin[0].0.doc.title = long;
    kept.bin[0].0.deleted_at -= Duration::days(27);
    drop(kept);
    let wide = gpui::px(crate::NARROWEST_WINDOW);
    (f.o.cx).simulate_resize(gpui::size(wide, gpui::px(600.0)));
    f.o.lay_sidebar_over();
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    assert!(f.binned()[0].ends_with("Gone for good in 3 days"));
    let row = f.o.cx.debug_bounds("bin-row-0").expect("shown");
    let name = f.o.cx.debug_bounds("bin-name-0").expect("shown");
    let button = f.o.cx.debug_bounds("bin-restore-Raids").expect("shown");
    assert!(row.right() <= wide && button.right() <= wide, "{row:?}");
    // The button stands under the words there, which have the whole width.
    let icon = gpui::px(60.0);
    assert!(name.size.width > row.size.width - icon, "{name:?} {row:?}");
}

#[gpui::test]
fn the_keys_reach_the_last_of_many_and_come_to_rest(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    let mut kept = f.kept.lock().unwrap();
    for n in 1..=30 {
        kept.add(f.ws, &format!("Page {n}"), "");
        let page = kept.docs.pop().unwrap();
        let id = page[0].summary.id;
        kept.put_in(id, vec![page]);
    }
    for n in 1..=30 {
        kept.add(f.ws, &format!("Kept {n}"), "");
    }
    drop(kept);
    let high = gpui::px(600.0);
    (f.o.cx).simulate_resize(gpui::size(gpui::px(900.0), high));
    f.at_bin();
    f.sees("ListItem", RAIDS_ROW);
    // A window that's drawn again and again would never get past this.
    f.keys("end");
    let last = f.o.cx.debug_bounds("bin-row-31").expect("shown");
    assert!(
        last.top() > gpui::px(0.0) && last.bottom() <= high,
        "{last:?}"
    );
    f.keys("home");
    let first = f.o.cx.debug_bounds("bin-row-0").expect("shown");
    assert!(first.top() > gpui::px(0.0), "{first:?}");
    // The list of docs, too.
    f.keys("escape end");
    let last = f.o.cx.debug_bounds("doc-Kept 30").expect("shown");
    assert!(last.bottom() <= high, "{last:?}");
}

#[gpui::test]
fn deleting_says_that_the_bin_keeps_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-delete");
    assert!(f.warns("It stays in the bin for 30 days"));
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn the_bin_can_be_walked(cx: &mut TestAppContext) {
    let mut f = two_deleted(cx, true);
    f.at_bin();
    f.can_be_walked("the bin");
}
