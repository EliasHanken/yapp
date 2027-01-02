//! The shape of a message field: a channel's, a thread's, and one that has Chat and AI. It's one
//! for all of them, so nothing in it jumps: what it has at its foot stays where it is, and the
//! text goes from between that to above it. As it asks an agent, the pills come on top.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, Context, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, canvas, div,
    prelude::FluentBuilder as _, px,
};

use super::{AT_REST, ComposeTarget};
use crate::ai_field::{PILLS, ROUND};
use crate::command_chip::key_hint;
use crate::emoji_picker::EmojiTarget;
use crate::icons::Icon;
use crate::keys;
use crate::motion::{self, between};
use crate::shell::Shell;
use crate::soft_height::soft_height;
use crate::text_input::MESSAGE_ROW;
use crate::ui::icon_button::IconButton;

/// How high the row at its foot is, and how far what's in it stays from the field's edge.
const FOOT: f32 = EDGE + ROUND + 1.0;
const EDGE: f32 = 7.0;
/// How wide the microphone is.
const MICROPHONE: f32 = 28.0;
/// Over and under the one line of a chat.
const ROUND_LINE: f32 = (AT_REST - 2.0 - MESSAGE_ROW) / 2.0;
/// Where the text begins beside the +, and above it.
const BESIDE: f32 = 45.0;
const ABOVE: f32 = 15.0;
/// Over the text and under it, where it's above what's at the foot.
const OVER: f32 = 12.0;
const UNDER: f32 = 10.0;
/// How high the text is at least while it asks.
const AI_TEXT: f32 = OVER + 48.0 + UNDER;
/// In less room than this the text of a chat is above what's at the foot too.
const NARROW: f32 = 440.0;
/// The same where there's no Chat and AI beside it, as in a thread.
const NARROW_ALONE: f32 = 300.0;
/// In less than this the microphone beside Chat and AI is in the + menu alone.
const NARROWEST: f32 = 260.0;

/// And GIFs and stickers have buttons of their own from here on.
const WIDE: f32 = 560.0;

/// What's known of a field from when it was last drawn.
pub(crate) struct Drawn {
    wide: Rc<Cell<Pixels>>,
    /// How wide what's at the right of its one line is.
    beside_text: Rc<Cell<Pixels>>,
}

impl Default for Drawn {
    fn default() -> Self {
        Drawn {
            wide: Default::default(),
            beside_text: Rc::new(Cell::new(px(190.0))),
        }
    }
}

impl Drawn {
    fn is_crowded(&self, offers_ai: bool) -> bool {
        self.is_narrower(if offers_ai { NARROW } else { NARROW_ALONE })
    }

    /// Once it was drawn: less than `than` wide.
    pub(crate) fn is_narrower(&self, than: f32) -> bool {
        let wide = f32::from(self.wide.get());
        wide > 0.0 && wide < than
    }
}

impl Shell {
    /// What's in `frame`, the field of `target`. `place` names what it writes in: another one's
    /// field isn't this one on its way.
    pub(super) fn render_field(
        &self,
        target: ComposeTarget,
        frame: Stateful<gpui::Div>,
        place: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(composer) = self.composer(target) else {
            return div().into_any_element();
        };
        let in_channel = target == ComposeTarget::Channel;
        let opened = self.is_opened(target, cx);
        let c = self.theme.colors;
        let is_dark = c.bg.l < 0.5;
        let asks = in_channel && self.asks_agent().is_some();
        let of = self.timeline_of(target);
        let mut files = composer.model().attachments().iter();
        let files = files
            .any(|file| !self.pictures_sent.has(of, &file.path))
            .then(|| self.render_pending_files(target, cx).into_any_element());
        let typo = self.render_typo_line(target, cx);
        let voice = self.render_voice_message_draft(target, cx);
        let answers = in_channel.then(|| self.render_who_answers(cx)).flatten();
        let more = files.is_some() || typo.is_some() || voice.is_some() || answers.is_some();
        let offers_ai = in_channel && self.offers_ai();
        let crowded = composer.drawn.is_crowded(offers_ai) && (opened || offers_ai);
        let above = asks || more || crowded;
        let reply = self.render_reply_bar(target, cx);
        let pills = in_channel.then(|| self.render_pills(cx)).flatten();
        let text = self.render_text_row(target, cx);
        // At rest it's one line, however long what it says is.
        let text = div()
            .when(!opened, |d| d.max_h(px(MESSAGE_ROW)).overflow_hidden())
            .child(text);
        let text = soft_height(format!("text-{place}"), text.into_any_element());
        // Beside the text there's room, and a press there writes.
        let writes = cx.listener(move |this, _: &MouseDownEvent, window, cx| {
            this.focus_composer_of(target, window, cx)
        });
        let beside = f32::from(composer.drawn.beside_text.get());
        let foot = self.render_field_foot(target, asks, cx);
        let turns = |to| match to {
            true => motion::FIELD.to(true),
            false => motion::FIELD_BACK.to(false),
        };
        let text = move |ai: f32| {
            move |body: gpui::Div, up: AnimationPhase| {
                let up = up.0;
                let high = between(MESSAGE_ROW + 2.0 * ROUND_LINE, AI_TEXT, ai);
                let text = div()
                    .min_h(px(high.max(0.0)))
                    .pt(px(between(ROUND_LINE, OVER, up)))
                    .pb(px(between(ROUND_LINE, UNDER, up)))
                    .pl(px(between(BESIDE, ABOVE, up)))
                    .pr(px(between(beside, ABOVE, up)))
                    .on_mouse_down(MouseButton::Left, writes)
                    .child(text);
                body.child(text)
                    .children(files)
                    .children(typo)
                    .children(answers)
                    .child(div().flex_none().h(px((FOOT * up).max(0.0))))
            }
        };
        let above_id = SharedString::from(format!("above-{place}"));
        let grown = move |frame: Stateful<gpui::Div>, ai: AnimationPhase| {
            let ai = ai.0;
            // In light it's white for AI, as the light round it is clearest on that.
            let ground = match is_dark {
                true => c.raised,
                false => motion::mix(c.raised, c.bg, ai),
            };
            // For the keys and a screen reader they're there from the first frame.
            let pills = pills.filter(|_| asks || ai > 0.01).map(|pills| {
                // They're gone before the field is low again.
                let seen = if asks { 1.0 } else { ai * 1.5 - 0.5 };
                div()
                    .flex_none()
                    .h(px((PILLS * ai).max(0.0)))
                    // They come from beyond the field's side, and are seen only in it.
                    .when(ai < 0.999, |pills| pills.overflow_hidden())
                    .opacity(seen.clamp(0.0, 1.0))
                    .child(pills)
            });
            let body = div().w_full().flex().flex_col();
            frame
                .bg(ground)
                .children(pills)
                .children(reply)
                .children(voice)
                .child(body.with_spring(above_id, turns(above), text(ai)))
                .child(foot)
        };
        // Over the field: what you write stays in sight.
        let menus = div().absolute().top_0().left(px(EDGE)).right(px(EDGE));
        let menus = menus
            .children(self.render_add_menus(target, cx))
            .children(in_channel.then(|| self.render_open_send_menu(cx)).flatten());
        let shape = SharedString::from(format!("shape-{place}"));
        frame
            .relative()
            .child(menus)
            .with_spring(shape, turns(asks), grown)
            .into_any_element()
    }

    /// What's at its foot: + and where it's sent, and at the right Chat and AI, and the button.
    fn render_field_foot(
        &self,
        target: ComposeTarget,
        asks: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(composer) = self.composer(target) else {
            return div().into_any_element();
        };
        let in_channel = target == ComposeTarget::Channel;
        let offers_ai = in_channel && self.offers_ai();
        let writes = self.is_opened(target, cx) && !asks && composer.command().is_none();
        let tools = writes.then(|| self.render_quick_tools(target, cx));
        // With least room it's in the + menu alone.
        let has_room = !composer.drawn.is_narrower(NARROW_ALONE);
        let scheduled =
            (in_channel && !asks && has_room).then(|| self.render_scheduled_pill(false, cx));
        let waiting = (self.timeline_of(target))
            .and_then(|here| self.slow_wait(here.channel()))
            .is_some();
        let beside = Rc::clone(&composer.drawn.beside_text);
        let measured = canvas(
            move |at, window, _| {
                let wide = at.size.width + px(EDGE + 8.0);
                if beside.replace(wide) != wide {
                    crate::wake::again(window);
                }
            },
            |_, _, _, _| {},
        );
        let right = div()
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(measured.absolute().top_0().left_0().size_full())
            .children(tools.flatten())
            .children(scheduled.flatten())
            .children(offers_ai.then(|| self.render_chat_or_ai(cx)))
            .child(
                div()
                    .ml(px(2.0))
                    .when(waiting, |d| d.opacity(0.5))
                    .child(self.render_round(target, cx)),
            );
        let whole = Rc::clone(&composer.drawn.wide);
        let whole = canvas(
            move |at, window, _| {
                if whole.replace(at.size.width) != at.size.width {
                    crate::wake::again(window);
                }
            },
            |_, _, _, _| {},
        );
        let add = div().flex_none().size(px(ROUND)).flex();
        let add = add.items_center().justify_center();
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(FOOT - 1.0))
            .px(px(EDGE))
            .pb(px(EDGE))
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(whole.absolute().top_0().left_0().size_full())
            .child(add.child(self.render_add(target, cx)))
            .children(asks.then(|| self.render_sent_to()))
            .child(div().flex_1())
            .child(right)
            .into_any_element()
    }

    /// The tools used all the time, which are in the + menu too: GIFs and stickers in Play, the
    /// microphone, which can be held, while nothing is written, and emoji. And in a code block,
    /// where Enter is a new line, the key that sends.
    fn render_quick_tools(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = self.composer(target)?;
        let t = self.theme;
        let mut tools = Vec::new();
        let is_wide = !composer.drawn.is_narrower(WIDE);
        if is_wide && composer.input.read(cx).in_code_block() {
            tools.push(key_hint(keys::SEND_NOW.shown(), "send", &t).into_any_element());
        }
        if is_wide && self.fun_within_reach(target) {
            let gif = IconButton::new("composer-gif", Icon::Gif, "GIF");
            let gif = gif.shortcut(keys::GIFS.shown()).build(&t);
            let gif = gif.on_click(cx.listener(move |this, _, window, cx| {
                this.writing_in = target;
                this.open_gif_picker_for(EmojiTarget::Composer(target), window, cx)
            }));
            let sticker = IconButton::new("composer-sticker", Icon::Sticker, "Sticker").build(&t);
            let sticker = sticker.on_click(cx.listener(move |this, _, window, cx| {
                this.writing_in = target;
                this.open_sticker_picker(window, cx)
            }));
            tools.extend([gif.into_any_element(), sticker.into_any_element()]);
        }
        // It's at the left of emoji, so that stays where it is as this one goes.
        let speaks = composer.is_blank(cx);
        let offers_ai = target == ComposeTarget::Channel && self.offers_ai();
        let has_room = !(offers_ai && composer.drawn.is_narrower(NARROWEST));
        let microphone = self.render_record_button(target, cx);
        if let Some(microphone) = microphone.filter(|_| has_room) {
            let how = if speaks {
                motion::SMALL
            } else {
                motion::LEAVING
            };
            let microphone = div().flex_none().h_full().with_spring(
                "speaks",
                how.to(speaks),
                move |room, at| {
                    let here = at.0.clamp(0.0, 1.0);
                    let room = room.w(px(MICROPHONE * here)).opacity(here);
                    let room = room.when(!speaks, |room| room.overflow_hidden());
                    room.children((speaks || here > 0.01).then_some(microphone))
                },
            );
            tools.push(microphone.into_any_element());
        }
        if !composer.drawn.is_crowded(offers_ai) {
            tools.push(self.render_emoji_button(target, cx));
        }
        if tools.is_empty() {
            return None;
        }
        let tools = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(tools);
        // They come as the field is pressed, so the second press of a double click there isn't
        // for the one that came under the pointer: a microphone would open by accident. And the
        // text under them doesn't take the keys from what a press on one opens.
        let tools = tools
            .capture_any_mouse_down(|press, _, cx| {
                if press.click_count > 1 {
                    cx.stop_propagation();
                }
            })
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
        Some(tools.into_any_element())
    }
}
