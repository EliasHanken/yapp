//! The pictures of a doc: brought from the server when the text that names them is shown, and
//! drawn in it. Only a doc's own pictures are ever shown, so reading a page asks nobody but the
//! server the page is from.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Task, WeakEntity, div, img, px,
};
use yapp_client_core::{ClientError, ClientHandle, DocPictureFile};
use yapp_domain::{DocId, DocPictureId};

use super::reader::COLUMN;
use crate::attachments::damaged_in_place;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::load_failed::retry_button;

/// No picture gets taller, so there's always some text beside it.
const TALLEST: f32 = 560.0;

enum Fetched {
    Coming(#[expect(dead_code, reason = "dropped, it stops")] Task<()>),
    Here(DocPictureFile),
    /// The doc has no such picture.
    Gone,
    Failed,
}

/// Those of the doc that's shown.
pub(crate) struct DocPictures {
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// Itself, for the button that tries again.
    me: WeakEntity<DocPictures>,
    doc: Option<DocId>,
    all: HashMap<DocPictureId, Fetched>,
}

impl DocPictures {
    pub(crate) fn new(rt: crate::job::Jobs, client: ClientHandle, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| DocPictures {
            rt,
            client,
            me: cx.weak_entity(),
            doc: None,
            all: HashMap::new(),
        })
    }

    /// `doc` is shown, with `pictures` in its text: get those that aren't here.
    pub(crate) fn show(
        &mut self,
        doc: DocId,
        pictures: impl IntoIterator<Item = DocPictureId>,
        cx: &mut Context<Self>,
    ) {
        if self.doc.replace(doc) != Some(doc) {
            self.all.clear();
        }
        for id in pictures {
            if !matches!(
                self.all.get(&id),
                Some(Fetched::Coming(_) | Fetched::Here(_))
            ) {
                self.get(doc, id, cx);
            }
        }
        cx.notify();
    }

    fn try_again(&mut self, id: DocPictureId, cx: &mut Context<Self>) {
        if let Some(doc) = self.doc {
            self.get(doc, id, cx);
            cx.notify();
        }
    }

    fn get(&mut self, doc: DocId, id: DocPictureId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.doc_picture(doc, id).await });
        let task = cx.spawn(async move |this, cx| {
            let got = match job.await {
                Ok(Ok(file)) => Fetched::Here(file),
                Ok(Err(ClientError::NotFound)) => Fetched::Gone,
                _ => Fetched::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                if this.doc == Some(doc) {
                    this.all.insert(id, got);
                    cx.notify();
                }
            });
        });
        self.all.insert(id, Fetched::Coming(task));
    }

    /// Picture `id`, which shows `what`, as the block `ix` of a text.
    pub(super) fn render(
        &self,
        ix: usize,
        id: DocPictureId,
        what: &SharedString,
        t: &Theme,
    ) -> AnyElement {
        let named = |says: String| {
            div()
                .id(("doc-block", ix))
                .debug_selector(move || format!("doc-picture-{ix}"))
                .role(Role::Image)
                .aria_label(says)
                .my(Theme::space(2))
        };
        let shows = match what.is_empty() {
            true => "a picture without a description".to_owned(),
            false => what.to_string(),
        };
        let instead = |says: String, shape: Icon| {
            let c = t.colors;
            named(says.clone())
                .max_w_full()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .py(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .text_color(c.muted)
                .child(icon(shape, t.layout.icon, c.muted))
                .child(div().min_w_0().child(says))
                .into_any_element()
        };
        match self.all.get(&id) {
            Some(Fetched::Here(file)) => {
                let (w, h) = (
                    file.size.width.max(1) as f32,
                    file.size.height.max(1) as f32,
                );
                let width = w.min(COLUMN).min(TALLEST * w / h);
                let t = *t;
                let picture = img(file.path.clone())
                    .size_full()
                    .rounded(px(t.radius.md))
                    .with_fallback(move || damaged_in_place(&t));
                named(match what.is_empty() {
                    true => "Picture without a description".to_owned(),
                    false => shows,
                })
                .w(px(width))
                .max_w_full()
                .aspect_ratio(w / h)
                .child(picture)
                .into_any_element()
            }
            Some(Fetched::Coming(_)) => instead(format!("Loading: {shows}"), Icon::File),
            Some(Fetched::Failed) => {
                let me = self.me.clone();
                let again = retry_button(("doc-picture-retry", ix), t)
                    .debug_selector(move || format!("doc-picture-retry-{ix}"))
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.try_again(id, cx));
                    });
                // Beside it, as nothing in a picture can be pressed.
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(instead(format!("Couldn’t load: {shows}"), Icon::Failed))
                    .child(again)
                    .into_any_element()
            }
            Some(Fetched::Gone) | None => {
                instead(format!("Not in this page any more: {shows}"), Icon::File)
            }
        }
    }
}
