//! How the Sounds page looks: the switch, and the list with what you can do with each.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::MAX_SOUNDS_PER_WORKSPACE;
use yapp_protocol::soundboard::SoundDto;

use super::SoundsPage;
use super::part::seconds;
use crate::flags;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::running::{card, pages};
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::empty_state::empty_state;
use crate::ui::icon_button::IconButton;
use crate::ui::in_view::in_view;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::switch::switch_row;
use crate::ui::waiting::loading;

/// While you hear one for yourself in a call.
pub(super) const CALL_CANT_HEAR: &str = "Your call can't hear you while it plays.";

impl Render for SoundsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.hand_keys(window, cx);
        let t = self.theme;
        let page = div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .text_size(px(t.size.small));
        match &self.form {
            Some((form, _)) => page.child(form.clone()),
            None => page
                .child(in_view("sounds-switch-part", self.render_switch(cx)))
                .children(notice_line("sounds-notice", self.notice.clone(), &t))
                .child(self.render_list(cx)),
        }
    }
}

impl SoundsPage {
    /// Whether sounds can be played here: to change for whoever may, to know for the rest.
    fn render_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let on = self.client.soundboard_is_on(self.workspace);
        if !self.may_switch() {
            let line = match on {
                true => "Anyone who may speak in a voice room here can play these there.",
                false => {
                    "Sounds are off here: nobody can play them until whoever manages the \
                     workspace turns them on."
                }
            };
            return helper_text(line, &t).into_any_element();
        }
        let detail = match on {
            true => {
                "On: anyone who may speak there can, one sound at a time. Everyone can turn \
                 them down or off for themselves."
            }
            false => "Off: nobody can play one. The sounds you add stay here.",
        };
        let lead = icon(Icon::Sounds, 16.0, t.colors.muted);
        let name = "Play sounds in voice rooms";
        card(pages::SOUNDBOARD, &t)
            .child(
                switch_row(
                    "sounds-switch",
                    lead,
                    name,
                    Some(detail.into()),
                    on,
                    true,
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.switch(cx))),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let sounds = match &self.sounds {
            Remote::Loading => return loading("Loading…", &t).small().into_any_element(),
            Remote::Failed(why) => {
                let retry = retry_button("sounds-again", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
                return load_failed(why.clone(), retry, &t).into_any_element();
            }
            Remote::Loaded(sounds) => sounds,
        };
        let adds = self.may_add().then(|| self.render_add(sounds.len(), cx));
        let in_a_call = self.client.voice_here().is_some();
        let note = (self.hearing.is_on() && in_a_call).then(|| {
            helper_text(CALL_CANT_HEAR, &t)
                .id("sounds-call-note")
                .role(Role::Status)
                .aria_label(CALL_CANT_HEAR)
        });
        let list = match sounds.is_empty() {
            true => {
                let hint = "Short ones, five seconds at most: a drum roll, a door, a laugh.";
                empty_state(Icon::Sounds, "No sounds yet", Some(hint.into()), &t)
                    .id("sounds-empty")
                    .role(Role::Status)
                    .aria_label("No sounds yet")
                    .into_any_element()
            }
            false => div()
                .id("sounds-here")
                .role(Role::List)
                .aria_label("Sounds")
                .flex()
                .flex_col()
                .children(sounds.iter().map(|sound| self.render_row(sound, cx)))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .children(adds.map(|adds| in_view("sounds-add-part", adds)))
            .children(note)
            .child(list)
            .into_any_element()
    }

    fn render_add(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        if count >= MAX_SOUNDS_PER_WORKSPACE {
            return div().child(helper_text(
                format!(
                    "That's all {MAX_SOUNDS_PER_WORKSPACE} there can be. Delete one to add another."
                ),
                &t,
            ));
        }
        div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .child(
                primary_button("sound-add", "Add a sound…", true, &t)
                    .debug_selector(|| "sound-add".into())
                    .track_focus(&self.add_button)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
            )
            .child(helper_text(
                format!("{count} of {MAX_SOUNDS_PER_WORKSPACE}"),
                &t,
            ))
    }

    fn render_row(&self, sound: &SoundDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (id, name) = (sound.id, SharedString::from(sound.name.to_string()));
        let length = seconds(std::time::Duration::from_millis(sound.duration_ms.into()));
        let about = match self.added_by(sound) {
            Some(who) => format!("{length}, added by {who}"),
            None => length,
        };
        let face = match &sound.emoji {
            Some(emoji) => flags::word(emoji.as_str()).into_any_element(),
            None => icon(Icon::Sounds, 14.0, c.muted).into_any_element(),
        };
        let button_id = |what: &str| SharedString::from(format!("sound-{what}-{id}"));
        let playing = self.hearing.is_of(id);
        let (glyph, says) = match playing {
            true => (Icon::Stop, format!("Stop {name}")),
            false => (Icon::Play, format!("Hear {name} yourself")),
        };
        let heard = sound.clone();
        let play = IconButton::new(button_id("play"), glyph, says)
            .build(&t)
            .when_some(self.rows.get(&id), |d, keys| d.track_focus(&keys.play))
            .on_click(cx.listener(move |this, _, _, cx| this.hear(&heard, cx)));
        let yours = self.may_change(sound).then(|| {
            let (changed, deleted) = (sound.clone(), sound.clone());
            let change = IconButton::new(button_id("change"), Icon::Edit, format!("Change {name}"))
                .build(&t)
                .when_some(self.rows.get(&id), |d, keys| d.track_focus(&keys.change))
                .on_click(cx.listener(move |this, _, _, cx| this.change(changed.clone(), cx)));
            let delete =
                IconButton::new(button_id("delete"), Icon::Delete, format!("Delete {name}"))
                    .danger()
                    .build(&t)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.ask_to_delete(deleted.clone(), cx)),
                    );
            [change, delete]
        });
        let row = div()
            .id(button_id("row"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{name}, {about}")))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .w(px(24.0))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_size(px(t.size.body))
                    .child(face),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(name))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(about),
                    ),
            )
            .child(play)
            .children(yours.into_iter().flatten());
        in_view(button_id("part"), row).into_any_element()
    }
}
