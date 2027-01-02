//! Moving through a message list by keyboard (#238). ⇧Tab in a composer puts the
//! keyboard on its list's newest row; ↑ ↓ Home End move; the row reached shows its bar
//! and the bar's keys act on it (`toolbar.rs`); Enter does the likeliest thing (tries again
//! what wasn't sent, opens its thread, opens its picture), ⌘E edits it, `.` repeats your
//! last reaction, M (or the Menu key) opens More, A its author's menu, Space plays its
//! voice message or video, and Escape closes what's open (not the composer's own), else goes
//! back to the composer (Tab moves focus on). Focus stays on the list, and the row is reported
//! to screen readers as the focused item (`aria_active_descendant`).

use gpui::{
    App, Context, FocusHandle, Focusable as _, InteractiveElement, Subscription, Window, actions,
};
use yapp_client_core::cache::DeliveryState;

use super::cursor::{self, Move, RowCursor};
use super::model::Tool;
use super::toolbar::RowMenu;
use crate::composer::ComposeTarget;
use crate::keys;
use crate::search::Reply;
use crate::shell::Shell;
use crate::ui::menu::ShowMenu;
use crate::ui::shortcut;

actions!(
    yapp_rows,
    [
        FocusRows, RowUp, RowDown, FirstRow, LastRow, OpenRow, ReactAgain, EditRow, RowMore,
        RowAuthor, PlayRow, LeaveRows
    ]
);

/// What a screen reader says `pane`'s list's keys are: a thread's replies have no
/// threads of their own.
pub fn keys_hint(pane: ComposeTarget) -> String {
    let edit = shortcut::spoken(keys::EDIT.shown());
    match pane {
        ComposeTarget::Channel => format!(
            "Up and Down move through messages. Enter opens a thread or a picture, \
             or tries again what wasn't sent. E reacts, Period repeats your last reaction, \
             R replies, T replies in a thread, S saves, P pins, {edit} edits, \
             M opens more, A opens the author's menu, Space plays a voice message or \
             a video, Backspace deletes. Escape goes back to writing."
        ),
        ComposeTarget::Thread => format!(
            "Up and Down move through replies. Enter opens a picture, or tries again what \
             wasn't sent. E reacts, Period repeats your last reaction, R replies, S saves, \
             P pins, {edit} edits, \
             M opens more, A opens the author's menu, Space plays a voice message or \
             a video, Backspace deletes. Escape goes back to writing."
        ),
    }
}

/// The key context word a message composer's input carries ([`TextInput::of_kind`]).
///
/// [`TextInput::of_kind`]: crate::text_input::TextInput::of_kind
pub const COMPOSER_KIND: &str = "Composer";

impl Shell {
    /// Keep [`Shell::rows_focused`] right as `pane`'s list (`handle`) gains and loses
    /// focus.
    pub(crate) fn watch_rows_focus(
        handle: &FocusHandle,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        [
            cx.on_focus(handle, window, move |this, _, cx| {
                this.rows_focused = Some(pane);
                cx.notify();
            }),
            cx.on_blur(handle, window, move |this, _, cx| {
                if this.rows_focused == Some(pane) {
                    this.rows_focused = None;
                    cx.notify();
                }
            }),
        ]
    }

    /// The focus handle of `pane`'s list, if it's shown.
    pub(crate) fn rows_focus(&self, pane: ComposeTarget) -> Option<&FocusHandle> {
        match pane {
            ComposeTarget::Channel => self.list.as_ref().map(|_| &self.list_focus),
            ComposeTarget::Thread => self.thread.as_ref().map(|t| &t.list_focus),
        }
    }

    /// The keyboard's row in `pane`, while that list has focus: drawn with its bar out.
    pub(crate) fn keyboard_row(&self, pane: ComposeTarget) -> Option<i64> {
        self.row_cursor
            .filter(|c| c.pane == pane && self.rows_focused == Some(pane))
            .map(|c| c.local_id)
    }

    /// The keyboard's row in `pane`, focused or not (the keys act on it only while its
    /// list has focus, which their binding to the list's context already says).
    pub(crate) fn cursor_in(&self, pane: ComposeTarget) -> Option<i64> {
        self.row_cursor
            .filter(|c| c.pane == pane)
            .map(|c| c.local_id)
    }

    /// The row keys, on a message list's element. Each acts only while the list itself
    /// has focus: in a box inside it (an edit's), letters and keys the box doesn't take
    /// go back to it ([`Context::propagate`]).
    pub(crate) fn on_row_keys<E: InteractiveElement>(
        &self,
        el: E,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> E {
        el.on_action(Self::row_key::<RowUp>(
            pane,
            |s, p, _, cx| s.move_cursor(p, Move::Up, cx),
            cx,
        ))
        .on_action(Self::row_key::<RowDown>(
            pane,
            |s, p, _, cx| s.move_cursor(p, Move::Down, cx),
            cx,
        ))
        .on_action(Self::row_key::<FirstRow>(
            pane,
            |s, p, _, cx| s.move_cursor(p, Move::First, cx),
            cx,
        ))
        .on_action(Self::row_key::<LastRow>(
            pane,
            |s, p, _, cx| s.move_cursor(p, Move::Last, cx),
            cx,
        ))
        .on_action(Self::row_key::<OpenRow>(pane, Self::open_cursor_row, cx))
        .on_action(Self::row_key::<ReactAgain>(
            pane,
            Self::react_again_to_cursor_row,
            cx,
        ))
        .on_action(Self::row_key::<EditRow>(pane, Self::edit_cursor_row, cx))
        .on_action(Self::row_key::<RowMore>(pane, Self::open_cursor_more, cx))
        // The message's own menu, as a right-click on it.
        .on_action(Self::row_key::<ShowMenu>(pane, Self::open_cursor_more, cx))
        .on_action(Self::row_key::<RowAuthor>(
            pane,
            Self::open_cursor_author,
            cx,
        ))
        .on_action(Self::row_key::<PlayRow>(pane, Self::play_cursor_row, cx))
        // Escape closes what's open first, as anywhere (`escape.rs`), but not what the
        // composer holds (a reply, a command, a GIF): with that, or nothing, open it
        // goes back to writing.
        .on_action(Self::row_key::<LeaveRows>(
            pane,
            |s, p, window, cx| {
                if !s.escape_outside_composer(window, cx) {
                    s.focus_composer_of(p, window, cx);
                }
                cx.notify();
            },
            cx,
        ))
    }

    /// A listener for row key `A` that runs `run` while `pane`'s list has focus.
    fn row_key<A: gpui::Action>(
        pane: ComposeTarget,
        run: fn(&mut Self, ComposeTarget, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &A, window, cx| {
            match this.rows_focus(pane).is_some_and(|f| f.is_focused(window)) {
                true => run(this, pane, window, cx),
                false => cx.propagate(),
            }
        })
    }

    /// ⇧Tab in a composer: onto its list, at the row the keyboard was on if it's still
    /// there, else the newest.
    pub(crate) fn focus_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = [ComposeTarget::Channel, ComposeTarget::Thread]
            .into_iter()
            .find(|&p| {
                self.composer(p)
                    .is_some_and(|c| c.input.focus_handle(cx).is_focused(window))
            });
        // No list to go to (an empty channel): ⇧Tab moves focus back, as anywhere.
        if !pane.is_some_and(|p| self.go_to_rows(p, window, cx)) {
            window.focus_prev(cx);
        }
    }

    /// Onto `pane`'s list, at the row the keyboard was on if it's still there, else the
    /// newest (⇧Tab, or "Go to the messages" in ⇧⌘J).
    /// Whether it went: not when the list is missing or empty.
    pub(crate) fn go_to_rows(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(handle) = self.rows_focus(pane).cloned() else {
            return false;
        };
        let at = self.cursor_position(pane);
        let count = self.list_of(pane).map_or(0, |l| l.len());
        // Held still: stay on it; else land on the newest.
        let Some(land) = at.or_else(|| cursor::moved(None, count, Move::Last)) else {
            return false;
        };
        self.put_cursor(pane, Some(land));
        self.let_boxes_rest();
        window.focus(&handle, cx);
        cx.notify();
        true
    }

    /// Where the keyboard's row in `pane` is in its list. A row that went leaves it on
    /// its neighbour ([`cursor::settle`]), which it then points at.
    fn cursor_position(&mut self, pane: ComposeTarget) -> Option<usize> {
        let c = self.row_cursor.filter(|c| c.pane == pane)?;
        let list = self.list_of(pane)?;
        let found = list.view.position_of(c.local_id).ok().flatten();
        let Some(ix) = cursor::settle(found, c.ix, list.len()) else {
            self.row_cursor = None;
            return None;
        };
        let local_id = match found {
            Some(_) => c.local_id,
            None => list.row(ix)?.local_id,
        };
        self.row_cursor = Some(RowCursor { pane, local_id, ix });
        Some(ix)
    }

    /// After `pane`'s list changed: the keyboard's row settles where it is now (on a
    /// neighbour if it went), so it stays drawn; `prepended` older rows moved it down.
    pub(crate) fn settle_cursor(&mut self, pane: ComposeTarget, prepended: usize) {
        if let Some(c) = self.row_cursor.as_mut().filter(|c| c.pane == pane) {
            c.ix += prepended;
        }
        self.cursor_position(pane);
    }

    /// Put the keyboard on row `ix` of `pane`'s list and scroll it into view.
    pub(crate) fn put_cursor(&mut self, pane: ComposeTarget, ix: Option<usize>) {
        let Some(list) = self.list_of(pane) else {
            return;
        };
        let Some((ix, row)) = ix.and_then(|ix| Some((ix, list.row(ix)?))) else {
            self.row_cursor = None;
            return;
        };
        crate::list_scroll::reveal_if_hidden(&list.state, ix);
        self.row_cursor = Some(RowCursor {
            pane,
            local_id: row.local_id,
            ix,
        });
    }

    fn move_cursor(&mut self, pane: ComposeTarget, step: Move, cx: &mut Context<Self>) {
        // From the keyboard's row, else from the one under the pointer.
        let hovered = self.hovered_row;
        let at = self.cursor_position(pane).or_else(|| {
            let list = self.list_of(pane)?;
            list.view.position_of(hovered?).ok().flatten()
        });
        let count = self.list_of(pane).map_or(0, |l| l.len());
        if pane == ComposeTarget::Channel && cursor::wants_older(at, step) {
            self.load_older(cx);
        }
        self.put_cursor(pane, cursor::moved(at, count, step));
        cx.notify();
    }

    /// Enter: what the row asks for most. One that wasn't sent is tried again. Then its
    /// thread: a root opens its own; a reply also sent to the channel opens its thread at
    /// it. Then its first picture.
    fn open_cursor_row(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.key_target_row(pane, window) else {
            return cx.propagate();
        };
        if matches!(row.state, DeliveryState::Failed { .. }) {
            return self.retry(row.local_id, cx);
        }
        let shown = !row.deleted && !self.is_collapsed(&row);
        let picture = (row.attachments.iter()).find(|f| shown && f.image.is_some() && !f.sticker);
        match (pane, row.thread_root, row.id, self.channel) {
            // Where its summary button is (it would open it too).
            (ComposeTarget::Channel, None, _, _) if self.summary_drawn(&row, pane) => {
                self.open_thread(&row, window, cx)
            }
            (ComposeTarget::Channel, Some(root), Some(id), Some(channel)) => {
                self.open_thread_at(channel, root, Reply::Server(id), window, cx)
            }
            _ => match picture {
                Some(picture) => self.open_image_viewer_from(picture.clone(), pane, window, cx),
                None => cx.propagate(),
            },
        }
    }

    /// `.`: your last reaction again, on a row that takes reactions.
    fn react_again_to_cursor_row(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.key_target_row(pane, window) {
            Some(row) if self.tools_on(pane, &row).contains(&Tool::React) => {
                self.react_again(pane, &row, window, cx)
            }
            _ => cx.propagate(),
        }
    }

    fn edit_cursor_row(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.key_target_row(pane, window) {
            Some(row) if self.row_actions_for(pane, &row).edit => {
                self.start_edit(pane, &row, window, cx)
            }
            _ => cx.propagate(),
        }
    }

    /// Space: play the row's voice message or video, or stop it.
    fn play_cursor_row(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.key_target_row(pane, window);
        let played = row.is_some_and(|row| {
            self.play_row(&row, pane, window, cx) || self.play_video_row(&row, pane, window, cx)
        });
        if !played {
            cx.propagate();
        }
    }

    /// M: the row's More menu, its first item lit for the arrow keys.
    fn open_cursor_more(
        &mut self,
        pane: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.key_target_row(pane, window) else {
            return cx.propagate();
        };
        let can = self.row_actions_for(pane, &row);
        if super::model::more(&can).is_empty() {
            return;
        }
        // The keys can't go to a link or a code block, so their rows are here: last, as M,
        // Down and Enter is a habit for the first row and mustn't open a site.
        let links = self.links_of(&row);
        let target = RowMenu::of_message(row.local_id, pane).with_links_last(links);
        let target = target.with_code(self.code_of(&row));
        self.row_menu.keyed(target, window, cx);
        cx.notify();
    }

    /// ⌘C with no text selected: the keyboard's row's words (not a folded one's).
    /// Whether it copied: with no keyboard row, ⌘C is left to whatever else takes it.
    pub(crate) fn copy_cursor_row(&mut self, pane: ComposeTarget, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.cursor_row(pane) else {
            return false;
        };
        if let Some(text) = copied_text(&row.body, self.is_collapsed(&row)) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
        true
    }

    /// The keyboard's row in `pane`, as held.
    pub(crate) fn cursor_row(
        &self,
        pane: ComposeTarget,
    ) -> Option<yapp_client_core::cache::MessageView> {
        let local_id = self.cursor_in(pane)?;
        match pane {
            ComposeTarget::Channel => self.list.as_ref()?.loaded_row(local_id),
            ComposeTarget::Thread => self.thread.as_ref()?.list.loaded_row(local_id),
        }
    }

    /// A click on a row hands the keys to the pointer: they act on the row under it
    /// (and its bar shows) until ↑ or ↓ takes the keyboard back to a row.
    pub(crate) fn clicked_row(&mut self, pane: ComposeTarget) {
        if self.row_cursor.is_some_and(|c| c.pane == pane) {
            self.row_cursor = None;
        }
    }
}

/// What ⌘C copies of a row saying `body`: its words as shown (markup taken out, as a
/// selection copies them), none if it's folded or says nothing.
fn copied_text(body: &str, collapsed: bool) -> Option<String> {
    let text = yapp_client_core::format::rendered(body).text;
    (!collapsed && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        AppContext as _, Entity, FocusHandle, IntoElement, ParentElement as _, Render,
        TestAppContext, VisualTestContext, div,
    };

    use super::*;
    use crate::message_row::toolbar::LIST_CONTEXT;
    use crate::text_input::TextInput;
    use crate::theme::Theme;

    /// A composer under a message list with an edit box in it, as the shell lays them
    /// out, writing down which row actions reach the list.
    struct Pane {
        list: FocusHandle,
        edit_box: Entity<TextInput>,
        composer: Entity<TextInput>,
        heard: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let note = |what: &'static str| {
                let heard = self.heard.clone();
                move || heard.borrow_mut().push(what)
            };
            let (up, leave, enter, more, focus_rows) = (
                note("up"),
                note("leave"),
                note("enter"),
                note("more"),
                note("rows"),
            );
            div()
                .on_action(move |_: &FocusRows, _, _| focus_rows())
                .child(
                    div()
                        .key_context(LIST_CONTEXT)
                        .track_focus(&self.list)
                        .on_action(move |_: &RowUp, _, _| up())
                        .on_action(move |_: &LeaveRows, _, _| leave())
                        .on_action(move |_: &OpenRow, _, _| enter())
                        // As `Shell::row_key` does: only while the list itself has
                        // focus, else handed back.
                        .on_action({
                            let list = self.list.clone();
                            move |_: &RowMore, window, cx| match list.is_focused(window) {
                                true => more(),
                                false => cx.propagate(),
                            }
                        })
                        .child(self.edit_box.clone()),
                )
                .child(self.composer.clone())
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<Pane>, &mut VisualTestContext) {
        cx.update(crate::keys::bind_keys);
        let colors = crate::shell::input_colors(&Theme::load(true));
        cx.add_window_view(|_, cx| Pane {
            list: cx.focus_handle(),
            edit_box: cx.new(|cx| TextInput::new("Edit", colors, cx).multiline(5)),
            composer: cx.new(|cx| {
                TextInput::new("Message", colors, cx)
                    .multiline(10)
                    .of_kind(COMPOSER_KIND)
            }),
            heard: Rc::default(),
        })
    }

    fn heard(pane: &Entity<Pane>, cx: &mut VisualTestContext) -> Vec<&'static str> {
        pane.read_with(cx, |p, _| p.heard.take())
    }

    /// #245 review: a thread's replies have no threads, so their hint says no thread keys.
    #[test]
    fn each_list_s_hint_says_only_its_own_keys() {
        let channel = keys_hint(ComposeTarget::Channel);
        assert!(channel.contains("Enter opens a thread") && channel.contains("T replies"));
        let thread = keys_hint(ComposeTarget::Thread);
        assert!(!thread.contains("thread"), "{thread}");
        assert!(thread.contains("R replies") && thread.contains("Escape"));
    }

    /// #868: there's no Command key on a Windows keyboard.
    #[test]
    fn each_list_s_hint_has_this_systems_key_for_editing() {
        for pane in [ComposeTarget::Channel, ComposeTarget::Thread] {
            let said = std::cell::RefCell::new(Vec::new());
            shortcut::testing::with_both_names(&mut (), |_| {
                let hint = keys_hint(pane);
                let edits = hint.split(", ").find(|part| part.ends_with(" edits"));
                said.borrow_mut().extend(edits.map(str::to_owned));
            });
            assert_eq!(said.into_inner(), ["Command E edits", "Control E edits"]);
        }
    }

    /// #245 review: ⌘C on a row copies its words as shown, without the markup.
    #[test]
    fn a_row_copies_as_shown() {
        assert_eq!(
            copied_text("**bold** and `code`", false).as_deref(),
            Some("bold and code")
        );
        assert_eq!(copied_text("folded", true), None, "a folded row's words");
        assert_eq!(copied_text("", false), None);
    }

    /// #238: ⇧Tab in a composer asks for the list, unless a command's chip takes it.
    #[gpui::test]
    fn shift_tab_in_a_composer_asks_for_its_list(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let composer = pane.read_with(cx, |p, _| p.composer.clone());
        cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(heard(&pane, cx), ["rows"]);
        composer.update(cx, |c, cx| {
            c.set_reports_start(true);
            cx.notify()
        });
        cx.simulate_keystrokes("shift-tab");
        assert!(heard(&pane, cx).is_empty(), "the chip's ⇧Tab");
        // #245 review: any other box, multi-line or not, keeps ⇧Tab for moving focus.
        let edit_box = pane.read_with(cx, |p, _| p.edit_box.clone());
        cx.update(|window, cx| window.focus(&edit_box.focus_handle(cx), cx));
        cx.simulate_keystrokes("shift-tab");
        assert!(heard(&pane, cx).is_empty(), "an edit box's ⇧Tab");
    }

    /// #238: the list's keys reach it while it has focus, and not while a box inside it
    /// (an edit) does, where ↑ and Escape are the box's.
    #[gpui::test]
    fn the_row_keys_work_on_the_list_not_in_a_box_inside_it(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let list = pane.read_with(cx, |p, _| p.list.clone());
        cx.update(|window, cx| window.focus(&list, cx));
        cx.simulate_keystrokes("up enter m escape");
        assert_eq!(heard(&pane, cx), ["up", "enter", "more", "leave"]);
        // #245 review: Tab moves focus on, as anywhere; only Escape leaves.
        cx.update(|window, cx| window.focus(&list, cx));
        cx.simulate_keystrokes("tab");
        assert!(heard(&pane, cx).is_empty(), "Tab isn't the list's");
        let edit_box = pane.read_with(cx, |p, _| p.edit_box.clone());
        cx.update(|window, cx| window.focus(&edit_box.focus_handle(cx), cx));
        // The box takes ↑ Enter and Escape itself. (Letters reach the list's keys,
        // whose handlers hand them back while the list itself hasn't focus.)
        cx.simulate_keystrokes("up enter escape");
        assert_eq!(heard(&pane, cx), Vec::<&str>::new(), "the box's");
        cx.simulate_keystrokes("m");
        assert!(heard(&pane, cx).is_empty());
        assert_eq!(
            edit_box.read_with(cx, |b, _| b.text().to_owned()),
            "m",
            "a letter handed back is typed"
        );
    }
}
