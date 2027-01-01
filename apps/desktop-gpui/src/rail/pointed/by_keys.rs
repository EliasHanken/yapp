//! The card by the keyboard alone: ⌘I on an icon opens it and closes it again, and so does the
//! row in the icon's menu. A tooltip can't be opened by a key, so this one is the rail's own.
//! It goes as Escape is pressed or the keys go on, and the pointer on another icon takes over.

use gpui::accesskit::Live;
use gpui::{FocusHandle, actions};

use super::*;
use crate::keys;
use crate::shell::CloseTopmost;

actions!(rail, [WhatsThere]);

/// An icon that has the keys.
pub(crate) const ICON_CONTEXT: &str = "RailIcon";

/// The card a key opened, for the icon that has the keys.
pub(in crate::rail) struct Keyed {
    pub(super) card: Entity<Card>,
    /// What had the keys before, for Escape.
    back: Option<FocusHandle>,
    /// What a screen reader was told is on it.
    said: Option<String>,
}

impl Shell {
    /// Show what goes on in `workspace`, beside its icon, or close that.
    pub(crate) fn toggle_whats_there(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Its menu has the same key.
        self.workspace_menu.close(window, cx);
        if self.close_whats_there(window, cx) {
            return;
        }
        let Some(at) = self.workspaces.iter().position(|w| w.id == workspace) else {
            return;
        };
        let Some(icon) = self.rail.keys.get(at) else {
            return;
        };
        let back = window.focused(cx);
        window.focus(icon, cx);
        let shell = cx.entity();
        let keys = shown_keys(keys::WORKSPACE.keys.get(at).copied());
        let card = cx.new(|cx| Card::new(&shell, workspace, keys, true, cx));
        (self.pointed.over, self.pointed.rests) = (Some(workspace), None);
        self.pointed.keyed = Some(Keyed {
            card: card.clone(),
            back,
            said: None,
        });
        self.ask_who_is_there(cx);
        card.update(cx, |card, cx| card.open(self, cx));
        self.say_whats_there(cx);
        cx.notify();
    }

    /// Escape: close it and give the keys back; whether it was open.
    pub(in crate::rail) fn close_whats_there(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(keyed) = self.pointed.drop_keyed() else {
            return false;
        };
        // Gone meanwhile, it would leave them nowhere: they stay on the icon. Escape works from
        // whatever is drawn.
        let is_drawn = |back: &&FocusHandle| window.is_action_available_in(&CloseTopmost, back, cx);
        if let Some(back) = keyed.back.as_ref().filter(is_drawn) {
            window.focus(back, cx);
        }
        cx.notify();
        true
    }

    /// Before each draw: it goes as its icon does, or as the keys go on from there.
    pub(in crate::rail) fn keyed_card(&mut self, window: &Window) -> Option<AnyView> {
        self.pointed.keyed.as_ref()?;
        let at = (self.workspaces.iter()).position(|w| Some(w.id) == self.pointed.over);
        let icon = at.and_then(|at| self.rail.keys.get(at));
        if !icon.is_some_and(|icon| icon.is_focused(window)) {
            self.pointed.drop_keyed();
        }
        Some(self.pointed.keyed.as_ref()?.card.clone().into())
    }

    /// Have a screen reader say what's on it, once, when all of that is there.
    pub(super) fn say_whats_there(&mut self, cx: &mut Context<Self>) {
        let Some(keyed) = self
            .pointed
            .keyed
            .as_mut()
            .filter(|keyed| keyed.said.is_none())
        else {
            return;
        };
        let card = keyed.card.read(cx);
        if card.coming || card.hidden {
            return;
        }
        let words = card.words();
        keyed.said = Some(words.clone());
        self.say(words, Live::Polite, cx);
    }

    /// Somebody may have been removed: what was said a moment ago goes from there with what's on
    /// the card.
    pub(super) fn unsay_whats_there(&mut self, cx: &mut Context<Self>) {
        let keyed = self.pointed.keyed.as_ref();
        let Some((said, card)) = keyed.and_then(|k| Some((k.said.clone()?, &k.card))) else {
            return;
        };
        if card.read(cx).words() != said {
            self.unsay(&said, cx);
        }
    }
}

impl Pointed {
    pub(in crate::rail) fn drop_keyed(&mut self) -> Option<Keyed> {
        let keyed = self.keyed.take()?;
        self.over = None;
        Some(keyed)
    }
}

impl Card {
    /// All that's on it, but for the shortcut.
    pub(super) fn words(&self) -> String {
        let (rooms, more) = self.rooms_shown();
        let rooms = rooms
            .iter()
            .map(|room| format!("{} {}", room.who(), room.place()));
        let parts = [self.name.to_string()]
            .into_iter()
            .chain(self.online.as_ref().map(Online::says))
            .chain(rooms)
            .chain(more)
            .chain(self.unread.says());
        parts.collect::<Vec<_>>().join(". ")
    }
}
