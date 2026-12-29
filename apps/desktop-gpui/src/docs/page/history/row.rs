//! A version in the list: who wrote it, each of them someone to press, and when.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::UserDto;

use super::super::super::person::{Someone, Wants};
use super::super::super::{authors, here};
use super::super::{DocsAsk, DocsPage};
use super::view::Room;
use super::when::When;
use super::{History, Which};
use crate::avatar::ProfileImages;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::list::{self, AFTER_LEAD, Column, Held, ListRow, ROW, Wide};
use crate::ui::pill;
use crate::ui::tooltip::Tooltip;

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

/// Part of the words that say who they are.
enum Said<'a> {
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

    /// "Ada, Tom and Mo", or where that's too long "Ada and 2".
    fn said(&self, is_short: bool) -> Vec<Said<'a>> {
        let all = self.named.len() + self.more;
        let (first, others) = match self.named {
            [] => return vec![Said::Words("Someone".to_owned())],
            [first, ..] if is_short && all > 1 => {
                return vec![Said::Name(first), Said::Words(format!(" and {}", all - 1))];
            }
            [first, others @ ..] => (first, others),
        };
        let mut said = vec![Said::Name(first)];
        for (ix, other) in others.iter().enumerate() {
            let is_last = ix + 1 == others.len() && self.more == 0;
            let between = if is_last { " and " } else { ", " };
            said.extend([Said::Words(between.to_owned()), Said::Name(other)]);
        }
        if self.more > 0 {
            said.push(Said::Words(format!(" and {} more", self.more)));
        }
        said
    }

    /// All of them, for a screen reader.
    fn names(&self) -> String {
        let said = self.said(false).into_iter().map(|part| match part {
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
                let name = self.names_to_press(ix, writers, is_narrow, cx);
                (name.into_any_element(), says, format!("doc-version-{n}"))
            }
            (_, writers) => {
                let by = writers.as_ref().map(|w| format!(" by {}", w.names()));
                let says = format!("Being written now{}", by.unwrap_or_default());
                let name = "Being written now".into_any_element();
                (name, says, "doc-version-now".to_owned())
            }
        };
        // Where there's no room for both, the name matters more.
        let made = (which == Which::Version(1) && !is_narrow).then_some("made the page");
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
            .tooltip(Tooltip::builder(tip, t))
            .on_click(cx.listener(move |this, _, _, cx| this.open_version(ix, false, cx)))
            .when(is_chosen, |row| {
                let at = self.version_at.clone();
                let into_sight = self.rows.is_focused(window) && window.last_input_was_keyboard();
                let drawn = gpui::canvas(
                    move |now, window, _| {
                        at.set(now);
                        if into_sight {
                            window.request_autoscroll(now);
                        }
                    },
                    |_, _, _, _| {},
                );
                row.child(drawn.absolute().inset_0())
            })
            .into_any_element()
    }

    /// Who wrote the version in row `ix`, in words. A row has one place for the keys, so a screen
    /// reader hears of them from the row, and the Menu key there has the first one's menu.
    fn names_to_press(
        &self,
        ix: usize,
        writers: &Writers<'_>,
        is_short: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let said = writers.said(is_short).into_iter().enumerate();
        let said = said.map(|(n, part)| match part {
            Said::Name(user) => {
                let name = self.name_to_press(format!("doc-by-{ix}-{n}"), user, cx);
                name.into_any_element()
            }
            // A space at an end would be lost.
            Said::Words(words) => (div().flex_none())
                .child(words.replace(' ', "\u{a0}"))
                .into_any_element(),
        });
        let said: Vec<AnyElement> = said.collect();
        div().flex().font_weight(FontWeight::MEDIUM).children(said)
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
        let history = self.history();
        let version = history.and_then(|h| h.summary(h.chosen()?));
        let author = version.and_then(|version| authors(version).first());
        if let Some(user) = author.cloned() {
            let wants = Wants::Menu(self.version_at.get().bottom_left());
            cx.emit(DocsAsk::Someone(Someone { user, wants }));
        }
    }
}
