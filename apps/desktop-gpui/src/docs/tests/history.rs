//! The history of a page: its versions by day, what changed in each, and the way back.

use gpui::{TestAppContext, px, size};
use time::Duration;

use yapp_domain::{DocEdit, DocPictureId};
use yapp_protocol::gateway::ServerFrame;

use super::*;
use crate::rich_text::steps;

const THIRD: &str = "# Be kind\n\n- [x] Read this\n- [x] Say hi\n\nMore on [our site](https://a.example).\n\nBring snacks.";

impl Fx<'_> {
    /// Wait until version `n` is in the list and its row starts with `says`.
    pub(super) fn sees_version(&mut self, n: u32, says: &str) {
        let row: &'static str = format!("doc-version-{n}").leak();
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| cx.debug_bounds(row).is_some());
        assert!(came, "no version {n}: {:#?}", self.named());
        let rows = self.versions();
        assert!(
            rows.iter().any(|r| r.starts_with(says)),
            "{says}: {rows:#?}"
        );
    }

    /// The versions that are listed, as they're read out.
    fn versions(&mut self) -> Vec<String> {
        let nodes = a11y_tree::tree(self.o.cx).nodes.into_iter();
        let rows = nodes
            .filter(|n| n.role == "ListItem")
            .filter_map(|n| n.label);
        // Those of the page have no time.
        rows.filter(|label| label.contains(", ") || label.starts_with("Being written"))
            .collect()
    }

    /// Wait until the words over the version begin with `says`, as they're read out.
    fn sees_change(&mut self, says: &str) {
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let nodes = a11y_tree::tree(cx).nodes;
            let mut said = nodes.iter().filter(|n| n.role == "Status");
            said.any(|n| n.label.as_deref().is_some_and(|l| l.starts_with(says)))
        });
        assert!(came, "no {says:?}: {:#?}", self.named());
    }

    /// House rules has three versions: Ada's, Tom's from yesterday, and Mo's.
    fn has_three(&mut self) {
        let mut kept = self.kept.lock().unwrap();
        let second = RULES.replace("Say hi", "Say hello");
        kept.save(0, "Tom", "House rules".into(), second);
        kept.save(0, "Mo", "House rules".into(), THIRD.into());
        for (ix, days) in [(0, 20), (1, 1)] {
            kept.docs[0][ix].summary.changed_at -= Duration::days(days);
        }
    }

    /// The history of a page with [those](Self::has_three).
    fn at_three(&mut self) {
        self.has_three();
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Mo, just now");
        self.click("doc-House rules");
        self.sees("Heading", "Be kind");
        self.click("docs-history");
        self.sees_version(3, "Mo, Today, ");
        self.sees_change("Change 1 of ");
    }

    /// The same on a server where people type together.
    fn at_three_together(&mut self) {
        self.has_three();
        self.pretend_live();
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Mo, just now");
        self.click("doc-House rules");
        self.opened(true, 0, THIRD);
        self.at_the_history();
        self.sees_version(3, "Mo, Today, ");
        self.sees_change("Change 1 of ");
    }

    /// The history of a page that was `old` and is `new`, with what changed.
    fn at_change(&mut self, old: String, new: String) {
        {
            let mut kept = self.kept.lock().unwrap();
            kept.save(0, "Tom", "House rules".into(), old);
            kept.save(0, "Mo", "House rules".into(), new);
        }
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Mo, just now");
        self.click("doc-House rules");
        self.sees("Button", "History");
        self.click("docs-history");
        self.sees_version(3, "Mo, ");
        self.waits("doc-change-at");
    }

    /// The history of House rules, which Tom changed until it had `n` versions.
    fn at_many(&mut self, n: u32) {
        for n in 2..=n {
            let text = format!("Text {n}.");
            (self.kept.lock().unwrap()).save(0, "Tom", "House rules".into(), text);
        }
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Tom, just now");
        self.click("doc-House rules");
        self.sees("Paragraph", &format!("Text {n}."));
        self.click("docs-history");
        self.sees_version(n, "Tom, ");
    }

    /// The same where people type together, so it hears of what's written.
    fn at_many_together(&mut self, n: u32) {
        for n in 2..=n {
            let text = format!("Text {n}.");
            (self.kept.lock().unwrap()).save(0, "Tom", "House rules".into(), text);
        }
        self.pretend_live();
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Tom, just now");
        self.click("doc-House rules");
        self.opened(true, 0, &format!("Text {n}."));
        self.at_the_history();
        self.sees_version(n, "Tom, ");
        self.sees_change("Change 1 of ");
    }

    /// The wheel over the list, up with more than nothing. The pointer was there already, so the
    /// keys were used last.
    fn scrolls_versions(&mut self, by: f32) {
        let at = self.o.cx.debug_bounds("docs-list").unwrap().center();
        self.o.cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(by))),
            ..Default::default()
        });
        self.o.cx.run_until_parked();
    }

    fn version_row(&mut self, n: u32) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.o.cx.debug_bounds(format!("doc-version-{n}").leak())
    }

    fn waits(&mut self, what: &'static str) {
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| cx.debug_bounds(what).is_some());
        assert!(came, "no {what}: {:#?}", self.named());
    }

    /// The server says that the list of pages changed. It does so only to who asked for that.
    fn list_changes(&mut self) {
        let workspace_id = self.ws;
        let watched = self.shell(|s, _, cx| s.docs_page().unwrap().read(cx).watched());
        assert_eq!(watched, [workspace_id], "it isn't told of the list");
        self.said(ServerFrame::DocsChanged { workspace_id });
        self.o.cx.executor().advance_clock(A_MOMENT);
    }

    /// How much is gone through to draw what's on screen once.
    pub(super) fn steps(&mut self) -> usize {
        steps::of(|| {
            self.o.cx.update(|window, _| window.refresh());
            self.o.cx.run_until_parked();
        })
    }

    pub(super) fn is_narrow(&mut self) {
        let wide = px(crate::NARROWEST_WINDOW);
        self.o.cx.simulate_resize(size(wide, px(500.0)));
        self.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn versions_stand_by_day_and_the_newest_shows_what_changed(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    let rows = f.versions();
    assert_eq!(rows.len(), 3, "{rows:#?}");
    assert!(rows[0].ends_with(". The page now"), "{rows:#?}");
    assert!(rows[1].starts_with("Tom, Yesterday, "), "{rows:#?}");
    assert!(rows[2].ends_with(". Made the page"), "{rows:#?}");
    // The task that was done, and the paragraph that came.
    f.sees_change("Change 1 of 2. ");
    assert!(
        f.has("Paragraph", "Added: Bring snacks."),
        "{:#?}",
        f.named()
    );
    assert!(f.has("Note", "Was not done"), "{:#?}", f.named());
    assert!(!f.has("Button", "Restore"), "it's the page as it is");
}

#[gpui::test]
fn the_arrows_move_through_the_versions_and_show_each(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.keys("down");
    f.sees_change("Change 1 of 1. Say (removed: hi) (added: hello)");
    assert!(f.has("Button", "Restore"));
    f.keys("down");
    f.sees("ListItem", "Not done: Say hi");
    assert!(!f.has("Button", "The next change"), "nothing is before it");
    f.keys("up up");
    f.sees("Paragraph", "Added: Bring snacks.");
}

#[gpui::test]
fn enter_goes_into_the_version_and_a_press_on_a_row_back_to_the_list(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    let on = |f: &mut Fx| f.shell(|s, window, cx| s.docs_page().unwrap().read(cx).has_keys(window));
    f.keys("enter");
    assert_eq!(on(&mut f), (false, true), "in the version");
    f.click("doc-version-2");
    f.sees_change("Change 1 of 1. ");
    assert_eq!(on(&mut f), (true, false), "in the list");
    f.keys("down");
    f.sees("ListItem", "Not done: Say hi");
    assert_eq!(on(&mut f), (true, false), "and there they stay");
}

#[gpui::test]
fn the_buttons_go_from_change_to_change_and_round(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.click("doc-change-next");
    f.sees_change("Change 2 of 2. Added: Bring snacks.");
    f.click("doc-change-next");
    f.sees_change("Change 1 of 2. ");
    f.click("doc-change-before");
    f.sees_change("Change 2 of 2. ");
}

#[gpui::test]
fn the_page_can_be_read_without_its_changes(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.click("doc-show-page");
    f.sees("Paragraph", "Bring snacks.");
    assert!(!f.has("Button", "The next change"), "{:#?}", f.named());
    f.click("doc-version-2");
    f.sees("ListItem", "Not done: Say hello");
    f.click("doc-show-changes");
    f.sees_change("Change 1 of 1. ");
}

#[gpui::test]
fn a_page_with_one_version_says_what_will_be_here(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-history");
    f.sees_version(1, "Ada, Today, ");
    f.sees("Heading", "Be kind");
    assert!(f.o.says("The page as it is now"), "{:#?}", f.named());
    assert!(f.o.says("Each time someone changes the page"));
    for button in ["Restore", "The next change"] {
        assert!(!f.has("Button", button), "{button}: {:#?}", f.named());
    }
    assert!(f.o.cx.debug_bounds("doc-show-changes").is_none());
}

#[gpui::test]
fn in_a_narrow_window_the_list_is_first_and_then_the_version(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.is_narrow();
    assert!(f.o.cx.debug_bounds("doc-version-2").is_some());
    assert!(
        f.o.cx.debug_bounds("doc-reading").is_none(),
        "only the list"
    );
    f.click("doc-version-2");
    f.sees_change("Change 1 of 1. ");
    assert!(
        f.o.cx.debug_bounds("doc-version-2").is_none(),
        "only the version"
    );
    let wide = px(crate::NARROWEST_WINDOW);
    let buttons = [
        "docs-restore",
        "docs-copy",
        "doc-change-next",
        "doc-show-page",
    ];
    for button in buttons {
        let at = f.o.cx.debug_bounds(button).expect(button);
        assert!(
            at.right() <= wide && at.left() >= px(0.),
            "{button} is at {at:?}"
        );
    }
    f.keys("escape");
    f.sees("Heading", "History of House rules");
    assert!(
        f.o.cx.debug_bounds("doc-version-2").is_some(),
        "back in the list"
    );
    f.keys("up enter");
    f.sees("Paragraph", "Added: Bring snacks.");
    f.keys("escape escape");
    f.sees("Button", "History");
}

#[gpui::test]
fn the_list_and_the_version_are_one_stop_each_for_tab(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    let on = |f: &mut Fx| f.shell(|s, window, cx| s.docs_page().unwrap().read(cx).has_keys(window));
    assert_eq!(on(&mut f), (true, false), "the list has the keys first");
    let mut stops = Vec::new();
    for _ in 0..40 {
        f.keys("tab");
        stops.push(on(&mut f));
    }
    let first = stops.iter().position(|at| at.0).expect("it comes round");
    let round = &stops[..=first];
    assert_eq!(round.iter().filter(|at| at.1).count(), 1, "{round:?}");
}

#[gpui::test]
fn what_is_being_written_now_is_over_the_versions(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.kept.lock().unwrap().typing = true;
    f.at_rules();
    f.click("docs-history");
    f.sees_version(1, "Being written now");
    assert!(!f.versions()[1].contains("The page now"));
    assert!(!f.has("Button", "Restore"));
    f.keys("down");
    f.sees("Button", "Restore");
}

#[gpui::test]
fn who_may_no_longer_change_the_page_is_led_out_of_its_history(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    f.sees("Paragraph", "Added: Bring snacks.");
    f.kept.lock().unwrap().may_write = false;
    f.list_changes();
    f.gone("Paragraph", "Added: Bring snacks.");
    f.gone("Heading", "History of House rules");
    assert!(f.versions().is_empty(), "{:#?}", f.named());
}

#[gpui::test]
fn who_the_open_page_says_may_only_read_is_led_out_as_well(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    f.keys("down down");
    f.sees("ListItem", "Not done: Say hi");
    // The page is over then, and opened anew it's only to read.
    f.opened(false, 0, THIRD);
    f.gone("ListItem", "Not done: Say hi");
    f.sees("Paragraph", "Bring snacks.");
    assert!(f.versions().is_empty(), "{:#?}", f.named());
}

#[gpui::test]
fn the_list_is_heard_of_in_a_history_and_while_its_beside_the_page(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    let watched = |f: &mut Fx| f.shell(|s, _, cx| s.docs_page().unwrap().read(cx).watched());
    assert_eq!(watched(&mut f), [f.ws]);
    f.keys("escape");
    f.gone("Heading", "History of House rules");
    assert_eq!(watched(&mut f), [f.ws], "the pages stand beside it");
    f.click("docs-tree-button");
    assert_eq!(watched(&mut f), []);
}

#[gpui::test]
fn a_version_that_is_gone_says_so_and_can_be_tried_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.kept.lock().unwrap().docs[0].remove(0);
    f.keys("down");
    // What it's compared with is gone, and it is there itself.
    f.sees("ListItem", "Not done: Say hello");
    assert!(f.has("Button", "Restore"));
    f.keys("down");
    f.waits("docs-retry-inside");
    f.click("docs-retry-inside");
    let went = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        cx.debug_bounds("doc-version-1").is_none()
    });
    assert!(went, "still listed: {:#?}", f.versions());
    assert_eq!(f.versions().len(), 2);
}

#[gpui::test]
fn a_new_version_joins_the_open_list_and_the_keys_stay(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    f.keys("down");
    f.sees_change("Change 1 of 1. ");
    f.meanwhile("All new.");
    f.list_changes();
    f.sees_version(4, "Tom, Today, ");
    f.sees_change("Change 1 of 1. Say (removed: hi) (added: hello)");
}

#[gpui::test]
fn an_emptied_page_shows_what_went_and_says_that_its_empty(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.meanwhile("");
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Button", "History");
    f.click("docs-history");
    f.sees_change("Change 1 of 1. Removed: Be kind");
    f.click("doc-show-page");
    f.gone("Heading", "Removed: Be kind");
    assert!(f.o.says("The page had nothing in it."));
}

#[gpui::test]
fn holding_an_arrow_down_ends_at_the_version_the_keys_are_on(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        for n in 2..=30 {
            kept.save(0, "Tom", "House rules".into(), format!("Text {n}."));
        }
    }
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Paragraph", "Text 30.");
    f.click("docs-history");
    f.sees_version(30, "Tom, ");
    f.keys(&["down"; 20].join(" "));
    f.click("doc-show-page");
    f.sees("Paragraph", "Text 10.");
}

/// It has less under it than the room the keys want: asking for that again at every draw, the
/// window drew for ever and this test had no end.
#[gpui::test]
fn the_oldest_version_comes_into_sight_and_the_window_rests(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        for n in 2..=40 {
            kept.save(0, "Tom", "House rules".into(), format!("Text {n}."));
        }
    }
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Paragraph", "Text 40.");
    f.click("docs-history");
    f.sees_version(40, "Tom, ");
    f.keys("end");
    let oldest = f.o.cx.debug_bounds("doc-version-1").expect("it's drawn");
    let height = f.o.cx.update(|window, _| window.viewport_size().height);
    assert!(oldest.bottom() <= height, "{oldest:?} of {height}");
}

#[gpui::test]
fn what_its_compared_with_can_be_tried_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    let first = f.kept.lock().unwrap().docs[0].remove(0);
    f.keys("down");
    f.waits("doc-changes-retry");
    assert!(f.has("ListItem", "Not done: Say hello"), "the page is here");
    f.kept.lock().unwrap().docs[0].insert(0, first);
    f.click("doc-changes-retry");
    f.sees_change("Change 1 of 1. Say (removed: hi) (added: hello)");
    assert!(f.o.cx.debug_bounds("doc-changes-retry").is_none());
}

#[gpui::test]
fn what_is_being_written_is_asked_for_each_time_the_keys_come_to_it(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let write = |f: &Fx, text: &str| f.kept.lock().unwrap().docs[0][0].text = text.into();
    f.kept.lock().unwrap().typing = true;
    write(&f, "One.");
    f.at_docs();
    f.click("doc-House rules");
    f.sees("Paragraph", "One.");
    f.click("docs-history");
    f.sees_version(1, "Being written now");
    f.waits("doc-reading");
    f.keys("down");
    f.sees("Button", "Restore");
    write(&f, "One. And two.");
    f.keys("up");
    f.gone("Button", "Restore");
    f.click("doc-show-page");
    f.sees("Paragraph", "One. And two.");
}

#[gpui::test]
fn a_picture_in_place_of_another_is_said_of_both(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let page = |n: u128| {
        let id = DocPictureId::from_uuid(uuid::Uuid::from_u128(n));
        format!("Look:\n\n![The door](yapp:{id})\n\nEnd.")
    };
    f.at_change(page(7), page(8));
    for says in ["This picture was taken out", "This picture is new"] {
        assert!(f.has("Note", says), "{says}: {:#?}", f.named());
    }
}

#[gpui::test]
fn the_newest_version_can_be_put_back_once_more_is_typed(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    assert!(!f.has("Button", "Restore"), "it's the page as it is");
    f.elsewhere(1, DocEdit::replacing(0, 0, "Typed "));
    assert!(f.has("Button", "Restore"), "{:#?}", f.named());
    assert!(f.versions()[0].starts_with("Being written now"));
}

#[gpui::test]
fn a_change_far_down_in_long_code_is_what_comes_into_view(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let page = |last: &str| {
        let lines: String = (0..200).map(|i| format!("line {i}\n")).collect();
        format!("```\n{lines}{last}\n```\n\nEnd.")
    };
    f.at_change(page("old"), page("new"));
    let view = f.o.cx.debug_bounds("doc-reading").unwrap();
    let code = f.o.cx.debug_bounds("doc-change-1").unwrap();
    assert!(code.size.height > view.size.height * 2., "it's a long one");
    assert!(
        code.bottom() > view.top() && code.bottom() <= view.bottom(),
        "its end is at {:?}, in {view:?}",
        code.bottom()
    );
}

/// Drawing a page with its changes takes a few steps for each of its letters, however many
/// changes there are.
fn draws_in_few_steps(cx: &mut TestAppContext, old: String, new: String) {
    let letters = old.len() + new.len();
    let mut f = gamers(cx, true);
    f.at_change(old, new);
    let steps = f.steps();
    assert!(steps > 0, "it's counted");
    assert!(steps <= letters * 5, "{steps} for {letters} letters");
}

#[gpui::test]
fn code_with_every_other_line_changed_is_soon_drawn(cx: &mut TestAppContext) {
    let code = |w: &str| {
        let line = |i: usize| match i % 2 {
            0 => format!("{w}line {i}\n"),
            _ => format!("same {i}\n"),
        };
        format!("```\n{}```", (0..1900).map(line).collect::<String>())
    };
    draws_in_few_steps(cx, code("a"), code("b"));
}

#[gpui::test]
fn code_that_was_moved_in_is_soon_drawn(cx: &mut TestAppContext) {
    let code = |w: &str| {
        let lines = (0..400).map(|i| format!("{w}line of code {i};\n"));
        format!("```\n{}```", lines.collect::<String>())
    };
    draws_in_few_steps(cx, code(""), code("    "));
}

#[gpui::test]
fn a_long_paragraph_with_every_other_word_changed_is_soon_drawn(cx: &mut TestAppContext) {
    let page = |w: &str| {
        let words = (0..950).map(|i| format!("{w}{} {}{i} ", i % 7, "stayhere".repeat(5)));
        words.collect::<String>()
    };
    draws_in_few_steps(cx, page("aa"), page("bb"));
}

#[gpui::test]
fn a_page_where_too_much_changed_says_so(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let page = |w: &str| {
        let words = (0..2800).map(|i| format!("{w}{} stayhere{i} ", i % 7));
        words.collect::<String>()
    };
    f.at_change(page("aa"), page("bb"));
    let says = "So much changed here that more may be marked as new than is.";
    assert!(f.o.says(says), "{:#?}", f.versions());
}

#[gpui::test]
fn the_menu_of_a_row_opens_its_history(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.has_three();
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Mo, just now");
    f.keys("shift-f10");
    f.click("menu: History");
    f.sees_version(3, "Mo, Today, ");
    assert!(f.has("Heading", "History of House rules"));
    f.keys("down");
    f.sees_change("Change 1 of 1. ");
    // The page is under it, and the list under that.
    f.keys("escape");
    f.sees("Paragraph", "Bring snacks.");
    f.keys("escape");
    f.sees("TreeItem", "House rules. Mo, just now");
}

#[gpui::test]
fn a_folder_has_no_history(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("shift-f10");
    assert!(f.has("MenuItem", "History"), "{:#?}", f.named());
    f.keys("escape down shift-f10");
    assert!(f.has("MenuItem", "Rename"), "{:#?}", f.named());
    assert!(!f.has("MenuItem", "History"), "{:#?}", f.named());
}

#[gpui::test]
fn whats_new_after_the_connection_was_gone_is_in_the_open_history(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three_together();
    f.meanwhile("All new.");
    f.shell(|s, _, cx| s.docs_connected(cx));
    f.sees_version(4, "Tom, Today, ");
}

#[gpui::test]
fn a_press_on_a_name_chooses_the_version_like_the_rest_of_its_row(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.click("doc-row-by: Tom");
    f.sees_change("Change 1 of 1. Say (removed: hi) (added: hello)");
    assert!(f.has("Button", "Tom’s profile"), "over the version");
    assert!(f.has("Button", "Restore"));
}

#[gpui::test]
fn many_names_in_a_row_stay_long_enough_to_read(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.has_three();
    {
        let mut kept = f.kept.lock().unwrap();
        let last = &mut kept.docs[0][2].summary;
        let names = ["Christina Vale", "Tom", "Dominic Ash", "Evangeline Moss"];
        last.authors = names.map(person).to_vec();
        last.more_authors = 2;
        let before = &mut kept.docs[0][1].summary;
        before.authors = ["Josephine Hall", "Mo", "Kim"].map(person).to_vec();
        before.more_authors = 3;
    }
    f.click("open-docs");
    f.sees(
        "TreeItem",
        "House rules. Christina Vale, Tom, Dominic Ash, Evangeline Moss +2, just now",
    );
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    f.click("docs-history");
    f.sees_version(
        3,
        "Christina Vale, Tom, Dominic Ash, Evangeline Moss and 2 more, ",
    );
    let wide = |f: &mut Fx, name: &str| {
        let name = format!("doc-row-by: {name}").leak();
        f.o.cx.debug_bounds(name).map(|at| f32::from(at.size.width))
    };
    // Beside "Now" there's room for one, and in the next row for two.
    assert!(wide(&mut f, "Christina Vale").unwrap() > 40.0);
    assert_eq!(wide(&mut f, "Tom"), None, "it's one of the others");
    assert!(wide(&mut f, "Josephine Hall").unwrap() > 40.0);
    assert!(wide(&mut f, "Mo").unwrap() > 15.0, "a short one is whole");
    assert_eq!(wide(&mut f, "Kim"), None);
    (f.o.cx).simulate_resize(size(px(1000.0), px(700.0)));
    f.o.cx.run_until_parked();
    assert!(wide(&mut f, "Christina Vale").unwrap() > 40.0);
    assert!(wide(&mut f, "Josephine Hall").unwrap() > 40.0);
    assert_eq!(wide(&mut f, "Mo"), None);
}

#[gpui::test]
fn a_history_that_couldnt_be_had_comes_once_the_connection_is_back(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.kept.lock().unwrap().broken = true;
    f.click("docs-history");
    f.waits("docs-retry-inside");
    f.kept.lock().unwrap().broken = false;
    f.shell(|s, _, cx| s.docs_connected(cx));
    f.sees_version(1, "Ada, Today, ");
}

#[gpui::test]
fn of_many_versions_only_those_in_sight_are_drawn(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many(200);
    let drawn = f.versions().len();
    assert!((20..60).contains(&drawn), "{drawn}");
    f.keys("end");
    assert!(f.version_row(1).is_some() && f.version_row(200).is_none());
    assert!(f.versions().len() < 60);
}

/// The one the keys are on may be scrolled away from: its menu brings it back.
#[gpui::test]
fn scrolled_away_from_it_stays_so_until_the_menu_key(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many(80);
    f.keys("down");
    f.scrolls_versions(-1500.0);
    assert!(f.version_row(79).is_none(), "it's out of sight");
    f.keys("shift-f10");
    assert!(f.version_row(79).is_some());
}

#[gpui::test]
fn every_version_the_keys_go_to_is_all_in_sight(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many(80);
    let walks = [
        (1080.0, "down"),
        (613.3, "up"),
        (613.3, "down"),
        (747.7, "up"),
    ];
    for (high, key) in walks {
        (f.o.cx).simulate_resize(size(px(1500.0), px(high)));
        let first = if key == "down" { "home" } else { "end" };
        f.keys(first);
        for step in 0..80 {
            let n = if key == "down" { 80 - step } else { step + 1 };
            let at = f.version_row(n).expect("it's drawn");
            let is_in = at.top() >= px(40.0) && at.bottom() <= px(high);
            assert!(is_in, "{key} to {n}: {at:?} of {high}");
            f.keys(key);
        }
    }
}

#[gpui::test]
fn the_version_the_keys_are_on_stays_in_sight_in_a_lower_window(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many(80);
    (f.o.cx).simulate_resize(size(px(1500.0), px(1000.0)));
    f.keys(&["down"; 25].join(" "));
    (f.o.cx).simulate_resize(size(px(1500.0), px(500.0)));
    f.o.cx.run_until_parked();
    let at = f.version_row(55).expect("it's drawn");
    assert!(at.bottom() <= px(500.0), "{at:?}");
}

#[gpui::test]
fn everyone_who_wrote_the_open_version_is_named_over_it_at_every_width(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.has_three();
    let names = ["Christina Valentine", "Dominic Ashworth", "Evangeline Moss"];
    {
        let mut kept = f.kept.lock().unwrap();
        let last = &mut kept.docs[0][2].summary;
        last.authors = names.map(person).to_vec();
        last.more_authors = 5;
    }
    f.click("open-docs");
    f.sees(
        "TreeItem",
        "House rules. Christina Valentine, Dominic Ashworth, Evangeline Moss +5, just now",
    );
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    f.click("docs-history");
    f.sees_version(
        3,
        "Christina Valentine, Dominic Ashworth, Evangeline Moss and 5 more, ",
    );
    f.sees_change("Change 1 of ");
    for wide in [1500.0, 1000.0, 560.0] {
        (f.o.cx).simulate_resize(size(px(wide), px(700.0)));
        f.o.cx.run_until_parked();
        if wide < 900.0 {
            f.click("doc-version-3");
        }
        let under = f.o.cx.debug_bounds("doc-version-names").unwrap();
        assert!(under.right() <= px(wide), "{wide}: {under:?}");
        for name in names {
            let at = f.o.cx.debug_bounds(format!("doc-by: {name}").leak());
            let at = at.expect(name);
            let is_in = at.right() <= under.right() && at.bottom() <= under.bottom();
            assert!(is_in && at.size.width > px(40.0), "{wide}, {name}: {at:?}");
        }
    }
}

/// Also when it's the one they're on already.
#[gpui::test]
fn the_keys_bring_back_the_version_they_go_to_after_scrolling_away(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many(80);
    f.scrolls_versions(-1500.0);
    assert!(f.version_row(80).is_none(), "it's out of sight");
    f.keys("home");
    assert!(f.version_row(80).is_some(), "home");
    f.keys("end");
    f.scrolls_versions(3000.0);
    assert!(f.version_row(1).is_none(), "it's out of sight");
    f.keys("end");
    assert!(f.version_row(1).is_some(), "end");
    f.scrolls_versions(3000.0);
    let has_keys =
        |f: &mut Fx| f.shell(|s, window, cx| s.docs_page().unwrap().read(cx).has_keys(window).0);
    f.keys("tab");
    assert!(!has_keys(&mut f));
    assert!(f.version_row(1).is_none(), "nothing went to it");
    f.keys("shift-tab");
    assert!(has_keys(&mut f));
    assert!(f.version_row(1).is_some(), "tab");
}

#[gpui::test]
fn someone_who_starts_to_write_doesnt_scroll_the_versions_back(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many_together(80);
    f.keys("home");
    f.scrolls_versions(-1500.0);
    let before = f.version_row(40).expect("it's drawn").top();
    f.elsewhere(1, DocEdit::replacing(0, 0, "Typed "));
    assert!(f.version_row(80).is_none(), "it's still out of sight");
    let after = f.version_row(40).expect("it's drawn").top();
    assert!((after - before).abs() < px(80.0), "{before:?} {after:?}");
    f.keys("home");
    assert!(f.versions()[0].starts_with("Being written now"));
}

/// The keys are on the newest, over which another comes.
#[gpui::test]
fn in_sight_the_version_stays_so_as_someone_starts_to_write(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_many_together(80);
    let list = f.o.cx.debug_bounds("docs-list").unwrap();
    let last = (1..80).rev().find(|n| {
        f.keys("down");
        f.version_row(*n).expect("it's drawn").bottom() > list.bottom() - px(20.0)
    });
    let last = last.expect("the keys are at the bottom of the list");
    f.elsewhere(1, DocEdit::replacing(0, 0, "Typed "));
    let list = f.o.cx.debug_bounds("docs-list").unwrap();
    let at = f.version_row(last).expect("it's drawn");
    assert!(at.bottom() <= list.bottom(), "{at:?} in {list:?}");
    f.keys("home");
    assert!(f.versions()[0].starts_with("Being written now"));
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn the_history_can_be_walked(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_three();
    f.can_be_walked("the history");
}
