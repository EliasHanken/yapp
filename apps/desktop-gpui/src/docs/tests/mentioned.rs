//! Opening a page from where it mentions you, in For you.

use gpui::TestAppContext;
use time::OffsetDateTime;
use yapp_domain::{DocCommentId, DocId, DocMentionId, WorkspaceId};
use yapp_protocol::docs_comments::DocMentionDto;

use super::{Fx, RULES, gamers};
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::person;

impl Fx<'_> {
    /// Ada mentioned you in House rules, or in a comment on it, and For you is open on that.
    pub(super) fn at_the_mention(&mut self, thread: Option<DocCommentId>) {
        let doc = self.kept.lock().unwrap().docs[0][0].summary.clone();
        self.mentioned_in((doc.workspace_id, doc.id), thread);
    }

    pub(super) fn mentioned_in(
        &mut self,
        (workspace_id, doc_id): (WorkspaceId, DocId),
        thread: Option<DocCommentId>,
    ) {
        let mentions = vec![DocMentionDto {
            id: DocMentionId::new(),
            doc_id,
            workspace_id,
            title: "House rules".into(),
            thread,
            by: Some(person("Ada")),
            line: "@offline is kind".into(),
            at: OffsetDateTime::now_utc(),
            done: false,
        }];
        self.kept.lock().unwrap().mentions = mentions.clone();
        let client = self.shell(|s, _, _| s.client.clone());
        let none = client.pretend_inbox(Some(Vec::new()));
        self.o.rt.block_on(none).unwrap();
        client.pretend_doc_mentions(mentions);
        self.o.cx.run_until_parked();
        self.shell(|s, _, _| s.window_active = true);
        self.shell(|s, window, cx| s.open_activity(window, cx));
        assert!(self.row().starts_with("New: Ada mentioned you"));
    }

    /// The one row of For you.
    fn row(&mut self) -> String {
        let tree = a11y_tree::tree(self.o.cx);
        let rows = tree.with_role("ListItem").into_iter();
        let labels = rows.filter_map(|row| row.label.clone());
        // The sidebar's channels are items too.
        let mut rows: Vec<String> = labels.filter(|l| !l.starts_with("Channel ")).collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0)
    }

    pub(super) fn number(&mut self) -> u32 {
        self.shell(|s, _, _| s.client.inbox().number())
    }
}

#[gpui::test]
fn a_mention_opens_its_page_before_docs_were_ever_listed(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.at_the_mention(None);
    f.keys("enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("Heading", "House rules"), "{:#?}", f.named());
    assert!(f.shell(|s, _, _| s.docs_open() && !s.activity_open()));

    f.click("back-to-activity");
    assert!(f.shell(|s, _, _| s.activity_open() && !s.docs_open()));
    assert!(f.row().contains("Ada mentioned you"));
    // Its keys lead back a step at a time, as in an event: the page, the list, For you.
    f.keys("enter");
    f.sees("Heading", "Be kind");
    f.keys("cmd-[");
    f.sees("TreeItem", "House rules. Ada, just now");
    f.keys("cmd-[");
    assert!(f.shell(|s, _, _| s.activity_open()));
}

#[gpui::test]
fn a_page_in_a_folder_opened_from_a_mention_has_its_place_in_the_list(cx: &mut TestAppContext) {
    let mut f = super::with_raids(cx, false);
    let bosses = f.kept.lock().unwrap().docs[2][0].summary.id;
    f.mentioned_in((f.ws, bosses), None);
    f.keys("enter");
    f.sees("Paragraph", "All of them");
    f.sees("Link", "Raids");
    f.keys("escape");
    assert!(f.has("Heading", "Docs"), "{:#?}", f.named());
    assert!(!f.has("Paragraph", "All of them"));
}

#[gpui::test]
fn the_page_you_look_at_is_seen_and_the_comment_you_opened(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.pretend_live();
    f.at_the_mention(None);
    f.keys("enter");
    assert_eq!(f.number(), 1, "it isn't there yet");
    f.opened(true, 0, RULES);
    assert!(f.written().is_some(), "{:#?}", f.named());
    assert_eq!(f.number(), 0);
    f.click("back-to-activity");
    assert!(
        f.row()
            .starts_with("Ada mentioned you in House rules, Gamers")
    );

    // One in a comment isn't seen with the page, but where it's opened.
    f.shell(|s, window, cx| s.open_docs(window, cx));
    let thread = Some(DocCommentId::new());
    f.at_the_mention(thread);
    f.shell(|s, window, cx| s.open_docs(window, cx));
    assert!(f.written().is_some(), "back in the page");
    assert_eq!(f.number(), 1);
    f.shell(|s, window, cx| s.open_activity(window, cx));
    f.keys("home enter");
    assert_eq!(f.number(), 0);
}

#[gpui::test]
fn one_that_comes_while_the_window_is_away_is_seen_once_youre_back(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.pretend_live();
    f.at_the_mention(None);
    f.shell(|s, _, _| s.window_active = false);
    f.keys("enter");
    f.opened(true, 0, RULES);
    assert_eq!(f.number(), 1);
    f.shell(|s, _, cx| {
        s.window_active = true;
        s.see_doc_mentions(cx);
    });
    assert_eq!(f.number(), 0);
}

#[gpui::test]
fn what_youre_writing_isnt_lost_to_a_page_opened_from_a_mention(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Page");
    f.types("Loot");
    f.keys("enter");
    f.types("Mine");
    f.at_the_mention(None);
    f.keys("enter");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    assert!(f.toast().unwrap().contains("still writing"));
    assert_eq!(f.number(), 1, "you haven't seen it");
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert_eq!(f.texts(), [RULES, "Mine"]);

    f.click("back-to-activity");
    f.keys("enter");
    f.sees("Heading", "Be kind");
    // An editor with nothing to lose gives way.
    f.click("docs-edit");
    f.shell(|s, window, cx| s.open_activity(window, cx));
    f.keys("enter");
    f.sees("Heading", "Be kind");
    assert!(f.has("Button", "Edit"));
}

#[gpui::test]
fn whats_unsent_in_the_page_stays_when_a_mention_in_it_is_opened(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.pretend_live();
    f.at_docs();
    f.click("doc-House rules");
    f.opened(true, 0, RULES);
    f.types("Mine. ");
    f.at_the_mention(None);
    f.keys("enter");
    let now = format!("Mine. {RULES}");
    assert_eq!(f.written().as_deref(), Some(now.as_str()));

    // Also while it's what is on screen.
    let doc = f.rules();
    f.shell(|s, window, cx| s.open_doc_at(doc.workspace_id, doc.id, None, window, cx));
    assert_eq!(f.written().as_deref(), Some(now.as_str()));
    assert_eq!(f.page(), now);
}

#[gpui::test]
fn a_page_you_lost_says_so_and_its_row_goes(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.at_the_mention(None);
    {
        let mut kept = f.kept.lock().unwrap();
        kept.docs.clear();
        kept.mentions.clear();
    }
    f.keys("enter");
    f.sees("Button", "Try again");
    f.click("back-to-activity");
    // As if the server hadn't said so: opening For you asks.
    let client = f.shell(|s, _, _| s.client.clone());
    let gone = run_jobs_until(&f.o.rt, f.o.cx, |_| client.inbox().number() == 0);
    assert!(gone, "{:#?}", f.named());
    assert!(!f.named().iter().any(|n| n.contains("Ada mentioned you")));
}

#[gpui::test]
fn a_page_you_lose_takes_its_number_away_while_youre_elsewhere(cx: &mut TestAppContext) {
    let mut f = gamers(cx, false);
    f.at_the_mention(None);
    f.shell(|s, _, cx| s.switch_workspace(1, cx));
    f.click("open-docs");
    // On your picture.
    let says = |f: &mut Fx, what: &str| f.named().iter().any(|n| n.contains(what));
    assert!(says(&mut f, "1 waiting for you"), "{:#?}", f.named());
    // What comes of the server saying so.
    let client = f.shell(|s, _, _| s.client.clone());
    client.pretend_doc_mentions(Vec::new());
    f.o.cx.run_until_parked();
    assert!(!says(&mut f, "waiting for you"), "{:#?}", f.named());
    assert!(f.shell(|s, _, _| !s.activity_open()));
}

#[gpui::test]
fn without_a_word_from_the_server_about_docs_the_row_says_why_it_doesnt_open(
    cx: &mut TestAppContext,
) {
    let (rt, client, dir) = crate::form::testing::offline_client();
    let (o, list) = crate::rooms::shell_tests::Opened::with(cx, (rt, client, dir), |_| {
        crate::rooms::shell_tests::two_workspaces(|ws| {
            crate::rooms::shell_tests::channel(ws, "plans", yapp_domain::ChannelKind::Public)
        })
    });
    let ws = list.workspaces[1].id;
    let kept = Default::default();
    let mut f = Fx { o, kept, ws };
    f.mentioned_in((f.ws, DocId::new()), None);
    f.keys("enter");
    assert!(f.shell(|s, _, _| s.activity_open()));
    assert!(f.toast().unwrap().contains("connected"));
}
