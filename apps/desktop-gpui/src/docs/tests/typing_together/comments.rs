//! Comments beside a page people type in, through the whole app.

use gpui::{TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_domain::{DocCommentId, DocEdit};
use yapp_protocol::docs_comments::{DocCommentDto, DocCommentsResponse, DocThreadDto};
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::http::UserDto;

use super::super::{Fx, RULES};
use super::at_rules_live;
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::person;

/// Where "kind" is in House rules, in characters.
const KIND: (usize, usize) = (5, 9);

fn comment(by: &UserDto, text: &str) -> DocCommentDto {
    DocCommentDto {
        id: DocCommentId::new(),
        author: Some(by.clone()),
        text: text.into(),
        at: OffsetDateTime::now_utc(),
        may_delete: false,
    }
}

/// `by` said `text` about "kind".
pub(super) fn about_kind(by: &UserDto, text: &str) -> DocThreadDto {
    let first = comment(by, text);
    DocThreadDto {
        id: first.id,
        at: Some(DocSelection {
            from: KIND.0,
            to: KIND.1,
        }),
        words: "kind".into(),
        done_at: None,
        done_by: None,
        comments: vec![first],
    }
}

/// House rules, open for typing together on a server with comments, which has these.
pub(super) fn with_comments(
    cx: &mut TestAppContext,
    may_change: bool,
    threads: Vec<DocThreadDto>,
) -> Fx<'_> {
    let mut f = at_rules_live(cx, may_change);
    f.o.cx.simulate_resize(size(px(1300.), px(900.)));
    let client = f.client();
    {
        let mut kept = f.kept.lock().unwrap();
        (kept.threads, kept.you) = (threads, Some(client.user().clone()));
    }
    f.said_something();
    f
}

impl Fx<'_> {
    /// The server says that there's something new among the comments, and is asked.
    fn said_something(&mut self) {
        let (client, id) = (self.client(), self.rules().id);
        let threads = self.kept.lock().unwrap().threads.clone();
        client.pretend_doc_comments(id, DocCommentsResponse { number: 0, threads });
        self.o.cx.run_until_parked();
    }

    /// The server has so many threads, and says so.
    fn come(&mut self, threads: usize) {
        let kept = self.kept.clone();
        let came = run_jobs_until(&self.o.rt, self.o.cx, |_| {
            kept.lock().unwrap().threads.len() == threads
        });
        assert!(came, "{:#?}", self.named());
        self.said_something();
    }

    /// The server's first thread is so, and it says so.
    fn comes_to_be(&mut self, so: impl Fn(&DocThreadDto) -> bool) {
        let kept = self.kept.clone();
        let came = run_jobs_until(&self.o.rt, self.o.cx, |_| {
            so(&kept.lock().unwrap().threads[0])
        });
        assert!(came, "{:#?}", self.named());
        self.said_something();
        self.is_answered();
    }

    /// What was asked for here is answered, which may take longer than hearing that it's done.
    /// Until then the box of an answer is still open, and Done and Reopen do nothing.
    fn is_answered(&mut self) {
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let answered = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let comments = page.read_with(cx, |p, cx| p.comments_for_tests(cx));
            comments.is_some_and(|c| c.read_with(cx, |c, _| !c.is_waiting()))
        });
        assert!(answered, "{:#?}", self.named());
    }

    /// Something of the page's text is selected, from one character to another.
    fn selects(&mut self, from: usize, to: usize) {
        self.shell(|s, _, cx| {
            let page = s.docs_page().unwrap().clone();
            let editor = page.read(cx).editor_for_tests(cx).unwrap();
            editor.update(cx, |e, cx| e.select_these(from, to, cx));
        });
    }

    /// Where the words with comments are.
    fn tinted(&mut self) -> Vec<(usize, usize)> {
        self.shell(|s, _, cx| {
            let editor = s.docs_page().unwrap().read(cx).editor_for_tests(cx);
            let noted = editor.unwrap().read(cx).noted().to_vec();
            noted.iter().map(|n| (n.words.start, n.words.end)).collect()
        })
    }

    /// The words of one comment are marked as the ones you look at.
    fn looks_at_one(&mut self) -> bool {
        self.shell(|s, _, cx| {
            let editor = s.docs_page().unwrap().read(cx).editor_for_tests(cx);
            editor.unwrap().read(cx).noted().iter().any(|n| n.is_chosen)
        })
    }

    /// What's in the box called `label`.
    fn in_box(&mut self, label: &str) -> Option<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let mut boxes = tree.nodes.iter();
        let field = boxes.find(|n| n.label.as_deref() == Some(label) && n.value.is_some())?;
        field.value.clone()
    }

    /// The comment was answered, which may take longer than hearing that it's there.
    fn box_is_free(&mut self) {
        let is_free = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let nodes = a11y_tree::tree(cx).nodes;
            let mut boxes = nodes.iter();
            boxes.any(|n| {
                n.label.as_deref() == Some("Write a comment") && n.value.as_deref() == Some("")
            })
        });
        assert!(is_free, "{:#?}", self.named());
    }

    fn sees_text(&mut self, of: &str) {
        let found = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let nodes = a11y_tree::tree(cx).nodes;
            nodes
                .iter()
                .any(|n| n.label.as_deref().is_some_and(|l| l.contains(of)))
        });
        assert!(found, "nothing says {of:?}: {:#?}", self.named());
    }
}

#[gpui::test]
fn what_others_said_stands_beside_the_page_and_its_words_are_marked(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.sees("Button", "Show the comments, 1 open");
    assert_eq!(f.tinted(), [KIND], "also while they're hidden");
    f.click("docs-comments");
    f.sees("Article", "Mira, just now: To whom?");
    assert!(f.has("Button", "Go to “kind”"), "{:#?}", f.named());
    // The mark stays on its words while others write.
    f.elsewhere(1, DocEdit::replacing(0, 0, "Hi! "));
    assert_eq!(f.tinted(), [(KIND.0 + 4, KIND.1 + 4)]);
    f.click("docs-comments");
    assert!(!f.has("Complementary", "Comments"));
}

#[gpui::test]
fn an_older_server_has_no_comments(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    assert!(f.o.cx.debug_bounds("docs-comments").is_none());
    f.keys("cmd-shift-k");
    assert!(!f.has("Complementary", "Comments"));
}

#[gpui::test]
fn a_comment_is_about_the_words_that_were_selected(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.selects(KIND.0, KIND.1);
    f.keys("cmd-shift-k");
    f.types("To whom?");
    f.keys("enter");
    f.come(1);
    f.sees_text(": To whom?");
    {
        let kept = f.kept.lock().unwrap();
        let at = kept.threads[0].at.unwrap();
        assert_eq!((at.from, at.to), KIND);
        assert_eq!(kept.threads[0].words, "kind");
    }
    f.box_is_free();
    assert_eq!(f.page(), RULES, "nothing went into the page");
}

#[gpui::test]
fn with_nothing_selected_a_comment_is_about_the_page(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.click("docs-comments");
    f.sees(
        "Status",
        "No comments yet. Select some words in the page to comment on them.",
    );
    f.types("Good page");
    f.click("doc-comment-send");
    f.come(1);
    f.sees_text(": Good page");
    assert_eq!(f.kept.lock().unwrap().threads[0].at, None);
}

#[gpui::test]
fn who_may_only_read_comments_on_what_they_selected(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, false, Vec::new());
    // Its first line, as it reads.
    let line = a11y_tree::tree(f.o.cx);
    assert!(line.has("Heading", "Be kind"), "{:#?}", f.named());
    f.shell(|s, _, cx| {
        let page = s.docs_page().unwrap().clone();
        let comments = page.read(cx).comments_for_tests(cx).unwrap();
        comments.update(cx, |c, cx| c.about_read("Be kind", cx));
    });
    f.click("docs-comments");
    f.types("Yes");
    f.keys("enter");
    f.come(1);
    f.sees_text(": Yes");
    let at = f.kept.lock().unwrap().threads[0].at.unwrap();
    assert_eq!((at.from, at.to), (2, 9));
}

#[gpui::test]
fn an_answer_goes_in_its_thread_and_done_puts_it_away(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.click("docs-comments");
    f.sees("Article", "Mira, just now: To whom?");
    f.click("doc-thread-answer");
    f.types("Everyone");
    f.keys("enter");
    f.comes_to_be(|t| t.comments.len() == 2);
    f.sees_text(": Everyone");
    assert_eq!(f.kept.lock().unwrap().threads[0].comments.len(), 2);
    f.click("doc-thread-done");
    f.comes_to_be(|t| t.done_at.is_some());
    f.sees("Button", "Show 1 done");
    assert!(f.tinted().is_empty(), "a closed one has no mark");
    assert!(!f.has("Article", "Mira, just now: To whom?"));
    f.click("doc-comments-done");
    f.sees("Article", "Mira, just now: To whom?");
    f.click("doc-thread-reopen");
    f.comes_to_be(|t| t.done_at.is_none());
    f.gone("Button", "Hide 1 done");
    assert_eq!(f.tinted().len(), 1);
}

#[gpui::test]
fn deleting_a_comment_asks_first_and_says_what_goes_with_it(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut thread = about_kind(&mira, "To whom?");
    thread.comments[0].may_delete = true;
    thread.comments.push(comment(&mira, "Hello?"));
    let mut f = with_comments(cx, true, vec![thread]);
    f.click("docs-comments");
    f.sees("Article", "Mira, just now: Hello?");
    f.click("doc-comment-delete");
    assert!(f.warns("The answer to it goes too."), "{:#?}", f.named());
    assert_eq!(f.kept.lock().unwrap().threads.len(), 1);
    f.keys("enter");
    f.come(0);
    f.gone("Article", "Mira, just now: Hello?");
}

#[gpui::test]
fn what_may_have_been_sent_stays_until_its_seen(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.kept.lock().unwrap().lost = true;
    f.click("docs-comments");
    f.types("Good page");
    f.keys("enter");
    f.sees(
        "Alert",
        "The server didn’t answer. Your comment may be there already.",
    );
    assert_eq!(f.in_box("Write a comment").as_deref(), Some("Good page"));
    assert_eq!(f.kept.lock().unwrap().threads.len(), 1, "it's there once");
    f.said_something();
    f.sees_text(": Good page");
    assert_eq!(f.in_box("Write a comment").as_deref(), Some(""));
    f.gone(
        "Alert",
        "The server didn’t answer. Your comment may be there already.",
    );
}

#[gpui::test]
fn a_comment_that_isnt_sent_is_there_when_you_come_back(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.click("docs-comments");
    f.types("Half a thought");
    f.shell(|s, window, cx| {
        let page = s.docs_page().unwrap().clone();
        page.update(cx, |p, cx| p.go_back(window, cx));
    });
    assert!(!f.has("Complementary", "Comments"));
    f.click("doc-House rules");
    f.sees("Complementary", "Comments");
    assert_eq!(
        f.in_box("Write a comment").as_deref(),
        Some("Half a thought")
    );
}

#[gpui::test]
fn words_deleted_before_its_sent_are_asked_for_again(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.selects(KIND.0, KIND.1);
    f.keys("cmd-shift-k");
    f.types("To whom?");
    f.elsewhere(1, DocEdit::replacing(KIND.0, KIND.1 - KIND.0, ""));
    f.keys("enter");
    f.sees_text("aren’t in the page any more");
    assert_eq!(f.in_box("Write a comment").as_deref(), Some("To whom?"));
    assert!(f.kept.lock().unwrap().threads.is_empty());
    // It can be about the page instead.
    f.click("doc-comment-about-page");
    f.click("doc-comment-send");
    f.come(1);
}

#[gpui::test]
fn someone_is_named_from_a_list_and_you_hear_if_they_cant_see_it(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.click("docs-comments");
    f.types("@to");
    f.sees("ListBoxOption", "Tom, @tom");
    f.keys("enter");
    assert_eq!(f.in_box("Write a comment").as_deref(), Some("@tom "));
    assert!(!f.has("ListBoxOption", "Tom, @tom"));
    // Escape closes the list first, and the text stays.
    f.types("@t");
    f.sees("ListBoxOption", "Tom, @tom");
    f.keys("escape");
    assert!(!f.has("ListBoxOption", "Tom, @tom"));
    f.types("om and @jonas");
    f.keys("enter");
    f.sees("Status", "Jonas can’t see this page, so they aren’t told.");
}

#[gpui::test]
fn what_someone_you_blocked_said_is_folded_until_you_ask(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "Boo")]);
    f.client().pretend_blocked(mira.id);
    f.click("docs-comments");
    f.sees(
        "Article",
        "Mira, just now: comment from someone you blocked",
    );
    f.click("doc-comment-show");
    f.sees("Article", "Mira, just now: Boo");
}

#[gpui::test]
fn the_comments_fit_in_every_window(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.click("docs-comments");
    f.sees("Article", "Mira, just now: To whom?");
    for wide in (560..=1400).step_by(40) {
        let wide = px(wide as f32);
        f.o.cx.simulate_resize(size(wide, px(600.)));
        f.o.cx.run_until_parked();
        let page = f.o.cx.debug_bounds("doc-live").unwrap();
        let beside = f.o.cx.debug_bounds("doc-comments").unwrap();
        assert!(beside.right() <= wide, "{beside:?} in {wide}");
        assert!(!page.intersects(&beside), "{page:?} and {beside:?}, {wide}");
        assert!(
            page.size.width > px(250.) && page.size.height > px(150.),
            "{page:?}, {wide}"
        );
        for button in ["docs-comments", "docs-more", "doc-comment-send"] {
            let at = f.o.cx.debug_bounds(button).expect(button);
            assert!(
                at.right() <= wide,
                "{button} ends at {:?} of {wide}",
                at.right()
            );
        }
    }
}

#[gpui::test]
fn an_answer_in_a_thread_thats_deleted_isnt_lost(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.click("docs-comments");
    f.click("doc-thread-answer");
    f.types("Everyone");
    f.kept.lock().unwrap().threads.clear();
    f.said_something();
    assert_eq!(f.in_box("Write a comment").as_deref(), Some("Everyone"));
    assert_eq!(f.in_box("Write an answer"), None);
    let why = "The comment you were answering was deleted. What you wrote is here.";
    f.sees("Alert", why);
    f.types("!");
    assert!(!f.has("Alert", why), "once you write on");
}

#[gpui::test]
fn a_thread_closed_elsewhere_isnt_marked_any_more(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    // The caret is in its words: that's the one you came for.
    f.selects(KIND.0 + 1, KIND.0 + 1);
    f.click("docs-comments");
    assert!(f.looks_at_one());
    f.kept.lock().unwrap().threads[0].done_at = Some(OffsetDateTime::now_utc());
    f.said_something();
    assert!(f.tinted().is_empty(), "{:?}", f.tinted());
    f.sees("Button", "Show 1 done");
}

#[gpui::test]
fn no_words_stand_out_once_the_comments_are_hidden(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.click("docs-comments");
    assert!(!f.looks_at_one(), "the caret is elsewhere");
    f.click("doc-comment-words");
    assert!(f.looks_at_one());
    f.click("docs-comments");
    assert!(!f.looks_at_one());
    assert_eq!(f.tinted(), [KIND], "they're still marked");
}

#[gpui::test]
fn a_mention_in_a_comment_opens_that_comment_from_activity(cx: &mut TestAppContext) {
    let ada = person("Ada");
    let threads = vec![about_kind(&ada, "To whom?"), about_kind(&ada, "@offline?")];
    let wanted = threads[1].id;
    let mut f = with_comments(cx, true, threads);
    f.at_the_mention(Some(wanted));
    assert_eq!(f.number(), 1);
    f.keys("enter");
    f.opened(true, 0, RULES);
    f.said_something();
    f.sees("Complementary", "Comments");
    f.sees("Article", "Ada, just now: @offline?");
    let chosen = f.shell(|s, _, cx| {
        let editor = s.docs_page().unwrap().read(cx).editor_for_tests(cx);
        let noted = editor.unwrap().read(cx).noted().to_vec();
        let chosen = noted.into_iter().find(|n| n.is_chosen);
        chosen.map(|n| n.id)
    });
    assert_eq!(chosen, Some(wanted));
    assert_eq!(f.number(), 0, "it's seen");
}

/// House rules with the comments shown, and two threads: Mira's, which you may delete, and
/// under it Tom's. The server does what it's asked and is slow to say so.
fn two_threads_and_slow(cx: &mut TestAppContext) -> Fx<'_> {
    let mut first = about_kind(&person("Mira"), "To whom?");
    first.comments[0].may_delete = true;
    let mut second = about_kind(&person("Tom"), "And why?");
    second.comments[0].may_delete = true;
    let mut f = with_comments(cx, true, vec![first, second]);
    f.click("docs-comments");
    f.sees("Article", "Tom, just now: And why?");
    f.slow();
    f
}

/// Whether the button `label` says that it has to wait.
fn waits(f: &mut Fx<'_>, label: &str) -> bool {
    let tree = a11y_tree::tree(f.o.cx);
    tree.labelled(label).description.as_deref() == Some("Waiting for the server")
}

#[gpui::test]
fn done_on_one_thread_and_at_once_on_another_both_arrive(cx: &mut TestAppContext) {
    let mut f = two_threads_and_slow(cx);
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[1].done_at.is_some());
    // It's folded away, and Mira's is the only one left to press.
    f.said_something();
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[0].done_at.is_some());
    f.answers();
    f.comes_to_be(|t| t.done_at.is_some());
    f.sees("Button", "Show 2 done");
    assert!(a11y_tree::tree(f.o.cx).with_role("Alert").is_empty());
}

#[gpui::test]
fn a_thread_that_waits_says_so_and_its_buttons_do_nothing(cx: &mut TestAppContext) {
    let mut f = two_threads_and_slow(cx);
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[1].done_at.is_some());
    f.said_something();
    f.click("doc-comments-done");
    f.sees("Button", "Open again: about “kind”");
    assert!(waits(&mut f, "Open again: about “kind”"));
    assert!(waits(&mut f, "Delete the comment by Tom"));
    // The other one is free.
    assert!(!waits(&mut f, "Done: about “kind”"));
    assert!(!waits(&mut f, "Delete the comment by Mira"));
    f.click("doc-thread-reopen");
    f.answers();
    f.is_answered();
    assert!(!waits(&mut f, "Open again: about “kind”"));
    assert!(f.kept.lock().unwrap().threads[1].done_at.is_some());
    f.click("doc-thread-reopen");
    f.did(|kept| kept.threads[1].done_at.is_none());
}

#[gpui::test]
fn what_isnt_done_is_said_at_its_thread_whatever_comes_of_another(cx: &mut TestAppContext) {
    let mut f = two_threads_and_slow(cx);
    f.kept.lock().unwrap().lost = true;
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[1].done_at.is_some());
    assert!(waits(&mut f, "Delete the comment by Tom"));
    // And one that goes well, asked for later and answered after it.
    f.kept.lock().unwrap().lost = false;
    let first = f.kept.lock().unwrap().threads[0].id;
    f.shell(|s, _, cx| {
        let page = s.docs_page().unwrap().clone();
        let comments = page.read(cx).comments_for_tests(cx).unwrap();
        comments.update(cx, |c, cx| c.set_done(first, true, cx));
    });
    f.did(|kept| kept.threads[0].done_at.is_some());
    f.answers();
    f.is_answered();
    let tree = a11y_tree::tree(f.o.cx);
    assert_eq!(tree.with_role("Alert").len(), 1, "{:#?}", f.named());
    assert!(!waits(&mut f, "Delete the comment by Tom"));
    // Pressed again, it's asked again, and what was said is gone.
    f.kept.lock().unwrap().threads[1].done_at = None;
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[1].done_at.is_some());
    f.is_answered();
    assert!(a11y_tree::tree(f.o.cx).with_role("Alert").is_empty());
}

#[gpui::test]
fn a_thread_that_goes_while_it_waits_leaves_nothing_behind(cx: &mut TestAppContext) {
    let mut f = two_threads_and_slow(cx);
    f.kept.lock().unwrap().lost = true;
    f.click("doc-thread-done");
    f.did(|kept| kept.threads[1].done_at.is_some());
    let gone = f.kept.lock().unwrap().threads.pop().unwrap();
    f.said_something();
    f.is_answered();
    f.answers();
    crate::form::testing::run_jobs(&f.o.rt, f.o.cx);
    assert!(!f.has("Article", "Tom, just now: And why?"));
    assert!(a11y_tree::tree(f.o.cx).with_role("Alert").is_empty());
    // Not even if it's there again.
    f.kept.lock().unwrap().threads.push(gone);
    f.said_something();
    f.click("doc-comments-done");
    f.sees("Article", "Tom, just now: And why?");
    assert!(a11y_tree::tree(f.o.cx).with_role("Alert").is_empty());
}

/// Your call's picture is over the comments, which are lower, and the text as wide as it was.
#[gpui::test]
fn your_call_lies_on_neither_the_text_nor_the_comments(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.o.cx
        .simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(850.0)));
    f.o.cx.run_until_parked();
    if f.o.cx.debug_bounds("doc-comments-close").is_none() {
        f.click("docs-comments");
    }
    let without = f.o.cx.debug_bounds("doc-comments-close").expect("shown");
    let room = yapp_domain::ChannelId::new();
    f.shell(|s, _, cx| crate::call_in_view::tests::watch_someone(s, room, cx));
    let picture = f.o.cx.debug_bounds("call-in-view").expect("there");
    let (text, close) = (
        f.o.cx.debug_bounds("doc-live").expect("the text"),
        f.o.cx.debug_bounds("doc-comments-close").expect("shown"),
    );
    assert!(picture.left() >= text.right(), "{picture:?}, {text:?}");
    assert!(picture.bottom() <= close.top(), "{picture:?}, {close:?}");
    assert!(close.top() > without.top());
    // Closed, the picture is beside the text.
    let waits = crate::call_in_view::tests::WAITS;
    f.o.cx.executor().advance_clock(waits);
    f.click("doc-comments-close");
    let picture = f.o.cx.debug_bounds("call-in-view").expect("there");
    let text = f.o.cx.debug_bounds("doc-live").expect("the text");
    assert!(picture.left() >= text.right(), "{picture:?}, {text:?}");
}

/// While you write, your call's picture comes and goes: the place, what's selected and the
/// keys stay, with comments beside the text and without.
#[gpui::test]
fn your_call_comes_and_goes_while_you_write(cx: &mut TestAppContext) {
    for with in [false, true] {
        let mut f = with_comments(cx, true, Vec::new());
        f.o.cx.simulate_resize(size(px(1440.), px(900.)));
        let words = "Some words that go on for longer than a line of the column is wide. ";
        let long: Vec<String> = (0..200)
            .map(|n| format!("{n} {}", words.repeat(3)))
            .collect();
        f.opened(true, 1, &long.join("\n\n"));
        f.said_something();
        if f.o.cx.debug_bounds("doc-comments-close").is_some() != with {
            f.click("docs-comments");
        }
        assert_eq!(f.o.cx.debug_bounds("doc-comments-close").is_some(), with);
        f.selects(4010, 4030);
        f.o.cx.run_until_parked();
        let scroll = f.shell(|s, _, cx| s.docs_page().unwrap().read(cx).scroll_for_tests(cx));
        scroll.set_offset(gpui::point(px(0.), px(-900.)));
        f.shell(|_, _, cx| cx.notify());
        f.o.cx.run_until_parked();
        let now = |f: &mut Fx<'_>| {
            let selected = f.shell(|s, window, cx| {
                let editor = s.docs_page().unwrap().read(cx).editor_for_tests(cx);
                let editor = editor.unwrap();
                let keys = window.focused(cx);
                (editor.read(cx).selection(), keys)
            });
            // As high as before: no line begins with other words.
            (selected, scroll.offset(), scroll.max_offset())
        };
        let before = now(&mut f);
        assert!(before.0.1.is_some() && before.1.y == px(-900.));
        let room = yapp_domain::ChannelId::new();
        f.shell(|s, _, cx| crate::call_in_view::tests::watch_someone(s, room, cx));
        f.o.cx.run_until_parked();
        assert!(f.o.cx.debug_bounds("call-in-view").is_some(), "it came");
        assert_eq!(now(&mut f), before, "comments: {with}");
        f.keys("x");
        let written = now(&mut f);
        f.shell(|s, _, cx| crate::call_in_view::tests::share_ends(s, room, cx));
        f.o.cx.run_until_parked();
        assert!(f.o.cx.debug_bounds("call-in-view").is_none(), "it went");
        assert_eq!(now(&mut f), written, "comments: {with}");
    }
}

/// The pages beside the one you write in stand there only where comments and your call's picture
/// leave them room (`page/side_tree.rs`), and are back once those go.
#[gpui::test]
fn the_pages_beside_give_way_to_comments_and_to_your_call(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    let room = yapp_domain::ChannelId::new();
    for (wide, all) in [(1440., false), (1700., true)] {
        f.o.cx.simulate_resize(size(px(wide), px(900.)));
        f.o.cx.run_until_parked();
        if f.o.cx.debug_bounds("doc-comments-close").is_some() {
            f.click("doc-comments-close");
        }
        let has = |f: &mut Fx<'_>, what| f.o.cx.debug_bounds(what).is_some();
        assert!(has(&mut f, "docs-tree"), "{wide}");
        f.click("docs-comments");
        assert!(has(&mut f, "doc-comments-close"), "{wide}");
        assert_eq!(has(&mut f, "docs-tree"), all, "comments, {wide}");
        for comments in [true, false] {
            f.shell(|s, _, cx| crate::call_in_view::tests::watch_someone(s, room, cx));
            f.o.cx.run_until_parked();
            assert!(has(&mut f, "call-in-view"), "{wide}");
            assert_eq!(has(&mut f, "docs-tree"), all, "a call, {wide}, {comments}");
            f.shell(|s, _, cx| crate::call_in_view::tests::share_ends(s, room, cx));
            f.o.cx.run_until_parked();
            // A press right after it went does nothing.
            (f.o.cx.executor()).advance_clock(crate::call_in_view::tests::WAITS);
            if comments {
                f.click("doc-comments-close");
            }
        }
        assert!(has(&mut f, "docs-tree"), "{wide}");
    }
}

#[gpui::test]
fn whats_unsent_is_only_its_own_accounts(cx: &mut TestAppContext) {
    let mut f = with_comments(cx, true, Vec::new());
    f.click("docs-comments");
    f.types("Good page");
    let (client, doc) = (f.client(), f.rules().id);
    f.shell(|s, _, cx| s.close_docs(cx));
    f.o.cx.run_until_parked();
    let left = |client: &yapp_client_core::ClientHandle, cx: &mut gpui::VisualTestContext| {
        let whose = client.account_key();
        cx.update(|_, cx| crate::docs::comments::has_unsaid(whose, doc, cx))
    };
    assert!(left(&client, f.o.cx));
    for (other, _dir) in crate::equal_ids_tests::others_with_the_same_ids(&client) {
        assert!(!left(&other, f.o.cx), "the same ids, not theirs");
    }
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn the_comments_can_be_walked(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut f = with_comments(cx, true, vec![about_kind(&mira, "To whom?")]);
    f.sees("Button", "Show the comments, 1 open");
    f.click("docs-comments");
    f.sees("Article", "Mira, just now: To whom?");
    f.can_be_walked("the comments");
}
