//! A page beside the chat, opened from a card there.

use gpui::{TestAppContext, px, size};

use super::{Fx, gamers};

impl Fx<'_> {
    /// House rules, beside the chat of a channel of its community.
    fn beside_the_chat(&mut self) {
        self.at_docs();
        self.click("row-plans");
        self.o.cx.simulate_resize(size(px(1280.0), px(832.0)));
        self.opens_beside();
        self.sees("Heading", "Be kind");
    }

    fn opens_beside(&mut self) {
        let doc = self.kept.lock().unwrap().docs[0][0].summary.clone();
        self.shell(|s, window, cx| s.open_doc_beside(doc.workspace_id, doc.id, 1, window, cx));
    }

    fn is_beside(&mut self) -> bool {
        self.shell(|s, _, _| s.doc_beside_the_chat().is_some())
    }

    fn chat_is_there(&mut self) -> bool {
        self.o.cx.debug_bounds("section-Messages").is_some()
    }
}

#[gpui::test]
fn its_beside_the_chat_and_back_leads_there(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.beside_the_chat();
    assert!(f.chat_is_there());
    assert!(
        !f.shell(|s, _, _| s.docs_open()),
        "the main area is the chat's"
    );
    assert!(f.has("Button", "Back to Chat"), "{:#?}", f.named());

    for back in ["docs-back", "doc-way-0"] {
        f.click(back);
        assert!(!f.is_beside(), "{back}");
        assert!(f.chat_is_there());
        f.opens_beside();
        f.sees("Heading", "Be kind");
    }
    f.keys("escape");
    assert!(!f.is_beside(), "it has the keys, and gives them back");
    assert!(f.shell(|s, window, cx| {
        use gpui::Focusable as _;
        s.composer.input.focus_handle(cx).is_focused(window)
    }));
}

#[gpui::test]
fn what_you_didnt_save_in_it_waits_in_docs(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.beside_the_chat();
    // Whether you may is known once it's listed.
    f.sees("Button", "Edit");
    f.click("docs-edit");
    f.types(" Mine.");
    f.shell(|s, _, cx| s.doc_beside_leaves(cx));
    crate::motion::frames::a_second(f.o.cx);
    assert!(f.shell(|s, _, cx| s.has_unsaved_doc(cx)));
    f.click("open-docs");
    assert!(f.has("Heading", "Edit House rules"), "{:#?}", f.named());
}

#[gpui::test]
fn in_docs_itself_it_isnt_open_twice(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.beside_the_chat();
    f.at_rules();
    assert!(!f.is_beside());
    assert!(f.has("Button", "Back to Docs"), "{:#?}", f.named());
}
