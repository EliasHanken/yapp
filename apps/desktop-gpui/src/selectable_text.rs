//! Wrapped, selectable text for message bodies. The element holds no selection state:
//! the owner passes the current highlight in and receives pointer events out, because
//! list rows are rebuilt every frame. While a drag is active, every visible instance
//! reports pointer moves over its own rows, so a drag can cross messages. A mention of a
//! person can be pressed ([`SelectableText::on_mention`]): it opens their card. Text
//! can be [formatted](SelectableText::formatted) (bold, italic, code, links), and a
//! link pressed ([`SelectableText::on_link`]). While the pointer rests on a number that's
//! a link, a hint says what it is ([`SelectableText::number_hints`]).

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Element,
    ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InteractiveElement as _,
    IntoElement as _, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, SharedString, Size, StatefulInteractiveElement as _, Style,
    Styled as _, Window, div, img, point, px, relative, size,
};

use yapp_client_core::format::Segment;

use crate::custom_emoji::in_text::{self, Emoji, as_read};
use crate::mention_pills::{self, Named, Pill, PillColors};
use crate::moving_picture::moving_picture;
use crate::rich_text::{Edit, RichColors, code_ranges, edited, recolor, styled_runs};
use crate::text_layout::{
    Layout, MeasureKey, TextMetrics, code_quads, colored_runs, lay_out, rows_of_letters,
    rows_of_words, selection_quads,
};
use crate::text_model::word_range;
use crate::theme::Theme;

/// What the pointer did, in byte offsets into this element's text.
#[derive(Clone, Debug)]
pub enum SelectEvent {
    /// Single click: start a selection here.
    Start(usize),
    /// Double click (word) or triple click (everything): select this range.
    Select(Range<usize>),
    /// A drag moved over this text.
    Extend(usize),
    /// The button was released.
    Finish,
}

impl SelectEvent {
    /// The same with each of its places in the text where `to` says.
    pub(crate) fn moved(self, to: impl Fn(usize) -> usize) -> SelectEvent {
        match self {
            SelectEvent::Start(at) => SelectEvent::Start(to(at)),
            SelectEvent::Select(range) => SelectEvent::Select(to(range.start)..to(range.end)),
            SelectEvent::Extend(at) => SelectEvent::Extend(to(at)),
            SelectEvent::Finish => SelectEvent::Finish,
        }
    }
}

type Handler = Rc<dyn Fn(SelectEvent, &mut Window, &mut App)>;
/// A mention was pressed: its text (`@alice`) and the bottom left of the pill pressed.
type RightHandler = Rc<dyn Fn(Option<usize>, &mut Window, &mut App)>;

type MentionHandler = Rc<dyn Fn(SharedString, Point<Pixels>, &mut Window, &mut App)>;
/// A link was pressed: its text and its address.
type LinkHandler = Rc<dyn Fn(SharedString, SharedString, &mut Window, &mut App)>;
/// The same for the right button.
type LinkMenuHandler =
    Rc<dyn Fn(SharedString, SharedString, &MouseDownEvent, &mut Window, &mut App)>;
/// The hint of a number that's a link.
type NumberHint = Rc<dyn Fn(u32, &mut Window, &mut App) -> AnyView>;

/// A link in the text.
pub(crate) struct Link {
    pub(crate) range: Range<usize>,
    pub(crate) address: SharedString,
    /// The number it is, if that alone makes it a link ([`Style::number`]).
    ///
    /// [`Style::number`]: yapp_client_core::format::Style::number
    number: Option<u32>,
}

impl Link {
    /// What it says and where it goes, its words being `words`. For a number that's its
    /// address twice: whoever wrote it had no say in where it goes.
    pub(crate) fn said(&self, words: impl Into<SharedString>) -> (SharedString, SharedString) {
        let words = match self.number {
            Some(_) => self.address.clone(),
            None => words.into(),
        };
        (words, self.address.clone())
    }
}

/// The pill under `p`, if any: an index into the mentions and the pill's row.
fn pill_hit(rows: &[(usize, Bounds<Pixels>)], p: Point<Pixels>) -> Option<(usize, Bounds<Pixels>)> {
    rows.iter().copied().find(|(_, row)| row.contains(&p))
}

/// The links among `segments`. A link's runs
/// (`[**a**b](…)` is two) are one link, so pressing any part of it goes with all of
/// its text.
pub(crate) fn links_in(segments: &[Segment]) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    for s in segments {
        let Some(url) = &s.style.link else { continue };
        match links.last_mut() {
            Some(last)
                if last.range.end == s.range.start
                    && last.address.as_ref() == &**url
                    && last.number == s.style.number =>
            {
                last.range.end = s.range.end
            }
            _ => links.push(Link {
                range: s.range.clone(),
                address: url.to_string().into(),
                number: s.style.number,
            }),
        }
    }
    links
}

/// Where words came or went: byte ranges, in order.
pub type Edits = Vec<(Range<usize>, Edit)>;

pub struct SelectableText {
    text: SharedString,
    color: Hsla,
    highlight: Option<(Range<usize>, Hsla)>,
    /// Mentions, drawn as pills, and whether each names a person (not `@here`).
    pills: Vec<(Range<usize>, PillColors, bool)>,
    /// A selection drag is in progress somewhere in the list.
    drag_active: bool,
    /// Where pointer events go; none for text that's only read.
    on_select: Option<Handler>,
    /// Where the right button goes: with the letter it's on, if it's on one.
    on_right: Option<RightHandler>,
    /// Where a press on a person's mention goes; none and mentions are only drawn.
    on_mention: Option<MentionHandler>,
    /// How each run looks, when the text is formatted.
    styles: Option<(Vec<Segment>, RichColors)>,
    /// What came and what went, when two versions are shown as one, and in whose colours.
    edits: Option<(Edits, Theme)>,
    links: Vec<Link>,
    /// Where a press on a link goes; none and links are only drawn.
    on_link: Option<LinkHandler>,
    on_link_menu: Option<LinkMenuHandler>,
    /// What tells this text's numbers from others', and their hints.
    number_hints: Option<(SharedString, NumberHint)>,
    /// The pictures in it, what tells them from others', and whether they may move.
    emoji: Vec<Emoji>,
    emoji_id: SharedString,
    emoji_move: bool,
    /// Whatever it's in is to scroll to this part of it.
    shows: Option<Range<usize>>,
    /// Only as wide as its words, instead of all the width there is.
    hugs: bool,
    /// Told where each row of its words is, as it's placed.
    tells: Option<Box<dyn Fn(Bounds<Pixels>)>>,
}

impl SelectableText {
    pub fn new(
        text: impl Into<SharedString>,
        color: Hsla,
        on_select: impl Fn(SelectEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        SelectableText {
            text: text.into(),
            color,
            highlight: None,
            pills: Vec::new(),
            drag_active: false,
            on_select: Some(Rc::new(on_select)),
            on_right: None,
            on_mention: None,
            styles: None,
            edits: None,
            shows: None,
            links: Vec::new(),
            on_link: None,
            on_link_menu: None,
            number_hints: None,
            emoji: Vec::new(),
            emoji_id: SharedString::default(),
            emoji_move: false,
            hugs: false,
            tells: None,
        }
    }

    /// Only as wide as its words need, as in a table's cell. Otherwise it takes all the width
    /// there is.
    pub fn hugging(mut self) -> Self {
        self.hugs = true;
        self
    }

    /// `tell` hears where each row of the words is, whenever they're placed.
    pub(crate) fn telling_where(mut self, tell: impl Fn(Bounds<Pixels>) + 'static) -> Self {
        self.tells = Some(Box::new(tell));
        self
    }

    /// The same text, drawn alike (mentions included), but not for selecting.
    pub fn read_only(text: impl Into<SharedString>, color: Hsla) -> Self {
        SelectableText {
            on_select: None,
            ..SelectableText::new(text, color, |_, _, _| {})
        }
    }

    pub fn highlight(mut self, range: Option<Range<usize>>, color: Hsla) -> Self {
        self.highlight = range.map(|r| (r, color));
        self
    }

    /// Draw `pills` (mentions in this text) as pills in `t`'s colors.
    pub fn mentions(mut self, pills: Vec<Pill>, t: &Theme) -> Self {
        self.pills = pills
            .into_iter()
            .map(|p| {
                let person = p.named != Named::Everyone;
                (p.range, PillColors::of(p.named, t), person)
            })
            .collect();
        self
    }

    /// The right button on this text calls `on` with where the letter under it starts, if it's
    /// on one. Whoever is around the text hears it after that.
    pub fn on_right(mut self, on: impl Fn(Option<usize>, &mut Window, &mut App) + 'static) -> Self {
        self.on_right = Some(Rc::new(on));
        self
    }

    /// Pressing a mention of a person calls `on` with its text (`@alice`) and the
    /// bottom left of the pill, instead of starting a selection.
    pub fn on_mention(
        mut self,
        on: impl Fn(SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_mention = Some(Rc::new(on));
        self
    }

    /// Draw the text formatted: `segments` (byte ranges into it, in order, covering
    /// it) say how each run looks, in `colors`. A message's text, its markup taken out
    /// (`client_core::format::rendered`).
    pub fn formatted(mut self, segments: Vec<Segment>, colors: RichColors) -> Self {
        self.links = links_in(&segments);
        self.styles = Some((segments, colors));
        self
    }

    /// Ask whatever it's in to have `part` of it in view.
    pub fn showing(mut self, part: Option<Range<usize>>) -> Self {
        self.shows = part;
        self
    }

    /// Show what came and what went among the words: `edits` are byte ranges, in order. An empty
    /// one is an empty line.
    pub fn edited(mut self, edits: Edits, t: &Theme) -> Self {
        self.edits = (!edits.is_empty()).then_some((edits, *t));
        self
    }

    /// Pressing a link calls `on` with its text and address, instead of starting a
    /// selection ([`Link::said`]).
    pub fn on_link(
        mut self,
        on: impl Fn(SharedString, SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_link = Some(Rc::new(on));
        self
    }

    /// The right button on a link that can be pressed calls `on` with its text and address, and
    /// whoever is around the text doesn't hear it.
    pub fn on_link_menu(
        mut self,
        on: impl Fn(SharedString, SharedString, &MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_link_menu = Some(Rc::new(on));
        self
    }

    /// While the pointer rests on a number that's a link, show the `hint` for it. `id` is
    /// this text's own among those around it.
    pub fn number_hints(
        mut self,
        id: impl Into<SharedString>,
        hint: impl Fn(u32, &mut Window, &mut App) -> AnyView + 'static,
    ) -> Self {
        self.number_hints = Some((id.into(), Rc::new(hint)));
        self
    }

    /// Draw `emoji`, in order, each over the room the text has for it. They play if they `move`.
    /// `id` is this text's own among those around it.
    pub(crate) fn emoji(
        mut self,
        emoji: Vec<Emoji>,
        id: impl Into<SharedString>,
        moves: bool,
    ) -> Self {
        (self.emoji, self.emoji_id, self.emoji_move) = (emoji, id.into(), moves);
        self
    }

    /// The pictures, in the middle of their rooms.
    fn pictures(
        &self,
        layout: &Layout,
        letters: Pixels,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let rooms: Vec<_> = self.emoji.iter().map(|e| (e.room.clone(), ())).collect();
        let mut rows = rows_of_letters(layout, &rooms);
        // One that had to be broken is where it begins.
        rows.dedup_by_key(|(ix, _)| *ix);
        let side = letters * in_text::SIZE;
        rows.into_iter()
            .map(|(ix, room)| {
                let Emoji { name, image, .. } = &self.emoji[ix];
                let selector = format!("emoji: {name}");
                let picture = match self.emoji_move {
                    true => {
                        let id = SharedString::from(format!("{}-{ix}", self.emoji_id));
                        moving_picture(id, image.clone(), |i| i.size(side)).into_any_element()
                    }
                    false => img(image.clone()).size(side).into_any_element(),
                };
                let mut picture = div()
                    .debug_selector(move || selector.clone())
                    .size(side)
                    .child(picture)
                    .into_any_element();
                let at = room.center() - point(side / 2., side / 2.) + origin;
                picture.prepaint_as_root(at, size(side, side).into(), window, cx);
                picture
            })
            .collect()
    }

    /// What shows the hints: over each row of a number, nothing to see.
    fn hint_areas(
        &self,
        rows: &[(usize, Bounds<Pixels>)],
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let Some((id, hint)) = &self.number_hints else {
            return Vec::new();
        };
        let numbers = rows.iter().enumerate();
        numbers
            .filter_map(|(at, (link, row))| {
                let number = self.links[*link].number?;
                let hint = hint.clone();
                let mut area = div()
                    .id(SharedString::from(format!("{id}-{at}")))
                    .debug_selector(move || format!("number: {number}"))
                    .w(row.size.width)
                    .h(row.size.height)
                    .tooltip(move |window, cx| hint(number, window, cx))
                    .into_any_element();
                area.prepaint_as_root(row.origin, row.size.into(), window, cx);
                Some(area)
            })
            .collect()
    }

    /// The text's runs: its color or formatting, and each mention's color.
    fn runs(&self, window: &Window) -> Vec<gpui::TextRun> {
        let spans = self.pills.iter().filter_map(|(range, colors, _)| {
            let ink = match self.edit_at(range) {
                None => colors.text,
                Some((Edit::Added, t)) => t.colors.accent_text,
                // As the words around it.
                Some((Edit::Removed, _)) => return None,
            };
            Some((range.clone(), ink))
        });
        let spans: Vec<_> = spans.collect();
        let font = window.text_style().font();
        match &self.styles {
            Some((segments, colors)) => {
                let runs = styled_runs(segments, &font, colors);
                let runs = match &self.edits {
                    Some((edits, t)) => edited(runs, edits, t),
                    None => runs,
                };
                recolor(runs, &spans)
            }
            None => colored_runs(self.text.len(), font, self.color, &spans),
        }
    }

    /// Whether what's at `range` came or went. Then it has that behind it, and no pill.
    fn edit_at(&self, range: &Range<usize>) -> Option<(Edit, &Theme)> {
        let (edits, t) = self.edits.as_ref()?;
        let next = edits.partition_point(|(edit, _)| edit.end <= range.start);
        let (_, edit) = edits.get(next).filter(|(e, _)| e.start < range.end)?;
        Some((*edit, t))
    }

    /// A press of `button` on one of `targets` (rows of the ranges `rows` index) calls `on`
    /// with which one and its row, instead of starting a selection; the pointer shows a hand
    /// over them.
    fn press(
        button: MouseButton,
        targets: &[(usize, Hitbox)],
        rows: Rc<Vec<(usize, Bounds<Pixels>)>>,
        window: &mut Window,
        on: impl Fn(usize, Bounds<Pixels>, &MouseDownEvent, &mut Window, &mut App) + 'static,
    ) {
        for (_, hitbox) in targets {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
        let hovered: Vec<Hitbox> = targets.iter().map(|(_, h)| h.clone()).collect();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || e.button != button
                || (button == MouseButton::Left && e.click_count != 1)
                || !hovered.iter().any(|h| h.is_hovered(window))
            {
                return;
            }
            if let Some((ix, row)) = pill_hit(&rows, e.position) {
                cx.stop_propagation();
                on(ix, row, e, window, cx);
            }
        });
    }

    pub fn drag_active(mut self, active: bool) -> Self {
        self.drag_active = active;
        self
    }
}

pub struct Prepaint {
    layout: Layout,
    hitbox: Hitbox,
    /// Each mention's pill, row by row: which mention, and the row.
    pill_rows: Vec<(usize, Bounds<Pixels>)>,
    /// The pills of people, as pointer targets, when they can be pressed.
    people: Vec<(usize, Hitbox)>,
    /// Each link, row by row, as pointer targets, when they can be pressed.
    links: Vec<(usize, Hitbox)>,
    /// Over the numbers, for their hints.
    hint_areas: Vec<AnyElement>,
    pictures: Vec<AnyElement>,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, ()) {
        let hugs = self.hugs;
        let mut style = Style::default();
        if !hugs {
            style.size.width = relative(1.).into();
        }
        let text = self.text.clone();
        let runs = self.runs(window);
        let key = MeasureKey::new(text.clone(), usize::MAX, window);
        let metrics = key.metrics();
        let id =
            window.request_keyed_measured_layout(style, key, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let (lines, height) = lay_out(text.clone(), &runs, width, metrics, window);
                let words = || {
                    let widths = lines.iter().map(|l| l.line.size(metrics.line_height).width);
                    // A whole pixel, so that rounding doesn't break the last word off.
                    widths.fold(px(0.), Pixels::max).ceil()
                };
                Size {
                    width: match (known.width, width) {
                        (None, Some(room)) if hugs => words().min(room),
                        (None, None) if hugs => words(),
                        _ => width.unwrap_or_default(),
                    },
                    height,
                }
            });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let runs = self.runs(window);
        let metrics = TextMetrics::of(window);
        let (lines, height) = lay_out(
            self.text.clone(),
            &runs,
            Some(bounds.size.width),
            metrics,
            window,
        );
        let layout = Layout {
            lines,
            line_height: window.line_height(),
            height,
        };
        if let Some(part) = &self.shows
            && let Some((_, first)) = rows_of_words(&layout, &[(part.clone(), ())]).first()
        {
            window.request_autoscroll(Bounds::new(first.origin + bounds.origin, first.size));
        }
        if let Some(tell) = &self.tells {
            for (_, row) in rows_of_letters(&layout, &[(0..self.text.len(), ())]) {
                tell(row + bounds.origin);
            }
        }
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let named = self.pills.iter().map(|(range, ..)| (range.clone(), ()));
        let pill_rows: Vec<_> = rows_of_letters(&layout, &named.collect::<Vec<_>>())
            .into_iter()
            .map(|(ix, row)| (ix, mention_pills::pill_bounds(row + bounds.origin)))
            .collect();
        // Over the text's own target, so the pointer shows a hand on them.
        let people = match self.on_mention {
            Some(_) => (pill_rows.iter())
                .filter(|(ix, _)| self.pills[*ix].2)
                .map(|(ix, row)| (*ix, window.insert_hitbox(*row, HitboxBehavior::Normal)))
                .collect(),
            None => Vec::new(),
        };
        let links: Vec<(usize, Hitbox)> = match self.on_link {
            Some(_) => {
                let links = self.links.iter().map(|link| (link.range.clone(), ()));
                rows_of_letters(&layout, &links.collect::<Vec<_>>())
                    .into_iter()
                    .map(|(ix, row)| (ix, row + bounds.origin))
                    .map(|(ix, row)| (ix, window.insert_hitbox(row, HitboxBehavior::Normal)))
                    .collect()
            }
            None => Vec::new(),
        };
        let rows: Vec<_> = links.iter().map(|(ix, h)| (*ix, h.bounds)).collect();
        let hint_areas = self.hint_areas(&rows, window, cx);
        let pictures = self.pictures(&layout, metrics.font_size, bounds.origin, window, cx);
        Prepaint {
            layout,
            hitbox,
            pill_rows,
            people,
            links,
            hint_areas,
            pictures,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = &prepaint.layout;
        // Under all the rest: what came or went, a mention, what's selected.
        if let Some((segments, colors)) = &self.styles {
            let code = code_ranges(segments);
            for quad in code_quads(layout, code, bounds.origin, colors.code_fill) {
                window.paint_quad(quad);
            }
        }
        if let Some((edits, t)) = &self.edits {
            let c = t.colors;
            for (ix, row) in rows_of_words(layout, edits) {
                let row = Bounds::new(row.origin + bounds.origin, row.size);
                let (range, edit) = &edits[ix];
                let (fill, line, down) = match edit {
                    Edit::Added => (c.added_pill, c.success, 1.0),
                    Edit::Removed => (c.removed_pill, c.danger, 0.5),
                };
                window.paint_quad(gpui::fill(row, fill).corner_radii(px(3.0)));
                if range.is_empty() {
                    // It has no letters to be underlined or struck through.
                    let thick = px(1.0);
                    let at = point(row.left(), row.top() + (row.size.height - thick) * down);
                    let line_at = Bounds::new(at, size(row.size.width, thick));
                    window.paint_quad(gpui::fill(line_at, line));
                }
            }
        }
        for (ix, row) in &prepaint.pill_rows {
            if self.edit_at(&self.pills[*ix].0).is_some() {
                continue;
            }
            let fill = self.pills[*ix].1.fill;
            window.paint_quad(gpui::fill(*row, fill).corner_radii(px(mention_pills::RADIUS)));
        }
        if let Some((range, color)) = self.highlight.clone() {
            for quad in selection_quads(layout, range, bounds.origin, bounds.size.width, color) {
                window.paint_quad(quad);
            }
        }
        for laid in &layout.lines {
            let origin = point(bounds.left(), bounds.top() + laid.y);
            let _ = laid.line.paint(
                origin,
                layout.line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        for picture in &mut prepaint.pictures {
            picture.paint(window, cx);
        }

        if self.on_select.is_some() {
            window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        }
        let rows_of = |targets: &[(usize, Hitbox)]| -> Rc<Vec<(usize, Bounds<Pixels>)>> {
            Rc::new(targets.iter().map(|(ix, h)| (*ix, h.bounds)).collect())
        };
        let people = rows_of(&prepaint.people);
        let links = rows_of(&prepaint.links);
        if let Some(on_mention) = self.on_mention.clone() {
            let texts: Vec<SharedString> = (self.pills.iter())
                .map(|(range, _, _)| SharedString::from(self.text[range.clone()].to_owned()))
                .collect();
            Self::press(
                MouseButton::Left,
                &prepaint.people,
                people.clone(),
                window,
                move |ix, row, _, w, cx| on_mention(texts[ix].clone(), row.bottom_left(), w, cx),
            );
        }
        let said: Rc<Vec<_>> = Rc::new(
            (self.links.iter())
                .map(|link| link.said(as_read(&self.text, &self.emoji, link.range.clone())))
                .collect(),
        );
        if let Some(on_link) = self.on_link.clone() {
            let said = said.clone();
            Self::press(
                MouseButton::Left,
                &prepaint.links,
                links.clone(),
                window,
                move |ix, _, _, w, cx| {
                    let (text, url) = said[ix].clone();
                    on_link(text, url, w, cx)
                },
            );
        }
        if let Some(on_link_menu) = self.on_link_menu.clone() {
            Self::press(
                MouseButton::Right,
                &prepaint.links,
                links.clone(),
                window,
                move |ix, _, press, w, cx| {
                    let (text, url) = said[ix].clone();
                    on_link_menu(text, url, press, w, cx)
                },
            );
        }
        for area in &mut prepaint.hint_areas {
            area.paint(window, cx);
        }
        let Some(on_select) = self.on_select.clone() else {
            return;
        };
        // Pointer offsets are answered from this frame's layout.
        let lines = std::mem::take(&mut prepaint.layout.lines);
        let layout = Rc::new(Layout {
            lines,
            line_height: prepaint.layout.line_height,
            height: prepaint.layout.height,
        });
        if let Some(on_right) = self.on_right.clone() {
            let (layout, hitbox) = (layout.clone(), prepaint.hitbox.clone());
            let text = self.text.clone();
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                let is_here = e.button == MouseButton::Right && hitbox.is_hovered(window);
                if phase != DispatchPhase::Bubble || !is_here {
                    return;
                }
                let from = layout.character_at(e.position - bounds.origin);
                let long = text[from..].chars().next().map_or(0, char::len_utf8);
                let (width, none) = (bounds.size.width, gpui::transparent_black());
                let rows = selection_quads(&layout, from..from + long, bounds.origin, width, none);
                let is_on_it = rows.iter().any(|row| row.bounds.contains(&e.position));
                on_right(is_on_it.then_some(from), window, cx);
            });
        }
        let len = self.text.len();
        // The place in the text at a point, as `within` finds it in the layout.
        let place_at = {
            let layout = layout.clone();
            move |p: Point<Pixels>, within: fn(&Layout, Point<Pixels>) -> usize| -> usize {
                let local = point(p.x - bounds.left(), p.y - bounds.top());
                if local.y < px(0.) {
                    0
                } else if local.y >= layout.height {
                    len
                } else {
                    within(&layout, local)
                }
            }
        };
        let at = place_at.clone();
        let offset_at = move |p: Point<Pixels>| at(p, Layout::index_for);

        let hitbox = prepaint.hitbox.clone();
        let text = self.text.clone();
        let rooms: Vec<_> = self.emoji.iter().map(|e| e.room.clone()).collect();
        let at = offset_at.clone();
        let on_down = on_select.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || e.button != MouseButton::Left
                || !hitbox.is_hovered(window)
                || pill_hit(&people, e.position).is_some()
                || pill_hit(&links, e.position).is_some()
            {
                return;
            }
            let offset = at(e.position);
            let event = match e.click_count {
                1 => SelectEvent::Start(offset),
                2 => {
                    let character = place_at(e.position, Layout::character_at);
                    let mut rooms = rooms.iter();
                    let room = rooms.find(|room| room.contains(&character)).cloned();
                    SelectEvent::Select(room.unwrap_or_else(|| word_range(&text, character)))
                }
                _ => SelectEvent::Select(0..text.len()),
            };
            on_down(event, window, cx);
        });
        if self.drag_active {
            let on_move = on_select.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                // Only the text whose rows are under the pointer answers, whatever the x.
                let over_rows = (bounds.top()..bounds.bottom()).contains(&e.position.y);
                if phase == DispatchPhase::Bubble
                    && e.pressed_button == Some(MouseButton::Left)
                    && over_rows
                {
                    on_move(SelectEvent::Extend(offset_at(e.position)), window, cx);
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    on_select(SelectEvent::Finish, window, cx);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Bounds, Context, Hsla, IntoElement, ParentElement as _, Render, ScaledPixels, Styled as _,
        TestAppContext, VisualTestContext, Window, div, hsla, point, px, size,
    };

    use super::{SelectableText, links_in, pill_hit};
    use crate::mention_pills::{Named, PillColors, pills};
    use crate::rich_text::RichColors;
    use crate::theme::Theme;

    struct Message(&'static str);

    impl Render for Message {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let ink = hsla(0., 0., 0., 1.);
            let shown = yapp_client_core::format::rendered(self.0);
            let colors = RichColors::of(&t, ink);
            let named = pills(&shown.text, "mira");
            div().size_full().child(
                SelectableText::read_only(shown.text, ink)
                    .formatted(shown.segments, colors)
                    .mentions(named, &t),
            )
        }
    }

    /// The boxes in `color` that are drawn.
    fn boxes(cx: &mut VisualTestContext, color: Hsla) -> Vec<Bounds<ScaledPixels>> {
        cx.run_until_parked();
        let quads = cx.update(|window, _| window.painted_quads());
        let quads = quads.iter();
        let boxes = quads.filter(|quad| quad.background.as_solid() == Some(color));
        let mut boxes: Vec<_> = boxes.map(|quad| quad.bounds).collect();
        // One with round corners is drawn in several pieces.
        boxes.dedup();
        boxes
    }

    /// Code has a box on each row it's on, whatever is beside it, and no other words have one.
    #[gpui::test]
    fn code_has_a_box_on_each_of_its_rows(cx: &mut TestAppContext) {
        let message = "Ask @mira: `cargo run --bin apples` or `this`, [there](https://a.example)";
        let (view, cx) = cx.add_window_view(|_, _| Message(message));
        let t = Theme::load(false);
        let (code, pill) = (t.colors.code, PillColors::of(Named::You, &t).fill);
        let wide = |boxes: &[Bounds<ScaledPixels>]| -> f32 {
            boxes.iter().map(|b| b.size.width.as_f32()).sum()
        };
        cx.simulate_resize(size(px(900.), px(600.)));
        let on_one_row = boxes(cx, code);
        assert_eq!(on_one_row.len(), 2, "{on_one_row:?}");
        assert!(on_one_row[0].right() < on_one_row[1].left());
        let named = boxes(cx, pill);
        assert_eq!(named.len(), 1);
        assert!(named[0].right() < on_one_row[0].left(), "beside it");
        let mut most = 0;
        for width in (90..620).step_by(5) {
            cx.simulate_resize(size(px(width as f32), px(600.)));
            let rows = boxes(cx, code);
            // None is wider for being on more rows, but for how far each reaches past its letters
            // and a pixel each, for a box begins and ends at one.
            let more = (rows.len() as f32 - 2.) * 2. * 2. * cx.update(|w, _| w.scale_factor());
            let off = wide(&rows) - wide(&on_one_row) - more;
            assert!(off.abs() <= rows.len() as f32, "{width}: {off} {rows:?}");
            most = most.max(rows.len());
        }
        assert!(most > 3, "on several rows: {most}");
        view.update(cx, |message, cx| {
            message.0 = "Ask @mira: cargo run\n```\napples\n```";
            cx.notify();
        });
        assert_eq!(boxes(cx, code), [], "a block has its own box");
    }

    /// At any width a mention has one box, over its letters: none is left at the end of the row
    /// above.
    #[gpui::test]
    fn a_mention_that_wraps_leaves_no_box_on_the_row_above(cx: &mut TestAppContext) {
        let message = "Thermos is washed, list is done. @mira how many apples are there";
        let (_, cx) = cx.add_window_view(|_, _| Message(message));
        let color = PillColors::of(Named::You, &Theme::load(false)).fill;
        let mut tops = std::collections::HashSet::new();
        for width in (70..520).step_by(3) {
            cx.simulate_resize(size(px(width as f32), px(600.)));
            let boxes = boxes(cx, color);
            assert_eq!(boxes.len(), 1, "{width}: {boxes:?}");
            assert!(boxes[0].size.width.as_f32() > 10., "{width}: {boxes:?}");
            tops.insert(boxes[0].top().as_f32() as i32);
        }
        assert!(tops.len() > 2, "on several rows: {tops:?}");
    }

    #[test]
    fn a_link_in_several_styles_is_one_link() {
        let shown = yapp_client_core::format::rendered("see [**the** docs](https://a.example) ok");
        let links = links_in(&shown.segments);
        assert_eq!(links.len(), 1);
        assert_eq!(&shown.text[links[0].range.clone()], "the docs");
        assert_eq!(links[0].address.as_ref(), "https://a.example");
    }

    #[test]
    fn a_press_finds_the_pill_row_under_it() {
        let first = Bounds::new(point(px(10.), px(0.)), size(px(40.), px(16.)));
        // The second mention wraps: two rows.
        let wrapped_a = Bounds::new(point(px(200.), px(0.)), size(px(60.), px(16.)));
        let wrapped_b = Bounds::new(point(px(0.), px(20.)), size(px(30.), px(16.)));
        let rows = [(0, first), (1, wrapped_a), (1, wrapped_b)];
        assert_eq!(pill_hit(&rows, point(px(12.), px(8.))), Some((0, first)));
        assert_eq!(
            pill_hit(&rows, point(px(5.), px(25.))),
            Some((1, wrapped_b)),
            "the wrapped part of a mention is the same mention"
        );
        assert_eq!(
            pill_hit(&rows, point(px(100.), px(8.))),
            None,
            "between pills"
        );
    }
}
