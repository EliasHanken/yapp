//! Naming someone in a comment.

use gpui::{App, Context, Focusable as _, Window};
use yapp_client_core::composer::ListKey;
use yapp_domain::mention_at;

use super::{Comments, Place};

impl Comments {
    /// What's in the box at `place`, or where the caret is in it, is another.
    pub(super) fn typed(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some(input) = self.input(place).cloned() else {
            return;
        };
        let typed = {
            let input = input.read(cx);
            let at = mention_at(input.text(), input.cursor());
            at.map(|(_, typed)| typed.to_owned())
        };
        self.names_at = Some(place);
        if typed.is_some() {
            let workspace = self.live.now().doc.map(|doc| doc.workspace_id);
            let came = |this: &mut Self, cx: &mut Context<Self>| {
                if let Some(place) = this.names_at {
                    this.typed(place, cx);
                }
            };
            let (client, rt) = (&self.client, &self.rt);
            (self.names).ask(workspace, client, rt, cx, |this| &mut this.names, came);
        }
        self.names.typed(typed.as_deref());
        let are_offered = self.names.are_offered();
        input.update(cx, |input, _| input.set_list_open(are_offered));
        cx.notify();
    }

    pub(super) fn name_key(&mut self, key: ListKey, cx: &mut Context<Self>) {
        if let Some(taken) = self.names.key(key) {
            self.take_name(taken, cx);
        }
        cx.notify();
    }

    /// Write the name of the one offered at `ix`.
    pub(super) fn take_name(&mut self, ix: usize, cx: &mut Context<Self>) {
        let input = self.names_at.and_then(|place| self.input(place).cloned());
        let (Some(input), Some(name)) = (input, self.names.at(ix)) else {
            return;
        };
        let name = format!("@{name} ");
        input.update(cx, |input, cx| {
            let at = mention_at(input.text(), input.cursor()).map(|(range, _)| range);
            if let Some(range) = at {
                input.replace(range, &name, cx);
            }
        });
    }

    /// The box the names are offered under has the keys.
    pub(super) fn offers_names(&self, place: Place, window: &Window, cx: &App) -> bool {
        let input = (self.input(place)).filter(|_| self.names_at == Some(place));
        self.names.are_offered()
            && input.is_some_and(|input| input.focus_handle(cx).is_focused(window))
    }
}
