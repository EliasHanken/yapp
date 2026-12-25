//! How a video looks in its message: its picture, and under it what plays, moves, mutes and
//! saves it. The same whether it plays or not, so nothing around it moves.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::ActionData;
use gpui::{
    AccessibleAction, AnyElement, App, Bounds, ClickEvent, Context, Div, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, ParentElement as _, Pixels, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px, relative,
};
use yapp_client_core::cache::MessageView;
use yapp_protocol::http::AttachmentDto;

use super::playing::CantShow;
use super::{Seen, Standing};
use crate::attachments::{IMAGE_MAX_H, IMAGE_MAX_W, fit_within};
use crate::composer::ComposeTarget;
use crate::file_menu::{Named, Thing};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::message_row::RowMenu;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::voice_message::{clock, in_words, keyed_place, total};

/// Narrower, there'd be no room for what's under the picture.
const MIN_WIDTH: f32 = 240.0;
/// Of the line that says how far it is: shorter, it couldn't be hit.
const MIN_LINE: f32 = 64.0;
const CALL_CANT_HEAR: &str = "The call can't hear you while its sound plays.";
const DAMAGED: &str = "This video is damaged and can't be played.";
const NOT_HERE: &str = "This computer can't play it. Save it to open it in another app.";

/// What the button that plays it shows, and its name.
fn watch_button(standing: Standing) -> Named {
    match standing {
        Standing::Playing => (Icon::Pause, "Pause"),
        Standing::Fetching { .. } => (Icon::Stop, "Stop loading"),
        Standing::Stopped | Standing::Paused => (Icon::Play, "Play"),
    }
}

/// The same for the button of its sound.
fn sound_button(muted: bool) -> Named {
    match muted {
        true => (Icon::Silent, "Sound on"),
        false => (Icon::Voice, "Sound off"),
    }
}

/// What a screen reader calls a video in a message.
fn label(seen: &Seen, standing: Standing) -> String {
    let more = match standing {
        Standing::Fetching { .. } => ", loading",
        Standing::Playing => ", playing",
        Standing::Paused => ", paused",
        Standing::Stopped => "",
    };
    format!("Video from {}, {}{more}", seen.who, in_words(seen.length()))
}

impl Shell {
    /// `file` in `row` for a menu, if it's a video that plays here: its buttons as they are
    /// now.
    pub(crate) fn video_thing(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
    ) -> Option<Thing> {
        let seen = self.video_in(row, pane, file)?;
        let refused = self.video_player.refused.get(&file.id);
        Some(match refused == Some(&CantShow::Damaged) {
            true => Thing::File,
            false => Thing::Video {
                watch: watch_button(self.video_player.standing(&seen)),
                sound: sound_button(self.video_player.muted),
            },
        })
    }

    /// `file` in `row` as `pane` shows it, if it's a video that plays here.
    pub(crate) fn render_video_message(
        &self,
        row: &MessageView,
        pane: ComposeTarget,
        file: &AttachmentDto,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let seen = self.video_in(row, pane, file)?;
        let standing = self.video_player.standing(&seen);
        let refused = self.video_player.refused.get(&file.id);
        let (w, h) = fit_within(
            seen.video.width,
            seen.video.height,
            IMAGE_MAX_W,
            IMAGE_MAX_H,
        );
        let sounds = standing == Standing::Playing && self.video_player.sounds();
        let note = match refused {
            Some(CantShow::Damaged) => Some(DAMAGED),
            Some(_) => Some(NOT_HERE),
            None => (self.client.voice_here())
                .filter(|_| sounds)
                .map(|_| CALL_CANT_HEAR),
        };
        // In a narrow window the last two go under the others, so its line can still be hit.
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(Theme::space(1))
            .when(refused != Some(&CantShow::Damaged), |d| {
                d.child(self.render_watch_button(&seen, standing, cx))
                    .child(self.render_video_line(&seen, cx))
                    .child(self.render_video_time(&seen))
                    .child(self.render_video_sound(cx).ml_auto())
            })
            .when(refused == Some(&CantShow::Damaged), |d| d.justify_end())
            .child(self.render_video_save(file, cx));
        let card = div().id(SharedString::from(format!("video-{}", file.id)));
        let menu = RowMenu::of_file(row.local_id, pane, file.id);
        Some(
            Self::with_file_menu(card, Some(menu), cx)
                .role(Role::Group)
                .aria_label(label(&seen, standing))
                // From any of what's in it.
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if keys::VIDEO_SOUND.is(&ev.keystroke.key) && !ev.is_held {
                        cx.stop_propagation();
                        this.mute_videos(cx);
                    }
                }))
                .w(px(w.max(MIN_WIDTH) + 10.0))
                .max_w_full()
                .p(px(4.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.panel)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(self.render_video_picture(&seen, standing, (w, h), cx))
                .child(controls)
                .children(note.map(|note| {
                    div()
                        .id("video-note")
                        .role(Role::Status)
                        .aria_label(note)
                        .px(px(4.0))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(note)
                }))
                .into_any_element(),
        )
    }

    /// The picture, or before there's one its name. A click plays or pauses, as the button
    /// under it does, which is there for the keyboard: Tab stops at that one only.
    fn render_video_picture(
        &self,
        seen: &Rc<Seen>,
        standing: Standing,
        (width, height): (f32, f32),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let damaged = self.video_player.refused.get(&seen.file.id) == Some(&CantShow::Damaged);
        let on = (self.video_player.on.as_ref()).filter(|on| on.is(seen));
        let drawn = on.map(|on| on.drawn.clone());
        let picture = self.video_player.picture(seen).cloned();
        let name = crate::invite_offer::plain_line(&seen.file.name);
        let press = match standing {
            Standing::Stopped | Standing::Paused => SharedString::from(format!("Play {name}")),
            Standing::Playing | Standing::Fetching { .. } => watch_button(standing).1.into(),
        };
        let (clicked, pressed) = (seen.clone(), seen.clone());
        let is_empty = picture.is_none();
        div()
            .id("video-picture")
            .debug_selector(|| "video-picture".into())
            .relative()
            .w_full()
            // As high as a narrow window makes it, so there's nothing above and below it.
            .aspect_ratio(width / height)
            .max_h(px(height))
            // An upright one is narrower than what's under it.
            .mx_auto()
            .overflow_hidden()
            .rounded(px(t.radius.sm))
            .bg(c.hover)
            // Pressing a damaged one does nothing.
            .when(!damaged, |d| {
                d.role(Role::Button)
                    .aria_label(press)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // The row under it would take the keys back for the list.
                        cx.stop_propagation();
                        this.press_watch(&clicked, window, cx)
                    }))
                    // GPUI would click its middle, which can be scrolled out of sight.
                    .on_a11y_action(AccessibleAction::Click, {
                        let shell = cx.weak_entity();
                        move |_, window, cx| {
                            let _ =
                                shell.update(cx, |this, cx| this.press_watch(&pressed, window, cx));
                        }
                    })
            })
            .children(picture)
            .when(standing != Standing::Playing && !damaged, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(44.0))
                                .rounded_full()
                                .bg(c.panel)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(Icon::Play, 20.0, c.text)),
                        ),
                )
            })
            .when(is_empty, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w_full()
                        .px(Theme::space(2))
                        .py(px(4.0))
                        .truncate()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(name),
                )
            })
            .when(standing == Standing::Fetching { slow: true }, |d| {
                d.child(
                    div()
                        .id("video-loading")
                        .role(Role::Status)
                        .aria_label("Loading…")
                        .absolute()
                        .top_0()
                        .left_0()
                        .px(Theme::space(2))
                        .py(px(4.0))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child("Loading…"),
                )
            })
            .children(drawn.map(|drawn| {
                canvas(
                    move |bounds, window, _| {
                        if bounds.intersects(&window.content_mask().bounds) {
                            drawn.set(true);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full()
            }))
    }

    fn render_watch_button(
        &self,
        seen: &Rc<Seen>,
        standing: Standing,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (glyph, label) = watch_button(standing);
        let seen = seen.clone();
        IconButton::new("video-play", glyph, label)
            .build(&self.theme)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.press_watch(&seen, window, cx)
            }))
    }

    fn render_video_time(&self, seen: &Seen) -> Div {
        let at = self.video_player.position(seen);
        let t = self.theme;
        div()
            .flex_none()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child(format!("{} / {}", clock(at), total(seen.length())))
    }

    fn render_video_sound(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (glyph, label) = sound_button(self.video_player.muted);
        IconButton::new("video-sound", glyph, label)
            .build(&self.theme)
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.mute_videos(cx)
            }))
    }

    fn render_video_save(&self, file: &AttachmentDto, cx: &mut Context<Self>) -> Stateful<Div> {
        let save = file.clone();
        IconButton::new("video-save", Icon::Download, "Save…")
            .build(&self.theme)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.save_file(save.clone(), cx)
            }))
    }

    /// How far it is, which is a slider: click it to play from there, or move by keyboard.
    fn render_video_line(&self, seen: &Rc<Seen>, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let (at, length) = (self.video_player.position(seen), seen.length());
        let part = at.as_secs_f32() / length.as_secs_f32().max(0.001);
        let line_at: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let (clicked_at, clicked, keyed) = (line_at.clone(), seen.clone(), seen.clone());
        // What a screen reader does with a slider: move it by a step, or set it.
        let moves = |to: fn(Duration, Duration, Option<&ActionData>) -> Option<Duration>| {
            let (shell, seen) = (cx.weak_entity(), seen.clone());
            move |data: Option<&ActionData>, window: &mut Window, cx: &mut App| {
                let _ = shell.update(cx, |this, cx| {
                    let at = this.video_player.position(&seen);
                    if let Some(to) = to(at, seen.length(), data) {
                        this.go_to_video_place(&seen, to, false, window, cx);
                    }
                });
            }
        };
        let further = moves(|at, length, _| keyed_place(at, length, "right"));
        let back = moves(|at, length, _| keyed_place(at, length, "left"));
        let set = moves(|_, length, data| set_place(length, data));
        div()
            .id("video-place")
            .role(Role::Slider)
            .aria_label("Place in the video")
            .aria_value(SharedString::from(format!(
                "{} of {}",
                clock(at),
                total(length)
            )))
            .aria_numeric_value(at.as_secs() as f64)
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(length.as_secs().max(1) as f64)
            .on_a11y_action(AccessibleAction::Increment, further)
            .on_a11y_action(AccessibleAction::Decrement, back)
            .on_a11y_action(AccessibleAction::SetValue, set)
            .debug_selector(|| "video-place".into())
            .map(reachable)
            .relative()
            .flex_1()
            .min_w(px(MIN_LINE))
            .h(px(24.0))
            .px(px(4.0))
            .flex()
            .items_center()
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.modifiers.modified() {
                    return;
                }
                // From where it is by now.
                let at = this.video_player.position(&keyed);
                if let Some(to) = keyed_place(at, keyed.length(), &ev.keystroke.key) {
                    cx.stop_propagation();
                    this.go_to_video_place(&keyed, to, false, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                cx.stop_propagation();
                // Enter or Space on it: as on Play.
                if click.is_keyboard() {
                    return this.press_watch(&clicked, window, cx);
                }
                let to = along(click.position().x, clicked_at.get(), clicked.length());
                this.go_to_video_place(&clicked, to, true, window, cx);
            }))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(c.line)
                    .child(
                        div()
                            .h_full()
                            .w(relative(part.clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(c.accent),
                    )
                    .child(
                        canvas(move |bounds, _, _| line_at.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .inset_0()
                            .size_full(),
                    ),
            )
    }
}

/// The place, in seconds, that assistive technology sets a video of this length to.
fn set_place(length: Duration, data: Option<&ActionData>) -> Option<Duration> {
    let Some(ActionData::NumericValue(seconds)) = data else {
        return None;
    };
    Duration::try_from_secs_f64(seconds.clamp(0.0, length.as_secs_f64())).ok()
}

/// The place in a video of this length that a click at `x` on its line means.
fn along(x: Pixels, line: Bounds<Pixels>, length: Duration) -> Duration {
    let part = f32::from(x - line.left()) / f32::from(line.size.width).max(1.0);
    length.mul_f32(part.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_set_from_outside_is_in_the_video() {
        let length = Duration::from_millis(9_500);
        let set = |to| set_place(length, Some(&ActionData::NumericValue(to)));
        assert_eq!(set(4.0), Some(Duration::from_secs(4)));
        assert_eq!(set(-1.0), Some(Duration::ZERO));
        assert_eq!(set(f64::INFINITY), Some(length));
        assert_eq!(set(f64::NAN), None);
        assert_eq!(set_place(length, None), None);
    }
}
