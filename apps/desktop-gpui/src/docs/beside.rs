//! One page beside the chat, opened from a card there (`beside_chat.rs`). It's a page of Docs like
//! any other, with the way back to the chat in its header. What you were writing in it and didn't
//! save isn't lost as it closes: it's in Docs then.

use gpui::{Context, Entity, Subscription, Window};
use yapp_domain::{DocId, WorkspaceId};

use super::{Docs, DocsPage};
use crate::beside_chat::Card;
use crate::shell::Shell;

/// The page beside the chat.
pub(super) struct Beside {
    doc: DocId,
    /// The row of the card it came from.
    row: i64,
    pub(super) workspace: WorkspaceId,
    pub(super) page: Entity<DocsPage>,
    asks: Subscription,
}

impl Beside {
    fn card(&self) -> Card {
        Card::Doc(self.doc, self.row)
    }
}

impl Docs {
    /// The one beside the chat, and the one that's going back into its card.
    pub(super) fn beside_ones(&self) -> impl Iterator<Item = &Beside> {
        self.beside.iter().chain(&self.leaves)
    }
}

impl Shell {
    /// Have the page `doc` of `workspace` beside the chat, from its card in `row`, with the keys on it. With a call in
    /// view, or while you're writing something else in those docs, it's opened in Docs.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "a job's results lead here, which come by themselves (#1231)"
        )
    )]
    pub(crate) fn open_doc_beside(
        &mut self,
        workspace: WorkspaceId,
        doc: DocId,
        row: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.offers_docs() {
            return;
        }
        let writes = (self.unsaved_docs(cx)).any(|whose| whose == Some(workspace));
        if writes || self.chat_is().is_some() {
            return self.open_doc_at(workspace, doc, None, window, cx);
        }
        self.close_pages(cx);
        self.leave_thread(cx);
        self.leave_panel(cx);
        self.close_menus();
        self.doc_beside_leaves(cx);
        // One that's still on its way back turns round.
        let docs = self.docs_kept();
        let back = docs.leaves.take_if(|beside| beside.doc == doc);
        let beside = back.unwrap_or_else(|| {
            let (page, asks) = self.new_docs_page(Some(workspace), window, cx);
            page.update(cx, |page, cx| {
                page.stands_beside_chat();
                page.open_at(workspace, doc, None, cx);
            });
            Beside {
                doc,
                row,
                workspace,
                page,
                asks,
            }
        });
        let page = beside.page.clone();
        self.docs_kept().beside = Some(Beside { row, ..beside });
        self.tell_docs_where(cx);
        self.focus_doc_beside(window, cx);
        // It knows its place from now on, and with that whether you may write.
        page.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn focus_doc_beside(&self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable as _;
        if let Some(page) = self.doc_page_beside() {
            window.focus(&page.focus_handle(cx), cx);
        }
    }

    fn doc_page_beside(&self) -> Option<&Entity<DocsPage>> {
        Some(&self.docs.as_ref()?.beside.as_ref()?.page)
    }

    /// The page that's open beside the chat.
    pub(crate) fn doc_beside_the_chat(&self) -> Option<Card> {
        Some(self.docs.as_ref()?.beside.as_ref()?.card())
    }

    /// The one that goes back into its card.
    pub(crate) fn doc_that_leaves(&self) -> Option<Card> {
        Some(self.docs.as_ref()?.leaves.as_ref()?.card())
    }

    /// The page to draw beside the chat: the open one, or else the one that's going.
    pub(crate) fn doc_to_draw_beside(&self) -> Option<Entity<DocsPage>> {
        let one = self.docs.as_ref()?.beside_ones().next()?;
        Some(one.page.clone())
    }

    /// It has so much room.
    pub(crate) fn doc_beside_is_as_wide(&self, wide: f32, cx: &mut Context<Self>) {
        if let Some(page) = self.doc_page_beside() {
            page.update(cx, |page, cx| page.is_as_wide(wide, cx));
        }
    }

    /// The page beside the chat is closed. It's there to be drawn until it's back in its card.
    pub(crate) fn doc_beside_leaves(&mut self, cx: &mut Context<Self>) {
        let Some(beside) = self.docs.as_mut().and_then(|docs| docs.beside.take()) else {
            return;
        };
        self.forget_leaving_doc(cx);
        if let Some(docs) = &mut self.docs {
            docs.leaves = Some(beside);
        }
        cx.notify();
    }

    /// It's back in its card: others see that you left it.
    pub(crate) fn forget_leaving_doc(&mut self, cx: &mut Context<Self>) {
        let Some(docs) = &mut self.docs else { return };
        let Some(left) = docs.leaves.take() else {
            return;
        };
        left.page.update(cx, |page, cx| page.put_aside(cx));
        if left.page.read(cx).has_unsaved(cx) {
            left.page.update(cx, |page, _| page.stands_in_docs());
            docs.pages
                .insert(Some(left.workspace), (left.page, left.asks));
        }
    }

    /// `doc` is beside the chat, from its card in `row`, as if a server had it.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn doc_beside_for_bench(
        &mut self,
        doc: yapp_protocol::docs::DocDto,
        row: i64,
        picture: (
            yapp_domain::DocPictureId,
            yapp_protocol::http::ImageInfo,
            std::path::PathBuf,
        ),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = doc.summary.workspace_id;
        let id = doc.summary.id;
        let (page, asks) = self.new_docs_page(Some(workspace), window, cx);
        page.update(cx, |page, cx| {
            page.stands_beside_chat();
            page.shows_for_bench(doc, picture, cx);
        });
        self.docs_kept().beside = Some(Beside {
            doc: id,
            row,
            workspace,
            page,
            asks,
        });
        self.focus_doc_beside(window, cx);
        cx.notify();
    }
}
