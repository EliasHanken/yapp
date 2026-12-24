//! How a voice message looks in a message, and the line on top while one plays that
//! isn't on screen.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, ParentElement as _, Pixels, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::VoiceSpeed;
use yapp_client_core::cache::MessageView;
use yapp_protocol::http::AttachmentDto;
use yapp_protocol::voice_messages::{VoiceDto, Waveform};

use super::bar::{BAR_HEIGHT, CALL_CANT_HEAR, bar, clock, in_words, place_or_total, time, total};
use super::listening::{Heard, STEP, Standing, asked_place, bars_played, keyed_place};
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::slides::slides;

/// The drawing's width, where there's room for it.
const WIDTH: f32 = 254.0;

fn speed_text(speed: VoiceSpeed) -> &'static str {
    match speed {
        VoiceSpeed::Normal => "1×",
        VoiceSpeed::Faster => "1.5×",
        VoiceSpeed::Double => "2×",
    }
}

/// What a screen reader calls a voice message in a message.
fn label(heard: &Heard, standing: Standing, is_new: bool) -> String {
    let more = match (standing, is_new) {
        (Standing::Damaged, _) => ", can't be played",
        (Standing::Fetching { .. }, _) => ", loading",
        (_, true) => ", not played",
        _ => "",
    };
    format!(
        "Voice message from {}, {}{more}",
        heard.who,
        in_words(heard.length())
    )
}

impl Shell {
    /// `file`, a voice message, in `row` as `pane` shows it.
    pub(crate) fn render_voice_message(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
        voice: VoiceDto,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let heard = self.heard_in(row, self.timeline_of(pane)?.channel(), file, voice);
        let listener = &self.voice_messages.listener;
        let (standing, is_new) = (listener.standing(file.id), listener.is_new(&heard));
        let whole = div()
            .id(SharedString::from(format!("voice-{}", file.id)))
            .role(Role::Group)
            .aria_label(label(&heard, standing, is_new));
        if standing == Standing::Damaged {
            return Some(
                whole
                    .child(self.render_damaged(file, cx))
                    .into_any_element(),
            );
        }
        let position = listener.position(file.id);
        let player = div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(self.render_play_button("voice-play", &heard, cx))
            .child(self.render_waveform(&heard, pane, position.unwrap_or_default(), cx))
            .child(time(place_or_total(position, heard.length()), &t))
            .child(self.render_speed_button("voice-speed", cx))
            .when(is_new, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(c.accent)
                        .debug_selector(|| "voice-new".into()),
                )
            });
        let note = match standing {
            Standing::Fetching { slow: true } => Some("Loading…"),
            Standing::Playing => self.client.voice_here().map(|_| CALL_CANT_HEAR),
            _ => None,
        };
        Some(
            whole
                .child(player)
                .children(note.map(|note| {
                    div()
                        .id("voice-note")
                        .role(Role::Status)
                        .aria_label(note)
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(note)
                }))
                .into_any_element(),
        )
    }

    /// Instead of the player: it's no use trying again, but another app may read it.
    fn render_damaged(&self, file: &AttachmentDto, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let save = file.clone();
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_color(t.colors.muted)
            .child(icon(Icon::Failed, 16.0, t.colors.warning))
            .child("This voice message is damaged and can't be played.")
            .child(
                IconButton::new("voice-save", Icon::Download, "Save…")
                    .build(&t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save_file(save.clone(), cx))),
            )
    }

    fn render_play_button(
        &self,
        id: &'static str,
        heard: &Rc<Heard>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (glyph, label) = match self.voice_messages.listener.standing(heard.file.id) {
            Standing::Playing => (Icon::Stop, "Stop playing"),
            Standing::Fetching { .. } => (Icon::Stop, "Stop loading"),
            Standing::Stopped | Standing::Damaged => (Icon::Play, "Play"),
        };
        let heard = heard.clone();
        IconButton::new(id, glyph, label)
            .build(&self.theme)
            .on_click(cx.listener(move |this, _, window, cx| {
                // The row under it would take the keys back for the list.
                cx.stop_propagation();
                this.press_play(&heard, window, cx)
            }))
    }

    fn render_speed_button(
        &self,
        id: impl Into<ElementId>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let speed = speed_text(self.voice_messages.listener.speed);
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(format!("Speed: {speed}"))
            .map(reachable)
            .flex_none()
            .min_w(px(34.0))
            .px(px(4.0))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .justify_center()
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.muted)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover).text_color(c.text))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.change_voice_speed(cx)
            }))
            .child(speed)
    }

    /// The drawing, which is a slider: click it to play from there, or move by keyboard.
    fn render_waveform(
        &self,
        heard: &Rc<Heard>,
        pane: ComposeTarget,
        at: Duration,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let length = heard.length();
        let played = bars_played(at, length);
        let levels = heard.voice.waveform.levels().iter().enumerate();
        let bars = levels.map(|(i, level)| {
            let height = f32::from(*level) / f32::from(Waveform::LOUDEST);
            bar(height, if i < played { c.accent } else { c.soft })
        });
        let drawn_at: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let listener = &self.voice_messages.listener;
        let plays = listener.is_at(heard.file.id);
        let seen = plays.then(|| listener.drawn.in_pane(pane).clone());
        let (clicked_at, clicked, keyed) = (drawn_at.clone(), heard.clone(), heard.clone());
        let slid = heard.clone();
        let go = move |this: &mut Self, to, window: &mut Window, cx: &mut Context<Self>| {
            // From where it is by now.
            let listener = &this.voice_messages.listener;
            let at = listener.position(slid.file.id).unwrap_or_default();
            this.go_to_place(&slid, asked_place(at, slid.length(), to), false, window, cx);
        };
        slides(div().id("voice-place"), go, cx)
            .role(Role::Slider)
            .aria_label("Place in the voice message")
            .aria_value(SharedString::from(format!(
                "{} of {}",
                clock(at),
                total(length)
            )))
            .aria_numeric_value(at.as_secs() as f64)
            .aria_numeric_value_step(STEP.as_secs_f64())
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(length.as_secs().max(1) as f64)
            .debug_selector(|| "voice-place".into())
            .map(reachable)
            .relative()
            .flex_1()
            .min_w_0()
            .max_w(px(WIDTH))
            .h(px(BAR_HEIGHT))
            .flex()
            .items_center()
            .justify_between()
            .overflow_hidden()
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .focus_visible(|s| s.bg(c.hover))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                // From where it is by now.
                let listener = &this.voice_messages.listener;
                let at = listener.position(keyed.file.id).unwrap_or_default();
                if ev.keystroke.modifiers.modified() {
                    return;
                }
                if let Some(to) = keyed_place(at, keyed.length(), &ev.keystroke.key) {
                    cx.stop_propagation();
                    this.go_to_place(&keyed, to, false, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                cx.stop_propagation();
                // Enter or Space on it: as on Play.
                if click.is_keyboard() {
                    return this.press_play(&clicked, window, cx);
                }
                let drawn_at = clicked_at.get();
                let along = f32::from(click.position().x - drawn_at.left())
                    / f32::from(drawn_at.size.width).max(1.0);
                let to = clicked.length().mul_f32(along.clamp(0.0, 1.0));
                this.go_to_place(&clicked, to, true, window, cx);
            }))
            .children(bars)
            .child(
                canvas(
                    move |bounds, window, _| {
                        drawn_at.set(bounds);
                        if let Some(seen) = seen
                            && bounds.intersects(&window.content_mask().bounds)
                        {
                            seen.set(true);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }

    /// The line on top while a voice message plays that isn't on screen: what it is, a
    /// way to it, and Stop.
    pub(crate) fn render_listening_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let listener = &self.voice_messages.listener;
        let heard = listener.heard().filter(|_| listener.out_of_view)?;
        let t = self.theme;
        let c = t.colors;
        let at = listener.position(heard.file.id).unwrap_or_default();
        let who = format!("Voice message from {}", heard.who);
        let status = match self.client.voice_here() {
            Some(_) => format!("Playing. {CALL_CANT_HEAR}"),
            None => "Playing".into(),
        };
        Some(
            div()
                .id("voice-listening")
                .role(Role::Group)
                .aria_label(format!("{who}, playing"))
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(4))
                .py(px(4.0))
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .child(self.render_play_button("voice-listening-stop", heard, cx))
                .child(
                    div()
                        .id("voice-listening-go")
                        .role(Role::Button)
                        .aria_label(format!("{who}: show it"))
                        .map(reachable)
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .focus_visible(|s| s.underline())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.go_to_what_is_heard(window, cx)),
                        )
                        .child(who),
                )
                .child(div().flex_none().text_color(c.muted).child(format!(
                    "{} / {}",
                    clock(at),
                    total(heard.length())
                )))
                .child(self.render_speed_button("voice-listening-speed", cx))
                .child(
                    div()
                        .id("voice-listening-status")
                        .role(Role::Status)
                        .aria_label(status)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(c.muted)
                        .children(self.client.voice_here().map(|_| CALL_CANT_HEAR)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::slides::Slide;

    #[test]
    fn the_keys_move_five_seconds_and_stay_inside() {
        let s = Duration::from_secs;
        let go = |at, key| keyed_place(s(at), s(12), key);
        let asked = |at, to| asked_place(s(at), s(12), to);
        assert_eq!(
            asked(2, Slide::More),
            s(7),
            "a screen reader's step is the arrows'"
        );
        assert_eq!(asked(2, Slide::Less), s(0));
        assert_eq!(asked(2, Slide::To(9.0)), s(9));
        assert_eq!(asked(2, Slide::To(-1.0)), s(0));
        assert_eq!(asked(2, Slide::To(1e300)), s(12));
        assert_eq!(go(3, "right"), Some(s(8)));
        assert_eq!(go(10, "right"), Some(s(12)));
        assert_eq!(go(8, "left"), Some(s(3)));
        assert_eq!(go(3, "left"), Some(s(0)));
        assert_eq!((go(3, "home"), go(3, "end")), (Some(s(0)), Some(s(12))));
        assert_eq!(go(3, "a"), None);
    }

    #[test]
    fn the_bars_fill_as_it_plays() {
        let s = Duration::from_secs;
        assert_eq!(bars_played(s(0), s(10)), 0);
        assert_eq!(bars_played(s(5), s(10)), Waveform::PARTS / 2);
        assert_eq!(bars_played(s(12), s(10)), Waveform::PARTS);
        assert_eq!(bars_played(s(0), s(0)), 0);
    }
}
