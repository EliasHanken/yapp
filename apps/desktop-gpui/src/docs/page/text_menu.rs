//! The right-click menu of a page's text, where it's written and where it's read. First what's
//! under the pointer (a picture, a link, a name, a task), then what's selected, then what can be
//! put there. Only what the person may do is offered. ⇧F10 and the Menu key open it at the
//! caret.

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, MouseDownEvent, Pixels, Point, Window, point, px,
};
use yapp_domain::{DocEdit, DocId, Stays, WorkspaceId};
use yapp_protocol::http::UserDto;

use super::super::adding::TakesPictures as _;
use super::super::cells::{self, TableDo};
use super::super::marks::{self, Markup};
use super::super::nameable::Nameable;
use super::super::person::{Someone, Wants};
use super::super::reader::{ReadSpot, Reader};
use super::super::text_editor::TextEditor;
use super::super::under::Under;
use super::{DocsAsk, DocsPage, Inside, Part};
use crate::file_menu::FileAction;
use crate::icons::Icon;
use crate::keys;
use crate::profile_card::mentioned;
use crate::remote::Remote;
use crate::text_input::{Copy, Cut, Paste};
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};

/// Something to do with a page's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextAction {
    Picture(FileAction),
    OpenLink,
    CopyAddress,
    Profile,
    Tick,
    Cut,
    Copy,
    CopyAsMarkdown,
    Paste,
    SelectAll,
    Comment,
    Mark(Markup),
    AddPicture,
    Table(TableDo),
    EditHere,
}

/// What a right-click was on, and what may be done there.
#[derive(Clone, PartialEq)]
pub(super) struct TextSpot {
    /// The page it's in, if it's one already: another may be shown before something's chosen.
    doc: Option<DocId>,
    under: Under,
    /// Where the block is that was read. `None` in the text that's written.
    read: Option<ReadSpot>,
    /// The Markdown then: others may write while the menu is open.
    text: String,
    has_selection: bool,
    /// The name under it is someone's here.
    is_someone: bool,
    may_comment: bool,
    /// Here, or for one that's read where it's written.
    may_write: bool,
    /// Tick a task and change a table right there. Where it's read that takes typing together.
    may_change_there: bool,
    may_add_picture: bool,
    /// What can be put on what's selected, and whether it has it.
    marks: Vec<(Markup, bool)>,
}

/// The formats, in the groups the menu has them in.
const WORDS: [Markup; 5] = [
    Markup::Bold,
    Markup::Italic,
    Markup::Strike,
    Markup::Code,
    Markup::Link,
];
const LINES: [Markup; 8] = [
    Markup::Heading(1),
    Markup::Heading(2),
    Markup::Heading(3),
    Markup::Bullets,
    Markup::Numbers,
    Markup::Tasks,
    Markup::Quote,
    Markup::CodeBlock,
];
const PUT_IN: [Markup; 2] = [Markup::Table, Markup::Divider];

type Item = MenuItem<TextAction>;

impl TextSpot {
    fn menu(&self) -> Menu<TextAction> {
        let groups = [self.about_this(), self.about_selected(), self.changes()];
        joined("doc-text-menu", "Text", groups)
    }

    /// What's under the pointer.
    fn about_this(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if self.under.picture.is_some() {
            let all = [FileAction::Open, FileAction::Copy, FileAction::Save];
            items.extend(all.map(|does| does.item(TextAction::Picture(does))));
        }
        if self.under.link.is_some() {
            let open = MenuItem::new(TextAction::OpenLink, "Open link").icon(Icon::OpenExternally);
            let copy = MenuItem::new(TextAction::CopyAddress, "Copy address").icon(Icon::Link);
            items.extend([open, copy]);
        }
        if self.is_someone {
            items.push(MenuItem::new(TextAction::Profile, "View profile").icon(Icon::Profile));
        }
        if let Some((_, done)) = self.under.task.filter(|_| self.may_change_there) {
            let label = if done {
                "Mark as not done"
            } else {
                "Mark as done"
            };
            items.push(MenuItem::new(TextAction::Tick, label).icon(Icon::Tasks));
        }
        items
    }

    fn about_selected(&self) -> Vec<Item> {
        let some = self.has_selection;
        let copy = MenuItem::new(TextAction::Copy, "Copy")
            .icon(Icon::Copy)
            .shortcut(keys::COPY.shown())
            .enabled(some);
        let mut items = Vec::new();
        match &self.read {
            Some(read) => {
                items.push(copy);
                if !read.source.is_empty() {
                    let label = "Copy this part as Markdown";
                    items.push(MenuItem::new(TextAction::CopyAsMarkdown, label).icon(Icon::Copy));
                }
            }
            None => items.extend([
                MenuItem::new(TextAction::Cut, "Cut")
                    .icon(Icon::Cut)
                    .shortcut(keys::CUT.shown())
                    .enabled(some),
                copy,
                MenuItem::new(TextAction::Paste, "Paste")
                    .icon(Icon::Paste)
                    .shortcut(keys::PASTE.shown()),
                MenuItem::new(TextAction::SelectAll, "Select all")
                    .shortcut(keys::SELECT_ALL.shown()),
            ]),
        }
        if self.may_comment {
            let label = if some {
                "Comment on this"
            } else {
                "Comment on the page"
            };
            let comment = MenuItem::new(TextAction::Comment, label)
                .icon(Icon::Thread)
                .shortcut(keys::COMMENT_ON_DOC.shown());
            items.push(comment);
        }
        items
    }

    /// What changes the text.
    fn changes(&self) -> Vec<Item> {
        if !self.may_write {
            return Vec::new();
        }
        let mut items = Vec::new();
        // What's under a submenu is chosen in it.
        let opens = |label: &'static str, glyph: Icon, menu| {
            MenuItem::new(TextAction::Mark(Markup::Bold), label)
                .icon(glyph)
                .submenu(menu)
        };
        if self.read.is_none() {
            let marks = |all: &[Markup]| self.marks_of(all);
            let format = joined("doc-format", "Format", [marks(&WORDS), marks(&LINES)]);
            items.push(opens("Format", Icon::Format, format));
            let mut put_in = marks(&PUT_IN);
            if self.may_add_picture {
                put_in.push(MenuItem::new(TextAction::AddPicture, "Picture…").icon(Icon::Picture));
            }
            items.push(opens(
                "Insert",
                Icon::Add,
                joined("doc-insert", "Insert", [put_in]),
            ));
        }
        if let Some(cell) = self.under.cell.as_ref().filter(|_| self.may_change_there) {
            let rows = cell.offers().into_iter().map(|does| {
                let (label, is_danger) = match does {
                    TableDo::RowAbove => ("Add a row above", false),
                    TableDo::RowBelow => ("Add a row below", false),
                    TableDo::ColumnLeft => ("Add a column to the left", false),
                    TableDo::ColumnRight => ("Add a column to the right", false),
                    TableDo::RemoveRow => ("Remove the row", true),
                    TableDo::RemoveColumn => ("Remove the column", true),
                };
                let item = MenuItem::new(TextAction::Table(does), label);
                if is_danger { item.danger() } else { item }
            });
            let menu = joined("doc-table-menu", "Table", [rows.collect()]);
            items.push(opens("Table", Icon::Table, menu));
        }
        if self.read.is_some() {
            items.push(MenuItem::new(TextAction::EditHere, "Edit here").icon(Icon::Edit));
        }
        items
    }

    fn marks_of(&self, all: &[Markup]) -> Vec<Item> {
        let items = all.iter().map(|what| {
            let (glyph, label) = what.look();
            let known = self.marks.iter().find(|(mark, _)| mark == what);
            let mut item = MenuItem::new(TextAction::Mark(*what), label)
                .icon(glyph)
                .enabled(known.is_some());
            if let Some(keys) = what.keys() {
                item = item.shortcut(keys);
            }
            match known {
                Some((_, true)) => item.checked(true),
                _ => item,
            }
        });
        items.collect()
    }

    /// Where the line at `at` is in `now`: others may have written over it. `None` if it's
    /// another line.
    fn still(&self, at: usize, now: &str) -> Option<usize> {
        let (start, line) = marks::line_at(&self.text, at)?;
        let edit = DocEdit::between(&self.text, now);
        let chars = edit.place(self.text[..start].chars().count(), Stays::After);
        let byte = now
            .char_indices()
            .nth(chars)
            .map_or(now.len(), |(at, _)| at);
        let is_same = marks::line_at(now, byte)? == (byte, line);
        is_same.then_some(byte + (at - start))
    }
}

/// A menu of `groups`, with a line between them.
fn joined(
    id: &'static str,
    name: &'static str,
    groups: impl IntoIterator<Item = Vec<Item>>,
) -> Menu<TextAction> {
    let groups = groups.into_iter().filter(|group| !group.is_empty());
    let menu = Menu::new(id, name).width(220.0);
    groups.enumerate().fold(menu, |menu, (ix, group)| {
        let menu = if ix > 0 { menu.separator() } else { menu };
        group.into_iter().fold(menu, Menu::item)
    })
}

impl DocsPage {
    /// The editor whose text is what's shown to write in.
    fn writes_in(&self, cx: &gpui::App) -> Option<Entity<TextEditor>> {
        if self.seeing.is_some() {
            return None;
        }
        match &self.writing {
            Some((editor, _)) => editor.read(cx).writes_in().cloned(),
            None => {
                let live = self.inside.as_ref()?.live()?;
                live.read(cx).writes_in().cloned()
            }
        }
    }

    /// Do `what` with what's read, if that's what is shown.
    pub(super) fn with_reader<R>(
        &mut self,
        cx: &mut Context<Self>,
        what: impl FnOnce(&mut Reader) -> Option<R>,
    ) -> Option<R> {
        if let Some(seeing) = &mut self.seeing {
            return what(&mut seeing.reader);
        }
        if let Some((editor, _)) = &self.writing {
            return editor.update(cx, |e, _| what(e.reader()?));
        }
        let inside = self.inside.as_mut()?;
        if let Some(live) = inside.live().cloned() {
            return live.update(cx, |live, _| what(live.reader()?));
        }
        match (&mut inside.part, &mut inside.text) {
            (Part::History(history), _) => what(history.reader_mut()?),
            (Part::Newest, Remote::Loaded(text)) => what(&mut text.reader),
            _ => None,
        }
    }

    /// The Markdown of what's shown, and the page it's of.
    fn shown_text(&self, cx: &gpui::App) -> Option<(String, Option<DocId>)> {
        if let Some(seeing) = &self.seeing {
            return Some((seeing.copy.text.clone(), Some(seeing.copy.doc)));
        }
        if let Some((editor, _)) = &self.writing {
            return Some(editor.read(cx).shown_text(cx));
        }
        let inside = self.inside.as_ref()?;
        let text = match (&inside.part, inside.live()) {
            (Part::History(history), _) => history.text()?.to_owned(),
            (_, Some(live)) => live.read(cx).text(cx)?,
            (_, None) => inside.text.loaded()?.doc.text.clone(),
        };
        Some((text, Some(inside.about.id)))
    }

    /// The workspace of the page that's shown: whose people can be named in it.
    fn shown_workspace(&self, cx: &gpui::App) -> Option<WorkspaceId> {
        if let Some(seeing) = &self.seeing {
            let open = self.inside.as_ref().map(|inside| &inside.about);
            let open = open.filter(|about| about.id == seeing.copy.doc);
            return Some(open.or(self.find(seeing.copy.doc))?.workspace_id);
        }
        match &self.writing {
            Some((editor, _)) => Some(editor.read(cx).workspace()),
            None => Some(self.inside.as_ref()?.about.workspace_id),
        }
    }

    /// The page that's shown is its newest text, and you may change that.
    fn may_edit_shown(&self, inside: &Inside, cx: &gpui::App) -> bool {
        match inside.live() {
            Some(live) => live.read(cx).may_write(),
            None => matches!(inside.part, Part::Newest) && self.may_change(&inside.about),
        }
    }

    /// What may be done at `under`, in the text that's written or at what's `read`.
    fn text_spot(&self, under: Under, read: Option<ReadSpot>, cx: &gpui::App) -> Option<TextSpot> {
        let (text, doc) = self.shown_text(cx)?;
        let editor = self.writes_in(cx).filter(|_| read.is_none());
        let is_covered = self.seeing.is_some() || self.writing.is_some();
        let inside = self.inside.as_ref().filter(|_| !is_covered);
        let live = inside.and_then(Inside::live).map(|live| live.read(cx));
        let selected = editor.as_ref().map(|editor| editor.read(cx).selection());
        let marks = selected.clone().map(|selected| {
            let all = WORDS.iter().chain(&LINES).chain(&PUT_IN);
            let can = all.filter(|what| marks::switch(&text, selected.clone(), **what).is_some());
            can.map(|what| (*what, marks::is_on(&text, selected.clone(), *what)))
                .collect()
        });
        let may_add_picture = match &self.writing {
            Some((editor, _)) => editor.read(cx).adds_to().is_ok(),
            None => live.is_some_and(|live| live.adds_to().is_ok()),
        };
        // Those whose names are drawn as somebody's. In a link that's read it's the link's.
        let people = Nameable::of(&self.client, self.shown_workspace(cx), cx);
        let is_links = read.is_some() && under.link.is_some();
        let name = under.name.as_ref().filter(|_| !is_links);
        let is_someone = name.is_some_and(|name| people.has(name));
        Some(TextSpot {
            doc,
            under,
            text,
            has_selection: match selected {
                Some(selected) => !selected.is_empty(),
                None => self.selected_words(cx).is_some(),
            },
            is_someone,
            may_comment: live.is_some_and(|live| live.comments().is_some()),
            may_write: match read {
                // An older server has no other way to change it than its editor.
                Some(_) => inside.is_some_and(|inside| self.may_edit_shown(inside, cx)),
                None => editor.is_some(),
            },
            may_change_there: match read {
                Some(_) => live.is_some_and(|live| live.may_write()),
                None => editor.is_some(),
            },
            read,
            may_add_picture,
            marks: marks.unwrap_or_default(),
        })
    }

    /// Whose name was pressed with the right button: they have a menu of their own. What's
    /// selected is text, whoever it names.
    fn whose_name(&self, spot: &TextSpot) -> Option<UserDto> {
        let name = spot.under.name.as_ref();
        let name = name.filter(|_| spot.is_someone && !spot.has_selection)?;
        self.client.known_user_named(mentioned(name))
    }

    /// The right button went down in the page: its text has a menu there.
    pub(super) fn right_clicked(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // It's heard first where it went down, and that may be over the text by now.
        let read = self.with_reader(cx, Reader::right_spot);
        let spot = match (read, self.writes_in(cx)) {
            (Some(read), _) => self.text_spot(read.under.clone(), Some(read), cx),
            (None, Some(editor)) => {
                let at = press.position;
                let under = editor.update(cx, |e, cx| e.pressed_right(at, window, cx));
                under.and_then(|under| self.text_spot(under, None, cx))
            }
            (None, None) => None,
        };
        if let Some(user) = spot.as_ref().and_then(|spot| self.whose_name(spot)) {
            let at = press.position;
            self.behind_name = spot.map(|spot| (spot, at));
            let wants = Wants::MenuInText(at);
            cx.emit(DocsAsk::Someone(Someone { user, wants }));
            return cx.stop_propagation();
        }
        if let Some(spot) = spot {
            self.text_menu.right_clicked(spot, press, window, cx);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// "Text…" in the menu of whose name was pressed: the text's own, where that was.
    pub(crate) fn show_text_behind_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((spot, at)) = self.behind_name.take() {
            self.text_menu.open_at(spot, at, window, cx);
            cx.notify();
        }
    }

    /// The Menu key or ⇧F10: the menu at the caret, or at the top of what's read.
    pub(super) fn show_text_menu(
        &mut self,
        _: &ShowMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spot = self.spot_by_key(window, cx);
        match spot {
            Some((spot, at)) => {
                self.text_menu.open_at(spot, at, window, cx);
                cx.notify();
            }
            None => cx.propagate(),
        }
    }

    fn spot_by_key(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(TextSpot, Point<Pixels>)> {
        use gpui::Focusable as _;
        if let Some(editor) = self.writes_in(cx) {
            let has_keys = editor.focus_handle(cx).is_focused(window);
            let at_caret = editor.update(cx, |e, _| e.at_caret(window));
            let (under, at) = at_caret.filter(|_| has_keys)?;
            return Some((self.text_spot(under, None, cx)?, at));
        }
        let live = self.inside.as_ref().and_then(Inside::live);
        let (keys, scroll) = match live.map(|live| live.read(cx)) {
            Some(live) => (live.reading_keys(), live.scroll()),
            None => (&self.reading, &self.text_scroll),
        };
        if !keys.is_focused(window) {
            return None;
        }
        let at = scroll.bounds().origin + point(px(24.), px(24.));
        self.with_reader(cx, |_| Some(()))?;
        let spot = self.text_spot(Under::default(), Some(ReadSpot::default()), cx)?;
        Some((spot, at))
    }

    pub(super) fn render_text_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.text_menu.target()?.menu();
        let t = self.theme;
        (self.text_menu).render(
            menu,
            |this| &mut this.text_menu,
            Self::choose_for_text,
            &t,
            cx,
        )
    }

    fn choose_for_text(
        &mut self,
        event: MenuEvent<TextAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        let at = self.text_menu.point();
        // The keys are where they were again, before anything is done there.
        let spot = self.text_menu.close(window, cx);
        cx.notify();
        let (MenuEvent::Chose(action), Some(spot)) = (event, spot) else {
            return;
        };
        if self.shown_text(cx).and_then(|(_, doc)| doc) != spot.doc {
            return cx.emit(DocsAsk::Say("That was on another page.".into()));
        }
        let under = &spot.under;
        match action {
            TextAction::OpenLink => {
                if let Some((words, address)) = &under.link {
                    cx.emit(DocsAsk::OpenLink(words.clone(), address.clone()));
                }
            }
            TextAction::CopyAddress => {
                if let Some((_, address)) = &under.link {
                    cx.write_to_clipboard(ClipboardItem::new_string(address.to_string()));
                    cx.emit(DocsAsk::Say("Copied the address.".into()));
                }
            }
            TextAction::Profile => {
                if let (Some(name), Some(at)) = (&under.name, at) {
                    cx.emit(DocsAsk::Person(name.clone(), at));
                }
            }
            TextAction::Picture(does) => {
                if let (Some(doc), Some((id, shows))) = (spot.doc, &under.picture) {
                    cx.emit(DocsAsk::Picture(does, doc, *id, shows.clone()));
                }
            }
            TextAction::Comment => {
                self.comment(window, cx);
            }
            TextAction::CopyAsMarkdown => {
                let source = spot
                    .read
                    .as_ref()
                    .and_then(|r| spot.text.get(r.source.clone()));
                if let Some(source) = source {
                    cx.write_to_clipboard(ClipboardItem::new_string(source.to_owned()));
                    cx.emit(DocsAsk::Say("Copied as Markdown.".into()));
                }
            }
            TextAction::Copy if spot.read.is_some() => {
                self.copy_selection(cx);
            }
            TextAction::EditHere => self.edit_here(&spot, window, cx),
            TextAction::Tick | TextAction::Table(_) => self.change_there(action, &spot, cx),
            TextAction::AddPicture => self.add_picture(window, cx),
            TextAction::Cut
            | TextAction::Copy
            | TextAction::Paste
            | TextAction::SelectAll
            | TextAction::Mark(_) => {
                let Some(editor) = self.writes_in(cx) else {
                    return;
                };
                editor.update(cx, |e, cx| match action {
                    TextAction::Cut => e.cut(&Cut, window, cx),
                    TextAction::Copy => e.copy(&Copy, window, cx),
                    TextAction::Paste => e.paste(&Paste, window, cx),
                    TextAction::SelectAll => e.select_all(cx),
                    TextAction::Mark(what) => e.mark(what, cx),
                    _ => {}
                });
            }
        }
    }

    /// Write in the text at the line that was read.
    fn edit_here(&mut self, spot: &TextSpot, window: &mut Window, cx: &mut Context<Self>) {
        let line = spot.read.as_ref().map_or(0, |read| read.line);
        let live = self.inside.as_ref().and_then(Inside::live).cloned();
        if let Some(live) = live {
            let now = live.read(cx).text(cx).unwrap_or_default();
            let at = spot.still(line, &now).unwrap_or(0);
            return live.update(cx, |live, cx| live.edit_at(at, cx));
        }
        self.edit(window, cx);
        if let Some(editor) = self.writes_in(cx) {
            editor.update(cx, |e, cx| e.go_to_byte(line, cx));
        }
    }

    /// Tick a task or change a table, from where it's written or read.
    fn change_there(&mut self, action: TextAction, spot: &TextSpot, cx: &mut Context<Self>) {
        let editor = self.writes_in(cx);
        let Some((now, _)) = self.shown_text(cx) else {
            return;
        };
        let selected = editor.as_ref().map(|editor| editor.read(cx).selection());
        let selected = selected.unwrap_or(0..0);
        let made = match (action, &spot.under) {
            (
                TextAction::Tick,
                Under {
                    task: Some((at, _)),
                    ..
                },
            ) => (spot.still(*at, &now)).and_then(|at| marks::tick(&now, at, selected)),
            (
                TextAction::Table(does),
                Under {
                    cell: Some(cell), ..
                },
            ) => {
                // Its own row, and not one that stands in its place now.
                let row = cell.row_start(&spot.text);
                // Its row may be as it was while the columns aren't.
                let has_columns =
                    !does.is_to_column() || spot.still(cell.table_start(), &now).is_some();
                row.filter(|_| has_columns)
                    .and_then(|row| spot.still(row, &now))
                    .and_then(|row| cell.in_row_at(&now, row))
                    .and_then(|cell| cells::change(&now, &cell, does, selected))
            }
            _ => None,
        };
        let Some(made) = made else {
            return cx.emit(DocsAsk::Say("Someone changed that meanwhile.".into()));
        };
        match editor {
            Some(editor) => editor.update(cx, |e, cx| e.rewrite(made, cx)),
            None => {
                if let Some(live) = self.inside.as_ref().and_then(Inside::live) {
                    live.update(cx, |live, cx| live.rewrite(made, cx));
                }
            }
        }
    }

    fn add_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((editor, _)) = &self.writing {
            editor.update(cx, |e, cx| e.pick_pictures(cx));
        } else if let Some(live) = self.inside.as_ref().and_then(Inside::live) {
            live.update(cx, |live, cx| live.add_picture(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_others_moved_is_still_found() {
        let was = "a\n- [ ] b\nc";
        let spot = TextSpot {
            doc: None,
            under: Under::default(),
            read: None,
            text: was.to_owned(),
            has_selection: false,
            is_someone: false,
            may_comment: false,
            may_write: true,
            may_change_there: true,
            may_add_picture: false,
            marks: Vec::new(),
        };
        assert_eq!(spot.still(2, was), Some(2));
        assert_eq!(spot.still(2, "a\nå\n- [ ] b\nc"), Some(5));
        assert_eq!(spot.still(2, "- [ ] b\nc"), Some(0));
        assert_eq!(spot.still(2, "a\n- [x] b\nc"), None, "it's another");
        assert_eq!(spot.still(2, "a\nc"), None);
    }
}
