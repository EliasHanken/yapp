//! What lies on a large picture, so that nothing around it takes its room. With the call
//! and the chat around it: its name at the bottom left, as on a tile, and its buttons at the
//! top right, which come with the pointer or the keys; Stop sharing stands there all the
//! while. Alone in the window: one bar at the bottom, which comes with the mouse or Tab and
//! goes when both rest, and in the corner what must never be out of sight: whether your
//! microphone is on, and that you share.

use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use super::your_microphone;
use crate::call_button::Tip;
use crate::keys;
use crate::sections::Part;
use crate::shell::Shell;
use crate::stage::{TileAction, TileId, named};
use crate::theme::Theme;
use crate::ui::button::danger_button;
use crate::ui::focus::keeps_focus;
use crate::ui::icon_button::IconButton;

/// How often it's looked at whether the mouse and the keys rest.
const LOOK: Duration = Duration::from_secs(1);
/// After so many looks without either, the bar goes.
const RESTS: u8 = 3;

/// The group that shows a large picture's buttons while the pointer is on it.
pub(crate) const LARGE: &str = "large-picture";

/// What the shell keeps of it.
pub(crate) struct OverPicture {
    /// Around the bar of a picture alone, and on its first button.
    bar: FocusHandle,
    first: FocusHandle,
    /// Around the buttons of a large one.
    buttons: FocusHandle,
    /// The keys are in one of those.
    has_keys: bool,
    /// The bar shows.
    shown: bool,
    /// The pointer is on the bar.
    pointed_at: bool,
    /// Looks since the mouse or a key moved.
    rested: u8,
    /// Someone looks, every [`LOOK`].
    watched: bool,
    /// Something reads the window aloud, or steers it: it finds the bar whether it's seen or
    /// not, as it can't bring what it doesn't know of.
    read: bool,
}

impl OverPicture {
    pub(crate) fn new(cx: &mut App) -> Self {
        OverPicture {
            bar: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            buttons: cx.focus_handle(),
            has_keys: false,
            shown: false,
            pointed_at: false,
            rested: 0,
            watched: false,
            read: false,
        }
    }

    /// Whether the bar is seen.
    #[cfg(test)]
    pub(super) fn bar_shows(&self) -> bool {
        self.shown
    }

    /// Whether someone still looks if it's to go.
    #[cfg(test)]
    pub(super) fn is_watched(&self) -> bool {
        self.watched
    }

    /// Whether the keys are in the bar or the buttons.
    pub(crate) fn has_keys(&self) -> bool {
        self.has_keys
    }

    /// Whether what had the keys went with the bar or the buttons.
    pub(crate) fn had_the_keys(&mut self) -> bool {
        std::mem::take(&mut self.has_keys)
    }
}

/// What lies on a large picture that isn't alone.
pub(crate) struct OnLarge {
    pub name: String,
    /// The size it arrives at, so a blurry picture can be told from a small one.
    pub size: Option<(u32, u32)>,
    /// Who watches it, where that's known.
    pub watched_by: Option<AnyElement>,
    /// They come with the pointer and the keys, in this order.
    pub buttons: Vec<AnyElement>,
    /// They stand there all the while: its sound, what it shows, one more, and its end.
    pub ends: Vec<AnyElement>,
}

impl Shell {
    /// Before each draw: whether the keys are in what lies on a picture.
    pub(crate) fn settle_over_picture(&mut self, window: &Window, cx: &mut Context<Self>) {
        let over = &mut self.over_picture;
        over.read = window.is_a11y_active();
        let around = [&over.bar, &over.buttons];
        let inside = around.iter().any(|keys| keys.contains_focused(window, cx));
        // As it was in the last frame: what goes in this one had them until now.
        over.has_keys = inside;
    }

    /// The mouse moved, or a key was pressed. Over a picture alone the bar stays, and the
    /// mouse brings it.
    pub(crate) fn stirred(&mut self, by_mouse: bool, cx: &mut Context<Self>) {
        self.over_picture.rested = 0;
        if by_mouse && self.bar_lies_on_picture() && !self.over_picture.shown {
            self.bring_bar(cx);
        }
    }

    /// Whether a picture is alone and has its bar lying on it. A game has ours over it, where
    /// no moving mouse brings it.
    fn bar_lies_on_picture(&self) -> bool {
        self.picture_alone() && self.large_game_here().is_none()
    }

    pub(super) fn bring_bar(&mut self, cx: &mut Context<Self>) {
        let over = &mut self.over_picture;
        (over.shown, over.rested, over.pointed_at) = (true, 0, false);
        cx.notify();
        if std::mem::replace(&mut over.watched, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                if !matches!(this.update(cx, Self::bar_stays), Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether the bar stays until the next look; it goes if not.
    fn bar_stays(&mut self, cx: &mut Context<Self>) -> bool {
        let in_use = self.over_picture.pointed_at || self.tile_menu.target().is_some();
        let alone = self.picture_alone();
        let over = &mut self.over_picture;
        over.rested = if in_use { 0 } else { over.rested + 1 };
        if alone && over.rested < RESTS {
            return true;
        }
        (over.shown, over.watched) = (false, false);
        cx.notify();
        false
    }

    /// Tab over a picture alone whose bar has gone: it's back, with the keys on its first
    /// button. Whether it did that.
    pub(crate) fn tab_brings_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.bar_lies_on_picture() || self.over_picture.shown {
            return false;
        }
        self.bring_bar(cx);
        window.focus(&self.over_picture.first, cx);
        true
    }

    /// On a picture alone in the window.
    pub(super) fn render_on_picture_alone(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let bar = self.over_picture.shown || self.over_picture.read;
        let bar = bar.then(|| self.render_bar_alone(cx));
        [self.render_corner()].into_iter().chain(bar).collect()
    }

    /// What you send, in the corner: small, and never gone.
    fn render_corner(&self) -> AnyElement {
        let t = self.theme;
        div()
            .debug_selector(|| "picture-corner".into())
            .absolute()
            .top(Theme::space(3))
            .right(Theme::space(3))
            .rounded(px(t.radius.sm))
            .bg(t.colors.bg.opacity(0.85))
            .text_size(px(t.size.small))
            .flex()
            .items_center()
            .children(your_microphone::render(&self.client, &t))
            .children(self.render_small_sign())
            .into_any_element()
    }

    /// Your microphone, your camera, the sound, the end of what you share, how close you are
    /// to theirs, and the way back:
    /// always in this order, so each is where it was.
    fn render_bar_alone(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let theirs = match self.large_tile().and_then(|id| self.brings(id)) {
            Some(tile) if tile.volume.is_some() => Some(tile.id.whose()),
            _ => None,
        };
        let closer = match self.large_tile() {
            Some(TileId::Share(share)) => self.closer_buttons(share, cx),
            _ => Vec::new(),
        };
        let sound = self.your_sound_switch();
        let stop = self.stop_yours("full-screen-stop", cx);
        let (glyph, words) = named(TileAction::TheRestToo);
        let back = IconButton::new("everything-back", glyph, words)
            .shortcut(keys::CLOSE.shown())
            .build(&t)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_only_picture(cx)));
        let bar = div()
            .id("full-screen-bar")
            .debug_selector(|| "full-screen-bar".into())
            .role(Role::Toolbar)
            .aria_label("The call")
            .track_focus(&self.over_picture.bar)
            .map(keeps_focus)
            .occlude()
            .when(!self.over_picture.shown, |d| d.opacity(0.0))
            // A move says that the pointer is here. That it's hovered isn't enough: after it
            // left the window, each draw looks for it where it was last.
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                // Seen before it can be pressed, wherever the pointer comes in.
                this.stirred(true, cx);
                this.over_picture.pointed_at = true;
            }))
            .on_hover(cx.listener(|this, on: &bool, _, _| {
                this.over_picture.pointed_at &= *on;
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .p(px(6.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg.opacity(0.92))
            .shadow_md()
            .child(
                self.render_microphone("full-screen-voice", Tip::Tooltip, cx)
                    .track_focus(&self.over_picture.first),
            )
            .children(self.camera_button_in("full-screen-camera", Tip::Tooltip, cx))
            .children(theirs.map(|user| self.render_share_volume_button(user, cx)))
            .children(sound.map(|s| self.render_sound_switch("full-screen-sound", &s, cx)))
            .children(stop)
            .children(closer)
            .child(back)
            .child(self.toast_room.keeps_off(Part::Shell));
        div()
            .absolute()
            .bottom(Theme::space(4))
            .left(Theme::space(3))
            .right(Theme::space(3))
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element()
    }

    /// The end of what you share, in a picture's bar.
    pub(crate) fn stop_yours(
        &self,
        at: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let words = self.your_sign()?.stop?;
        Some(
            danger_button(at, words, &self.theme)
                .debug_selector(move || at.into())
                .flex_none()
                .py(px(3.0))
                .on_click(cx.listener(|this, _, _, cx| this.stop_all_yours(cx))),
        )
    }

    /// What lies on a large picture with the rest around it.
    pub(crate) fn render_on_large(&self, on: OnLarge) -> [AnyElement; 2] {
        let t = self.theme;
        let c = t.colors;
        let backed = || div().rounded(px(t.radius.sm)).bg(c.bg.opacity(0.9));
        let size = on.size.map(|(width, height)| {
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_color(c.muted)
                .child(format!("{width} × {height}"))
        });
        let label = backed()
            .debug_selector(|| "large-name".into())
            .absolute()
            .left(Theme::space(2))
            .bottom(Theme::space(2))
            .max_w(gpui::relative(0.7))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .py(px(2.0))
            .text_size(px(t.size.small))
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(on.name)),
            )
            .children(on.watched_by)
            .children(size);
        // A menu opened from one of them keeps them in sight.
        let shows = self.over_picture.has_keys || self.tile_menu.target().is_some();
        // Not seen, they can't be pressed either: a pointer on them is on the picture.
        let come = backed()
            .flex()
            .gap(px(2.0))
            .when(!shows, |d| {
                d.opacity(0.0).group_hover(LARGE, |s| s.opacity(1.0))
            })
            .children(on.buttons);
        let buttons = div()
            .id("large-buttons")
            .debug_selector(|| "large-buttons".into())
            .track_focus(&self.over_picture.buttons)
            .map(keeps_focus)
            // A double-click on a button isn't one on the picture.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .top(Theme::space(2))
            .right(Theme::space(2))
            .flex()
            .gap(px(4.0))
            .child(come)
            .children(on.ends.into_iter().map(|one| backed().child(one)));
        [label.into_any_element(), buttons.into_any_element()]
    }

    /// The button that makes the share of `user` shown large do `action`, as its menu has it.
    pub(crate) fn render_large_button(
        &self,
        id: &'static str,
        tile: TileId,
        action: TileAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, words) = named(action);
        let button = IconButton::new(id, glyph, words);
        let button = match action {
            TileAction::StopSharing => button.tint(self.theme.colors.danger),
            TileAction::OnlyThis => button.shortcut(keys::ONLY_PICTURE.shown()),
            TileAction::Back => button.shortcut(keys::CLOSE.shown()),
            _ => button,
        };
        button
            .build(&self.theme)
            .on_click(
                cx.listener(move |this, _, window, cx| this.tile_does(tile, action, window, cx)),
            )
            .into_any_element()
    }
}
