//! Escape, wherever focus is: it closes what's open, the topmost first, one thing per
//! press (someone being dragged, a question, a panel, the image viewer, the actions palette, what you write on your card, a profile card, a menu (Send ▾, +, Aa), your settings, the sidebar over the page, a request being read, an enlarged share, an edit, quick reactions,
//! a recording, suggestions, a command's form, a command being written, a GIF in the draft, a reply, a thread, a text selection, a highlight, a role being tried out). Text
//! boxes see Escape first; the composer and the edit box hand it here, so it works the same
//! from them.
//!
//! Escape and every other shortcut reach the shell through what has the keys. When that
//! leaves the screen (the composer, under an enlarged camera), the shell takes them.

use gpui::{Context, FocusHandle, Focusable as _, Window};

use crate::shell::Shell;
use crate::stage::TileId;

/// What can be open, topmost first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layer {
    /// Someone carried to another voice room: put back.
    Carried,
    Confirm,
    Panel,
    /// The image viewer, over the whole app.
    ImageViewer,
    Actions,
    ProfileCard,
    /// The Send ▾ menu (#165).
    SendMenu,
    /// The composer's + menu.
    AddMenu,
    /// The composer's Aa menu.
    FormatMenu,
    CallDetails,
    /// The call's sounds (`soundboard.rs`).
    Sounds,
    /// Your settings, over the app (`settings_popup.rs`).
    Settings,
    /// The sidebar, lying over the page (`sidebar.rs`).
    Sidebar,
    /// A request being read: back to the list, or to For you.
    Request,
    /// A share or a camera filling the main area, the messages out of sight.
    EnlargedShare,
    /// A bot's panel in the chat's place (`panels.rs`): back to the chat.
    AppPanel,
    Edit,
    QuickReactions,
    /// A voice message being recorded: stopped, not deleted.
    Recording,
    Suggestions,
    /// A command's form (`/poll`): back to plain text.
    CommandForm,
    /// A command being written, its name a chip: cancelled, its text with it.
    Command,
    DraftGif,
    Reply,
    /// The field asks an agent (`ai_field.rs`): it's for the chat again, with what's in it.
    AiField,
    /// The same with the chat beside it (`watch_and_talk.rs`): what's being written there
    /// goes first.
    EnlargedBesideChat,
    Thread,
    /// A page beside the chat (`beside_chat.rs`): back into its card.
    PageBeside,
    Selection,
    Highlight,
    /// An answer only you see, above an empty composer: the newest goes.
    AnswerCard,
    /// Catching up on what's unread (`catch_up.rs`).
    CatchUp,
    /// A role being tried out: stopped, once nothing else is open.
    TryingOut,
}

impl Layer {
    const TOP_FIRST: [Layer; 33] = [
        Layer::Carried,
        Layer::Confirm,
        Layer::Panel,
        Layer::ImageViewer,
        Layer::Actions,
        Layer::ProfileCard,
        Layer::SendMenu,
        Layer::AddMenu,
        Layer::FormatMenu,
        Layer::CallDetails,
        Layer::Sounds,
        Layer::Settings,
        Layer::Sidebar,
        Layer::Request,
        Layer::EnlargedShare,
        Layer::AppPanel,
        Layer::Edit,
        Layer::QuickReactions,
        Layer::Recording,
        Layer::Suggestions,
        Layer::CommandForm,
        Layer::Command,
        Layer::DraftGif,
        Layer::Reply,
        Layer::AiField,
        Layer::EnlargedBesideChat,
        Layer::Thread,
        Layer::PageBeside,
        Layer::Selection,
        Layer::Highlight,
        Layer::AnswerCard,
        Layer::CatchUp,
        Layer::TryingOut,
    ];

    /// Whether it's over the page or the messages: going back closes it first.
    pub(crate) fn is_over_the_page(self) -> bool {
        self.is_above(Layer::Request)
    }

    /// Whether it's over an open panel.
    pub(crate) fn is_over_a_panel(self) -> bool {
        self.is_above(Layer::AppPanel)
    }

    fn is_above(self, other: Layer) -> bool {
        Layer::TOP_FIRST
            .iter()
            .take_while(|l| **l != other)
            .any(|l| *l == self)
    }

    /// Whether it's something the composer holds (what's being written, or about to
    /// be), which Escape from elsewhere mustn't throw away.
    pub(crate) fn in_composer(self) -> bool {
        matches!(
            self,
            Layer::Recording
                | Layer::Suggestions
                | Layer::CommandForm
                | Layer::Command
                | Layer::DraftGif
                | Layer::Reply
                | Layer::AiField
                | Layer::AnswerCard
        )
    }
}

impl Shell {
    /// What's open and may give the message box the keys as it closes.
    pub(crate) fn open_beside_the_box(&self, cx: &gpui::App) -> Vec<Layer> {
        let leaves_them = |l: &Layer| {
            use Layer::*;
            l.in_composer() || matches!(l, Carried | QuickReactions | Selection | Highlight)
        };
        (Layer::TOP_FIRST.into_iter())
            .filter(|l| !leaves_them(l) && self.is_open(*l, cx))
            .collect()
    }
}

/// The topmost open layer, by `open`.
pub(crate) fn topmost(open: impl Fn(Layer) -> bool) -> Option<Layer> {
    Layer::TOP_FIRST.into_iter().find(|l| open(*l))
}

/// The topmost open layer, by `open`, that isn't the composer's (#270): what Escape on
/// a message list closes, past a reply or a GIF the composer holds.
pub(crate) fn topmost_outside_composer(open: impl Fn(Layer) -> bool) -> Option<Layer> {
    topmost(|l| !l.in_composer() && open(l))
}

/// What had the keys before something was enlarged.
pub(crate) struct KeysBefore {
    keys: FocusHandle,
    /// The tile it was, if it was one: it isn't drawn meanwhile, and may never be again.
    tile: Option<TileId>,
    /// It's in the chat, where they go back once that is in sight.
    in_chat: bool,
}

impl KeysBefore {
    pub(crate) fn was_a_tile(&self) -> bool {
        self.tile.is_some()
    }
}

/// Where the keys go when what had them is gone:
///
/// - Back to what had them before, if that is drawn ([`Shell::return_keys`]).
/// - If it isn't, and you closed what's gone, to where you write
///   ([`Shell::keys_after_you_closed`]).
/// - If it went by itself, they stay on the window ([`Shell::keep_the_keys`]). A game that
///   ends keeps its place, and so its keys (`games/inside.rs`). Going to a game yourself ends
///   what you had before, so nothing that happens by itself puts you back into a text box.
impl Shell {
    /// Whether a dialog, a question, an invite or the image viewer covers the whole window.
    pub(crate) fn window_covered(&self) -> bool {
        self.has_modal() || self.covered_besides_dialogs()
    }

    /// Whether a question, an invite or the image viewer does.
    pub(crate) fn covered_besides_dialogs(&self) -> bool {
        self.confirming.is_some() || self.image_viewer.is_some() || self.invite_over()
    }

    /// Whether the open channel's messages are out of sight: behind any of those, under a
    /// page, or with something enlarged, a panel or a thread in their place. Nothing there is read
    /// meanwhile.
    pub(crate) fn channel_covered(&self) -> bool {
        self.window_covered() || self.chat_put_away() || !self.chat_in_sight()
    }

    /// Give the keys back to what had them before a share or camera was enlarged, once
    /// none is, unless something else took them meanwhile.
    pub(crate) fn return_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(before) = &self.keys_before_enlarged else {
            return;
        };
        // A terminal keeps them with the chat beside it, to be scrolled with; a tile has them
        // back once it's on the stage again.
        let waits = self.is_open(Layer::EnlargedShare, cx)
            || self.opened_terminal_here().is_some()
            || (self.watching_large() && before.tile.is_some())
            || (before.in_chat && self.chat_unseen());
        if waits {
            return;
        }
        // A tile that went, with a share that ended, would leave them on nothing.
        let gone = !self.is_there(before);
        // A terminal has them itself; what was drawn last still has it.
        let in_terminal =
            (self.terminals.keys.take()).is_some_and(|around| around.contains_focused(window, cx));
        if let Some(before) = self.keys_before_enlarged.take()
            && !gone
            && (in_terminal
                || self.over_picture.has_keys()
                || self.game_inside.has_keys(window)
                || self.focus.is_focused(window))
        {
            cx.defer_in(window, move |_, window, cx| window.focus(&before.keys, cx));
        }
    }

    /// Whether what had the keys can have them again: a tile only while it's drawn.
    fn is_there(&self, before: &KeysBefore) -> bool {
        before.tile.is_none_or(|tile| {
            let on_stage = match tile {
                TileId::Game(_) => {
                    let call = self.client.voice_here();
                    call.and_then(|call| self.game_tile_in(call)) == Some(tile)
                }
                _ => self.brings(tile).is_some(),
            };
            on_stage && self.call_stage_in_view()
        })
    }

    /// You closed what had the keys (Escape, a button, its menu): back to what had them
    /// before, or else to where you write. Nothing moves if you're writing already.
    pub(crate) fn keys_after_you_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing_somewhere(window, cx) {
            return;
        }
        let before = self.keys_before_enlarged.as_ref();
        let goes_back = before.is_some_and(|before| self.is_there(before));
        window.focus(&self.focus, cx);
        if !goes_back {
            self.keys_before_enlarged = None;
            self.keys_to_the_chat(window, cx);
        }
    }

    /// Whether the keys are in the chat, an edit or a thread's reply box that you see.
    pub(crate) fn writing_somewhere(&self, window: &Window, cx: &gpui::App) -> bool {
        let in_chat = window
            .focused(cx)
            .is_some_and(|keys| self.is_in_chat(&keys, cx));
        (in_chat && !self.chat_unseen()) || self.writing_beside(window, cx)
    }

    /// What has the `keys` now gets them back once nothing is large ([`Self::return_keys`]).
    pub(crate) fn keep_for_later(&mut self, keys: Option<FocusHandle>, cx: &gpui::App) {
        self.keys_before_enlarged = keys.map(|keys| KeysBefore {
            tile: self.stage_look.tile_with(&keys),
            in_chat: self.is_in_chat(&keys, cx),
            keys,
        });
    }

    /// Whether `keys` are the message box's, the messages' or an edit's.
    pub(crate) fn is_in_chat(&self, keys: &FocusHandle, cx: &gpui::App) -> bool {
        let edit = self.editing.as_ref().map(|edit| &edit.input);
        let mut written = edit.into_iter().chain([&self.composer.input]);
        *keys == self.list_focus || written.any(|input| input.focus_handle(cx) == *keys)
    }

    /// Whether Escape can close `layer`: it's open, and nothing you were writing in a chat
    /// you can't see now, nor an edit scrolled out of sight.
    fn closes(&self, layer: Layer, window: &Window, cx: &gpui::App) -> bool {
        let written = layer == Layer::Edit || (layer.in_composer() && layer != Layer::Recording);
        let unseen = (written && self.chat_unseen())
            || (layer == Layer::Edit && !self.edit_may_go(window, cx))
            || (layer == Layer::AiField && !self.escape_leaves_ai(window, cx));
        self.is_open(layer, cx) && !unseen
    }

    /// Escape away from the composer (on a message list): close the topmost open thing
    /// that isn't the composer's, which is kept (#270). Returns whether something closed.
    pub(crate) fn escape_outside_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(layer) = topmost_outside_composer(|l| self.closes(l, window, cx)) else {
            return false;
        };
        self.close(layer, window, cx);
        true
    }

    /// Close the topmost open thing. Returns whether there was one.
    pub(crate) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut layer) = topmost(|l| self.closes(l, window, cx)) else {
            return false;
        };
        // You write in the message box, not in the edit: what's there goes first.
        if layer == Layer::Edit && self.editing.as_ref().is_some_and(|e| !e.typing_here) {
            let in_the_box = topmost(|l| l.in_composer() && self.closes(l, window, cx));
            layer = in_the_box.unwrap_or(layer);
        }
        // What's written in the chat stays while you're on the page beside it, or it's under that.
        if (layer == Layer::Edit || layer.in_composer()) && self.page_goes_first(window, cx) {
            layer = Layer::PageBeside;
        }
        self.close(layer, window, cx);
        true
    }

    /// Close `layer`.
    pub(crate) fn close(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        match layer {
            Layer::Panel | Layer::Settings => self.leave_modal(window, cx),
            Layer::ImageViewer => self.close_image_viewer(window, cx),
            Layer::Actions => self.close_actions(window, cx),
            Layer::Carried => self.put_back(window, cx),
            Layer::ProfileCard => self.step_back_on_card(window, cx),
            Layer::SendMenu => self.close_send_menu(window, cx),
            Layer::AddMenu => self.close_add_menu(window, cx),
            Layer::FormatMenu => self.close_format_menu(window, cx),
            Layer::CallDetails => self.close_call_details(window, cx),
            Layer::Sounds => self.close_sounds(window, cx),
            Layer::Sidebar => self.put_sidebar_back(window, cx),
            Layer::Request => self.leave_page(window, cx),
            Layer::EnlargedShare | Layer::EnlargedBesideChat => {
                let on_window = self.focus.is_focused(window) || self.game_inside.has_keys(window);
                let game = self.large_game_here().filter(|_| on_window);
                self.close_large(cx);
                if game.is_some() && self.large_game_here().is_none() {
                    self.keys_after_you_closed(window, cx);
                }
            }
            Layer::AppPanel => self.go_to_chat(window, cx),
            Layer::Edit => self.cancel_edit(window, cx),
            Layer::QuickReactions => self.close_quick_reactions(window, cx),
            Layer::Confirm => self.answered(crate::confirm::Answer::No, window, cx),
            Layer::Recording => self.stop_voice_message(cx),
            Layer::Suggestions => {
                let writing_in = self.writing_in();
                if let Some(composer) = self.composer_mut(writing_in) {
                    composer.stop_suggesting(cx);
                }
            }
            Layer::CommandForm => self.close_form(self.writing_in(), cx),
            Layer::Command => self.cancel_command(self.writing_in(), window, cx),
            Layer::DraftGif => self.remove_draft_gif(self.writing_in(), cx),
            Layer::AiField => self.turn_to_ai(false, window, cx),
            Layer::Reply => {
                self.cancel_reply(self.writing_in(), cx);
            }
            Layer::Thread => self.close_thread(window, cx),
            Layer::PageBeside => self.close_page_beside(window, cx),
            Layer::Selection => self.clear_text_selection(),
            Layer::Highlight => self.clear_highlight(),
            Layer::AnswerCard => {
                self.dismiss_newest_card();
            }
            Layer::CatchUp => self.leave_catch_up(window, cx),
            Layer::TryingOut => self.stop_trying_out(window, cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #245 review: Escape on a message list goes back to the composer, keeping what's
    /// in it (a reply, a command, a GIF), so only these are the composer's.
    /// #270: Escape on a row closes what's open outside the composer, even under a
    /// reply or a GIF the composer holds, and leaves those be.
    #[test]
    fn escape_on_a_row_reaches_past_the_composer_s_layers() {
        let open = [Layer::Reply, Layer::Selection];
        assert_eq!(
            topmost_outside_composer(|l| open.contains(&l)),
            Some(Layer::Selection)
        );
        let open = [Layer::DraftGif, Layer::Thread, Layer::Highlight];
        assert_eq!(
            topmost_outside_composer(|l| open.contains(&l)),
            Some(Layer::Thread)
        );
        let open = [Layer::Reply, Layer::Command];
        assert_eq!(topmost_outside_composer(|l| open.contains(&l)), None);
    }

    #[test]
    fn the_composer_s_layers_are_what_it_holds() {
        let composer = [
            Layer::Recording,
            Layer::Suggestions,
            Layer::CommandForm,
            Layer::Command,
            Layer::DraftGif,
            Layer::Reply,
            Layer::AiField,
            Layer::AnswerCard,
        ];
        for layer in Layer::TOP_FIRST {
            assert_eq!(layer.in_composer(), composer.contains(&layer), "{layer:?}");
        }
    }

    #[test]
    fn the_topmost_open_layer_goes_first() {
        assert_eq!(topmost(|_| false), None);
        assert_eq!(
            topmost(|_| true),
            Some(Layer::Carried),
            "someone being dragged is let go before anything closes"
        );
        let open = [Layer::Panel, Layer::Confirm];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::Confirm),
            "a question over a dialog goes first"
        );
        let open = [Layer::Highlight, Layer::Selection, Layer::Edit];
        assert_eq!(topmost(|l| open.contains(&l)), Some(Layer::Edit));
        let open = [Layer::Highlight, Layer::Reply, Layer::Suggestions];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::Suggestions),
            "suggestions above the reply they're typed under"
        );
        let open = [Layer::Reply, Layer::DraftGif];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::DraftGif),
            "the GIF above the reply it answers with"
        );
        assert_eq!(topmost(|l| l == Layer::Highlight), Some(Layer::Highlight));
        let open = [Layer::Thread, Layer::Selection, Layer::ProfileCard];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::ProfileCard),
            "a profile card over the messages it was opened from"
        );
        let open = [Layer::EnlargedShare, Layer::Edit, Layer::Selection];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::EnlargedShare),
            "an enlarged share covers the messages being edited"
        );
        let open = [Layer::EnlargedBesideChat, Layer::Reply];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::Reply),
            "the chat beside it is in sight, so what's written there goes first"
        );
    }

    #[test]
    fn the_image_viewer_closes_before_what_it_covers_but_after_a_dialog_over_it() {
        let open = [
            Layer::ImageViewer,
            Layer::Edit,
            Layer::Thread,
            Layer::EnlargedShare,
        ];
        assert_eq!(topmost(|l| open.contains(&l)), Some(Layer::ImageViewer));
        let open = [Layer::ImageViewer, Layer::Panel];
        assert_eq!(
            topmost(|l| open.contains(&l)),
            Some(Layer::Panel),
            "Settings opened over the viewer closes first"
        );
    }
}
