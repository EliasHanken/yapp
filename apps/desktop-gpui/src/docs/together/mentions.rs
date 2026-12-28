//! Naming someone in the page's text: who's offered while you type, and that somebody you named
//! can't see the page. The server tells those who can.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Styled as _, Task, Window, deferred, div, px, size,
};
use yapp_client_core::composer::ListKey;
use yapp_domain::{mentioned_names, mentions};
use yapp_protocol::http::UserDto;

use super::super::names::{Names, not_told};
use super::super::text_editor::TextEditor;
use super::{Together, TogetherEvent};

/// How wide the list is.
const WIDE: f32 = 260.0;
/// A name nothing was written after for so long is meant as it is.
const PAUSE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Mentions {
    names: Names,
    /// As much as was typed of the name at the caret, when something was last written.
    typed: Option<String>,
    /// Until it's taken as it is.
    pause: Option<Task<()>>,
    /// Whose sight of the page was asked about, once each.
    asked: HashSet<String>,
    /// Those you named who can't see it, until you've read that.
    cant_see: Vec<UserDto>,
}

impl Together {
    /// Something was written here: offer the people it may name, or see to the one it named.
    pub(super) fn offer_names(&mut self, editor: &Entity<TextEditor>, cx: &mut Context<Self>) {
        if !self.client.server_has_doc_comments() {
            return;
        }
        let typed = editor.read(cx).name_typed();
        if typed.is_some() {
            let workspace = self.about().map(|doc| doc.workspace_id);
            let came = |this: &mut Self, cx: &mut Context<Self>| {
                if let Some(editor) = this.editor.clone() {
                    this.offer_names(&editor, cx);
                }
            };
            let (client, rt) = (&self.client, &self.rt);
            let names = &mut self.mentions.names;
            names.ask(workspace, client, rt, cx, |t| &mut t.mentions.names, came);
        }
        let was = std::mem::replace(&mut self.mentions.typed, typed.clone());
        if let (None, Some(name)) = (&typed, was) {
            self.named(&name, editor, cx);
        }
        self.mentions.pause = typed.clone().map(|name| {
            let editor = editor.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                let _ = this.update(cx, |this, cx| this.named(&name, &editor, cx));
            })
        });
        self.mentions.names.typed(typed.as_deref());
        self.show_offered(editor, cx);
    }

    fn show_offered(&self, editor: &Entity<TextEditor>, cx: &mut Context<Self>) {
        let are_offered = self.mentions.names.are_offered();
        editor.update(cx, |e, _| e.set_list_open(are_offered));
        cx.notify();
    }

    /// The caret may be elsewhere: the list was for where it was.
    pub(super) fn mind_names(&mut self, editor: &Entity<TextEditor>, cx: &mut Context<Self>) {
        if self.mentions.names.are_offered() && editor.read(cx).name_typed() != self.mentions.typed
        {
            self.mentions.typed = None;
            self.mentions.names.typed(None);
            self.show_offered(editor, cx);
        }
    }

    /// Close the list. Whether it was open.
    pub(super) fn stop_offering(
        &mut self,
        editor: &Entity<TextEditor>,
        cx: &mut Context<Self>,
    ) -> bool {
        let was_open = self.mentions.names.close();
        self.show_offered(editor, cx);
        was_open
    }

    pub(super) fn name_key(&mut self, key: ListKey, cx: &mut Context<Self>) {
        if let Some(taken) = self.mentions.names.key(key) {
            self.take_name(taken, cx);
        }
        cx.notify();
    }

    fn take_name(&mut self, ix: usize, cx: &mut Context<Self>) {
        let name = self.mentions.names.at(ix).map(str::to_owned);
        if let (Some(name), Some(editor)) = (name, self.editor.clone()) {
            // Once it's written, that's who was typed.
            self.mentions.typed = Some(name.clone());
            editor.update(cx, |e, cx| e.write_name(&name, cx));
        }
    }

    /// `typed` was written to its end: ask whether that's somebody who can't see the page. The
    /// people offered may not be here yet.
    fn named(&mut self, typed: &str, editor: &Entity<TextEditor>, cx: &mut Context<Self>) {
        // Without the full stop of a sentence, which a name may have within it.
        let Some(name) = mentioned_names(&format!("@{typed}")).pop() else {
            return;
        };
        // It may have been deleted, and in code it names nobody.
        let is_there = mentions(&editor.read(cx).text(), &name);
        if !is_there || !self.mentions.asked.insert(name.clone()) {
            return;
        }
        let (client, doc, asks) = (self.client.clone(), self.live.id(), name.clone());
        let job = (self.rt).spawn(async move { client.who_cant_see(doc, &[&asks]).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| match answer {
                Ok(Ok(people)) if people.is_empty() => {}
                Ok(Ok(people)) => {
                    this.mentions.cant_see.extend(people);
                    cx.emit(TogetherEvent::Changed);
                }
                // Asked again when they're named again.
                _ => {
                    this.mentions.asked.remove(&name);
                }
            });
        })
        .detach();
    }

    /// Who won't hear that you named them.
    pub(in super::super) fn not_told(&self) -> Option<String> {
        not_told(&self.mentions.cant_see)
    }

    /// You've read that.
    pub(in super::super) fn heard_not_told(&mut self, cx: &mut Context<Self>) {
        self.mentions.cant_see.clear();
        cx.emit(TogetherEvent::Changed);
    }

    /// The list of people at the name that's being typed. It's drawn over what's around it.
    pub(super) fn render_offered(
        &mut self,
        editor: &Entity<TextEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let names = &mut self.mentions.names;
        if !names.are_offered() || !editor.focus_handle(cx).is_focused(window) {
            return None;
        }
        names.ask_for_pictures(&self.client, &self.rt, window, cx, |this| {
            this.mentions.names.images()
        });
        let of = size(px(WIDE), px(names.height()));
        let at = editor.update(cx, |e, _| e.beside_name(of, window))?;
        let list = names.list("doc-names", &self.theme, cx, Self::take_name);
        let shown = div().absolute().left(at.x).top(at.y).w(px(WIDE));
        // The text has rows of its own height.
        let list = list.occlude().line_height(gpui::relative(1.4));
        Some(shown.child(deferred(list)).into_any_element())
    }
}
