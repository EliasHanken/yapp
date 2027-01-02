//! Rows on a panel and in a message's card (`WidgetNode::Rows`): what each is about, how it's
//! going and its button, in columns that line up. The order is the bot's; a row that changes
//! place glides there (`small_moves/glide.rs`). Your own row has a mark no bot can draw.
//!
//! On a panel a list is one Tab stop: the arrows walk its rows, → goes to a row's button. The
//! keys hold on to a row by its id, not its place, and a press is for the row it began on
//! (`presses.rs`). In a card a list is only read.

use gpui::{
    AnyElement, App, Context, FocusHandle, Font, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::interactions::WidgetButton;
use yapp_client_core::running::Running;
use yapp_domain::ChannelId;
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::{PanelDto, PanelRow, RowIcon, RowTone};
use yapp_protocol::widgets::WidgetNode;

use super::moving;
use crate::app_nodes::bar;
use crate::app_widgets::{BotButton, Reach};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::small_moves::glide::Gliding;
use crate::theme::{Theme, ThemeColors};
use crate::ui::grid::{self, Grid, GridKey, Step};
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::ui_font::{number_font, width_of};

/// A row's button with the keys is in this: the arrows leave it, Enter presses it.
pub(crate) const BUTTON_CONTEXT: &str = "RowButton";

/// A person's picture, and an icon.
const PICTURE: f32 = 24.0;
const ICON: f32 = 16.0;
/// A tone's shape, and the room between it and the value.
const SHAPE: f32 = 14.0;
const AFTER_SHAPE: f32 = 5.0;
/// Between the columns.
const BETWEEN: f32 = 10.0;
/// The most of a row that what's after its words gets.
const MOST_AFTER: f32 = 0.42;
/// What a button is around its words, with room for the shape it shows while it waits.
const AROUND_BUTTON: f32 = 40.0;
/// How far your own row's mark reaches out of the page's column, on both sides.
const YOURS: f32 = 8.0;
/// What a screen reader says of your own row, apart from the bot's words on it.
const YOUR_ROW: &str = "Your row, marked by YAPP";
/// Longer words than these may be cut after two lines, so they're in a tooltip too.
const LONG_NAME: usize = 24;
const LONG_NOTE: usize = 40;

/// What a list keeps between draws.
pub(super) struct RowList {
    /// Its rows, and the one the keys are on, or would be.
    grid: Grid,
    /// The button of that row.
    button: FocusHandle,
    /// The rows it was drawn with last.
    ids: Vec<String>,
    /// What was said of the row the keys are on, if it runs by itself.
    told: Option<Told>,
}

/// What a screen reader heard of a row when the keys came to it. The time left goes on, and
/// would be read out each second.
struct Told {
    row: PanelRow,
    over: bool,
    said: String,
}

/// What of a row has the keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Has {
    Row,
    Button,
}

impl RowList {
    fn new(scroll: gpui::ScrollHandle, cx: &mut App) -> Self {
        RowList {
            grid: Grid::new(scroll, cx),
            button: cx.focus_handle(),
            ids: Vec::new(),
            told: None,
        }
    }

    /// What to say of the row the keys are on, `now` being what it would be this moment: it
    /// stays the same until the row is another, or its time is over.
    fn still_said(&mut self, shown: &Shown<'_>) -> Option<String> {
        let over = shown.running.as_ref()?.is_over();
        let same = |told: &&Told| told.row == *shown.row && told.over == over;
        if self.told.as_ref().filter(same).is_none() {
            self.told = Some(Told {
                row: shown.row.clone(),
                over,
                said: shown.said.clone(),
            });
        }
        self.told.as_ref().map(|told| told.said.clone())
    }

    fn has_keys(&self, window: &Window) -> Option<Has> {
        if self.button.is_focused(window) {
            return Some(Has::Button);
        }
        self.grid.has_keys(window).then_some(Has::Row)
    }

    fn lit(&self) -> Option<&String> {
        self.ids.get(self.grid.lit()?)
    }
}

/// How wide each column of a list is, so its rows line up. None: no row has it.
struct Columns {
    lead: Option<Pixels>,
    /// The leads are numbers, which end together.
    numbers: bool,
    picture: Option<Pixels>,
    /// The value and what's under it.
    after: Option<Pixels>,
    /// A row's button, unless it's on a line of its own (`narrow`).
    button: Option<Pixels>,
    /// A row with a bar leaves room for a button it doesn't have, because another with a bar
    /// has one: all bars are as long, or they couldn't be compared.
    even_bars: bool,
    narrow: bool,
}

/// Which list of a page: the `n`th on `panel`'s. Its buttons don't work while `off`.
#[derive(Clone, Copy)]
pub(super) struct ListOn<'a> {
    pub channel: ChannelId,
    pub panel: &'a PanelDto,
    pub off: bool,
    pub n: usize,
}

/// A row as this reader sees it.
struct Shown<'a> {
    row: &'a PanelRow,
    said: String,
    name: String,
    person: Option<UserDto>,
    /// It's about the reader.
    yours: bool,
    value: Option<String>,
    /// Under the value.
    under: Vec<String>,
    /// How far it is, if it runs by itself.
    running: Option<Running>,
}

/// How a row is drawn where it is.
struct RowLook<'a> {
    columns: &'a Columns,
    /// The start of its elements' ids.
    key: String,
    button: Option<AnyElement>,
    /// Long words are cut after two lines.
    cut: bool,
    /// The keys are on it.
    ringed: bool,
}

impl Shown<'_> {
    fn has_bar(&self) -> bool {
        self.running.is_some() || self.row.bar.is_some()
    }
}

impl Shell {
    /// Call before `content` is drawn. The keys stay on the row they're on, wherever it is
    /// now, or go to the nearest if it went: then to the row, not to its button.
    pub(super) fn settle_rows(
        &mut self,
        content: &[WidgetNode],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.panels.open else {
            return;
        };
        let now: Vec<&[PanelRow]> = (content.iter())
            .filter_map(|node| match node {
                WidgetNode::Rows { rows } => Some(rows.as_slice()),
                _ => None,
            })
            .collect();
        let held = open.rows.iter().enumerate().find_map(|(n, list)| {
            let has = list.has_keys(window)?;
            Some((n, has, list.lit().cloned()))
        });
        for (n, rows) in now.iter().enumerate() {
            if open.rows.len() == n {
                open.rows.push(RowList::new(open.scroll.clone(), cx));
            }
            let list = &mut open.rows[n];
            if rows.iter().map(|row| &row.id).eq(&list.ids) {
                continue;
            }
            let lit = list.lit().cloned();
            list.ids = rows.iter().map(|row| row.id.clone()).collect();
            list.grid.holds(rows.len());
            // Where Tab comes back to, too.
            if let Some(at) = lit.and_then(|lit| list.ids.iter().position(|id| *id == lit)) {
                list.grid.light(at);
            }
        }
        open.rows.truncate(now.len());
        let Some((n, has, id)) = held else {
            return;
        };
        let place = id.and_then(|id| {
            now.iter().enumerate().find_map(|(n, rows)| {
                let at = rows.iter().position(|row| row.id == id)?;
                Some((n, at))
            })
        });
        match place {
            Some((n, at)) => {
                let list = &mut open.rows[n];
                list.grid.light(at);
                if has == Has::Button && now[n][at].button.is_some() {
                    if !list.button.is_focused(window) {
                        window.focus(&list.button, cx);
                    }
                } else if !list.grid.has_keys(window) {
                    list.grid.enter(window, cx);
                }
            }
            None => {
                let nearest = open.rows.get(n).filter(|list| !list.ids.is_empty());
                match nearest {
                    Some(list) if has == Has::Button => drop(list.grid.enter(window, cx)),
                    Some(_) => {}
                    None => window.focus(&self.panels.page, cx),
                }
            }
        }
    }

    /// The list of these `rows`.
    pub(super) fn render_rows(
        &mut self,
        on: ListOn<'_>,
        rows: &[PanelRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ListOn {
            channel, panel, n, ..
        } = on;
        let people: Vec<_> = rows.iter().filter_map(|row| row.person).collect();
        self.ask_who_they_are(channel, &people, cx);
        if rows.iter().any(|row| row.at.is_some()) {
            self.keep_times_fresh(cx);
        }
        let mut shown: Vec<Shown<'_>> = rows
            .iter()
            .map(|row| self.shown_row(channel, row))
            .collect();
        if let Some(list) = self.panels.open.as_mut().and_then(|o| o.rows.get_mut(n)) {
            let on = list.has_keys(window).and_then(|_| list.grid.lit());
            let said = on.and_then(|i| shown.get(i).and_then(|row| list.still_said(row)));
            match (on.and_then(|i| shown.get_mut(i)), said) {
                (Some(row), Some(said)) => row.said = said,
                _ => list.told = None,
            }
        }
        let columns = self.columns(&shown, self.page_room(), self.little_room(), window);
        let gliding = Gliding::default();
        let mut drawn = Vec::with_capacity(rows.len());
        for (i, row) in shown.into_iter().enumerate() {
            let id = SharedString::from(format!("panel-row-{}", row.row.id));
            let said = SharedString::from(row.said.clone());
            let yours = row.yours;
            let (button, has) = self.row_button(on, i, &row, window, cx);
            let look = RowLook {
                columns: &columns,
                key: format!("panel-row-{}", row.row.id),
                button,
                // The row the keys are on shows all it says: a tooltip takes a pointer.
                cut: has.is_none(),
                ringed: has == Some(Has::Row),
            };
            let inside = self.draw_row(i, row, look, cx);
            let Some(list) = self.panels.open.as_ref().and_then(|open| open.rows.get(n)) else {
                break;
            };
            let place = div().id(id.clone()).debug_selector({
                let id = id.clone();
                move || id.to_string()
            });
            let place = list.grid.placed(i, place, window);
            let row = gliding.row(id.into(), i, inside);
            let place = place.role(Role::ListItem).aria_label(said);
            let place = place.when(yours, |d| d.aria_description(YOUR_ROW));
            drawn.push(place.relative().child(row).into_any_element());
        }
        // Named for its panel, so another's rows with the same ids stand still.
        let id = format!("rows-{}-{}-{n}", panel.installation_id, panel.panel_id);
        let el = div().id(SharedString::from(id));
        let shell = cx.entity().downgrade();
        let Some(list) = self.panels.open.as_ref().and_then(|open| open.rows.get(n)) else {
            return div().into_any_element();
        };
        list.grid
            .frame(el, window, move |key, window, cx| {
                let _ = shell.update(cx, |this, cx| this.panel_row_key(n, *key, window, cx));
            })
            .role(Role::List)
            .relative()
            .flex()
            .flex_col()
            .child(gliding.top_mark())
            .children(drawn)
            .into_any_element()
    }

    /// The list of these `rows` in a card, `room` wide, for a message in `channel`. `key` begins
    /// its elements' ids. There's nothing to press in it, and its words are never cut: a card's
    /// rows aren't Tab stops, and only the row with the keys would show all.
    pub(crate) fn render_card_rows(
        &mut self,
        channel: ChannelId,
        key: &str,
        rows: &[PanelRow],
        room: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let people: Vec<_> = rows.iter().filter_map(|row| row.person).collect();
        self.ask_who_they_are(channel, &people, cx);
        if rows.iter().any(|row| row.at.is_some()) {
            self.keep_times_fresh(cx);
        }
        // Without what a card has no place for, whatever a newer server lets by.
        let rows: Vec<PanelRow> = (rows.iter().cloned())
            .map(|row| PanelRow {
                runs: None,
                button: None,
                ..row
            })
            .collect();
        let shown: Vec<Shown<'_>> = rows
            .iter()
            .map(|row| self.shown_row(channel, row))
            .collect();
        let columns = self.columns(&shown, room, false, window);
        let mut drawn = Vec::with_capacity(rows.len());
        for (i, row) in shown.into_iter().enumerate() {
            let key = format!("{key}-row-{}", row.row.id);
            let place = div().id(SharedString::from(key.clone()));
            let place = place.role(Role::ListItem);
            let place = place.aria_label(SharedString::from(row.said.clone()));
            let place = place.when(row.yours, |d| d.aria_description(YOUR_ROW));
            let look = RowLook {
                columns: &columns,
                key,
                button: None,
                cut: false,
                ringed: false,
            };
            drawn.push(place.child(self.draw_row(i, row, look, cx)));
        }
        div()
            .id(SharedString::from(format!("{key}-rows")))
            .role(Role::List)
            .flex()
            .flex_col()
            .children(drawn)
            .into_any_element()
    }

    fn shown_row<'a>(&self, channel: ChannelId, row: &'a PanelRow) -> Shown<'a> {
        let reader = self.node_reader(channel);
        let running = reader.running(row);
        // The time left, or else a moment, is the value when there's none, and else under it.
        let left = running.as_ref().map(|now| now.left.clone());
        let mut times = left.into_iter().chain(row.at.map(|at| reader.moment(at)));
        let value = row.value.clone().or_else(|| times.next());
        Shown {
            row,
            said: reader.say_row(row),
            name: reader.row_name(row).to_owned(),
            person: row.person.and_then(|id| reader.person(id)).cloned(),
            yours: reader.is_you(row),
            value,
            under: row.value_note.clone().into_iter().chain(times).collect(),
            running,
        }
    }

    fn columns(&self, rows: &[Shown<'_>], room: f32, narrow: bool, window: &Window) -> Columns {
        let size = self.theme.size;
        let text = window.text_system();
        let font = number_font();
        let wide = |words: &str, size: f32, weight| {
            let font = Font {
                weight,
                ..font.clone()
            };
            width_of(text, words, size, font)
        };
        let widest = |widths: &mut dyn Iterator<Item = Pixels>| widths.reduce(Pixels::max);
        let mut leads = rows.iter().filter_map(|r| r.row.lead.as_deref());
        let numbers = leads
            .clone()
            .all(|lead| lead.contains(|c: char| c.is_ascii_digit()));
        let lead = widest(
            &mut leads
                .by_ref()
                .map(|l| wide(l, size.body, FontWeight::NORMAL)),
        );
        let picture = match (
            rows.iter().any(|r| r.row.person.is_some()),
            rows.iter().any(|r| r.row.icon.and_then(glyph).is_some()),
        ) {
            (true, _) => Some(px(PICTURE)),
            (false, true) => Some(px(ICON)),
            (false, false) => None,
        };
        let after = widest(&mut rows.iter().filter_map(|r| {
            let shape = r.row.tone.and_then(shape).map(|_| px(SHAPE));
            let value = (r.value.as_deref()).map(|v| wide(v, size.body, FontWeight::SEMIBOLD));
            let first = match (shape, value) {
                (Some(shape), Some(value)) => Some(shape + px(AFTER_SHAPE) + value),
                (shape, value) => shape.or(value),
            };
            let under = r
                .under
                .iter()
                .map(|u| wide(u, size.caption, FontWeight::NORMAL));
            first.into_iter().chain(under).reduce(Pixels::max)
        }));
        let button = widest(&mut rows.iter().filter_map(|r| {
            let button = r.row.button.as_ref()?;
            Some(wide(&button.label, size.small, FontWeight::MEDIUM) + px(AROUND_BUTTON))
        }));
        let even_bars = (rows.iter()).any(|r| r.has_bar() && r.row.button.is_some());
        Columns {
            lead,
            numbers,
            picture,
            after: after.map(|after| after.min(px(room * MOST_AFTER))),
            button,
            even_bars,
            narrow,
        }
    }

    /// The button of a panel's row, the `i`th of its list, and what of the row has the keys.
    fn row_button(
        &self,
        on: ListOn<'_>,
        i: usize,
        shown: &Shown<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<Has>) {
        let row = shown.row;
        let ListOn {
            channel,
            panel,
            off,
            n,
        } = on;
        let list = self.panels.open.as_ref().and_then(|open| open.rows.get(n));
        let has = list.filter(|list| list.grid.lit() == Some(i));
        let button_keys = has.map(|list| list.button.clone());
        let has = has.and_then(|list| list.has_keys(window));
        let button = (row.button.as_ref()).map(|button| {
            let me = self.client.user_id();
            let button = BotButton {
                // Named for what it does too: a press on what it was isn't one on this.
                id: SharedString::from(format!("panel-row-{}-button-{}", row.id, button.custom_id)),
                at: WidgetButton {
                    channel,
                    installation: panel.installation_id,
                    widget: panel.panel_id.clone(),
                    custom_id: button.custom_id.clone(),
                    row: Some(row.id.clone()),
                },
                bot: &panel.bot,
                label: &button.label,
                row: Some(&shown.name),
                style: button.style,
                on: button.on.contains(&me),
                off,
                reach: Reach::ByItsRow(button_keys),
            };
            (self.render_row_button(button, n, cx))
                .debug_selector(|| format!("panel-row-{}-button", row.id))
                .into_any_element()
        });
        (button, has)
    }

    /// What's drawn of a row, the `i`th of its list.
    fn draw_row(
        &mut self,
        i: usize,
        shown: Shown<'_>,
        look: RowLook<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let row = shown.row;
        let RowLook {
            columns,
            key,
            button,
            cut,
            ringed,
        } = look;
        let named = |part: &str| {
            let name = format!("{key}-{part}");
            move || name
        };

        let lead = columns.lead.map(|width| {
            let slot = div().debug_selector(named("lead")).flex_none().w(width);
            let slot = slot
                .text_color(c.muted)
                .when(columns.numbers, |d| d.text_right());
            slot.children(row.lead.clone())
        });
        let picture = columns.picture.map(|width| {
            let slot = div().flex_none().w(width).flex().justify_center();
            slot.children(match (&shown.person, row.icon.and_then(glyph)) {
                (Some(person), _) => Some(self.render_avatar(person, PICTURE, cx)),
                (None, Some(shown)) => Some(icon(shown, ICON, c.muted).into_any_element()),
                (None, None) => None,
            })
        });
        let (beside, under) = match columns.narrow {
            true => (None, button),
            // A row without one ends with its value, at the page's edge.
            false => {
                let holds = button.is_some() || (columns.even_bars && shown.has_bar());
                let width = columns.button.filter(|_| holds);
                (width.map(|width| (width, button)), None)
            }
        };
        let long = shown.name.chars().count() > LONG_NAME
            || row
                .note
                .as_ref()
                .is_some_and(|n| n.chars().count() > LONG_NOTE);
        let whole: Vec<&str> = [Some(shown.name.as_str()), row.note.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let whole = whole.join(". ");
        // One that runs moves by itself, and what the bot sent is for older apps.
        let still = row.bar.map(|full| f32::from(full.min(100)) / 100.0);
        let share = shown.running.as_ref().map(|now| now.share).or(still);
        let next = shown.running.as_ref().and_then(|now| now.next);
        let about = div()
            .id(SharedString::from(format!("{key}-about")))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(named("name"))
                    .flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .min_w_0()
                            .when(cut, two_lines)
                            .child(shown.name.clone()),
                    )
                    .when(shown.yours, |d| d.child(you(&key, &t))),
            )
            .children(row.note.clone().map(|note| {
                let note = div().mt(px(2.0)).child(note);
                let note = note.when(cut, two_lines);
                note.text_size(px(t.size.small)).text_color(c.muted)
            }))
            .children(share.map(|share| {
                let fill = match row.tone {
                    Some(RowTone::Warning) => c.warning,
                    Some(RowTone::Bad) => c.danger,
                    _ => c.text,
                };
                bar(share, fill, &t)
                    .mt(px(5.0))
                    .debug_selector(named("bar"))
                    .relative()
                    .children(next.map(|next| moving::seen(next, cx)))
            }))
            .children(under.map(|button| div().mt(px(6.0)).child(button)))
            .when(cut && long, |d| d.tip(Tooltip::builder(whole, t)));
        let after = columns.after.map(|width| {
            let shape = row.tone.and_then(shape);
            let ink = row.tone.map_or(c.text, |tone| ink(tone, &c));
            div()
                .debug_selector(named("value"))
                .flex_none()
                .w(width)
                .flex()
                .flex_col()
                .items_end()
                .text_right()
                .child(
                    div()
                        .max_w_full()
                        .flex()
                        .items_center()
                        .gap(px(AFTER_SHAPE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink)
                        .children(shape.map(|glyph| icon(glyph, SHAPE, ink)))
                        .children(shown.value.map(|value| div().min_w_0().child(value))),
                )
                .children(shown.under.into_iter().map(|line| {
                    let line = div().max_w_full().child(line);
                    line.text_size(px(t.size.caption)).text_color(c.muted)
                }))
        });
        div()
            .debug_selector(named("drawn"))
            .relative()
            .flex()
            .items_center()
            .gap(px(BETWEEN))
            .py(px(7.0))
            .font(number_font())
            .when(i > 0, |d| d.border_t_1().border_color(c.line))
            .when(shown.yours, |d| d.children(yours(named("you"), &t)))
            .children(lead)
            .children(picture)
            .child(about)
            .children(after)
            .children(beside.map(|(width, button)| {
                let slot = div().flex_none().w(width).flex().justify_end();
                slot.children(button)
            }))
            .children(list_ring(ringed, &t))
            .into_any_element()
    }

    /// A row's button. With the keys on it the arrows go back to list `n`, or on.
    fn render_row_button(
        &self,
        button: BotButton<'_>,
        n: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let leaves = |step: Option<Step>| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.leave_row_button(n, step, window, cx)
            }
        };
        let (back, up, down) = (
            leaves(None),
            leaves(Some(Step::Up)),
            leaves(Some(Step::Down)),
        );
        div()
            .key_context(BUTTON_CONTEXT)
            .on_action(cx.listener(move |this, _: &grid::Left, window, cx| back(this, window, cx)))
            .on_action(cx.listener(move |this, _: &grid::Up, window, cx| up(this, window, cx)))
            .on_action(cx.listener(move |this, _: &grid::Down, window, cx| down(this, window, cx)))
            .child(self.render_bot_button(button, cx))
    }

    fn leave_row_button(
        &mut self,
        n: usize,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = self.panels.open.as_mut().and_then(|o| o.rows.get_mut(n));
        if let Some(list) = list {
            if let Some(step) = step {
                list.grid.step(step);
            }
            list.grid.enter(window, cx);
        }
        cx.notify();
    }

    /// A key on list `n`.
    fn panel_row_key(
        &mut self,
        n: usize,
        key: GridKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = self.panels.open.as_mut().and_then(|o| o.rows.get_mut(n));
        let Some(list) = list else {
            return;
        };
        let (lit, button) = (list.lit().cloned(), list.button.clone());
        match key {
            // Enter only goes there: what it presses then is in sight, and said.
            GridKey::Pick | GridKey::Go(Step::Right) => {
                if lit.is_some_and(|id| self.row_has_button(&id)) {
                    window.focus(&button, cx);
                }
            }
            GridKey::Go(step) => drop(list.grid.step(step)),
        }
        cx.notify();
    }

    /// Whether row `id` of the open panel's page has a button.
    fn row_has_button(&self, id: &str) -> bool {
        let page = (self.panels.open.as_ref())
            .and_then(|open| self.panels.held.get(&open.key))
            .and_then(|shows| shows.page());
        page.is_some_and(|page| {
            page.content.iter().any(|node| match node {
                WidgetNode::Rows { rows } => {
                    rows.iter().any(|row| row.id == id && row.button.is_some())
                }
                _ => false,
            })
        })
    }
}

/// Its words on two lines at most, with "…" where more is cut off.
pub(super) fn two_lines(words: gpui::Div) -> gpui::Div {
    words.line_clamp(2).text_ellipsis()
}

/// The keyboard's ring round a row.
fn list_ring(on: bool, t: &Theme) -> Option<gpui::Div> {
    on.then(|| grid::ring(t).left(px(-4.0)).right(px(-4.0)))
}

/// Your own row: a bar in the margin and a ground across it. A bot fills only the column
/// between the margins, and no block of its has a ground, so nothing it writes looks so.
fn yours(name: impl FnOnce() -> String, t: &Theme) -> [gpui::Div; 2] {
    let c = t.colors;
    let ground = div()
        .debug_selector(name)
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-YOURS))
        .right(px(-YOURS))
        .rounded(px(t.radius.sm))
        .bg(c.accent_pill);
    let edge = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-YOURS))
        .w(px(3.0))
        .rounded(px(1.5))
        .bg(c.accent);
    [ground, edge]
}

/// The word on it, in a filled shape.
fn you(key: &str, t: &Theme) -> impl IntoElement {
    let c = t.colors;
    div()
        .id(SharedString::from(format!("{key}-mark")))
        .role(Role::Note)
        .aria_label(YOUR_ROW)
        .flex_none()
        .self_center()
        .px(px(6.0))
        .rounded_full()
        .bg(c.accent_strong)
        .text_color(c.on_strong)
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::SEMIBOLD)
        .tip(Tooltip::builder(
            "Your row. YAPP marks it, not the bot.",
            *t,
        ))
        .child("You")
}

/// A tone's shape: never only a colour.
fn shape(tone: RowTone) -> Option<Icon> {
    Some(match tone {
        RowTone::Good => Icon::Check,
        RowTone::Busy => Icon::Retry,
        RowTone::Warning => Icon::Report,
        RowTone::Bad => Icon::Close,
        RowTone::Off => Icon::Stop,
        RowTone::Unsure => Icon::Unsure,
        RowTone::Unknown => return None,
    })
}

fn ink(tone: RowTone, c: &ThemeColors) -> gpui::Hsla {
    match tone {
        RowTone::Good => c.success,
        RowTone::Busy => c.accent_text,
        RowTone::Warning => c.warning,
        RowTone::Bad => c.danger,
        RowTone::Off | RowTone::Unsure => c.muted,
        RowTone::Unknown => c.text,
    }
}

fn glyph(icon: RowIcon) -> Option<Icon> {
    Some(match icon {
        RowIcon::Person => Icon::Profile,
        RowIcon::People => Icon::Members,
        RowIcon::Clock => Icon::Pending,
        RowIcon::Calendar => Icon::Calendar,
        RowIcon::Place => Icon::Place,
        RowIcon::Home => Icon::Home,
        RowIcon::Car => Icon::Car,
        RowIcon::Food => Icon::Food,
        RowIcon::Game => Icon::Game,
        RowIcon::Trophy => Icon::Trophy,
        RowIcon::Music => Icon::Sounds,
        RowIcon::Book => Icon::Book,
        RowIcon::Computer => Icon::Screen,
        RowIcon::Tool => Icon::Tool,
        RowIcon::Money => Icon::Money,
        RowIcon::Star => Icon::Star,
        RowIcon::Code => Icon::Code,
        RowIcon::Box => Icon::Package,
        RowIcon::Unknown => return None,
    })
}
