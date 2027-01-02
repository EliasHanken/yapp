//! A version in the list: who wrote it, and when. A press anywhere on it chooses it. Those who wrote
//! it have their menu there, and their card over the version ([`super::view`]).

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledText, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::UserDto;

use super::super::super::person::{Someone, Wants, has_menu_of};
use super::super::super::{authors, here};
use super::super::{DocsAsk, DocsPage};
use super::view::Room;
use super::when::When;
use super::{History, Which};
use crate::avatar::ProfileImages;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::closed_up::{Part, closed_up};
use crate::ui::list::{self, AFTER_LEAD, Column, Held, ListRow, ROW, Wide};
use crate::ui::pill;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// The room for two faces.
const FACES: f32 = 38.0;
/// From the start of a row to the name.
pub(super) const BEFORE_NAME: f32 = FACES + AFTER_LEAD;
/// The room for a time.
const WHEN: f32 = 40.0;
/// The list is a narrow one everywhere: beside a version, or in a narrow window.
const ROOM: list::Room = list::Room::Narrow;
const AT_END: Column = Column::new("", 0.0).in_narrow(Wide::AsNeeded).at_end();

/// Who wrote a version: those who are named, and how many more there are.
pub(super) struct Writers<'a> {
    pub(super) named: &'a [UserDto],
    more: usize,
}

/// A name that's no longer than this isn't cut.
const SHORT_NAME: usize = 8;

/// Part of the words that say who they are.
pub(super) enum Said<'a> {
    Name(&'a UserDto),
    Words(String),
}

impl<'a> Writers<'a> {
    pub(super) fn of(version: &'a DocSummaryDto) -> Writers<'a> {
        Writers {
            named: authors(version),
            more: version.more_authors as usize,
        }
    }

    fn count(&self) -> usize {
        self.named.len() + self.more
    }

    /// "Ada, Tom and Mo". Of more than two at most `most` are named: "Ada, Tom and 4 more",
    /// or where that's too long, as in the list of pages, "Ada, Tom +4".
    pub(super) fn said(&self, most: usize, is_short: bool) -> Vec<Said<'a>> {
        let all = self.count();
        let most = if all <= 2 { 2 } else { most.max(1) };
        let named = &self.named[..self.named.len().min(most)];
        let more = all - named.len();
        if named.is_empty() {
            return vec![Said::Words("Someone".to_owned())];
        }
        let mut said = Vec::new();
        for (ix, user) in named.iter().enumerate() {
            let is_last = ix + 1 == named.len() && more == 0;
            match (ix, is_last) {
                (0, _) => {}
                (_, true) => said.push(Said::Words(" and ".to_owned())),
                (_, false) => said.push(Said::Words(", ".to_owned())),
            }
            said.push(Said::Name(user));
        }
        if more > 0 {
            said.push(Said::Words(match is_short {
                true => format!(" +{more}"),
                false => format!(" and {more} more"),
            }));
        }
        said
    }

    /// All of them, for a screen reader.
    fn names(&self) -> String {
        let said = self
            .said(usize::MAX, false)
            .into_iter()
            .map(|part| match part {
                Said::Name(user) => shown_name(user).to_owned(),
                Said::Words(words) => words,
            });
        said.collect()
    }

    /// Their faces, two at most.
    fn faces(&self, most: usize, images: &ProfileImages, t: &Theme) -> Div {
        let faces = self.named.iter().take(most);
        let faces = faces.map(|who| here::face(Some(who), here::IN_LIST, images, t));
        let nobody = self.named.is_empty();
        let nobody = nobody.then(|| here::face(None, here::IN_LIST, images, t));
        div().flex().gap(px(2.0)).children(faces).children(nobody)
    }
}

impl DocsPage {
    /// One version: who, and when. `goes_on` if the next is of the same day.
    pub(super) fn render_row(
        &self,
        history: &History,
        (ix, which, when): (usize, Which, &When),
        goes_on: bool,
        room: Room,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let is_narrow = room == Room::Narrow;
        let writers = history.summary(which).map(Writers::of);
        let is_now = ix == 0 && which != Which::BeingWritten;
        let (name, says, id) = match (which, &writers) {
            (Which::Version(n), Some(writers)) => {
                let made = if n == 1 { ". Made the page" } else { "" };
                let newest = if is_now { ". The page now" } else { "" };
                let says = format!("{}, {}{made}{newest}", writers.names(), when.whole());
                // Of many there's room for two in the wide list, but not beside "Now".
                let most = if room == Room::Full && !is_now { 2 } else { 1 };
                let name = self.names_in_row(ix, writers.said(most, room != Room::Full), cx);
                (name.into_any_element(), says, format!("doc-version-{n}"))
            }
            (_, writers) => {
                let by = writers.as_ref().map(|w| format!(" by {}", w.names()));
                let says = format!("Being written now{}", by.unwrap_or_default());
                let name = "Being written now".into_any_element();
                (name, says, "doc-version-now".to_owned())
            }
        };
        // Where there's no room for both, the names matter more.
        let is_ones = writers.as_ref().is_some_and(|w| w.count() == 1);
        let says_made = which == Which::Version(1) && !is_narrow && is_ones;
        let made = says_made.then_some("made the page");
        let made = made.map(|made| div().text_color(c.muted).child(made).into_any_element());
        let time = (which != Which::BeingWritten).then(|| match is_now && is_narrow {
            true => "now".to_owned(),
            false => when.time(),
        });
        let time = time.map(|time| {
            let time = div().min_w(px(WHEN)).flex().justify_end().child(time);
            time.text_color(c.muted).into_any_element()
        });
        let faces = self.render_faces(writers.as_ref(), goes_on, is_narrow);
        let is_chosen = history.at == ix;
        let held = match Held::of(is_chosen, self.rows.is_focused(window), window) {
            // It's what's shown, wherever the keys are.
            Held::No if is_chosen => Held::Chosen,
            held => held,
        };
        let (selector, tip) = (id.clone(), SharedString::from(says.clone()));
        let row = ListRow::new(ROOM, Role::ListItem, name, says)
            .held(held)
            .lead(faces)
            .cell(&AT_END, made)
            .cell(&AT_END, time);
        let row = match is_now && !is_narrow {
            true => row.beside(pill::tag("Now", &t)),
            false => row,
        };
        row.build(SharedString::from(id), &t)
            .debug_selector(move || selector)
            .aria_selected(is_chosen)
            .aria_position_in_set(ix + 1)
            .aria_size_of_set(history.count())
            .tip_beside(Tooltip::builder(tip, t))
            .on_click(cx.listener(move |this, _, _, cx| this.open_version(ix, false, cx)))
            .into_any_element()
    }

    /// Who wrote the version in row `ix`, as it's `said` there. A row has one
    /// place for the keys, so a screen reader hears of them from the row, and the Menu key there has
    /// the first one's menu.
    fn names_in_row(&self, ix: usize, said: Vec<Said<'_>>, cx: &mut Context<Self>) -> Div {
        let said = said.into_iter().enumerate();
        let said = said.map(|(n, part)| match part {
            Said::Name(user) => {
                let name = shown_name(user);
                let selector = format!("doc-row-by: {name}");
                let shown = div()
                    .id(SharedString::from(format!("doc-row-by-{ix}-{n}")))
                    .debug_selector(move || selector)
                    .truncate();
                let page = cx.entity().downgrade();
                let shown = has_menu_of(shown, user, move |someone, _, cx| {
                    let _ = page.update(cx, |_, cx| cx.emit(DocsAsk::Someone(someone)));
                });
                match is_short(name) {
                    true => Part::whole(shown.flex_none().child(name.to_owned())),
                    false => Part::cut(StyledText::new(name.to_owned()), |name| {
                        shown.min_w_0().child(name)
                    }),
                }
            }
            Said::Words(words) => Part::whole(between(words)),
        });
        let line = div().flex().min_w_0().font_weight(FontWeight::MEDIUM);
        line.child(closed_up(said.collect()))
    }

    /// Who wrote the version that's shown, each of them someone to press, over it. Where all of them
    /// don't fit in a line, they go on in the next if it `wraps`, and else the longer ones are cut.
    pub(super) fn names_over(
        &self,
        writers: &Writers<'_>,
        wraps: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let said = writers.said(usize::MAX, false).into_iter().enumerate();
        let said = said.map(|(n, part)| match part {
            Said::Name(user) => {
                let name = StyledText::new(shown_name(user).to_owned());
                Part::cut(name, |name| {
                    let shown = self.name_for_keys(format!("doc-version-by-{n}"), user, name, cx);
                    match wraps || is_short(shown_name(user)) {
                        true => shown.flex_none().max_w_full(),
                        false => shown,
                    }
                })
            }
            Said::Words(words) => Part::whole(between(words)),
        });
        let said: Vec<Part> = said.collect();
        let line = div().flex().min_w_0().text_color(self.theme.colors.soft);
        match wraps {
            true => line.flex_wrap().children(said),
            false => line.child(closed_up(said)),
        }
    }

    /// The faces of `writers`, with the line from one to the next of the same day.
    fn render_faces(&self, writers: Option<&Writers<'_>>, goes_on: bool, is_narrow: bool) -> Div {
        let (t, c) = (self.theme, self.theme.colors);
        let most = if is_narrow { 1 } else { 2 };
        let faces = match writers {
            Some(writers) => writers.faces(most, &self.images, &t),
            None => div().child(icon(Icon::Edit, t.layout.icon, c.muted)),
        };
        let line = goes_on.then(|| {
            div()
                .absolute()
                .left(gpui::relative(0.5))
                .top(px(23.0))
                .h(px(16.0))
                .w(px(1.0))
                .bg(c.line)
        });
        div()
            .relative()
            // As high as the row is inside its frame.
            .h(px(ROW - 2.0))
            .when(!is_narrow, |d| d.w(px(FACES)))
            .flex()
            .items_center()
            .justify_center()
            .children(line)
            .child(faces)
    }

    /// The Menu key in the versions: the menu of who wrote the one it's on.
    pub(in super::super) fn show_author(&mut self, cx: &mut Context<Self>) {
        let Some(under) = self.chosen_in_sight() else {
            return;
        };
        let history = self.history();
        let version = history.and_then(|h| h.summary(h.chosen()?));
        let author = version.and_then(|version| authors(version).first());
        if let Some(user) = author.cloned() {
            let wants = Wants::Menu(under);
            cx.emit(DocsAsk::Someone(Someone { user, wants }));
        }
    }
}

fn is_short(name: &str) -> bool {
    name.chars().count() <= SHORT_NAME
}

/// `words` between two names. A space at an end would be lost.
fn between(words: String) -> AnyElement {
    (div().flex_none())
        .child(words.replace(' ', "\u{a0}"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_fixture::person;

    #[test]
    fn of_more_than_two_who_wrote_it_the_rest_are_counted() {
        let four = ["Ada", "Tom", "Mo", "Kim"].map(person);
        let said = |named: usize, more: usize, most: usize| {
            let named = &four[..named];
            let writers = Writers { named, more };
            let said = writers
                .said(most, false)
                .into_iter()
                .map(|part| match part {
                    Said::Name(user) => shown_name(user).to_owned(),
                    Said::Words(words) => words,
                });
            said.collect::<String>()
        };
        assert_eq!(said(4, 2, 2), "Ada, Tom and 4 more");
        assert_eq!(said(4, 2, 1), "Ada and 5 more");
        assert_eq!(said(3, 0, 2), "Ada, Tom and 1 more");
        // Two are both named, wherever they are.
        assert_eq!(
            (said(2, 0, 1), said(1, 0, 1)),
            ("Ada and Tom".into(), "Ada".into())
        );
        assert_eq!(said(1, 1, 2), "Ada and 1 more");
        let writers = Writers {
            named: &four[..],
            more: 2,
        };
        let short = writers.said(1, true).pop();
        assert!(matches!(short, Some(Said::Words(words)) if words == " +5"));
        assert_eq!(said(0, 0, 2), "Someone");
        assert_eq!(said(4, 0, usize::MAX), "Ada, Tom, Mo and Kim");
        assert_eq!(said(3, 2, usize::MAX), "Ada, Tom, Mo and 2 more");
    }
}
