//! A page or a folder as a row of the list.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, FocusHandle, HighlightStyle, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, StyledText, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::super::DocsPage;
use super::sections::{Listed, Shows};
use crate::docs::here::{self, name_of};
use crate::docs::tree::Line;
use crate::docs::{find, is_folder, when, who_and_when, who_changed};
use crate::icons::{Icon, icon};
use crate::message_list::past_label;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;
use crate::ui::list::{Column, Held, ListRow, Room, Wide};
use crate::ui::menu::ContextMenu;
use crate::ui::tooltip::{Tips as _, Tooltip};

pub(super) const HERE: Column = Column::new("Here now", 80.0)
    .in_middle(Wide::Px(46.0))
    .in_narrow(Wide::AsNeeded);
pub(super) const WHO: Column = Column::new("Changed by", 104.0).in_middle(Wide::Px(18.0));
pub(super) const WHEN: Column = Column::new("When", 72.0)
    .in_middle(Wide::Px(64.0))
    .in_narrow(Wide::Px(44.0))
    .at_end();
pub(super) const ONLY_FOR: Column = Column::new("Only for", 112.0);

/// What's said under "Only for" where the names aren't known here.
const SOME: &str = "Some";
const DOT: f32 = 6.0;
pub(in crate::docs::page) const LOCK: f32 = 13.0;
const CHEVRON: f32 = 14.0;
/// What can be pressed around the arrow.
const AROUND_ARROW: f32 = 24.0;

impl DocsPage {
    /// The page `listed` was changed last by someone, itself or one in it that isn't shown.
    /// `None` for what's open: the pages in it say it themselves.
    fn changed<'a>(&self, listed: &Listed<'a>) -> Option<&'a DocSummaryDto> {
        let itself = Some(listed.doc).filter(|d| !is_folder(d));
        let within = listed.within.and_then(|within| within.newest);
        itself
            .into_iter()
            .chain(within)
            .max_by_key(|d| d.changed_at)
    }

    /// All of a row, for a screen reader.
    fn says(
        &self,
        listed: &Listed,
        path: Option<&str>,
        here: &here::Readers,
        now: OffsetDateTime,
    ) -> String {
        let doc = listed.doc;
        // Of a folder it's only what's in it that matters.
        let saved = (!is_folder(doc)).then(|| who_and_when(doc, now, &self.tz));
        let holds = listed.line.and_then(|line| line.holds_in_words());
        let path = path.map(|path| format!("in {path}"));
        let found = listed.piece.map(|piece| format!("“{}”", piece.text));
        let closed = doc.closed.then(|| match self.overview.only_for.of(doc.id) {
            Some(names) => format!("only for {names}"),
            None => "only some see it".to_owned(),
        });
        let about = saved.into_iter().chain(holds).chain(path).chain(closed);
        let about = about.chain(found);
        let about = about.collect::<Vec<_>>().join(", ");
        let says = match (is_folder(doc), about.is_empty()) {
            (true, true) => format!("{}. Folder", doc.title),
            (true, false) => format!("{}. Folder, {about}", doc.title),
            (false, _) => format!("{}. {about}", doc.title),
        };
        match here.users.is_empty() {
            true => says,
            false => format!("{says}. Open now: {}", here.names()),
        }
    }

    /// What more is to be seen in it: that it's new, and the last change in a folder.
    fn says_more(&self, listed: &Listed, is_new: bool, now: OffsetDateTime) -> Option<String> {
        let new_inside = listed.within.is_some_and(|within| within.has_new);
        let new = match (is_new, new_inside) {
            (true, _) => Some("Changed since you last opened it.".to_owned()),
            (_, true) => Some("Something in it changed since you last opened it.".to_owned()),
            _ => None,
        };
        let inside = listed.within.and_then(|within| within.newest);
        let last = inside.map(|page| {
            let who = who_and_when(page, now, &self.tz);
            format!("Last changed in it: {}, by {who}.", page.title)
        });
        let more: Vec<String> = new.into_iter().chain(last).collect();
        (!more.is_empty()).then(|| more.join(" "))
    }

    /// `words`, with what's typed in the field marked in them.
    fn with_marks(&self, words: &str) -> AnyElement {
        if self.shows() != Shows::Found {
            return SharedString::from(words.to_owned()).into_any_element();
        }
        let marks = find::marks(words, &find::words(&self.overview.typed));
        self.marked(words, marks)
    }

    fn marked(&self, words: &str, marks: Vec<Range<usize>>) -> AnyElement {
        let c = self.theme.colors;
        let look = HighlightStyle {
            color: Some(c.accent_text),
            background_color: Some(c.accent_pill),
            ..HighlightStyle::default()
        };
        let marks = marks.into_iter().map(|mark| (mark, look));
        StyledText::new(words.to_owned())
            .with_highlights(marks)
            .into_any_element()
    }

    pub(super) fn render_listed(
        &self,
        listed: &Listed,
        (room, held): (Room, Held),
        now: OffsetDateTime,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let doc = listed.doc;
        let (id, title) = (doc.id, doc.title.clone());
        let here = self.who_is_here(listed);
        let changed = self.changed(listed);
        let is_new = self.is_new(doc);
        let (role, level) = match (listed.line, self.shows()) {
            (Some(line), _) => (Role::TreeItem, line.level),
            (None, Shows::Found) => (Role::ListBoxOption, 1),
            (None, _) => (Role::ListItem, 1),
        };
        let holds = listed.line.map_or(0, |line| line.holds);
        let is_open = listed.line.is_some_and(|line| line.open);
        let glyph = match (is_folder(doc), is_open) {
            (true, true) => Icon::ShowInFolder,
            (true, false) => Icon::Folder,
            (false, _) => Icon::File,
        };
        let has_new = is_new || listed.within.is_some_and(|within| within.has_new);
        let has_menu = self.may_change(doc);
        let path = listed.line.is_none().then(|| self.path_of(doc)).flatten();
        let says = self.says(listed, path.as_deref(), &here, now);
        let mut row = ListRow::new(room, role, self.with_marks(&title), says)
            .held(held)
            .in_tree(
                level,
                listed
                    .line
                    .filter(|_| holds > 0)
                    .map(|line| self.render_arrow(&line, &self.rows, Self::toggle, cx)),
            )
            .lead(icon(glyph, t.layout.icon, c.muted));
        if holds > 0 && room != Room::Narrow {
            let count = div().text_size(px(t.size.small)).text_color(c.muted);
            row = row.beside(count.flex_none().child(holds.to_string()));
        }
        if has_new {
            let selector = format!("doc-new-{title}");
            let dot = div().debug_selector(move || selector).flex_none();
            row = row.beside(dot.size(px(DOT)).rounded_full().bg(c.accent_text));
        }
        if let Some(path) = &path {
            row = row.path(self.with_marks(path));
        }
        if let Some(piece) = listed.piece {
            row = row.under(self.marked(&piece.text, piece.marks.clone()));
        }
        let row = row
            .cell(&HERE, self.here_cell(doc, &here, room))
            .cell(&WHO, changed.map(|page| self.who_cell(page, room)))
            .cell(&WHEN, changed.map(|page| self.when_cell(page, now, room)))
            .cell(&ONLY_FOR, self.only_for_cell(doc));
        let row = match has_menu {
            true => {
                row.actions(self.render_more_button(doc, &self.rows, |this| &mut this.menu, cx))
            }
            false => row,
        };
        let is_asked = self.menu.target() == Some(&id);
        let shown = is_asked.then(|| self.menu_in_list(doc)).flatten();
        let shown = shown.and_then(|menu| {
            (self.menu).render(menu, |this| &mut this.menu, Self::choose_from_menu, &t, cx)
        });
        let pressed = doc.clone();
        row.build(SharedString::from(format!("doc-{id}")), &t)
            .debug_selector(move || format!("doc-{title}"))
            .aria_position_in_set(listed.nth.0)
            .aria_size_of_set(listed.nth.1)
            .when_some(listed.line, |d, line| {
                d.aria_level(line.level)
                    .when(line.holds > 0, |d| d.aria_expanded(line.open))
            })
            .when_some(self.says_more(listed, is_new, now), |d, more| {
                d.aria_description(SharedString::from(more))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.press(pressed.clone(), cx)))
            .when(has_menu, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        this.go_on(id);
                        this.menu.right_clicked(id, press, window, cx);
                        cx.notify();
                    }),
                )
            })
            .children(shown)
    }

    /// For a button in a row: a press on it is its own, also one that slips, so the row isn't
    /// picked up by it. The keys go to the list, `rows`, as with a press beside it.
    fn keeps_the_press(
        rows: &FocusHandle,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        let rows = rows.clone();
        move |_, window, cx| {
            cx.stop_propagation();
            window.focus(&rows, cx);
        }
    }

    /// The arrow of something that holds others: it shows them, by `toggle`, and opens nothing.
    /// `rows` has the keys of the list it's in.
    pub(in crate::docs::page) fn render_arrow(
        &self,
        line: &Line,
        rows: &FocusHandle,
        toggle: fn(&mut Self, DocId, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c, id) = (self.theme, self.theme.colors, line.doc.id);
        let selector = format!("doc-arrow-{}", line.doc.title);
        let glyph = if line.open {
            Icon::Unfold
        } else {
            Icon::Disclose
        };
        div()
            .id(SharedString::from(format!("doc-arrow-{id}")))
            .debug_selector(move || selector)
            .flex_none()
            .size(px(AROUND_ARROW))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radius.xs))
            .hover(|s| s.bg(c.selected))
            .on_mouse_down(MouseButton::Left, Self::keeps_the_press(rows))
            .child(icon(glyph, CHEVRON, c.muted))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                toggle(this, id, cx)
            }))
            .into_any_element()
    }

    /// ⋯, which a right-click and the Menu key do too. `menu` is that of the list, whose keys
    /// `rows` has.
    pub(in crate::docs::page) fn render_more_button(
        &self,
        doc: &DocSummaryDto,
        rows: &FocusHandle,
        menu: fn(&mut Self) -> &mut ContextMenu<DocId>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let (id, selector) = (doc.id, format!("doc-more-{}", doc.title));
        let more = SharedString::from(format!("doc-more-{id}"));
        icon_button(more, Icon::More, "More", &self.theme)
            .aria_label(SharedString::from(format!("Menu for {}", doc.title)))
            .debug_selector(move || selector)
            // The Menu key opens it on the row the keys are on.
            .tab_stop(false)
            .on_mouse_down(MouseButton::Left, Self::keeps_the_press(rows))
            .on_click(cx.listener(move |this, click, window, cx| {
                cx.stop_propagation();
                menu(this).button_clicked(id, click, window, cx);
                cx.notify();
            }))
    }

    /// Who's in it now, or with less room and nobody there, that only some see it.
    fn here_cell(
        &self,
        doc: &DocSummaryDto,
        here: &here::Readers,
        room: Room,
    ) -> Option<AnyElement> {
        let most = match room {
            Room::Wide => here::InList::Three,
            Room::Middle => here::InList::Two,
            Room::Narrow => here::InList::One,
        };
        let faces = here::small_row(doc.id, here, most, &self.images, &self.theme);
        let is_closed = doc.closed && room != Room::Wide;
        faces.or_else(|| is_closed.then(|| self.render_lock()))
    }

    pub(in crate::docs::page) fn render_lock(&self) -> AnyElement {
        icon(Icon::PrivateChannel, LOCK, self.theme.colors.muted)
            .flex_none()
            .into_any_element()
    }

    /// The face of who changed it last, and with room for it their name.
    fn who_cell(&self, page: &DocSummaryDto, room: Room) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let last = page.changed_by.as_ref().or(page.authors.first());
        let name = (room == Room::Wide).then(|| {
            let name = div().min_w_0().truncate().text_color(c.soft);
            name.child(name_of(last))
        });
        let ms = |at: OffsetDateTime| at.unix_timestamp().saturating_mul(1000);
        let now = ms(OffsetDateTime::now_utc());
        let at = past_label(ms(page.changed_at), now, &self.tz);
        let says = format!("{}, {at}", who_changed(page));
        div()
            .id(SharedString::from(format!("doc-by-{}", page.id)))
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .tip(Tooltip::builder(says, t))
            .child(here::face(last, here::IN_LIST, &self.images, &t))
            .children(name)
            .into_any_element()
    }

    fn when_cell(&self, page: &DocSummaryDto, now: OffsetDateTime, room: Room) -> AnyElement {
        let (t, c, at) = (self.theme, self.theme.colors, page.changed_at);
        let short = room == Room::Narrow;
        let says = match self.shows() {
            Shows::ByDay => when::when_in_group(at, now, &self.tz),
            _ => when::how_long_ago(at, now, &self.tz, short),
        };
        let color = if says == when::NOW { c.text } else { c.muted };
        let size = if short { t.size.small } else { t.size.body };
        div()
            .flex_none()
            .text_size(px(size))
            .text_color(color)
            .child(says)
            .into_any_element()
    }

    /// Whom it's only for: their names where they're known, or that it's some.
    fn only_for_cell(&self, doc: &DocSummaryDto) -> Option<AnyElement> {
        let (t, c) = (self.theme, self.theme.colors);
        let names = self.overview.only_for.of(doc.id);
        let says = SharedString::from(names.unwrap_or(SOME).to_owned());
        let hint = match names {
            Some(names) => format!("Only for {names}"),
            None => "Only some see it".to_owned(),
        };
        let cell = div()
            .id(SharedString::from(format!("doc-only-for-{}", doc.id)))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(c.soft)
            .tip(Tooltip::builder(hint, t))
            .child(self.render_lock())
            .child(div().min_w_0().truncate().child(says));
        doc.closed.then(|| cell.into_any_element())
    }
}
