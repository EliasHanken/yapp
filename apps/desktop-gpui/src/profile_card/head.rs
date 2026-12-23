//! Who a card is about, under the banner: their name large, @username, their status with
//! its shape and the time where they are, and their status sentence; their picture beside
//! it all. Settings › Profile draws the same, with a field for the name.

use gpui::{
    AnyElement, Div, FontWeight, HighlightStyle, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledText, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::Status;

use super::model::LocalTime;
use crate::icons::{Icon, icon};
use crate::status;
use crate::status_sentence::Sentence;
use crate::theme::Theme;
use crate::ui::pill::bot_tag;
use crate::ui::tooltip::Tooltip;

/// A name's size, and the smaller one a long name takes.
const NAME: f32 = 20.0;
const LONG_NAME: f32 = 17.0;
/// The most characters a name in the larger size has.
const LONG_AFTER: usize = 22;
/// The status shape's size.
const SHAPE: f32 = 9.0;

/// What a card says of someone under their name.
pub struct Under {
    pub username: String,
    /// A bot's tag; whether it's one of YAPP's own.
    pub bot: Option<bool>,
    pub status: Status,
    /// The time where they are, if they share it.
    pub local_time: Option<LocalTime>,
    pub sentence: Option<Sentence>,
}

/// `name` over what's `under` it, and `picture` at the right.
pub fn head(name: AnyElement, under: Under, picture: AnyElement, t: &Theme) -> Div {
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(name)
        .child(handle(&under.username, under.bot, t))
        .child(presence(under.status, under.local_time, t))
        .children(under.sentence.map(|sentence| said(sentence, t)));
    beside(words, picture)
}

/// Someone's `picture` at the right of the `words` about them.
pub fn beside(words: Div, picture: AnyElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(14.0))
        .child(words)
        .child(picture)
}

/// How large `name` is written.
pub fn name_size(name: &str) -> f32 {
    match name.chars().count() > LONG_AFTER {
        true => LONG_NAME,
        false => NAME,
    }
}

/// Someone's name on two lines at most; the whole of a long one shows on hover.
pub fn name(name: String, t: &Theme) -> Stateful<Div> {
    let size = name_size(&name);
    div()
        .id("card-name")
        .debug_selector(|| "card-name".to_owned())
        .text_size(px(size))
        .line_height(px((size * 1.2).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .line_clamp(2)
        .text_ellipsis()
        .when(size < NAME, |d| {
            d.tooltip(Tooltip::builder(name.clone(), *t))
        })
        .child(name)
}

/// Words a screen reader reads as they're written.
pub fn label(id: &'static str, said: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).role(Role::Label).aria_label(said)
}

/// @username, with its tag for a `bot` (whether it's one of YAPP's own).
pub fn handle(username: &str, bot: Option<bool>, t: &Theme) -> Stateful<Div> {
    let handle = format!("@{username}");
    label("card-handle", handle.clone())
        .mt(px(3.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(t.size.small))
        .text_color(t.colors.muted)
        .child(div().min_w_0().truncate().child(handle))
        .children(bot.map(|official| bot_tag(official, t).debug_selector(|| "card-bot".to_owned())))
}

/// Their status as a shape and a word in its colour, and what time it is for them.
fn presence(shown: Status, local_time: Option<LocalTime>, t: &Theme) -> Div {
    let c = t.colors;
    let word = status::label(shown);
    let status = label("card-status", word)
        .flex()
        .items_center()
        .gap(px(6.0))
        .when(shown != Status::Unknown, |d| {
            d.child(status::badge(shown, SHAPE, c.panel, t))
        })
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(status::color(shown, t))
                .child(word),
        );
    let time = local_time.map(|LocalTime { clock, said }| {
        label("card-local-time", said.clone())
            .tooltip(Tooltip::builder(said, *t))
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_color(c.muted)
            .child(icon(Icon::Pending, 12.0, c.muted))
            .child(format!("{clock} there"))
    });
    div()
        .mt(px(3.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(10.0))
        .text_size(px(t.size.small))
        .child(status)
        .children(time)
}

/// Their sentence, all of it, and quieter when it ends.
fn said(sentence: Sentence, t: &Theme) -> Stateful<Div> {
    let line = sentence.line();
    let quiet = HighlightStyle {
        color: Some(t.colors.muted),
        ..HighlightStyle::default()
    };
    let end = (sentence.end.is_some()).then_some((sentence.text.len()..line.len(), quiet));
    label("card-sentence", line.clone())
        .debug_selector(|| "card-sentence".to_owned())
        .mt(px(7.0))
        .child(StyledText::new(line).with_highlights(end))
}
