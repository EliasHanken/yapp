//! The one New button over the list: it says where the page goes, and that can be another place.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::MAX_DOC_DEPTH;
use yapp_protocol::docs::DocSummaryDto;

use super::super::{DocsAsk, DocsPage, Place};
use crate::docs::editor::Subject;
use crate::docs::naming::Naming;
use crate::docs::{Spot, is_folder};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::ui::button::primary_button;
use crate::ui::list::Room;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};
use crate::ui::tooltip::Tooltip;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum New {
    Page,
    Folder,
    /// It goes there instead.
    In(Spot),
}

impl DocsPage {
    /// Whether something can be put in `doc`.
    fn takes_more(&self, doc: &DocSummaryDto) -> bool {
        self.client.server_has_doc_trees()
            && self.may_change(doc)
            && self.way_to(doc).len() + 1 < MAX_DOC_DEPTH
    }

    /// Where something new goes: what was chosen, or in the folder the keys are on, or beside the
    /// page they are on. `None` if you can't make any.
    pub(super) fn new_goes(&self) -> Option<Spot> {
        if let Some(spot) = &self.overview.new_in {
            return Some(spot.clone());
        }
        let at = self.cursor.and_then(|at| self.find(at));
        if let Some(doc) = at {
            let over = self.way_to(doc).into_iter().rev();
            let itself = Some(doc).filter(|d| is_folder(d));
            let into = itself.into_iter().chain(over);
            if let Some(into) = into.into_iter().find(|d| self.takes_more(d)) {
                return Some(in_doc(into));
            }
        }
        let places = self.places.iter().filter(|p| p.may_write());
        let here = at.map(|doc| doc.workspace_id);
        let mut places = places.collect::<Vec<_>>();
        places.sort_by_key(|p| Some(p.id) != here);
        places.first().map(|p| at_top(p))
    }

    /// Everywhere it can go: the top of each workspace, and the folders.
    fn spots(&self) -> Vec<Spot> {
        let of = |place: &Place| {
            let top = place.may_write().then(|| at_top(place));
            let folders = place.docs().iter().filter(|d| is_folder(d));
            let folders = folders.filter(|d| self.takes_more(d)).map(in_doc);
            top.into_iter().chain(folders).collect::<Vec<_>>()
        };
        self.places.iter().flat_map(of).collect()
    }

    pub(super) fn new_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(spot) = self.new_goes() {
            self.write(Subject::New(spot), window, cx);
        }
    }

    pub(super) fn new_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self
            .new_goes()
            .filter(|_| self.client.server_has_doc_trees())
        {
            cx.emit(DocsAsk::Name(Naming::Folder(spot)));
        }
    }

    fn workspace_of(&self, spot: &Spot) -> &str {
        let place = self.places.iter().find(|p| p.id == spot.workspace);
        place.map_or("", |p| &p.name)
    }

    fn new_menu(&self, spot: &Spot) -> Menu<New> {
        let c = self.theme.colors;
        let place = match spot.parent {
            Some(_) => format!("In {}, {}", spot.name, self.workspace_of(spot)),
            None => format!("In {}", spot.name),
        };
        let page = MenuItem::new(New::Page, "Page").icon(Icon::File);
        let mut menu = Menu::new("docs-new-menu", "New")
            .note(place, c.muted)
            .item(page.shortcut(keys::NEW_DOC.shown()));
        if self.client.server_has_doc_trees() {
            let folder = MenuItem::new(New::Folder, "Folder").icon(Icon::Folder);
            menu = menu.item(folder.shortcut(keys::NEW_DOC_FOLDER.shown()));
        }
        let spots = self.spots();
        if spots.len() > 1 {
            let elsewhere = Menu::new("docs-new-places", "Where it goes");
            let elsewhere = spots.into_iter().fold(elsewhere, |menu, at| {
                let item = MenuItem::new(New::In(at.clone()), at.name.clone());
                let item = match at.parent {
                    Some(_) => item
                        .icon(Icon::Folder)
                        .hint(self.workspace_of(&at).to_owned()),
                    None => item.icon(Icon::Book),
                };
                menu.item(item.checked(at == *spot))
            });
            // What it does itself is never asked for: it only shows the places.
            let other = MenuItem::new(New::In(spot.clone()), "Somewhere else").icon(Icon::Move);
            menu = menu.separator().item(other.submenu(elsewhere));
        }
        menu
    }

    fn chose_new(&mut self, event: MenuEvent<New>, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        self.overview.new_menu.close(window, cx);
        match event {
            MenuEvent::Chose(New::Page) => self.new_page(window, cx),
            MenuEvent::Chose(New::Folder) => self.new_folder(cx),
            MenuEvent::Chose(New::In(spot)) => {
                self.overview.new_in = Some(spot);
                // What goes there is still to be said.
                self.overview.new_menu.keyed((), window, cx);
                return cx.notify();
            }
            _ => {}
        }
        // It was for this once, and what's next goes where the keys are again.
        self.overview.new_in = None;
        cx.notify();
    }

    /// The button, with its menu; nothing for someone who can't make pages.
    pub(super) fn render_new(&self, room: Room, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, spot) = (self.theme, self.new_goes()?);
        let says = SharedString::from(format!("New in {}", spot.name));
        let words = room != Room::Narrow;
        let is_open = self.overview.new_menu.target().is_some();
        let glyph = icon(Icon::Add, 14.0, t.colors.on_strong).flex_none();
        let button = primary_button("docs-new", "", true, &t)
            .debug_selector(|| "docs-new".to_owned())
            .aria_label(says.clone())
            // The menu says it too, right where the hint would be.
            .when(!is_open, |d| d.tooltip(Tooltip::builder(says, t)))
            .h(px(t.layout.icon_button))
            .py_0()
            .items_center()
            .font_weight(FontWeight::MEDIUM)
            .when(!words, |d| d.w(px(t.layout.icon_button)).px_0())
            .child(glyph)
            .when(words, |d| d.child(div().ml(px(6.0)).child("New")))
            .on_click(cx.listener(|this, click, window, cx| {
                this.overview.new_in = None;
                (this.overview.new_menu).button_clicked((), click, window, cx);
                cx.notify();
            }));
        let menu = is_open.then(|| self.new_menu(&spot)).and_then(|menu| {
            (self.overview.new_menu).render(
                menu,
                |this| &mut this.overview.new_menu,
                Self::chose_new,
                &t,
                cx,
            )
        });
        let button = div().relative().flex_none().child(button).children(menu);
        Some(button.into_any_element())
    }
}

fn at_top(place: &Place) -> Spot {
    Spot {
        workspace: place.id,
        parent: None,
        name: place.name.clone(),
    }
}

fn in_doc(doc: &DocSummaryDto) -> Spot {
    Spot {
        workspace: doc.workspace_id,
        parent: Some(doc.id),
        name: doc.title.clone(),
    }
}
