//! How loud the sound of someone's share is for you: a slider in their menu while you watch
//! it, and that menu on the share itself: a right-click, or the Menu key on its tile, and a
//! button where it's enlarged. The choice is client-core's
//! ([`yapp_client_core::call::ShareVolume`]), for you alone and on this device.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, div,
};
use yapp_client_core::call::ShareVolume;
use yapp_domain::UserId;

use crate::icons::Icon;
use crate::person_menu::{MenuPlace, PersonAction};
use crate::shell::Shell;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{MenuItem, MenuSlider, Scale, ShowMenu};

/// Whether it steps back while someone talks: in its menu, and in Settings › Voice.
pub(crate) const QUIETER: &str = "Quieter while people talk";

/// Its usual is where it begins ([`ShareVolume::default`]).
const SCALE: Scale = Scale {
    most: 100,
    step: 5,
    usual: 70,
};

/// The slider, at `volume`.
pub(crate) fn slider(volume: ShareVolume) -> MenuSlider<PersonAction> {
    let percent = volume.percent();
    MenuSlider::new(
        "Their share's sound",
        glyph(volume),
        SCALE,
        percent,
        |percent| PersonAction::ShareVolume(ShareVolume::new(percent)),
    )
}

/// The rows of someone's share you watch: how loud it is for you, and whether every share
/// gets `quieter` while people talk.
pub(crate) fn actions(volume: ShareVolume, quieter: bool) -> [PersonAction; 2] {
    [
        PersonAction::ShareVolume(volume),
        PersonAction::QuieterShares(!quieter),
    ]
}

/// [`QUIETER`], ticked if choosing it would turn it off.
pub(crate) fn quieter_item(turn_on: bool) -> MenuItem<PersonAction> {
    MenuItem::new(PersonAction::QuieterShares(turn_on), QUIETER).checked(!turn_on)
}

fn glyph(volume: ShareVolume) -> Icon {
    match volume.percent() {
        0 => Icon::Silent,
        1..=50 => Icon::Quieter,
        _ => Icon::Voice,
    }
}

impl Shell {
    /// `share`, the tile of a share of `user` that you watch, with their menu.
    pub(crate) fn share_with_menu(
        &self,
        share: Stateful<Div>,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let place = MenuPlace::Share(user);
        self.with_right_click(share, user, cx)
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(this.person_in_call(user), place, window, cx)
            }))
            .children(self.render_person_menu(place, cx))
    }

    /// `share`, with the menu of `user`, whose it is, on a right-click.
    pub(crate) fn with_right_click(
        &self,
        share: Stateful<Div>,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        share.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press, window, cx| {
                cx.stop_propagation();
                this.open_person_menu(this.person_in_call(user), press, window, cx)
            }),
        )
    }

    /// Where the share of `user` is enlarged: a button that says how loud it is for you, and
    /// opens their menu, where that's set.
    pub(crate) fn render_share_volume_button(
        &self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = MenuPlace::Share(user);
        let volume = self.client.share_volume(user);
        let says = format!("{} % for you", volume.percent());
        let button = IconButton::new("share-volume", glyph(volume), "Sound of this share");
        div()
            .relative()
            .child(
                button
                    .words(says.clone())
                    .hint(format!("Sound of this share: {says}"))
                    .build(&self.theme)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.person_keyed(this.person_in_call(user), place, window, cx)
                    })),
            )
            .children(self.render_person_menu(place, cx))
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
