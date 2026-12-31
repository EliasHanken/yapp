//! How loud the sound of someone's share is for you: a slider in their menu while you watch
//! it, and in the share's own (`stage/tile_menu.rs`), which a button opens where it's
//! enlarged. The choice is client-core's
//! ([`yapp_client_core::call::ShareVolume`]), for you alone and on this device.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div,
};
use yapp_client_core::call::ShareVolume;
use yapp_domain::UserId;

use crate::icons::Icon;
use crate::person_menu::PersonAction;
use crate::shell::Shell;
use crate::stage::{MenuOf, TileId};
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{Edge, MenuItem, MenuSlider, Opener, Scale};

/// Whether it steps back while someone talks: in its menu, and in Settings › Voice.
pub(crate) const QUIETER: &str = "Quieter while people talk";

/// Its usual is where it begins ([`ShareVolume::default`]).
const SCALE: Scale = Scale {
    least: 0,
    most: 100,
    step: 5,
    usual: 70,
};

/// The slider, at `volume`; moving it chooses `action`.
pub(crate) fn slider<A: 'static>(
    volume: ShareVolume,
    action: impl Fn(ShareVolume) -> A + 'static,
) -> MenuSlider<A> {
    let percent = volume.percent();
    MenuSlider::new(
        "Their share's sound",
        glyph(volume),
        SCALE,
        percent,
        move |percent| action(ShareVolume::new(percent)),
    )
}

/// The rows of someone's share you watch, in their own menu: how loud it is for you, and whether every share
/// gets `quieter` while people talk.
pub(crate) fn actions(volume: ShareVolume, quieter: bool) -> [PersonAction; 2] {
    [
        PersonAction::ShareVolume(volume),
        PersonAction::QuieterShares(!quieter),
    ]
}

/// [`QUIETER`], which chooses `action`; ticked if that would turn it off.
pub(crate) fn quieter_item<A>(turn_on: bool, action: A) -> MenuItem<A> {
    MenuItem::new(action, QUIETER).checked(!turn_on)
}

pub(crate) fn glyph(volume: ShareVolume) -> Icon {
    match volume.percent() {
        0 => Icon::Silent,
        1..=50 => Icon::Quieter,
        _ => Icon::Voice,
    }
}

impl Shell {
    /// Where the share of `user` is enlarged: a button that says how loud it is for you, and
    /// opens their menu, where that's set.
    pub(crate) fn render_share_volume_button(
        &self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let volume = self.client.share_volume(user);
        let says = format!("{} % for you", volume.percent());
        let by_it = self.tile_menu.opener() == Some(Opener::Button);
        let menu = by_it
            .then(|| self.brings(TileId::Share(user.into())))
            .flatten();
        let menu = menu.and_then(|tile| {
            // Alone in the window, the button is at its bottom.
            let edge = if tile.alone {
                Edge::RightAbove
            } else {
                Edge::Right
            };
            self.render_tile_menu_along(edge, &tile, cx)
        });
        let button = IconButton::new("share-volume", glyph(volume), "Sound of this share");
        div()
            .relative()
            .child(
                button
                    .words(says.clone())
                    .hint(format!("Sound of this share: {says}"))
                    .build(&self.theme)
                    .on_click(cx.listener(move |this, click, window, cx| {
                        if let Some(tile) = this.brings(TileId::Share(user.into())) {
                            let of = MenuOf::tile(&tile);
                            this.tile_menu.button_clicked(of, click, window, cx);
                        }
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_begins_at_its_usual() {
        assert_eq!(SCALE.usual, ShareVolume::default().percent());
        assert_eq!(SCALE.most, ShareVolume::FULL.percent());
    }
}

#[cfg(test)]
mod shell_tests;
