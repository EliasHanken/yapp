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
use crate::shell::Shell;
use crate::stage::{MenuOf, TileId};
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{MenuSlider, Opener, Scale};

/// Its usual is where it begins ([`ShareVolume::default`]).
const SCALE: Scale = Scale {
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

fn glyph(volume: ShareVolume) -> Icon {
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
        let menu = by_it.then(|| self.brings(TileId::Share(user))).flatten();
        let menu = menu.and_then(|tile| self.render_tile_menu(&tile, cx));
        let button = IconButton::new("share-volume", glyph(volume), "Sound of this share");
        div()
            .relative()
            .child(
                button
                    .words(says.clone())
                    .hint(format!("Sound of this share: {says}"))
                    .build(&self.theme)
                    .on_click(cx.listener(move |this, click, window, cx| {
                        if let Some(tile) = this.brings(TileId::Share(user)) {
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
