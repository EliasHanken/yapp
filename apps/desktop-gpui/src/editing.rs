//! Editing and deleting messages from the chat. Edit opens the message's text in place,
//! in a box of its own (Enter saves, Escape cancels; Up in an empty composer edits your
//! newest message), so a draft in the composer is left alone. While editing, files can
//! be removed and the GIF swapped, removed or added (`edit_gif.rs`). Delete asks first,
//! in the confirm dialog.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Role, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, canvas, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_domain::{AttachmentId, ChannelId, MessageBody, MessageId};
use yapp_protocol::http::GifChange;

use crate::channel_gone::UNSENT_SHOWN_FOR;
use crate::composer::ComposeTarget;
use crate::confirm::Confirmation;
use crate::emoji_picker::EmojiTarget;
use crate::errors;
use crate::icons::Icon;
use crate::message_actions::last_editable;
use crate::shell::{Shell, input_colors};
use crate::text_input::{Cancel, CaretMoved, MESSAGE_ROW, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::unsent::excerpt;

/// A message being edited in place.
pub struct Editing {
    /// Where the message is shown: the caret goes back to that composer afterwards.
    pub pane: ComposeTarget,
    pub channel: ChannelId,
    pub message: MessageId,
    pub input: Entity<TextInput>,
    /// The chat or thread it's in, where an edit you leave waits for you.
    place: Timeline,
    /// The message's text when editing began.
    was: String,
    /// The message's files when editing began.
    pub files: Vec<AttachmentId>,
    /// Files marked for removal, removed on save.
    pub removed: Vec<AttachmentId>,
    /// What happens to the message's GIF on save.
    pub gif: crate::edit_gif::EditGif,
    /// Why the last save failed, or why it can't be saved.
    pub error: Option<String>,
    pub saving: bool,
    /// Whether the edit box, not the composer, is where you were last typing: the
    /// composer's emoji button then writes here.
    pub typing_here: bool,
    /// Whether any of the box was in view when the messages round it were drawn last (it may
    /// be scrolled away): in the chat, and in the thread, as a reply can be in both.
    seen: Rc<[Cell<bool>; 2]>,
    _subs: [Subscription; 4],
}

impl Editing {
    /// Is this the edit of `message`?
    pub fn is(&self, message: Option<MessageId>) -> bool {
        Some(self.message) == message
    }

    /// Whether anything would be lost with it.
    fn has_changes(&self, cx: &App) -> bool {
        self.input.read(cx).text() != self.was
            || !self.removed.is_empty()
            || self.gif.request() != GifChange::Keep
    }
}

/// How far back Up looks for your newest message.
const EDIT_LOOKBACK: usize = 50;

impl Shell {
    pub(crate) fn start_edit(
        &mut self,
        pane: ComposeTarget,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(message), Some(place)) =
            (self.channel, row.id, self.timeline_of(pane))
        else {
            return;
        };
        // The toolbar that started this goes away with no "pointer left" to clear it.
        self.over_toolbar = None;
        // One at a time: the one you had open waits, or goes on here if it's this message's.
        self.leave_edit(cx);
        if let Some(at) = self.edits_left.iter().position(|e| e.message == message) {
            let edit = self.edits_left.remove(at);
            window.focus(&edit.input.focus_handle(cx), cx);
            self.editing = Some(Editing {
                pane,
                place,
                typing_here: true,
                ..edit
            });
            return cx.notify();
        }
        let (theme, colors) = (self.theme, input_colors(&self.theme));
        let body = row.body.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Edit message", colors, cx)
                .multiline(10)
                .formatted(crate::shell::rich_colors(&theme));
            input.set_text(body, cx);
            input
        });
        let subs = [
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                this.save_edit(window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Cancel, window, cx| {
                this.cancel_edit(window, cx)
            }),
            cx.subscribe(&input, |this, input, _: &CaretMoved, cx| {
                this.selection_moved(&input, cx)
            }),
            cx.on_focus(&input.focus_handle(cx), window, |this, _, _| {
                if let Some(e) = this.editing.as_mut() {
                    e.typing_here = true;
                }
            }),
        ];
        window.focus(&input.focus_handle(cx), cx);
        self.editing = Some(Editing {
            pane,
            channel,
            message,
            input,
            place,
            was: row.body.clone(),
            files: row.attachments.iter().map(|f| f.id).collect(),
            removed: Vec::new(),
            gif: crate::edit_gif::EditGif::new(row.gif.clone()),
            error: None,
            saving: false,
            typing_here: true,
            seen: Rc::default(),
            _subs: subs,
        });
        cx.notify();
    }

    /// Up in `pane`'s empty composer: edit your newest message there (in a thread, your
    /// newest reply).
    pub(crate) fn edit_last(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (me, may_post) = (self.client.user_id(), self.may_change_words());
        let Some(list) = self.list_of(pane) else {
            return;
        };
        let len = list.len();
        let rows: Vec<MessageView> = (len.saturating_sub(EDIT_LOOKBACK)..len)
            .filter_map(|i| list.row(i))
            .collect();
        if let Some(row) = last_editable(&rows, me, may_post).cloned() {
            self.start_edit(pane, &row, window, cx);
        }
    }

    pub(crate) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.focus_composer_of(editing.pane, window, cx);
            cx.notify();
        }
    }

    /// Leaving where the edit is: what you changed waits there, as a draft does.
    pub(crate) fn leave_edit(&mut self, cx: &App) {
        let edit = self.editing.take().filter(|e| e.has_changes(cx));
        self.edits_left.extend(edit);
    }

    /// `place` is open: the edit you left there last goes on, unless you're editing something
    /// else. The composer keeps the keyboard.
    pub(crate) fn return_to_edit(&mut self, place: Timeline, cx: &mut Context<Self>) {
        self.drop_edits_of_deleted(place, cx);
        if self.editing.is_some() {
            return;
        }
        // One whose message isn't held here now would be nowhere to be seen.
        let held = |e: &Editing| matches!(self.client.message(e.message), Ok(Some(_)));
        let mut left = self.edits_left.iter();
        if let Some(at) = left.rposition(|e| e.place == place && held(e)) {
            let edit = self.edits_left.remove(at);
            self.editing = Some(Editing {
                typing_here: false,
                ..edit
            });
        }
    }

    /// The edits left in `place` whose messages were deleted meanwhile go, saying what you
    /// had written.
    fn drop_edits_of_deleted(&mut self, place: Timeline, cx: &mut Context<Self>) {
        let there = self.edits_left.iter().filter(|e| e.place == place);
        let there: Vec<MessageId> = there.map(|e| e.message).collect();
        let deleted = self.client.deleted_among(&there).unwrap_or_default();
        let gone = (self.edits_left).extract_if(.., |e| deleted.contains(&e.message));
        let wrote = gone.filter_map(|e| {
            let text = e.input.read(cx).text();
            (*text != e.was && !text.trim().is_empty()).then(|| excerpt(text))
        });
        let wrote = wrote.collect::<Vec<_>>().join("”, “");
        if !wrote.is_empty() {
            let line =
                format!("The message you were editing was deleted. You had written: “{wrote}”");
            self.show_toast_for(line, None, Some(UNSENT_SHOWN_FOR), cx);
        }
    }

    /// Whether Escape may throw the edit away: nothing in it is lost, or you see it.
    pub(crate) fn edit_may_go(&self, window: &Window, cx: &App) -> bool {
        let edit = self.editing.as_ref();
        edit.is_none_or(|edit| self.sees(edit, window) || !edit.has_changes(cx))
    }

    /// Whether the box of `edit` is in view: it was when its messages were drawn last, and
    /// they're on screen now.
    fn sees(&self, edit: &Editing, window: &Window) -> bool {
        [ComposeTarget::Channel, ComposeTarget::Thread]
            .into_iter()
            .filter(|pane| edit.seen[*pane as usize].get())
            .filter_map(|pane| self.rows_focus(pane))
            .any(|messages| messages.is_rendered(window))
    }

    /// `pane`'s messages are being drawn anew: whether the edit is in view there is to be
    /// seen. Not with every draw of the window, most of which only repeat them
    /// (`sections.rs`).
    pub(crate) fn look_for_edit(&self, pane: ComposeTarget) {
        if let Some(edit) = &self.editing {
            edit.seen[pane as usize].set(false);
        }
    }

    /// Something changed in `channel`, or anywhere: the edit you have open there goes with
    /// its message if that was deleted, saying what you had written.
    pub(crate) fn mind_edit_of_deleted(
        &mut self,
        channel: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) {
        let there = |e: &&Editing| channel.is_none_or(|channel| channel == e.channel);
        let Some(edit) = self.editing.as_ref().filter(there) else {
            return;
        };
        let deleted = self.client.deleted_among(&[edit.message]);
        if deleted.is_ok_and(|deleted| !deleted.is_empty()) {
            let place = edit.place;
            self.edit_gone = Some(edit.input.focus_handle(cx));
            self.leave_edit(cx);
            self.drop_edits_of_deleted(place, cx);
            cx.notify();
        }
    }

    /// Before drawing: the keys of an edit that went with its message are the window's, as
    /// you may be typing still. The message box would send that, and on the messages the
    /// letters pin and delete.
    pub(crate) fn settle_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .edit_gone
            .take()
            .is_some_and(|keys| keys.is_focused(window))
        {
            window.focus(&self.focus, cx);
        }
    }

    /// Mark one of the edited message's files for removal, or bring it back.
    pub(crate) fn toggle_removed(&mut self, file: AttachmentId, cx: &mut Context<Self>) {
        if let Some(e) = self.editing.as_mut() {
            match e.removed.iter().position(|f| *f == file) {
                Some(i) => {
                    e.removed.remove(i);
                }
                None => e.removed.push(file),
            }
            e.error = None;
            cx.notify();
        }
    }

    /// Enter while editing: save. The edit stays open until the server accepts it.
    pub(crate) fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_mut() else {
            return;
        };
        if editing.saving {
            return;
        }
        let text = editing.input.read(cx).text().to_string();
        let files_left = editing.files.len() - editing.removed.len();
        let gif_left = editing.gif.shown().is_some();
        if let Err(e) = check_edit(&text, files_left, gif_left) {
            editing.error = Some(e);
            cx.notify();
            return;
        }
        editing.saving = true;
        editing.error = None;
        let (channel, message, removed) =
            (editing.channel, editing.message, editing.removed.clone());
        let gif = editing.gif.request();
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .edit_message_with(channel, message, &text, &removed, gif)
                .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                let failed = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(why) = failed {
                    // It may wait where you left it.
                    let mut edits = s.editing.iter_mut().chain(&mut s.edits_left);
                    if let Some(e) = edits.find(|e| e.message == message) {
                        e.saving = false;
                        e.error = Some(format!("Not saved: {why}"));
                    }
                } else {
                    s.edits_left.retain(|e| e.message != message);
                    if let Some(e) = s.editing.take_if(|e| e.message == message) {
                        s.focus_composer_of(e.pane, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The edit box that stands in for the message's text, with how to leave it.
    pub(crate) fn render_edit_box(
        &self,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editing) = self.editing.as_ref() else {
            return div().into_any_element();
        };
        let t = self.theme;
        let c = t.colors;
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .map(reachable)
                .text_color(c.accent_text)
                .cursor_pointer()
                .hover(|s| s.underline())
                .focus_visible(|s| s.underline())
                .child(label)
        };
        let help = if editing.saving {
            div().child("Saving…").into_any_element()
        } else {
            div()
                .flex()
                .gap(px(3.0))
                .child("Esc to")
                .child(
                    link("edit-cancel", "cancel")
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_edit(window, cx))),
                )
                .child("· Enter to")
                .child(
                    link("edit-save", "save")
                        .on_click(cx.listener(|this, _, window, cx| this.save_edit(window, cx))),
                )
                .into_any_element()
        };
        let seen = editing.seen.clone();
        let look = canvas(
            move |bounds, window, _| {
                let shown = window.content_mask().bounds.intersects(&bounds);
                let seen = &seen[pane as usize];
                seen.set(seen.get() || shown);
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .child(look.absolute().inset_0())
            // A click on a row focuses the message list; inside the edit it must not.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .pt(px(2.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.accent)
                    .bg(c.bg)
                    .text_size(px(t.size.body))
                    .line_height(px(MESSAGE_ROW))
                    .flex()
                    .items_start()
                    .gap(Theme::space(2))
                    .child(div().flex_1().min_w_0().child(editing.input.clone()))
                    .child(
                        icon_button("edit-gifs", Icon::Gif, "Add or swap the GIF", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_gif_picker_for(EmojiTarget::Edit, window, cx)
                            })),
                    )
                    .child(
                        icon_button("edit-emoji", Icon::Emoji, "Emoji", &t)
                            .size(px(MESSAGE_ROW))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_emoji_picker(EmojiTarget::Edit, window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(help),
            )
            .when_some(editing.error.clone(), |d, e| {
                d.child(problem(e, &t).text_size(px(t.size.caption)))
            })
            .into_any_element()
    }

    /// Delete on a message: ask first, quoting it.
    pub(crate) fn delete_row(
        &mut self,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(message)) = (self.channel, row.id) else {
            return;
        };
        let ask = crate::confirm::asks::delete_message(&row.body);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.delete_message(channel, message, cx)
        });
        self.ask(confirmation, window, cx);
    }

    fn delete_message(&mut self, channel: ChannelId, message: MessageId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.delete_message(channel, message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => s.show_failure(Some("Not deleted"), &e, cx),
                    Err(e) => s.show_problem(format!("Not deleted: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Whether an edit leaving `text`, `files_left` files and maybe a GIF can be saved, or
/// why not (said before asking the server, which checks the same).
pub fn check_edit(text: &str, files_left: usize, gif_left: bool) -> Result<(), String> {
    match MessageBody::parse_optional(text) {
        Err(e) => Err(errors::sentence(&e.to_string())),
        Ok(None) if files_left == 0 && !gif_left => {
            Err("A message needs text, a file or a GIF. To remove it all, delete it.".into())
        }
        Ok(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_needs_text_a_file_or_a_gif() {
        assert!(check_edit("new words", 0, false).is_ok());
        assert!(check_edit("", 1, false).is_ok(), "the file carries it");
        assert!(check_edit("  \n", 2, false).is_ok());
        assert!(check_edit("", 0, true).is_ok(), "the GIF carries it");
        let empty = check_edit(" ", 0, false).unwrap_err();
        assert!(empty.contains("delete"), "{empty}");
        let long = "x".repeat(yapp_domain::MAX_BODY_CHARS + 1);
        assert!(
            check_edit(&long, 1, true).is_err(),
            "too long even with a file"
        );
    }
}
