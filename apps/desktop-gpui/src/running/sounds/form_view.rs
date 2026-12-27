//! How making a sound looks, from the top down: the file and which part of it, what it's
//! called, and that you may share it. Changing one is only what it's called.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, MouseDownEvent,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Window,
    anchored, deferred, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::emoji;

use super::form::{Chosen, FormEvent, Read, SoundForm, What};
use super::part::{seconds, sliders};
use super::view::CALL_CANT_HEAR;
use crate::flags;
use crate::form;
use crate::icons::{Icon, icon};
use crate::popover::{may_click, pressed_at};
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};
use crate::ui::card_parts::group;
use crate::ui::check_box::check_row;
use crate::ui::in_view::in_view;
use crate::ui::problem::problem;

const WHICH_FILES: &str = "A WAV, MP3 or Ogg file on this device. Up to 5 seconds of it become \
    the sound, and only those are sent.";
const MAY_SHARE: &str = "I made this, or I'm allowed to share it here";

impl Render for SoundForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (file, rights) = match &self.what {
            What::Add {
                file, may_share, ..
            } => {
                let rights = check_row("sound-may-share", MAY_SHARE, *may_share, &t)
                    .debug_selector(|| "sound-may-share".into())
                    .on_click(cx.listener(|this, _, _, cx| this.flip_may_share(cx)));
                let rights = in_view("sound-rights-part", rights);
                (Some(self.render_file(file, cx)), Some(rights))
            }
            What::Change(_) => (None, None),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.small))
            .children(file)
            .child(self.render_label(window, cx))
            .children(rights)
            .child(in_view(
                "sound-end-part",
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .children((self.problem.clone()).map(|why| problem(why, &t)))
                    .child(self.render_buttons(cx)),
            ))
    }
}

impl SoundForm {
    fn render_file(&self, file: &Chosen, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let choose = match file.is_none() {
            true => "Choose a file…",
            false => "Another file…",
        };
        let choose = secondary_button("sound-choose", choose, &t)
            .debug_selector(|| "sound-choose".into())
            .track_focus(&self.choose)
            .when(file.is_reading(), |b| b.opacity(0.6).cursor_default())
            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)));
        let hear = file.read.as_ref().map(|_| self.render_hear(cx));
        // The keys are here when the file has been read: the same part, wherever it is now.
        let buttons = in_view(
            "sound-file-part",
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(Theme::space(2))
                        .children(hear)
                        .child(choose),
                )
                .children(self.render_other_file(file))
                .children(file.read.as_ref().map(|_| self.render_loudness())),
        );
        let card = group("The sound", &t);
        match &file.read {
            Some(read) => card.child(self.render_read(read, cx)),
            None => card.child(helper_text(WHICH_FILES, &t)),
        }
        .child(buttons)
        .into_any_element()
    }

    /// What became of the file that was chosen last, unless it's the one that's here.
    fn render_other_file(&self, file: &Chosen) -> Option<AnyElement> {
        let t = self.theme;
        if file.is_reading() {
            let reading = helper_text("Reading the file…", &t)
                .id("sound-reading")
                .role(Role::Status)
                .aria_label("Reading the file…");
            return Some(reading.into_any_element());
        }
        let why = file.refused.clone()?;
        let why = problem(why, &t).debug_selector(|| "sound-refused".into());
        Some(why.into_any_element())
    }

    /// The file, and which part of it is the sound.
    fn render_read(&self, read: &Read, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex()
                    .gap(Theme::space(2))
                    .text_color(t.colors.muted)
                    .child(div().min_w_0().truncate().child(read.called.clone()))
                    .child(div().flex_none().child(seconds(read.whole()))),
            )
            .children(sliders(read.part, &read.drawn, Self::move_part, &t, cx))
    }

    fn render_hear(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = match self.hearing.is_on() {
            true => "Stop",
            false => "Hear it",
        };
        secondary_button("sound-hear", label, &self.theme)
            .debug_selector(|| "sound-hear".into())
            .on_click(cx.listener(|this, _, _, cx| this.hear(cx)))
    }

    /// How loud you hear it, and that your call doesn't.
    fn render_loudness(&self) -> impl IntoElement + use<> {
        let note = match self.hearing.is_on() && self.in_a_call() {
            true => CALL_CANT_HEAR,
            false => "As loud as others will hear it, however loud the file is.",
        };
        helper_text(note, &self.theme)
            .id("sound-hear-note")
            .role(Role::Status)
            .aria_label(note)
    }

    fn render_label(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let (face, label) = match &self.emoji {
            Some(chosen) => {
                let name = emoji::get(chosen.as_str()).map_or(chosen.as_str(), |e| e.name());
                let face = flags::word(chosen.as_str()).into_any_element();
                (face, format!("Emoji: {name}. Pick another"))
            }
            None => {
                let face = icon(Icon::Emoji, 16.0, t.colors.muted).into_any_element();
                (face, "Pick an emoji".to_owned())
            }
        };
        let words = match self.emoji {
            Some(_) => "Another emoji…",
            None => "Pick an emoji…",
        };
        let pick = secondary_button("sound-emoji", words, &t)
            .debug_selector(|| "sound-emoji".into())
            .aria_label(gpui::SharedString::from(label))
            .track_focus(&self.pick_emoji)
            .on_click(cx.listener(|this, click, window, cx| {
                this.toggle_picker(pressed_at(click), window, cx)
            }));
        // Under its button, which closes it too, and over the page: it's wider than the page
        // is in a narrow window.
        let picker = self.picker.as_ref().map(|(picker, _)| {
            let picker = div()
                .debug_selector(|| "sound-emoji-picker".into())
                .occlude()
                .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, _, cx| {
                    this.pressed_outside(may_click(press), cx)
                }))
                .child(picker.clone());
            let anchored = anchored().snap_to_window_with_margin(px(8.0));
            let over = deferred(anchored.child(picker)).with_priority(1);
            div().absolute().left_0().top_full().child(over)
        });
        let none = self.emoji.is_some().then(|| {
            ghost_button("sound-no-emoji", "No emoji", &t)
                .on_click(cx.listener(|this, _, window, cx| this.no_emoji(window, cx)))
        });
        group("What it's called", &t)
            .child(in_view(
                "sound-name-part",
                form::field("Name", &self.name, &t, window, cx),
            ))
            .child(in_view(
                "sound-emoji-part",
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(div().text_size(px(t.size.title)).child(face))
                    .child(div().relative().child(pick).children(picker))
                    .children(none),
            ))
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let done = match (&self.what, self.is_saving()) {
            (_, true) => "Saving…",
            (What::Add { .. }, false) => "Add sound",
            (What::Change(_), false) => "Save",
        };
        let ready = !self.is_saving() && self.ready(cx).is_ok();
        div()
            .flex()
            .justify_end()
            .gap(Theme::space(2))
            .child(
                secondary_button("sound-cancel", "Cancel", &t)
                    .debug_selector(|| "sound-cancel".into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Left))),
            )
            // Before everything is there it says what's missing.
            .child(
                primary_button("sound-save", done, ready, &t)
                    .debug_selector(|| "sound-save".into())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
    }
}
