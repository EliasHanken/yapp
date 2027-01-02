//! The sounds you can play in your call: a field to find one by typing, the list under it,
//! and how you hear them all. The keys stay in the field: ↑ ↓ pick a sound, Enter plays it,
//! Tab goes on to the volume, Escape closes. It stays open, for the next one.

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::composer::ListKey;
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, KnownSounds, SoundboardPrefs};
use yapp_domain::SoundId;
use yapp_protocol::soundboard::SoundDto;
use yapp_protocol::voice_host::HeldBackBy;

use crate::errors;
use crate::flags;
use crate::form::{self, trap_focus};
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::segmented::{segment, segmented};
use crate::settings::sounds::{VOLUMES, volume_step};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Navigate, TextInput};
use crate::theme::Theme;
use crate::ui::button::ghost_button;
use crate::ui::check_box::check_row;
use crate::ui::focus::says_disabled;
use crate::ui::load_failed::retry_button;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

/// Where ↑ and ↓ go through the sounds.
pub(crate) const KEY_CONTEXT: &str = "Sounds";

const WIDTH: f32 = 320.0;
/// What's left of a narrow window beside the panel.
const MARGIN: f32 = 16.0;
/// A sound's row, and how many show before the list scrolls.
const ROW: f32 = 32.0;
const ROWS_SHOWN: f32 = 8.0;

pub(super) enum PanelEvent {
    Dismiss,
    /// Add a sound to the ones here.
    Add,
}

pub(super) struct SoundPanel {
    rt: crate::job::Jobs,
    client: ClientHandle,
    theme: Theme,
    /// Whether you may add sounds here.
    adds: bool,
    scope: FocusHandle,
    find: Entity<TextInput>,
    /// The sound Enter plays, among those shown.
    lit: usize,
    scroll: ScrollHandle,
    /// One was pressed, and the server hasn't answered.
    asking: Option<Task<()>>,
    /// Why the last one wasn't played.
    problem: Option<String>,
    /// Counts the seconds until the next one can be.
    counting: Option<Task<()>>,
    _subs: [Subscription; 3],
}

impl EventEmitter<PanelEvent> for SoundPanel {}

impl Focusable for SoundPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.has_field() {
            true => self.find.focus_handle(cx),
            false => self.scope.clone(),
        }
    }
}

/// Why you can't play sounds, while someone keeps you from speaking.
fn why_not(by: HeldBackBy) -> &'static str {
    match by {
        HeldBackBy::Mute => "A moderator muted you, so you can't play sounds for now.",
        HeldBackBy::TimeOut => "You're timed out, so you can't play sounds for now.",
        HeldBackBy::Lockdown => "You can only listen until the lockdown is lifted.",
        HeldBackBy::Limited => "Only some roles may play sounds in this channel.",
        HeldBackBy::Rules => "Agree to this workspace's rules to play sounds.",
        HeldBackBy::Unknown => "You can't play sounds here now.",
    }
}

/// `wait` in whole seconds, never less than it is.
fn seconds(wait: Duration) -> u64 {
    wait.as_millis()
        .div_ceil(1000)
        .try_into()
        .unwrap_or(u64::MAX)
}

/// The sounds whose name has `query` in it, in the workspace's order.
fn found(sounds: &[SoundDto], query: &str) -> Vec<SoundDto> {
    let query = query.trim().to_lowercase();
    let named = |s: &&SoundDto| s.name.as_str().to_lowercase().contains(&query);
    sounds.iter().filter(named).cloned().collect()
}

impl SoundPanel {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        adds: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| {
            let mut input = TextInput::new("Find a sound", input_colors(&theme), cx);
            input.set_list_open(true);
            input
        });
        let subs = [
            cx.subscribe(&find, |this, _, _: &Changed, cx| {
                this.lit = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }),
            cx.subscribe(&find, |this, _, key: &Navigate, cx| this.key(key.0, cx)),
            cx.subscribe_in(&find, window, |_, _, _: &Cancel, _, cx| {
                cx.emit(PanelEvent::Dismiss)
            }),
        ];
        let mut panel = SoundPanel {
            rt,
            client,
            theme,
            adds,
            scope: cx.focus_handle(),
            find,
            lit: 0,
            scroll: ScrollHandle::new(),
            asking: None,
            problem: None,
            counting: None,
            _subs: subs,
        };
        panel.refresh(cx);
        panel
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        self.find.update(cx, |find, cx| find.set_colors(colors, cx));
        cx.notify();
    }

    pub(super) fn set_adds(&mut self, adds: bool, cx: &mut Context<Self>) {
        if self.adds != adds {
            self.adds = adds;
            cx.notify();
        }
    }

    pub(super) fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.scope.contains_focused(window, cx)
    }

    /// What it shows changed: draw it again, each second while you wait for the next one.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.counting = self.wait().map(|wait| {
            let to_next = Duration::from_nanos(u64::from(wait.subsec_nanos()));
            cx.spawn(async move |this, cx| {
                let next = to_next + Duration::from_millis(5);
                cx.background_executor().timer(next).await;
                let _ = this.update(cx, |this, cx| this.refresh(cx));
            })
        });
        cx.notify();
    }

    fn wait(&self) -> Option<Duration> {
        self.client.call_sounds()?.wait
    }

    fn sounds(&self) -> KnownSounds {
        let call = self.client.call_sounds();
        call.map_or(KnownSounds::Loading, |call| call.sounds)
    }

    fn online(&self) -> bool {
        self.client.connection() == ConnectionState::Online
    }

    /// Whether there are sounds to find and play here.
    fn has_field(&self) -> bool {
        self.client.microphone_held_back().is_none()
            && matches!(self.sounds(), KnownSounds::Known(sounds) if !sounds.is_empty())
    }

    /// Whether one can be played now.
    fn ready(&self) -> bool {
        self.online()
            && self.asking.is_none()
            && self.wait().is_none()
            && self.client.microphone_held_back().is_none()
    }

    fn shown(&self, cx: &App) -> Vec<SoundDto> {
        match self.sounds() {
            KnownSounds::Known(sounds) => found(&sounds, self.find.read(cx).text()),
            KnownSounds::Loading | KnownSounds::Failed => Vec::new(),
        }
    }

    fn key(&mut self, key: ListKey, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        let Some(last) = shown.len().checked_sub(1) else {
            return;
        };
        let lit = self.lit.min(last);
        self.lit = match key {
            ListKey::Up => lit.checked_sub(1).unwrap_or(last),
            ListKey::Down if lit == last => 0,
            ListKey::Down => lit + 1,
            ListKey::Home => 0,
            ListKey::End => last,
            ListKey::Enter => return self.play(shown[lit].id, cx),
            ListKey::Tab | ListKey::Escape => return,
        };
        self.scroll.scroll_to_item(self.lit);
        cx.notify();
    }

    /// Play `sound` to the call, if one can be now. It comes back as anyone's does.
    fn play(&mut self, sound: SoundId, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.problem = None;
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.play_sound(sound).await });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.problem = match done {
                    // How long to wait is counted at the top.
                    Ok(Ok(()) | Err(ClientError::RateLimited { .. })) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(format!("Couldn't play that: {e}")),
                };
                this.asking = None;
                this.refresh(cx);
            });
        }));
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut SoundboardPrefs), cx: &mut Context<Self>) {
        let changed = self.client.change_soundboard_prefs(change);
        self.problem = (changed.err()).map(|e| errors::user_message(&e, "this device"));
        cx.notify();
    }

    fn render_row(
        &self,
        ix: usize,
        sound: &SoundDto,
        lit: bool,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (id, name) = (sound.id, SharedString::from(sound.name.as_str().to_owned()));
        let face = match &sound.emoji {
            Some(emoji) => flags::word(emoji.as_str()).into_any_element(),
            None => icon(Icon::Sounds, 14.0, c.muted).into_any_element(),
        };
        div()
            .id(("sound", ix))
            .debug_selector(move || format!("sound-{id}"))
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(lit)
            .h(px(ROW))
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .rounded(px(t.radius.sm))
            .when(lit, |d| d.aria_active_descendant().bg(c.selected))
            .map(|d| match ready {
                true => d.cursor_pointer().hover(|s| s.bg(c.hover)),
                false => says_disabled(d),
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.lit = ix;
                this.play(id, cx);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(20.0))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(face),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .into_any_element()
    }

    /// The field and the list, grey while none can be played.
    fn render_sounds(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (shown, ready) = (self.shown(cx), self.ready());
        // Some may have been taken down since.
        let lit = self.lit.min(shown.len().saturating_sub(1));
        let rows: Vec<AnyElement> = (shown.iter().enumerate())
            .map(|(ix, sound)| self.render_row(ix, sound, ix == lit, ready, cx))
            .collect();
        let nothing = rows
            .is_empty()
            .then(|| self.quiet_line("No sound is called that"));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .px(Theme::space(2))
                    .py(px(5.0))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.bg)
                    .child(self.find.clone()),
            )
            .child(
                div()
                    .id("sounds-list")
                    .role(Role::ListBox)
                    .aria_label("Sounds")
                    .max_h(px(ROW * ROWS_SHOWN))
                    .flex()
                    .flex_col()
                    .when(!ready, |d| d.opacity(0.5))
                    .children(rows)
                    .children(nothing)
                    .scrolls_with(&self.scroll, &t),
            )
            .into_any_element()
    }

    fn quiet_line(&self, line: &'static str) -> AnyElement {
        (note(line, &self.theme).py(Theme::space(2))).into_any_element()
    }

    /// The way to another sound, for whoever may add one.
    fn render_add(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.adds.then(|| {
            ghost_button("sounds-add", "Add a sound…", &self.theme)
                .debug_selector(|| "sounds-add".into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Add)))
        })
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(held) = self.client.microphone_held_back() {
            return self.quiet_line(why_not(held.by));
        }
        match self.sounds() {
            KnownSounds::Loading => self.quiet_line("Getting the sounds…"),
            KnownSounds::Failed => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(Theme::space(2))
                .child(problem("Couldn't get the sounds.", &self.theme))
                .child(
                    retry_button("sounds-retry", &self.theme)
                        .on_click(cx.listener(|this, _, _, _| this.client.fetch_call_sounds())),
                )
                .into_any_element(),
            KnownSounds::Known(sounds) if sounds.is_empty() => {
                self.quiet_line("This workspace has no sounds yet.")
            }
            KnownSounds::Known(_) => self.render_sounds(cx),
        }
    }

    /// How you hear everyone's: for you alone, and kept on this device.
    fn render_hearing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let prefs = self.client.soundboard_prefs();
        let chosen = volume_step(prefs.volume);
        let steps = VOLUMES.iter().map(|&(volume, label)| {
            segment(
                ("sounds-volume", usize::from(volume)),
                label,
                volume == chosen,
                &t,
            )
            // A click leaves the keys in the field.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(
                cx.listener(move |this, _, _, cx| this.change(|prefs| prefs.volume = volume, cx)),
            )
        });
        let volume = segmented("sounds-volume", "Volume for you", &t).children(steps);
        let mute = check_row("sounds-mute-all", "Mute all sounds for me", !prefs.on, &t)
            .on_click(cx.listener(|this, _, _, cx| this.change(|prefs| prefs.on = !prefs.on, cx)));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .pt(Theme::space(3))
            .border_t_1()
            .border_color(t.colors.line)
            .child(section_label("Volume for you", &t))
            .child(volume.when(!prefs.on, |d| d.opacity(0.5)))
            .child(mute)
    }
}

impl Render for SoundPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The field came after the panel opened: the keys go on to it.
        if self.has_field() && self.scope.is_focused(window) {
            let field = self.find.focus_handle(cx);
            cx.defer_in(window, move |_, window, cx| window.focus(&field, cx));
        }
        let t = self.theme;
        let c = t.colors;
        let wide = f32::from(window.viewport_size().width) - MARGIN;
        let can_wait = self.has_field();
        let status: Option<SharedString> = match (self.online(), self.wait()) {
            (false, _) => Some("Reconnecting…".into()),
            (true, Some(wait)) if can_wait => Some(format!("Next in {} s", seconds(wait)).into()),
            (true, _) => None,
        };
        trap_focus(div().id("sound-panel"), &self.scope)
            .key_context(format!("{} {KEY_CONTEXT}", form::KEY_CONTEXT).as_str())
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.key(ListKey::Up, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.key(ListKey::Down, cx)))
            .role(Role::Dialog)
            .aria_label("Sounds")
            .debug_selector(|| "sound-panel".to_owned())
            .w(px(WIDTH.min(wide)))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .text_size(px(t.size.small))
            .text_color(c.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sounds"),
                    )
                    .children(status.map(|status| div().text_color(c.muted).child(status))),
            )
            .child(self.render_body(cx))
            .children((self.render_add(cx)).map(|add| div().flex().child(add)))
            .children(
                self.problem
                    .clone()
                    .map(|why| problem(why, &t).debug_selector(|| "sounds-problem".to_owned())),
            )
            .child(self.render_hearing(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_that_has_begun_counts() {
        let ms = Duration::from_millis;
        assert_eq!(seconds(ms(1)), 1);
        assert_eq!(seconds(ms(4_000)), 4);
        assert_eq!(seconds(ms(4_001)), 5);
    }

    #[test]
    fn everything_that_keeps_you_quiet_is_said() {
        use HeldBackBy::{Limited, Lockdown, Mute, Rules, TimeOut, Unknown};
        for by in [Mute, TimeOut, Lockdown, Limited, Rules, Unknown] {
            assert!(why_not(by).ends_with('.'), "{by:?}");
        }
    }
}
