//! The soundboard in your call (docs/plans/2026-12-22-soundboard.md): the Sounds button
//! among the call's, the panel that hangs from it (`panel.rs`), and who played what beside
//! them for a moment. What plays, and how loud, is client-core's; a sound nobody else in
//! the call makes room for plays from here (`alone.rs`).

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, KeyBinding, MouseDownEvent, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    actions, div, point, prelude::FluentBuilder as _, px,
};
use yapp_domain::{SoundName, UserId};

use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::popover::{self, PopoverToggle};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::floating;

mod alone;
mod panel;
#[cfg(test)]
mod tests;

pub(crate) use alone::play as play_alone;
use panel::{PanelEvent, SoundPanel};

actions!(
    yapp_soundboard,
    [
        /// ⌘⇧S: open or close the call's sounds.
        ToggleSounds
    ]
);

/// The shortcut, as the tooltip spells it.
const KEYS: &str = "mod-shift-s";
/// How long it's shown who played what.
const SHOWN_FOR: Duration = Duration::from_secs(3);

pub fn bind_keys(cx: &mut App) {
    let shell = Some("Shell");
    cx.bind_keys([
        KeyBinding::new("cmd-shift-s", ToggleSounds, shell),
        KeyBinding::new("ctrl-shift-s", ToggleSounds, shell),
    ]);
}

/// What the shell keeps of it.
#[derive(Default)]
pub(crate) struct Soundboard {
    toggle: PopoverToggle,
    /// The panel, while it's open.
    panel: Option<OpenPanel>,
    /// What each person played a moment ago.
    played: HashMap<UserId, Played>,
}

struct OpenPanel {
    view: Entity<SoundPanel>,
    /// What had the keys before, if it's still there.
    keys_before: Option<FocusHandle>,
    _sub: Subscription,
}

struct Played {
    name: SharedString,
    /// Takes it away again.
    _over: Task<()>,
}

impl Shell {
    /// Whether the panel is open, for Escape.
    pub(crate) fn sounds_open(&self) -> bool {
        self.soundboard.panel.is_some()
    }

    /// Whether the call's buttons are on screen, with Sounds among them.
    fn sounds_in_reach(&self) -> bool {
        self.channel.is_some()
            && self.channel == self.client.voice_here()
            && !self.page_open()
            && !self.picture_alone()
            && self.client.call_sounds().is_some()
    }

    /// Open the call's sounds, going to the call first if something else is on screen.
    pub(crate) fn open_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let call = self.client.voice_here();
        let Some(call) = call.filter(|_| self.client.call_sounds().is_some()) else {
            return;
        };
        // What has the keys goes with the page or the thread it's in.
        let moves = self.channel != Some(call) || self.page_open();
        let keys_before = window.focused(cx).filter(|_| !moves);
        if moves {
            self.select_channel(call, cx);
        }
        if self.picture_alone() {
            self.toggle_only_picture(cx);
        }
        if !self.sounds_open() {
            self.soundboard.toggle.clicked(None);
            self.show_sound_panel(keys_before, window, cx);
        }
    }

    pub(crate) fn toggle_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_covered() {
            return;
        }
        match self.sounds_open() {
            true => self.close_sounds(window, cx),
            false => self.open_sounds(window, cx),
        }
    }

    /// `keys_before` gets the keys back when it closes; without it, the message box.
    fn show_sound_panel(
        &mut self,
        keys_before: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let view = cx.new(|cx| SoundPanel::new(rt, client, theme, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            PanelEvent::Dismiss => this.close_sounds(window, cx),
        });
        window.focus(&view.focus_handle(cx), cx);
        self.soundboard.panel = Some(OpenPanel {
            view,
            keys_before,
            _sub: sub,
        });
        cx.notify();
    }

    /// Close the panel and give the keys back, unless something else has them by now.
    pub(crate) fn close_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.soundboard.toggle.close();
        self.put_panel_away(window, cx);
    }

    /// The keys go back at once, before the press that closes it reaches what it's on: that
    /// takes them if it can, and a menu it opens remembers where they were.
    fn put_panel_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.soundboard.panel else {
            return;
        };
        if open.view.read(cx).has_keys(window, cx)
            && let Some(before) = self.keys_to_give_back(window, cx)
        {
            window.focus(&before, cx);
        }
        self.soundboard.panel = None;
        cx.notify();
    }

    /// What gets the keys back from something that takes them now. The panel closes under
    /// what covers the window, so if that has them, whatever gets them from it.
    pub(crate) fn keys_to_give_back(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<FocusHandle> {
        match &self.soundboard.panel {
            Some(open) if open.view.read(cx).has_keys(window, cx) => {
                let message_box = || {
                    let composer = self.composer(ComposeTarget::Channel)?;
                    Some(composer.input.focus_handle(cx))
                };
                open.keys_before.clone().or_else(message_box)
            }
            _ => window.focused(cx),
        }
    }

    /// Before drawing: the panel closes with the buttons it hangs from, and under whatever
    /// covers the window, which it would be drawn over.
    pub(crate) fn settle_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let there = self.sounds_in_reach() && !self.window_covered();
        if self.sounds_open() && !there {
            self.close_sounds(window, cx);
        }
    }

    /// Something the panel shows changed.
    pub(crate) fn sounds_changed(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.soundboard.panel {
            open.view.update(cx, |panel, cx| panel.refresh(cx));
        }
    }

    pub(crate) fn retheme_sounds(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.soundboard.panel {
            let theme = self.theme;
            open.view.update(cx, |panel, cx| panel.set_theme(theme, cx));
        }
    }

    /// The Sounds button among the call's, with its panel while that's open; nothing in a
    /// call without sounds.
    pub(crate) fn render_sounds_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.client.call_sounds()?;
        let button = IconButton::new("stage-sounds", Icon::Sounds, "Sounds")
            .shortcut(KEYS)
            .toggled(self.sounds_open())
            .build(&self.theme)
            .debug_selector(|| "stage-sounds".to_owned())
            .on_click(cx.listener(|this, click, window, cx| {
                this.soundboard.toggle.clicked(popover::pressed_at(click));
                match this.soundboard.toggle.is_open() {
                    true => this.show_sound_panel(window.focused(cx), window, cx),
                    false => this.put_panel_away(window, cx),
                }
            }));
        // Over the messages; under a large picture the buttons are at the bottom.
        let above = self.watching_large();
        let (anchor, gap) = match above {
            true => (Anchor::BottomLeft, px(-6.0)),
            false => (Anchor::TopLeft, px(6.0)),
        };
        let t = self.theme;
        let panel = (self.soundboard.panel.as_ref()).map(|open| {
            // The surface is what scrolls in a low window, or that would cut its shadow off.
            let panel = div()
                .id("sounds-floating")
                .bg(t.colors.panel)
                .border_1()
                .border_color(t.colors.line)
                .rounded(px(t.radius.md))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                    this.soundboard.toggle.pressed_outside(press.position);
                    this.put_panel_away(window, cx);
                }))
                .child(open.view.clone());
            div()
                .absolute()
                .left_0()
                .map(|d| match above {
                    true => d.top_0(),
                    false => d.bottom_0(),
                })
                .child(floating(panel, anchor, point(px(0.0), gap), None))
        });
        Some(
            div()
                .relative()
                .child(button)
                .children(panel)
                .into_any_element(),
        )
    }

    /// `by` played a sound in your call: say so beside them for a moment.
    pub(crate) fn sound_played(
        &mut self,
        by: UserId,
        name: Option<SoundName>,
        cx: &mut Context<Self>,
    ) {
        let name = name.map_or("a sound".into(), |name| name.to_string().into());
        let over = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.soundboard.played.remove(&by);
                cx.notify();
            });
        });
        let played = Played { name, _over: over };
        self.soundboard.played.insert(by, played);
        cx.notify();
    }

    /// The sound `user` played a moment ago.
    pub(crate) fn just_played(&self, user: UserId) -> Option<SharedString> {
        let played = self.soundboard.played.get(&user)?;
        Some(played.name.clone())
    }

    /// The same as a sign beside them (`place` keeps its name apart).
    pub(crate) fn played_sign(&self, place: &'static str, user: UserId) -> Option<AnyElement> {
        let name = self.just_played(user)?;
        let t = self.theme;
        let color = t.colors.accent_text;
        let sign = div()
            .debug_selector(move || format!("{place}-played-{user}"))
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.caption))
            .text_color(color)
            .child(icon(Icon::Sounds, 12.0, color))
            .child(div().min_w_0().truncate().child(name));
        Some(sign.into_any_element())
    }
}
