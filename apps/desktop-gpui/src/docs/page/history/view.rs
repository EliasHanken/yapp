//! How the history is drawn: the days with their versions on the left, and the version on the
//! right under a bar with what can be done with it.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::UserDto;

use super::super::super::here;
use super::super::super::nameable::Nameable;
use super::super::super::reader::COLUMN;
use super::super::view::KEYS;
use super::super::{DocsPage, Inside};
use super::when::When;
use super::{History, Which, WithoutChanges};
use crate::avatar::ProfileImages;
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::follow;
use crate::ui::load_failed::retry_button;
use crate::ui::pill;
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tooltip::Tooltip;
use crate::ui::waiting::SLOW;
use crate::ui::way_back::{self, back_to};

/// In a window this wide the version stands beside the list. In a narrower one it takes its place.
const BESIDE_FROM: f32 = 900.0;
/// In one this wide the list has its full width, and the bar over the version is one line.
const ROOMY_FROM: f32 = 1180.0;
const LIST: f32 = 324.0;
const SMALL_LIST: f32 = 280.0;
/// The line over the list that names its columns, and one with a day.
const COLUMNS: f32 = 30.0;
const DAY: f32 = 36.0;
/// A row of the list, as in every list of one line.
const ROW: f32 = 32.0;
/// The room for two faces, and for one.
const FACES: f32 = 38.0;
/// The room for a time.
const WHEN: f32 = 40.0;
/// What's left free on both sides of a version's text: the bar beside a change stands in it.
const MARGIN: f32 = 44.0;
const SMALL_MARGIN: f32 = 24.0;

const ONLY_ONE: &str =
    "Each time someone changes the page, it is kept here. You can always go back.";

/// How much room there is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Narrow,
    Small,
    Full,
}

impl Room {
    fn of(window: &Window) -> Room {
        match window.viewport_size().width {
            wide if wide >= px(ROOMY_FROM) => Room::Full,
            wide if wide >= px(BESIDE_FROM) => Room::Small,
            _ => Room::Narrow,
        }
    }
}

/// Who wrote a version: those who are named, and how many more there are.
struct Writers<'a> {
    named: Vec<&'a UserDto>,
    more: usize,
}

impl<'a> Writers<'a> {
    fn of(version: &'a DocSummaryDto) -> Writers<'a> {
        Writers {
            named: match version.authors.is_empty() {
                true => version.changed_by.iter().collect(),
                false => version.authors.iter().collect(),
            },
            more: version.more_authors as usize,
        }
    }

    /// "Ada, Tom and Mo", or where that's too long "Ada and 2".
    fn names(&self, is_short: bool) -> String {
        let names: Vec<&str> = self.named.iter().copied().map(shown_name).collect();
        let all = names.len() + self.more;
        match &names[..] {
            [] => "Someone".to_owned(),
            [one] if all == 1 => (*one).to_owned(),
            [one, ..] if is_short => format!("{one} and {}", all - 1),
            [first @ .., last] if self.more == 0 => format!("{} and {last}", first.join(", ")),
            names => format!("{} and {} more", names.join(", "), self.more),
        }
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
    /// Whose pictures the history shows.
    pub(in super::super) fn faces_in_history(&self) -> Vec<yapp_domain::ProfileImageId> {
        let history = self.history().into_iter();
        let versions = history.flat_map(|h| h.now.iter().chain(h.versions()));
        let faces = versions.flat_map(|version| Writers::of(version).named);
        faces.filter_map(|who| who.avatar).collect()
    }

    /// Before it's drawn: it goes by how much room the window has.
    pub(in super::super) fn fit_history(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.mind_history(Room::of(window) == Room::Narrow, cx);
    }

    /// The header over the history: the way back to the page, or to the list.
    pub(in super::super) fn render_history_header(
        &self,
        inside: &Inside,
        history: &History,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, title) = (self.theme, inside.about.title.clone());
        let is_narrow = Room::of(window) == Room::Narrow;
        let (to, name, says): (SharedString, SharedString, SharedString) =
            match (is_narrow, history.is_open) {
                (true, true) => {
                    let name = SharedString::from(self.version_name(history));
                    let says = format!("{title}, {name}").into();
                    ("History".into(), name, says)
                }
                (true, false) => {
                    let says = format!("History of {title}").into();
                    ("Page".into(), "History".into(), says)
                }
                (false, _) => {
                    let says = format!("History of {title}").into();
                    (title.into(), "History".into(), says)
                }
            };
        let has_text = history.text().is_some();
        let back = back_to("docs-back", to, Some(keys::BACK.here(cx)), &t)
            .flex_shrink_1()
            .min_w_0()
            .max_w(px(320.0))
            .track_focus(&self.back)
            .on_click(cx.listener(|this, _, window, cx| {
                this.go_back(window, cx);
            }));
        let heading = div()
            .id("docs-title")
            .role(Role::Heading)
            .aria_label(says)
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(name);
        self.header()
            .child(back)
            .child(way_back::inside(&t))
            .child(heading)
            .when(has_text, |d| {
                d.child(
                    icon_button("docs-copy", Icon::Copy, "Copy this version as Markdown", &t)
                        .debug_selector(|| "docs-copy".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.copy_version(cx))),
                )
            })
            .into_any_element()
    }

    /// The version that's shown, by its time: "Yesterday, 19:05".
    fn version_name(&self, history: &History) -> String {
        let now = OffsetDateTime::now_utc();
        let which = history.wanted().or(history.chosen());
        match which {
            Some(Which::BeingWritten) => "Being written now".to_owned(),
            Some(which) => {
                (history.summary(which)).map_or("Version".to_owned(), |v| self.when(v, now).whole())
            }
            None => "Version".to_owned(),
        }
    }

    fn when(&self, version: &DocSummaryDto, now: OffsetDateTime) -> When {
        When::new(version.changed_at, now, &self.tz)
    }

    pub(in super::super) fn render_history(
        &self,
        history: &History,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &history.versions {
            Some(Remote::Failed(why)) => return self.render_failed(why, cx),
            Some(Remote::Loaded(_)) => {}
            // The keys stay in it while it's on its way.
            _ => {
                return div()
                    .flex_1()
                    .child(self.render_loading())
                    .into_any_element();
            }
        }
        let room = Room::of(window);
        let list = (room != Room::Narrow || history.shows_only_list())
            .then(|| self.render_versions(history, room, window, cx));
        let version = (!history.shows_only_list()).then(|| self.render_version(history, room, cx));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .children(list)
            .children(version)
            .into_any_element()
    }

    /// The versions by day.
    fn render_versions(
        &self,
        history: &History,
        room: Room,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let now = OffsetDateTime::now_utc();
        let rows: Vec<Which> = history.rows().collect();
        let day_of = |which: &Which| match history.summary(*which) {
            Some(version) if *which != Which::BeingWritten => self.when(version, now),
            _ => When::new(now, now, &self.tz),
        };
        let days: Vec<When> = rows.iter().map(day_of).collect();
        let mut shown: Vec<AnyElement> = Vec::with_capacity(rows.len() * 2);
        for (ix, (which, when)) in rows.iter().zip(&days).enumerate() {
            let is_same_day = |other: Option<&When>| other.is_some_and(|o| o.date() == when.date());
            if !is_same_day(ix.checked_sub(1).map(|before| &days[before])) {
                shown.push(
                    div()
                        .flex_none()
                        .h(px(DAY))
                        .px(Theme::space(2))
                        .pt(px(6.0))
                        .flex()
                        .items_center()
                        .text_size(px(t.size.caption))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.soft)
                        .child(when.day())
                        .into_any_element(),
                );
            }
            let goes_on = is_same_day(days.get(ix + 1));
            shown.push(self.render_row(history, (ix, *which, when), goes_on, room, window, cx));
        }
        let is_only = history.versions().len() == 1 && !history.is_being_written();
        let only = is_only.then(|| {
            div()
                .pt(px(10.0))
                .pr(Theme::space(2))
                .pl(px(8.0 + FACES + 10.0))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(read_out("doc-only-version", ONLY_ONE.into()))
        });
        let columns = (room != Room::Narrow).then(|| {
            div()
                .flex_none()
                .mx(Theme::space(2))
                .px(Theme::space(2))
                .h(px(COLUMNS))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(div().flex_1().pl(px(FACES + 10.0)).child("Who"))
                .child("When")
        });
        let title = history.versions().first().map(|v| v.title.as_str());
        let label = format!("Versions of {}. {KEYS}", title.unwrap_or("the page"));
        let list = div()
            .on_children_prepainted(follow(&history.list_scroll))
            .id("docs-versions-scroll")
            .size_full()
            .flex()
            .flex_col()
            .px(Theme::space(2))
            .pb(Theme::space(2))
            .children(shown)
            .children(only)
            .scrolls_with(&history.list_scroll, &t);
        div()
            .map(|d| match room {
                Room::Narrow => d.flex_1().min_w_0(),
                Room::Small => d.flex_none().w(px(SMALL_LIST)),
                Room::Full => d.flex_none().w(px(LIST)),
            })
            .when(room != Room::Narrow, |d| {
                d.border_r_1().border_color(c.line)
            })
            .min_h_0()
            .flex()
            .flex_col()
            .children(columns)
            .child(self.walked(Role::List, label, list.into_any_element(), window, cx))
            .into_any_element()
    }

    /// One version: who, and when. `goes_on` if the next is of the same day.
    fn render_row(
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
                let says = format!("{}, {}{made}{newest}", writers.names(false), when.whole());
                (writers.names(is_narrow), says, format!("doc-version-{n}"))
            }
            (_, writers) => {
                let by = writers.as_ref().map(|w| format!(" by {}", w.names(false)));
                let says = format!("Being written now{}", by.unwrap_or_default());
                let name = "Being written now".to_owned();
                (name, says, "doc-version-now".to_owned())
            }
        };
        // Where there's no room for both, the name matters more.
        let made = (which == Which::Version(1) && !is_narrow).then_some("made the page");
        let most = if is_narrow { 1 } else { 2 };
        let faces = match &writers {
            Some(writers) => writers.faces(most, &self.images, &t),
            None => div().child(icon(Icon::Edit, t.layout.icon, c.muted)),
        };
        // From one face to the next of the same day.
        let line = goes_on.then(|| {
            div()
                .absolute()
                .left(gpui::relative(0.5))
                .top(px(23.0))
                .h(px(16.0))
                .w(px(1.0))
                .bg(c.line)
        });
        let faces = div()
            .relative()
            .flex_none()
            .h_full()
            .when(!is_narrow, |d| d.w(px(FACES)))
            .flex()
            .items_center()
            .justify_center()
            .children(line)
            .child(faces);
        let time = (which != Which::BeingWritten).then(|| when.time());
        let chosen = history.at == ix;
        let row = version_row(
            id.into(),
            says.into(),
            chosen,
            self.rows.is_focused(window),
            &t,
        )
        .hover(|s| s.bg(if chosen { c.selected } else { c.hover }))
        .when(chosen && self.rows.is_focused(window), |d| {
            d.when(window.last_input_was_keyboard(), |d| {
                d.border_color(c.focus_ring)
            })
        })
        .child(faces)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .when(is_now && !is_narrow, |d| d.child(pill::tag("Now", &t))),
        )
        .children(made.map(|made| div().flex_none().text_color(c.muted).child(made)))
        .children(time.map(|time| {
            let time = if is_now && is_narrow {
                "now".to_owned()
            } else {
                time
            };
            (div().flex_none().min_w(px(WHEN)).flex().justify_end())
                .text_color(c.muted)
                .child(time)
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.open_version(ix, false, cx)));
        self.kept_in_sight(row, chosen, window)
    }

    /// The version itself, under its bar.
    fn render_version(&self, history: &History, room: Room, cx: &mut Context<Self>) -> AnyElement {
        let body = match (&history.failed, history.shown()) {
            (Some((of, why)), _) if Some(*of) == history.wanted() => self.render_failed(why, cx),
            (_, None) => coming(self),
            (_, Some(_)) => self.render_words_of(history, room, cx),
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.render_bar(history, room, cx))
            .child(body)
            .into_any_element()
    }

    /// Over the version: when it is from, the way from change to change, and Restore.
    fn render_bar(&self, history: &History, room: Room, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        // In its place before the version is here, so that nothing moves as it comes.
        let restore = history.is_older().then(|| {
            let is_ready = self.asking.is_none() && history.to_restore().is_some();
            button::primary_button("docs-restore", "Restore", is_ready, &t)
                .debug_selector(|| "docs-restore".to_owned())
                .flex_none()
                .on_click(cx.listener(|this, _, _, cx| this.restore(cx)))
        });
        let name = (room != Room::Narrow).then(|| {
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(self.version_name(history))
        });
        let about = SharedString::from(self.about_version(history));
        let about = read_out("doc-version-about", about)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(c.muted);
        let first = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(Theme::space(2))
            .children(name)
            .child(about);
        let changes = self.render_steps(history, cx);
        let bar = div()
            .flex_none()
            .border_b_1()
            .border_color(c.line)
            .pr(Theme::space(3))
            .pl(if room == Room::Narrow {
                Theme::space(4)
            } else {
                px(20.0)
            });
        match room {
            Room::Full => bar
                .h(px(t.layout.header_height))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(first)
                .children(changes.into_iter().flatten())
                .children(restore),
            _ => {
                let line = || div().h(px(38.0)).flex().items_center().gap(Theme::space(2));
                bar.py(px(3.0))
                    .child(line().child(first).children(restore))
                    .children(changes.map(|changes| line().children(changes)))
            }
        }
        .into_any_element()
    }

    /// What's to know of the version beside its time.
    fn about_version(&self, history: &History) -> String {
        let Some(shown) = history.shown() else {
            return String::new();
        };
        let is_only = history.versions().len() == 1;
        let is_newest = history.newest() == Some(shown.doc.summary.version);
        let is_now = is_newest && !history.is_being_written();
        let now = OffsetDateTime::now_utc();
        match &shown.changes {
            Err(WithoutChanges::NotNow(_)) => "What changed can’t be shown now".to_owned(),
            Err(WithoutChanges::First) => match (is_now, is_only) {
                (true, true) => "The page as it is now".to_owned(),
                _ => "The oldest version that’s kept".to_owned(),
            },
            Ok(changes) => {
                let than = match shown.which {
                    Which::BeingWritten => When::new(now, now, &self.tz),
                    Which::Version(_) => self.when(&shown.doc.summary, now),
                };
                format!(
                    "Changes since {}",
                    self.when(&changes.since, now).beside(&than)
                )
            }
        }
    }

    /// "1 of 5" with the arrows, and whether the changes are shown. Nothing where there's no
    /// version to compare with.
    fn render_steps(&self, history: &History, cx: &mut Context<Self>) -> Option<Vec<AnyElement>> {
        let (t, c) = (self.theme, self.theme.colors);
        let is_plain = history.is_plain;
        let changes = match history.shown() {
            Some(shown) => Some(shown.changes.as_ref().ok()?),
            // It's on its way.
            None => {
                history.before(history.wanted()?)?;
                None
            }
        };
        let steps = changes.filter(|_| !is_plain).map(|changes| {
            let (all, at) = changes.reader.changes();
            let (count, says) = match (all, at) {
                (0, _) => {
                    let none = "No word changed".to_owned();
                    (none.clone(), none)
                }
                (_, at) => {
                    let count = format!("{} of {all}", at.unwrap_or(0) + 1);
                    let words = changes.reader.change_in_words().unwrap_or_default();
                    let says = format!("Change {count}. {words}");
                    (count, says)
                }
            };
            let count = div()
                .id("doc-change-at")
                .debug_selector(|| "doc-change-at".to_owned())
                .role(Role::Status)
                .aria_label(SharedString::from(shortened(says)))
                .flex_none()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(count);
            let arrow = |id: &'static str, glyph, label: &'static str, is_next: bool| {
                icon_button(id, glyph, label, &t)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| this.step_to_change(is_next, cx)))
            };
            let arrows = (all > 0).then(|| {
                [
                    arrow("doc-change-before", Icon::Fold, "The change before", false),
                    arrow("doc-change-next", Icon::Unfold, "The next change", true),
                ]
            });
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(count)
                .child(div().w(px(4.0)))
                .children(arrows.into_iter().flatten())
                .into_any_element()
        });
        let choice = |id: &'static str, label: &'static str, plain: bool| {
            segment(id, label, is_plain == plain, &t)
                .debug_selector(move || id.to_owned())
                .flex_none()
                .py(px(2.0))
                .on_click(cx.listener(move |this, _, _, cx| this.show_plain(plain, cx)))
        };
        let look = segmented("doc-version-look", "What to show of it", &t)
            .flex_none()
            .child(choice("doc-show-changes", "Changes", false))
            .child(choice("doc-show-page", "Page", true));
        let steps = steps.into_iter().chain([look.into_any_element()]);
        Some(steps.collect())
    }

    /// The text of the version that's shown.
    fn render_words_of(&self, history: &History, room: Room, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let Some((shown, reader)) = history.shown().zip(history.reader()) else {
            return coming(self);
        };
        let workspace = shown.doc.summary.workspace_id;
        let people = Nameable::of(&self.client, Some(workspace), cx);
        let words = reader.render(self.pictures.read(cx), &people, &t, &self.on_heard(cx));
        let quiet = |says: String| {
            read_out("doc-version-note", says.into())
                .mb(Theme::space(3))
                .text_size(px(t.size.small))
                .text_color(c.muted)
        };
        let note = match &shown.changes {
            Err(WithoutChanges::NotNow(why)) => Some(format!("What changed can’t be shown: {why}")),
            Ok(changes) if changes.is_rough && !history.is_plain => {
                Some("So much changed here that more may be marked as new than is.".to_owned())
            }
            _ => None,
        };
        // It's asked for again with the list, where it may not be any more.
        let again = matches!(&shown.changes, Err(WithoutChanges::NotNow(_))).then(|| {
            let button = retry_button("doc-changes-retry", &t)
                .debug_selector(|| "doc-changes-retry".to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refocus = true;
                    this.retry(cx)
                }));
            div().flex().mb(Theme::space(3)).child(button)
        });
        let is_empty =
            shown.doc.text.trim().is_empty() && (history.is_plain || reader.changes().0 == 0);
        let margin = match room {
            Room::Narrow => SMALL_MARGIN,
            _ => MARGIN,
        };
        let title = SharedString::from(shown.doc.summary.title.clone());
        let region = div()
            .id("doc-reading")
            .debug_selector(|| "doc-reading".to_owned());
        scrolls(region, &self.text_scroll)
            .role(Role::Document)
            .aria_label(title)
            .key_context(scroll_keys::KEY_CONTEXT)
            .track_focus(&self.reading)
            .flex_1()
            .min_h_0()
            .px(px(margin))
            .py(Theme::space(5))
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN))
                    .mx_auto()
                    .children(note.map(quiet))
                    .children(again)
                    .child(words)
                    .when(is_empty, |d| {
                        let says = "The page had nothing in it.";
                        d.child(read_out("doc-version-empty", says.into()).text_color(c.muted))
                    }),
            )
            .scrolls_with(&self.text_scroll, &t)
            .into_any_element()
    }
}

/// A row of the list, before what's in it. The list of pages gets one for all lists; this is to
/// be that one then.
fn version_row(
    id: SharedString,
    says: SharedString,
    chosen: bool,
    has_keys: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::ListItem)
        .aria_label(says.clone())
        .aria_selected(chosen)
        .when(chosen, |d| {
            d.bg(c.selected)
                .when(has_keys, |d| d.aria_active_descendant())
        })
        .tooltip(Tooltip::builder(says, *t))
        .flex_none()
        .w_full()
        .h(px(ROW))
        .px(px(7.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
}

/// Words that a screen reader gets too.
fn read_out(id: &'static str, says: SharedString) -> Stateful<Div> {
    let words = div().id(id).role(Role::Note).aria_label(says.clone());
    words.child(says)
}

/// Where the version comes, without a word unless it takes long.
fn coming(page: &DocsPage) -> AnyElement {
    use gpui::AnimationExt as _;
    let loading = page.render_loading();
    // Seen once it has been awaited for a while, and never fading in.
    let wait = gpui::Animation::new(SLOW + Duration::from_millis(1));
    div()
        .flex_1()
        .child(loading)
        .with_animation("doc-version-coming", wait, |d, passed| {
            d.opacity(if passed < 1.0 { 0.0 } else { 1.0 })
        })
        .into_any_element()
}

/// What's read out is about where one is, not the whole of it.
fn shortened(says: String) -> String {
    const MOST: usize = 300;
    match says.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &says[..end]),
        None => says,
    }
}
