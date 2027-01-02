//! Settings › About › Licences: everything YAPP is built with, who made it and the whole text of
//! its licence. A page inside About, and each thing is a page inside that one.
//!
//! The texts are a few megabytes. They're unpacked beside the window as the page opens
//! (`yapp-licences`), and let go of with the page. Only the rows, and the parts of a text, that
//! are in sight are drawn.

mod reading;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Point, Render,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, point, px,
};
use yapp_licences::{Program, Thing, built_into};

use self::reading::Reading;
use super::SettingsPanel;
use crate::paged::{self, find::Findable as _};
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::card_parts::framed;
use crate::ui::grid;
use crate::ui::keys_to::{self, KeysTo};
use crate::ui::list::{Heights, Held, ListRow, Room, TWO_LINES};
use crate::ui::note::note;
use crate::ui::scroll_keys;
use crate::ui::section_label::section_label;
use crate::ui::waiting::waiting;

/// The section on About, and the page it opens.
pub(super) const NAME: &str = "Licences";
const ABOUT: &str = "What YAPP is built with, who made it, and the licence each part comes under.";
/// Our own line over the list.
const OURS: &str = "YAPP stands on the work of many others. Here's all that's in it, who made it, and its licence.";
const FIND: &str = "Find a part, a maker or a licence";
const NONE_FOUND: &str = "Nothing by that name.";
const YAPP: &str = "YAPP";

/// What Settings keeps for it.
pub(super) struct Licences {
    open: Option<(Entity<LicencesPage>, Entity<TextInput>)>,
    /// What opens it on About.
    button: FocusHandle,
    /// It went, and the keys go back to the button.
    went: bool,
}

impl Licences {
    pub(super) fn new(cx: &App) -> Self {
        Licences {
            open: None,
            button: cx.focus_handle().tab_stop(true),
            went: false,
        }
    }

    /// The page, while it's open.
    pub(super) fn page(&self) -> Option<&Entity<LicencesPage>> {
        self.open.as_ref().map(|(page, _)| page)
    }

    pub(super) fn search(&self) -> Option<&Entity<TextInput>> {
        self.open.as_ref().map(|(_, find)| find)
    }

    /// The name of what's open, and of what's around that.
    pub(super) fn names(&self, cx: &App) -> Option<(SharedString, Option<SharedString>)> {
        Some(match self.page()?.read(cx).reading_name() {
            Some(name) => (name, Some(NAME.into())),
            None => (NAME.into(), None),
        })
    }

    /// Back from a thing to the list, or from the list to About.
    pub(super) fn go_back(&mut self, cx: &mut App) {
        let Some((page, _)) = &self.open else {
            return;
        };
        if !page.update(cx, |page, cx| page.stop_reading(cx)) {
            self.open = None;
            self.went = true;
        }
    }

    /// All of it is let go of.
    pub(super) fn left(&mut self) {
        self.open = None;
    }

    pub(super) fn hand_keys(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.went) {
            window.focus(&self.button, cx);
        }
    }

    pub(super) fn set_theme(&self, theme: Theme, cx: &mut App) {
        if let Some(page) = self.page() {
            page.update(cx, |page, cx| page.set_theme(theme, cx));
        }
    }
}

impl SettingsPanel {
    /// What About says of it.
    pub(super) fn render_licences(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .id(NAME)
            .role(Role::Group)
            .aria_label(NAME)
            .debug_selector(|| "about-licences".to_owned())
            .findable(NAME)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(section_label(NAME, &t))
            .child(note(ABOUT, &t))
            .child(
                div().flex().pt(Theme::space(1)).child(
                    secondary_button("licences", "See all licences", &t)
                        .debug_selector(|| "licences".to_owned())
                        .track_focus(&self.licences.button)
                        .on_click(cx.listener(|this, _, _, cx| this.open_licences(cx))),
                ),
            )
            .into_any_element()
    }

    pub(super) fn open_licences(&mut self, cx: &mut Context<Self>) {
        let (theme, scroll) = (self.theme, self.frame.inner.scroll.clone());
        let page = cx.new(|cx| LicencesPage::new(theme, scroll, cx));
        let find = page.read(cx).find.clone();
        self.licences.open = Some((page, find));
        self.frame.inner.opened();
        cx.notify();
    }
}

/// Something in the list, and what it's found by.
struct Listed {
    thing: Thing,
    /// Its licence in words.
    licence: SharedString,
    /// All that's said of it in its row, in small letters.
    words: String,
}

impl Listed {
    fn new(thing: Thing) -> Self {
        let licence = in_words(&thing.licence);
        let words = [
            &thing.name,
            &thing.version,
            &thing.by,
            &thing.licence,
            &licence,
        ];
        Listed {
            words: words.map(|word| word.to_lowercase()).join(" "),
            licence: licence.into(),
            thing,
        }
    }

    /// Whether `typed` finds it: `Some(true)` where each of its words begins one of this.
    fn is_found(&self, typed: &[String]) -> Option<bool> {
        let begins = |typed: &String| {
            let mut at = self.words.match_indices(typed.as_str());
            at.any(|(at, _)| {
                let before = self.words[..at].chars().next_back();
                !before.is_some_and(char::is_alphanumeric)
            })
        };
        (typed.iter().all(|typed| self.words.contains(typed))).then(|| typed.iter().all(begins))
    }

    /// All of it, for a screen reader.
    fn says(&self) -> String {
        let Thing {
            name, version, by, ..
        } = &self.thing;
        let name = match version.is_empty() {
            true => name.clone(),
            false => format!("{name} {version}"),
        };
        let by = match by.is_empty() {
            true => String::new(),
            false => format!("By {by}. "),
        };
        format!("{name}. {by}{}", self.licence)
    }
}

/// An SPDX expression as one would say it.
fn in_words(licence: &str) -> String {
    let words = licence.split(' ').map(|word| match word {
        "OR" => "or",
        "AND" => "and",
        "WITH" => "with",
        "LicenseRef-public-domain" => "Public domain",
        "LicenseRef-Apache-2.0-notice" => "Apache-2.0",
        word if word.starts_with("LicenseRef-") => "Its own terms",
        word => word,
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Everything in the app, YAPP first.
fn all() -> Vec<Listed> {
    let mut all: Vec<Listed> = built_into(Program::App)
        .into_iter()
        .map(Listed::new)
        .collect();
    all.sort_by_key(|listed| listed.thing.name != YAPP);
    all
}

/// Where the keys go in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rows;

pub(super) struct LicencesPage {
    theme: Theme,
    /// What the page scrolls in, which is the window's.
    scroll: ScrollHandle,
    focus: FocusHandle,
    find: Entity<TextInput>,
    /// `None` while it's being unpacked.
    all: Option<Vec<Listed>>,
    /// Which of them are listed, from the top down.
    shown: Vec<usize>,
    /// The list, which is one Tab stop, and the row in it the keys are on.
    rows: FocusHandle,
    at: usize,
    had_keys: bool,
    /// That row is to be in sight.
    brings: bool,
    /// How far down the page the list begins.
    down: Rc<Cell<f32>>,
    reading: Option<Reading>,
    /// How far the list was scrolled when that was opened.
    left_at: Point<Pixels>,
    keys_to: Option<KeysTo<Rows>>,
    _unpacks: Task<()>,
    _typed: [Subscription; 2],
}

impl LicencesPage {
    fn new(theme: Theme, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| {
            let mut input = TextInput::new(FIND, input_colors(&theme), cx);
            input.set_label(FIND, cx);
            input
        });
        let typed = [
            cx.subscribe(&find, |this, _, _: &Changed, cx| this.find(cx)),
            cx.subscribe(&find, |this, find, _: &Submit, cx| {
                if !find.read(cx).text().trim().is_empty() {
                    this.read_on(this.at, cx);
                }
            }),
        ];
        let unpacks = cx.background_spawn(async { all() });
        let unpacks = cx.spawn(async move |this, cx| {
            let all = unpacks.await;
            let _ = this.update(cx, |this, cx| {
                this.all = Some(all);
                this.find(cx);
            });
        });
        LicencesPage {
            theme,
            scroll,
            focus: cx.focus_handle(),
            find,
            all: None,
            shown: Vec::new(),
            rows: cx.focus_handle().tab_stop(true),
            at: 0,
            had_keys: false,
            brings: false,
            down: Rc::default(),
            reading: None,
            left_at: Point::default(),
            keys_to: Some(KeysTo::page()),
            _unpacks: unpacks,
            _typed: typed,
        }
    }

    fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        (self.find).update(cx, |find, cx| find.set_colors(input_colors(&theme), cx));
        cx.notify();
    }

    /// List what's typed finds, or everything.
    fn find(&mut self, cx: &mut Context<Self>) {
        let typed = self.find.read(cx).text().to_lowercase();
        let typed: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
        let all = self.all.as_deref().unwrap_or_default();
        let found = all.iter().enumerate();
        let mut found: Vec<(bool, usize)> = found
            .filter_map(|(ix, listed)| Some((!listed.is_found(&typed)?, ix)))
            .collect();
        // "MPL" is a licence before it's a part of "simple".
        found.sort_unstable();
        self.shown = found.into_iter().map(|(_, ix)| ix).collect();
        self.at = 0;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    fn listed(&self, row: usize) -> Option<&Listed> {
        self.all.as_ref()?.get(*self.shown.get(row)?)
    }

    fn reading_name(&self) -> Option<SharedString> {
        Some(self.reading.as_ref()?.name())
    }

    /// Open what's in `row`.
    fn read_on(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(listed) = self.listed(row) else {
            return;
        };
        self.reading = Some(Reading::new(&listed.thing, listed.licence.clone()));
        self.at = row;
        self.left_at = self.scroll.offset();
        self.scroll.set_offset(Point::default());
        self.keys_to = Some(KeysTo::page());
        cx.notify();
    }

    /// Back to the list, as it was left. Whether something was open.
    fn stop_reading(&mut self, cx: &mut Context<Self>) -> bool {
        if self.reading.take().is_none() {
            return false;
        }
        self.scroll.set_offset(self.left_at);
        self.keys_to = Some(KeysTo::place(Rows));
        cx.notify();
        true
    }

    /// Take the keys to another row; up from the first, to the field.
    fn goes(&mut self, step: grid::Step, window: &mut Window, cx: &mut Context<Self>) {
        use grid::Step;
        let last = self.shown.len().saturating_sub(1);
        let screen = (f32::from(self.scroll.bounds().size.height) / TWO_LINES) as usize;
        let screen = screen.saturating_sub(1).max(1);
        self.at = match step {
            Step::Up if self.at == 0 => {
                window.focus(&self.find.focus_handle(cx), cx);
                self.scroll.set_offset(Point::default());
                0
            }
            Step::Up => self.at - 1,
            Step::Down => self.at + 1,
            Step::PageUp => self.at.saturating_sub(screen),
            Step::PageDown => self.at + screen,
            Step::First => 0,
            Step::Last => last,
            Step::Left | Step::Right => self.at,
        }
        .min(last);
        self.brings = true;
        cx.notify();
    }

    /// Scroll to the row the keys are on, if it isn't in sight.
    fn bring(&mut self, heights: &Heights) {
        if !std::mem::take(&mut self.brings) {
            return;
        }
        let (over, high) = (self.down.get(), f32::from(self.scroll.bounds().size.height));
        let down = -f32::from(self.scroll.offset().y);
        let to = match self.at {
            // With what's over the list.
            0 => Some(0.0).filter(|to| *to != down),
            at => heights
                .to_show(at..at + 1, down - over, high)
                .map(|to| to + over),
        };
        if let Some(to) = to {
            self.scroll.set_offset(point(px(0.0), px(-to.ceil())));
        }
    }

    fn render_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let field = framed(self.find.clone(), &t).on_key_down(cx.listener(
            |this, key: &KeyDownEvent, window, cx| {
                if key.keystroke.key == "down" && !this.shown.is_empty() {
                    cx.stop_propagation();
                    window.focus(&this.rows, cx);
                    cx.notify();
                }
            },
        ));
        let list = match (&self.all, self.shown.is_empty()) {
            (None, _) => {
                let size = (f32::from(paged::column(window.viewport_size())), TWO_LINES);
                waiting("licences-waiting", "Loading the licences…", size, &t).into_any_element()
            }
            (_, true) => note(NONE_FOUND, &t).into_any_element(),
            _ => self.render_rows(window, cx),
        };
        let (down, scroll) = (self.down.clone(), self.scroll.clone());
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(note(OURS, &t))
            .child(field)
            .child(
                div()
                    .on_children_prepainted(move |at, _, _| {
                        if let Some(list) = at.first() {
                            let down_by = scroll.offset().y + scroll.bounds().top();
                            down.set(f32::from(list.top() - down_by));
                        }
                    })
                    .child(list),
            )
            .into_any_element()
    }

    /// The rows in sight, and empty space for the others.
    fn render_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let has_keys = self.rows.is_focused(window);
        if has_keys && !std::mem::replace(&mut self.had_keys, has_keys) {
            self.brings |= window.last_input_was_keyboard();
        }
        self.had_keys = has_keys;
        let heights = Heights::new(self.shown.iter().map(|_| TWO_LINES));
        self.bring(&heights);
        let room = window.viewport_size();
        let down = -f32::from(self.scroll.offset().y) - self.down.get();
        // The page is never higher than the window.
        let seen = heights.in_sight(down, f32::from(room.height));
        let space = |rows| div().flex_none().h(px(heights.of(rows)));
        let in_list = Room::of(paged::column(room));
        let rows = seen.clone().filter_map(|row| {
            let listed = self.listed(row)?;
            let thing = &listed.thing;
            let held = Held::of(row == self.at, has_keys, window);
            let name = SharedString::from(thing.name.clone());
            Some(
                ListRow::new(in_list, Role::ListItem, name, listed.says())
                    .held(held)
                    .path(SharedString::from(thing.version.clone()))
                    .under(SharedString::from(thing.by.clone()))
                    .end(listed.licence.clone(), true)
                    .build(("licence", row), &t)
                    .aria_position_in_set(row + 1)
                    .aria_size_of_set(self.shown.len())
                    .on_click(cx.listener(move |this, _, _, cx| this.read_on(row, cx))),
            )
        });
        let rows: Vec<_> = rows.collect();
        let goes = |step| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.goes(step, window, cx)
            }
        };
        let (up, down) = (goes(grid::Step::Up), goes(grid::Step::Down));
        let (first, last) = (goes(grid::Step::First), goes(grid::Step::Last));
        let (page_up, page_down) = (goes(grid::Step::PageUp), goes(grid::Step::PageDown));
        div()
            .id("licences-list")
            .debug_selector(|| "licences-list".to_owned())
            .role(Role::List)
            .aria_label(format!("{NAME}, {}", self.shown.len()))
            .key_context(grid::KEY_CONTEXT)
            .track_focus(&self.rows)
            .on_action(cx.listener(move |this, _: &grid::Up, window, cx| up(this, window, cx)))
            .on_action(cx.listener(move |this, _: &grid::Down, window, cx| down(this, window, cx)))
            .on_action(
                cx.listener(move |this, _: &grid::First, window, cx| first(this, window, cx)),
            )
            .on_action(cx.listener(move |this, _: &grid::Last, window, cx| last(this, window, cx)))
            .on_action(
                cx.listener(move |this, _: &grid::PageUp, window, cx| page_up(this, window, cx)),
            )
            .on_action(
                cx.listener(move |this, _: &grid::PageDown, window, cx| {
                    page_down(this, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &grid::Pick, _, cx| this.read_on(this.at, cx)))
            .flex()
            .flex_col()
            .child(space(0..seen.start))
            .children(rows)
            .child(space(seen.end..self.shown.len()))
            .into_any_element()
    }
}

impl Render for LicencesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(to) = self.keys_to.take() {
            let rows = self.rows.clone();
            keys_to::hand(to, &self.focus, |Rows| Some(rows), window, cx);
        }
        let page = div().id("licences-page").track_focus(&self.focus);
        let theme = self.theme;
        match &mut self.reading {
            Some(reading) => scroll_keys::scrolls(page, &self.scroll)
                .role(Role::Document)
                .aria_label(reading.name())
                .key_context(scroll_keys::KEY_CONTEXT)
                .child(reading.render(&self.scroll, &theme, window)),
            None => page.child(self.render_list(window, cx)),
        }
    }
}
