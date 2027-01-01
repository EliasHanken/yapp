//! The shape of a field that has Chat and AI. It's one for both, so nothing in it jumps: what it
//! has at its foot stays where it is, the text goes from between that to above it, and the pills
//! come on top.

use std::rc::Rc;

use gpui::{
    AnimationExt as _, AnimationPhase, AnyElement, Context, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, SharedString, Stateful,
    Styled as _, canvas, div, prelude::FluentBuilder as _, px,
};

use super::layout::PILLS;
use crate::composer::{AT_REST, ComposeTarget};
use crate::motion::{self, between};
use crate::shell::Shell;
use crate::soft_height::soft_height;
use crate::text_input::MESSAGE_ROW;

/// How high the row at its foot is, and how far what's in it stays from the field's edge.
const FOOT: f32 = 44.0;
const EDGE: f32 = 7.0;
/// Over and under the one line of a chat.
const ROUND_LINE: f32 = (AT_REST - 2.0 - MESSAGE_ROW) / 2.0;
/// Where the text begins beside the +, and above it.
const BESIDE: f32 = 53.0;
const ABOVE: f32 = 17.0;
/// How high the text is at least while it asks.
const AI_TEXT: f32 = 76.0;
/// In less room than this the text of a chat is above what's at the foot too.
const NARROW: f32 = 440.0;

const HERE: ComposeTarget = ComposeTarget::Channel;

impl Shell {
    /// What's in `frame`, the open channel's field. `place` names the channel: another one's
    /// field isn't this one on its way.
    pub(crate) fn render_chat_and_ai(
        &self,
        frame: Stateful<gpui::Div>,
        place: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = self.theme.colors;
        let is_dark = c.bg.l < 0.5;
        let asks = self.asks_agent().is_some();
        let files = (!self.composer.model().attachments().is_empty())
            .then(|| self.render_pending_files(HERE, cx).into_any_element());
        let typo = self.render_typo_line(HERE, cx);
        let above = asks || files.is_some() || typo.is_some() || self.field_is_narrow();
        let reply = self.render_reply_bar(HERE, cx);
        let pills = self.render_pills(cx);
        let text = self.render_text_row(HERE, cx);
        let text = soft_height(format!("text-{place}"), text);
        // Beside the text there's room, and a press there writes.
        let writes = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            this.focus_composer_of(HERE, window, cx)
        });
        let beside = self.ai_field.beside_text.get().into();
        let foot = self.render_field_foot(asks, cx);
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
                    .pt(px(between(ROUND_LINE, 10.0, up)))
                    .pb(px(between(ROUND_LINE, 6.0, up)))
                    .pl(px(between(BESIDE, ABOVE, up)))
                    .pr(px(between(beside, ABOVE, up)))
                    .on_mouse_down(MouseButton::Left, writes)
                    .child(text);
                body.child(text)
                    .children(files)
                    .children(typo)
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
                .child(body.with_spring(above_id, turns(above), text(ai)))
                .child(foot)
        };
        // Over the field: what you write stays in sight.
        let menus = div().absolute().top_0().left(px(EDGE)).right(px(EDGE));
        let menus = menus
            .children(self.render_add_menus(cx))
            .children(self.render_open_send_menu(cx));
        let shape = SharedString::from(format!("shape-{place}"));
        frame
            .relative()
            .child(menus)
            .with_spring(shape, turns(asks), grown)
            .into_any_element()
    }

    fn field_is_narrow(&self) -> bool {
        let wide = f32::from(self.ai_field.wide.get());
        wide > 0.0 && wide < NARROW
    }

    /// What's at its foot: + and where it's sent, and at the right Chat and AI, and the button.
    fn render_field_foot(&self, asks: bool, cx: &mut Context<Self>) -> AnyElement {
        let writes = self.is_opened(HERE, cx) && !asks;
        let emoji = (writes && !self.field_is_narrow()).then(|| self.render_emoji_button(cx));
        let scheduled = (!asks).then(|| self.render_scheduled_pill(false, cx));
        let waiting = (self.timeline_of(HERE))
            .and_then(|here| self.slow_wait(here.channel()))
            .is_some();
        let beside = Rc::clone(&self.ai_field.beside_text);
        let measured = canvas(
            move |at, window, _| {
                let wide = at.size.width + px(EDGE + 8.0);
                if beside.replace(wide) != wide {
                    window.request_animation_frame();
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
            .children(emoji)
            .children(scheduled.flatten())
            .child(self.render_chat_or_ai(cx))
            .child(
                div()
                    .ml(px(6.0))
                    .when(waiting, |d| d.opacity(0.5))
                    .child(self.render_round(cx)),
            );
        let whole = Rc::clone(&self.ai_field.wide);
        let whole = canvas(move |at, _, _| whole.set(at.size.width), |_, _, _, _| {});
        let add = div().flex_none().size(px(36.0)).flex();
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
            .gap(px(6.0))
            .child(whole.absolute().top_0().left_0().size_full())
            .child(add.child(self.render_add(cx)))
            .children(asks.then(|| self.render_sent_to()))
            .child(div().flex_1())
            .child(right)
            .into_any_element()
    }
}
