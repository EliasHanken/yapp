//! The top of what's open in Docs: back as a button of its own, and beside it the path, "Docs /
//! Raids / Bosses". The names before the last lead there. In a small window the middle ones are
//! behind "…", in a menu. It's made from the list of pages you see, so it names nothing else. For
//! a page you opened from For you, that's the first name, as back leads there.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, Focusable as _, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_protocol::docs::DocSummaryDto;

use super::{DocsAsk, DocsPage, LeadsTo};
use crate::activity::FOR_YOU;
use crate::docs::is_folder;
use crate::icons::Icon;
use crate::keys;
use crate::theme::Theme;
use crate::ui::menu::{Edge, Menu, MenuEvent, MenuItem};
use crate::ui::way_back::{Here, Place, back_button, dots, path};

/// Where a name on the path leads.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Way {
    ForYou,
    /// To the chat the page is beside.
    Chat,
    /// To the list.
    List,
    /// To what the page is in.
    Over(Box<DocSummaryDto>),
    /// To the page, from its history or your copy of it.
    Page,
    /// One step, as the button goes.
    Back,
}

impl Way {
    fn glyph(&self) -> Icon {
        match self {
            Way::ForYou => Icon::Bell,
            Way::Chat => Icon::Thread,
            Way::List => Icon::Book,
            Way::Over(doc) if is_folder(doc) => Icon::Folder,
            Way::Over(_) | Way::Page => Icon::File,
            Way::Back => Icon::Pending,
        }
    }
}

pub(super) type Named = (SharedString, Way);

impl DocsPage {
    /// The names before `about` on its path.
    pub(super) fn way_over(&self, about: &DocSummaryDto) -> Vec<Named> {
        let over = self.way_to(about).into_iter();
        let over = over.map(|d| (d.title.clone().into(), Way::Over(Box::new(d.clone()))));
        let first = match self.leads_to() {
            LeadsTo::ForYou => (FOR_YOU, Way::ForYou),
            LeadsTo::Chat => ("Chat", Way::Chat),
            LeadsTo::List => ("Docs", Way::List),
        };
        std::iter::once((first.0.into(), first.1))
            .chain(over)
            .collect()
    }

    /// The same for something that's in `about` itself, such as its history.
    pub(super) fn way_into(&self, about: &DocSummaryDto) -> Vec<Named> {
        let mut way = self.way_over(about);
        way.push((about.title.clone().into(), Way::Page));
        way
    }

    /// The way from the list back to For you. Only the button if it `is_tight`.
    pub(super) fn render_way_out(&self, is_tight: bool, cx: &mut Context<Self>) -> Div {
        let names = vec![(FOR_YOU.into(), Way::ForYou)];
        let [back, path] = self.render_way(FOR_YOU, names, Here::new("docs-title", "Docs"), cx);
        let way = div().flex().items_center().gap(Theme::space(1)).child(back);
        match is_tight {
            true => way.flex_none(),
            false => way.flex_1().min_w_0().child(path),
        }
    }

    /// The button back to `to`, and the path through `names` to `here`.
    pub(super) fn render_way(
        &self,
        to: &str,
        names: Vec<Named>,
        here: Here,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let t = self.theme;
        let back = back_button("docs-back", to, Some(keys::BACK.here(cx)), &t)
            .track_focus(&self.back)
            .on_click(cx.listener(|this, _, window, cx| {
                // Over the list it leads out of Docs, also while you're finding something there.
                match this.shows_list() && this.bin.is_none() && this.seeing.is_none() {
                    true => this.go_way(Way::ForYou, window, cx),
                    false => _ = this.go_back(window, cx),
                }
            }));
        // Whose they are isn't on the path: every page here is of the community you're in.
        let whose = self.place.as_ref();
        let whose = whose.map(|place| SharedString::from(format!("Docs in {}", place.name)));
        let places = names.iter().enumerate().map(|(ix, (name, way))| {
            let way = way.clone();
            let go = cx.listener(move |this, _, window, cx| this.go_way(way.clone(), window, cx));
            let is_docs = ix == 0 && name == "Docs";
            Place::new(name.clone(), go).says(whose.clone().filter(|_| is_docs))
        });
        let places = places.collect();
        let behind = cx.processor(move |this, hidden: Range<usize>, _, cx| {
            this.render_behind(&names[hidden], cx)
        });
        let path = path("doc-way", places, here, behind, &t);
        [back.into_any_element(), path.into_any_element()]
    }

    /// "…" for the names there's no room for, with its menu.
    fn render_behind(&mut self, names: &[Named], cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_open = self.way_menu.target().is_some();
        if names.is_empty() {
            // There's room for them again.
            if is_open {
                self.way_menu.dismiss();
                cx.notify();
            }
            return None;
        }
        let t = self.theme;
        let menu = is_open.then(|| {
            let mut menu = Menu::new("doc-way-menu", "Where this page is");
            for (name, way) in names {
                menu = menu.item(MenuItem::new(way.clone(), name.clone()).icon(way.glyph()));
            }
            (self.way_menu).render_along(
                Edge::Left,
                menu,
                |this| &mut this.way_menu,
                Self::choose_way,
                &t,
                cx,
            )
        });
        let words: Vec<&str> = names.iter().map(|(name, _)| &name[..]).collect();
        let dots = dots("doc-way-more", words.join(" / "), is_open, &t).on_click(cx.listener(
            |this, click, window, cx| {
                this.way_menu.button_clicked((), click, window, cx);
                cx.notify();
            },
        ));
        let dots = div().relative().flex_none().child(dots);
        Some(dots.children(menu.flatten()).into_any_element())
    }

    fn choose_way(&mut self, event: MenuEvent<Way>, window: &mut Window, cx: &mut Context<Self>) {
        self.way_menu.close(window, cx);
        if let MenuEvent::Chose(way) = event {
            self.go_way(way, window, cx);
        }
        cx.notify();
    }

    fn go_way(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        match way {
            Way::ForYou => cx.emit(DocsAsk::BackToForYou),
            Way::Chat => cx.emit(DocsAsk::BackToChat),
            Way::Back => {
                self.go_back(window, cx);
            }
            Way::Page => {
                if self.seeing.take().is_none() {
                    self.close_history(cx);
                }
                self.turned(cx);
                window.focus(&self.focus_handle(cx), cx);
            }
            Way::List => {
                self.seeing = None;
                self.go_to(None, cx);
            }
            Way::Over(doc) => {
                self.seeing = None;
                self.go_to(Some(*doc), cx);
            }
        }
    }
}
