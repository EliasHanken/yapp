//! Watching shares in your call (M2b slice 3), as plain decisions the stage draws:
//! which shares get a tile, which one fills the main area, and how a share is named.
//! Watching is on demand (M2b decision 1): a share's tile shows who shares, and its
//! video starts only once you open it. The tiles themselves are drawn as every shared
//! thing's are (`stage/shared_tile.rs`); here is an opened share enlarged to fill the main
//! area. The frames themselves are `share_video.rs`'s.
//!
//! Your own share has a tile too (issue #113), drawn from what you capture (never
//! received back), at the size and rate it is shown and only while it is on screen
//! ([`your_preview`]). You can hide it; that's kept on this device, and the tile stays in
//! its place, grey, with Show and Stop sharing on it. A share that captures this app
//! itself isn't drawn: it would show itself, smaller and smaller, without end.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{PreviewSize, ScreenShare, ShareId, ShareTarget, SoundOf, TileSize};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareKind, ShareSlot};

use crate::pop_out::Target;
use crate::share::{Another, is_being_picked};
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::stage::{Detail, TileAction, TileId, pop_out_button, said_over};
use crate::theme::Theme;
use crate::watch_and_talk::over_picture::{LARGE, OnLarge};
use crate::watchers::render_beside;

pub(crate) mod closer;

/// The most pixels your own share is drawn with on its tile, each way: a tile is for
/// seeing that it goes out, and what. Enlarged, it's drawn at the size it has there.
const MOST_ON_A_TILE: (f32, f32) = (1280.0, 720.0);

/// A share in your call, as its tile on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShareTile {
    pub id: ShareId,
    pub kind: Option<ShareKind>,
    /// You opened it: its video is received and shown. Your own is open unless you hid it.
    pub watching: bool,
    /// Your own share, drawn from what you capture.
    pub yours: bool,
    /// You blocked them: it can't be opened.
    pub blocked: bool,
    /// Your own, which you're still picking in the system's picker.
    pub picking: bool,
    /// Someone else's, which they say has sound now.
    pub with_sound: bool,
}

/// Others' shares on your call's stage: of everyone in it who shares but you (yours are
/// [`your_tile`]), in the call's order, and the second of one person after their first.
pub(crate) fn share_tiles(
    people: &[VoiceStateDto],
    me: UserId,
    watched: &HashSet<ShareId>,
    blocked: impl Fn(UserId) -> bool,
) -> Vec<ShareTile> {
    people
        .iter()
        .filter(|seat| seat.user_id != me)
        .flat_map(|seat| {
            let both = ShareId::both(seat.user_id).into_iter();
            both.filter_map(|id| Some((id, seat.share(id.slot)?)))
        })
        .map(|(id, share)| ShareTile {
            id,
            kind: share.kind,
            watching: watched.contains(&id),
            yours: false,
            blocked: blocked(id.user),
            picking: false,
            with_sound: share.sound,
        })
        .collect()
}

/// What your share of `target` is, for whatever names it to you: the tile and the line at the
/// top say the same. The system's picker doesn't tell, but its `sound` does: only a whole screen
/// has the computer's, and where shares can have one (`sounds`), what has none is a window.
pub(crate) fn kind_of_yours(
    target: ShareTarget,
    sound: Option<&SoundOf>,
    sounds: bool,
) -> Option<ShareKind> {
    target.kind().or(match sound {
        Some(SoundOf::Computer) => Some(ShareKind::Screen),
        Some(SoundOf::App(_)) => Some(ShareKind::Window),
        None => sounds.then_some(ShareKind::Window),
    })
}

/// The tile of your own share `id` on your call's stage, while it is on: not drawn if
/// you've `hidden` it, but still there. `kind`: [`kind_of_yours`].
pub(crate) fn your_tile(
    share: &ScreenShare,
    kind: Option<ShareKind>,
    id: ShareId,
    hidden: bool,
) -> Option<ShareTile> {
    let ScreenShare::On(_) = share else {
        return None;
    };
    Some(ShareTile {
        id,
        kind,
        watching: !hidden,
        yours: true,
        blocked: false,
        picking: false,
        with_sound: false,
    })
}

/// Your own share, as its tile is named.
pub(crate) fn your_share_name(kind: Option<ShareKind>, slot: ShareSlot) -> String {
    format!("Your {}", what_it_is(kind, slot))
}

/// "screen", "second window"; "share" where they picked in the system's picker, which
/// doesn't say.
pub(crate) fn what_it_is(kind: Option<ShareKind>, slot: ShareSlot) -> &'static str {
    match (kind, slot) {
        (Some(ShareKind::Screen), ShareSlot::First) => "screen",
        (Some(ShareKind::Window), ShareSlot::First) => "window",
        (Some(ShareKind::Other) | None, ShareSlot::First) => "share",
        (Some(ShareKind::Screen), ShareSlot::Second) => "second screen",
        (Some(ShareKind::Window), ShareSlot::Second) => "second window",
        (Some(ShareKind::Other) | None, ShareSlot::Second) => "second share",
    }
}

/// Where your own share, or your own camera, is on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Drawn {
    /// Its tile on the stage, this big (in the window's points).
    Tile(f32, f32),
    /// Filling the main area, this big.
    Enlarged(f32, f32),
}

/// Frames a second of your own share on its tile: enough to see it move, at little
/// cost. Enlarged, it is drawn at [`ENLARGED_FPS`], to look closely at what goes out.
const TILE_FPS: u32 = 15;
const ENLARGED_FPS: u32 = 30;

/// How big, and how often, to draw your own share where it is `drawn` on a screen of
/// `scale` pixels a point. None while it isn't on screen, or if it would show itself.
pub(crate) fn your_preview(
    drawn: Option<Drawn>,
    shows_this_app: bool,
    scale: f32,
) -> Option<PreviewSize> {
    if shows_this_app {
        return None;
    }
    let pixels = |points: f32| (points * scale).round().max(2.0);
    let (width, height, fps) = match drawn? {
        Drawn::Tile(width, height) => {
            // Smaller both ways alike, so it keeps the tile's shape.
            let (wide, high) = (pixels(width), pixels(height));
            let fits = (MOST_ON_A_TILE.0 / wide)
                .min(MOST_ON_A_TILE.1 / high)
                .min(1.0);
            ((wide * fits).round(), (high * fits).round(), TILE_FPS)
        }
        Drawn::Enlarged(width, height) => (pixels(width), pixels(height), ENLARGED_FPS),
    };
    Some(PreviewSize {
        width: width as u32,
        height: height as u32,
        fps,
    })
}

/// The same for your own camera. It's you, moving: at a share's few frames a second your
/// tile would look as if the camera lagged.
pub(crate) fn your_camera_preview(drawn: Option<Drawn>, scale: f32) -> Option<PreviewSize> {
    let size = your_preview(drawn, false, scale)?;
    Some(PreviewSize {
        fps: ENLARGED_FPS,
        ..size
    })
}

/// What your tile says in place of the picture: why it shows none, if it doesn't draw
/// your share.
/// `small`: on a tile, among its buttons and labels.
pub(crate) fn your_tile_note(shows_this_app: bool, small: bool) -> Option<&'static str> {
    shows_this_app.then_some(match small {
        true => "Others see it. Not shown here.",
        false => "Others see it. Not shown here, where it would show itself over and over.",
    })
}

/// The share filling the main area: the one you enlarged (`wanted`), while it is still
/// on the stage and watched. Otherwise none, and the stage is back in its place.
pub(crate) fn enlarged(wanted: Option<ShareId>, tiles: &[ShareTile]) -> Option<ShareId> {
    let wanted = wanted?;
    tiles
        .iter()
        .any(|tile| tile.id == wanted && tile.watching)
        .then_some(wanted)
}

/// A share by whose it is: "Ada's screen", "Ada's second window".
pub(crate) fn share_name(name: &str, kind: Option<ShareKind>, slot: ShareSlot) -> String {
    format!("{name}'s {}", what_it_is(kind, slot))
}

/// Whether `share` is on the call's own screen: the conversation `open` is your
/// call on this device (`here`), and its stage isn't `folded` away, or the share is
/// `enlarged`.
pub(crate) fn in_view(
    share: ShareId,
    open: Option<ChannelId>,
    here: Option<ChannelId>,
    folded: Option<ChannelId>,
    enlarged: Option<ShareId>,
) -> bool {
    open.is_some_and(|open| here == Some(open) && (folded != Some(open) || enlarged == Some(share)))
}

impl Shell {
    /// The shares on the stage of `people`'s call, which is yours: your own first.
    pub(crate) fn share_tiles_in(&self, people: &[VoiceStateDto]) -> Vec<ShareTile> {
        let me = self.client.user_id();
        let blocked = |user| self.client.is_blocked(user);
        let others = share_tiles(people, me, &self.client.watched_shares(), blocked);
        self.your_tiles().chain(others).collect()
    }

    /// What your share of `target` in `slot` is ([`kind_of_yours`]).
    pub(crate) fn your_kind(&self, slot: ShareSlot, target: ShareTarget) -> Option<ShareKind> {
        // The second has no sound, so nothing is known by it.
        let first = !slot.is_second();
        let sound = self.client.your_share_sound().filter(|_| first);
        let sounds = first && self.client.share_support().system_audio;
        kind_of_yours(target, sound.as_ref().map(|sound| &sound.of), sounds)
    }

    /// The tile of your own share in `slot`, while it is on, or you pick it beside the other.
    fn your_tile(&self, slot: ShareSlot) -> Option<ShareTile> {
        if is_being_picked(&self.client, slot) {
            return Some(ShareTile {
                id: ShareId::new(self.client.user_id(), slot),
                kind: None,
                watching: false,
                yours: true,
                blocked: false,
                picking: true,
                with_sound: false,
            });
        }
        let share = self.client.your_share(slot);
        your_tile(
            &share,
            share
                .target()
                .and_then(|target| self.your_kind(slot, target)),
            ShareId::new(self.client.user_id(), slot),
            self.your_share_hidden[slot.index()],
        )
    }

    fn your_tiles(&self) -> impl Iterator<Item = ShareTile> {
        (ShareSlot::BOTH.into_iter()).filter_map(|slot| self.your_tile(slot))
    }

    /// The shares whose pictures are kept: those you watch, and your own unless you've
    /// hidden them.
    fn drawn_shares(&self) -> HashSet<ShareId> {
        let mut drawn = self.client.watched_shares();
        let yours = self.your_tiles().filter(|tile| tile.watching);
        drawn.extend(yours.map(|tile| tile.id));
        drawn
    }

    /// Have your own shares drawn, each at the size and rate it is shown now, or not at all
    /// while it is off screen: so nothing while the window can't be seen either. And say how
    /// large others' are shown, as whoever shares sends no more than somebody can use.
    pub(crate) fn follow_your_preview(&self, window: &Window) {
        self.client
            .show_their_shares(self.their_shares_shown(window));
        for slot in ShareSlot::BOTH {
            let preview = self.preview_of(slot, window);
            self.client.show_share(slot, preview);
        }
    }

    /// At the top of the main area: why a share you watch is less sharp than it was, until you
    /// close that, or the share.
    pub(crate) fn render_smaller_note(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let share = self.share_made_smaller?;
        if !self.client.watched_shares().contains(&share) {
            // Opened again, it starts afresh.
            self.share_made_smaller = None;
            return None;
        }
        let name = self.name_in_call(share.user);
        let note = format!(
            "{name}'s screen is less sharp now: the connection couldn't keep up with the larger \
             picture. To try it again, close their screen and open it again."
        );
        let close = |this: &mut Self| this.share_made_smaller = None;
        Some(self.render_note_bar("share-made-smaller", note, cx, close))
    }

    /// Others' shares in sight in this window, and how large in pixels. One in a window of its
    /// own isn't drawn here, and is told of by `pop_outs_ask`.
    fn their_shares_shown(&self, window: &Window) -> Vec<(ShareId, TileSize)> {
        if !window.visibility().is_visible() {
            return Vec::new();
        }
        let pixels = |points: f32| (points * window.scale_factor()).round() as u32;
        let watched = self.client.watched_shares().into_iter();
        let here = watched.filter(|id| !self.pop_outs.has(Target::Share(*id)));
        let drawn = here.filter_map(|id| {
            let (Drawn::Tile(width, height) | Drawn::Enlarged(width, height)) =
                self.share_drawn(id, window)?;
            let size = TileSize {
                width: pixels(width),
                height: pixels(height),
            };
            Some((id, size))
        });
        drawn.collect()
    }

    /// Where the picture of the share `id` is, if it's in sight.
    fn share_drawn(&self, id: ShareId, window: &Window) -> Option<Drawn> {
        if self.enlarged_share_here().is_some_and(|tile| tile.id == id) {
            let size = window.viewport_size();
            return Some(Drawn::Enlarged(
                f32::from(size.width),
                f32::from(size.height),
            ));
        }
        let tile = self.stage_look.shown.of(TileId::Share(id));
        let (width, height) = tile.filter(|_| self.call_tiles_in_view())?;
        Some(Drawn::Tile(width, height))
    }

    fn preview_of(&self, slot: ShareSlot, window: &Window) -> Option<PreviewSize> {
        if !window.visibility().is_visible() {
            return None;
        }
        let id = ShareId::new(self.client.user_id(), slot);
        let hidden = self.your_tile(slot).is_none_or(|tile| !tile.watching);
        let drawn = match self.share_drawn(id, window) {
            Some(Drawn::Tile(..)) if hidden => None,
            drawn => drawn,
        };
        let shows_this_app = self.client.your_share_shows_this_app(slot);
        your_preview(drawn, shows_this_app, window.scale_factor())
    }

    /// Hide your own share in `slot` from yourself, or show it again (from its grey tile);
    /// the first's is kept on this device, and a second begins as that. Showing it only draws
    /// it for you again: what's captured is as it was.
    pub(crate) fn hide_your_share(
        &mut self,
        slot: ShareSlot,
        hidden: bool,
        cx: &mut Context<Self>,
    ) {
        self.your_share_hidden[slot.index()] = hidden;
        if slot == ShareSlot::First {
            self.client.hide_your_share(hidden);
        }
        self.forget_unwatched_videos(cx);
        cx.notify();
    }

    /// The share filling the main area now: one you enlarged in the open conversation's
    /// call, while you're in it on this device and still watch it.
    pub(crate) fn enlarged_share_here(&self) -> Option<ShareTile> {
        let channel = self.channel?;
        if self.client.voice_here() != Some(channel) {
            return None;
        }
        let tiles = self.share_tiles_in(&self.client.voice_in(channel));
        let share = enlarged(self.enlarged_share, &tiles)?;
        tiles.into_iter().find(|tile| tile.id == share)
    }

    /// A share by whose it is ("Ada's screen", "Your screen").
    pub(crate) fn share_title(&self, tile: ShareTile) -> String {
        if tile.yours {
            return your_share_name(tile.kind, tile.id.slot);
        }
        let name = crate::calls::person_name(self.client.known_user(tile.id.user).as_ref());
        share_name(&name, tile.kind, tile.id.slot)
    }

    /// Start receiving `share`. It opens on its tile, showing nothing old: what
    /// was left of an earlier share of theirs goes (client-core may not have said yet
    /// that it ended).
    pub(crate) fn open_share(&mut self, share: ShareId, cx: &mut Context<Self>) {
        if self.enlarged_share == Some(share) {
            self.enlarged_share = None;
        }
        self.share_videos.forget(share, cx);
        self.client.watch_share(share);
        cx.notify();
    }

    /// Stop receiving `share`, and let go of its last picture.
    pub(crate) fn close_share(&mut self, share: ShareId, cx: &mut Context<Self>) {
        if self.client.watched_shares().contains(&share) {
            self.leaves_share(share);
        }
        self.client.unwatch_share(share);
        if self.enlarged_share == Some(share) {
            self.enlarged_share = None;
        }
        self.forget_unwatched_videos(cx);
        cx.notify();
    }

    /// Drop the pictures of shares no longer watched, and give their images back to GPUI.
    /// One no longer watched isn't enlarged either, so it doesn't fill the main area by
    /// itself if it's opened again later.
    pub(crate) fn forget_unwatched_videos(&mut self, cx: &mut Context<Self>) {
        let watched = self.drawn_shares();
        if self
            .enlarged_share
            .is_some_and(|share| !watched.contains(&share))
        {
            self.enlarged_share = None;
        }
        self.stage_look.only_watched(&watched);
        self.share_videos.keep_only(&watched, cx);
    }

    /// A new picture of `share` is waiting. Taken and drawn only while the share
    /// is on screen: otherwise it waits, and the app isn't redrawn for every frame of a
    /// share nobody is looking at (client-core says so again now and then, so it shows
    /// up to date once you look).
    pub(crate) fn share_frame_came(&mut self, share: ShareId, cx: &mut Context<Self>) {
        if self.take_share_frame(share, cx) {
            cx.notify();
        }
    }

    /// Take the pictures that waited while their shares were out of view, now that they
    /// may be in it again (a still screen may send no new one for a long time).
    /// Also lets go of shares no longer watched: client-core stops watching an ended
    /// share on its own, without an event of its own.
    pub(crate) fn catch_up_share_videos(&mut self, cx: &mut Context<Self>) {
        self.forget_unwatched_videos(cx);
        for share in self.drawn_shares() {
            self.take_share_frame(share, cx);
        }
    }

    /// Take the waiting picture of `share` if it is on screen: on the
    /// stage of your call, open here and not folded away, or enlarged. Its video draws
    /// it; returns whether the shell must draw too, as it's the share's first, or the large
    /// one's in another size.
    fn take_share_frame(&mut self, share: ShareId, cx: &mut Context<Self>) -> bool {
        let in_view = in_view(
            share,
            self.channel,
            self.client.voice_here(),
            self.stage_folded,
            self.enlarged_share,
        );
        let frame = match in_view {
            true => self.client.share_frame(share),
            // Elsewhere it's in the corner of the page, or now and then in your call's box.
            false => match self.picture_for_corner(share, cx) {
                Ok(frame) => frame,
                Err(()) => self.picture_for_card(share, cx),
            },
        };
        let Some(frame) = frame else {
            return false;
        };
        let before = self.share_videos.size(share, cx);
        let first = self.share_videos.put(share, frame, cx);
        // Large, it says its size, and shows whole again in another shape.
        let large = self.enlarged_share == Some(share);
        first || large && self.share_videos.size(share, cx) != before
    }

    /// Fill the main area with `share` (`None`: back to the stage).
    pub(crate) fn enlarge_share(&mut self, share: Option<ShareId>, cx: &mut Context<Self>) {
        if share.is_some() {
            self.makes_room_in_the_call();
        }
        self.enlarged_share = share;
        self.large_press = Default::default();
        self.closer.whole();
        cx.notify();
    }

    /// The video of `share`, called `title`, or what's showing until it arrives.
    pub(crate) fn render_share_video(
        &self,
        share: ShareId,
        yours: bool,
        title: &str,
        small: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let shows_this_app = yours && self.client.your_share_shows_this_app(share.slot);
        let video = self.share_videos.draw(share, Fit::Whole, cx);
        let waiting = match (video, yours) {
            (Some(video), _) if !shows_this_app => return video.into_any_element(),
            (_, true) => your_tile_note(shows_this_app, small)
                .unwrap_or_default()
                .to_owned(),
            (_, false) => format!("Connecting to {title}…"),
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(Theme::space(3))
            // Clear of what a tile has over its label.
            .when(small && shows_this_app, |d| d.pb(px(40.0)))
            .text_center()
            .text_size(px(match small {
                true => t.size.caption,
                false => t.size.small,
            }))
            .text_color(c.muted)
            .child(div().min_w_0().child(waiting))
            .into_any_element()
    }

    /// An opened share filling the main area: its video, whose it is, and Shrink (or
    /// Escape) and Stop watching; for your own, Hide for me and Stop sharing.
    pub(crate) fn render_enlarged_share(
        &self,
        tile: ShareTile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let title = self.share_title(tile);
        let view = div()
            .id("enlarged-share")
            .debug_selector(|| "enlarged-share".into());
        let id = TileId::Share(tile.id);
        let brings = self.brings(id);
        let view = match &brings {
            Some(tile) => self.large_with_menu(view, tile, cx),
            None => view,
        };
        let described = brings.as_ref().and_then(|tile| tile.described());
        let switches = brings.as_ref().is_some_and(|tile| tile.switches);
        let alone = self.picture_alone();
        let said = brings.as_ref().filter(|_| !alone);
        let said = said.and_then(|tile| said_over(8.0, tile, &t));
        let sound = brings.as_ref().and_then(|tile| tile.sound.clone());
        let sound = sound.map(|sound| {
            let button = self.render_sound_switch("share-sound", &sound.icon_alone(), cx);
            button.into_any_element()
        });
        let pops_out = brings.as_ref().filter(|tile| tile.pop_out_button());
        let pops_out = pops_out.map(|tile| {
            let button = pop_out_button("share-pop-out", tile).build(&t);
            let button = button.on_click(cx.listener(move |this, _, window, cx| {
                this.tile_does(id, TileAction::PopOut, window, cx)
            }));
            button.into_any_element()
        });
        let watched_by = brings.and_then(|tile| tile.watched_by);
        let room = div()
            .id("large-room")
            .relative()
            .group(LARGE)
            .size_full()
            .when(!alone, |d| d.rounded(px(t.radius.md)))
            .overflow_hidden()
            .bg(c.rail);
        let video = self.render_share_video(tile.id, tile.yours, &title, false, cx);
        let room = self.render_closer(room, tile.id, video, cx);
        let on_it = (!alone).then(|| {
            let closer = self.closer_buttons(tile.id, cx);
            let mut button = |name, action| self.render_large_button(name, id, action, cx);
            let put_away = match tile.yours {
                true => TileAction::Hide,
                false => TileAction::StopWatching,
            };
            let buttons = [
                button("only-picture", TileAction::OnlyThis),
                button("share-shrink", TileAction::Back),
                button("share-close", put_away),
            ];
            let another = tile.yours && self.another_share() == Some(Another::Offered);
            let ends = [
                sound,
                switches.then(|| button("share-switch", TileAction::Switch)),
                another.then(|| button("share-another", TileAction::ShareAnother)),
                (tile.yours).then(|| button("share-stop", TileAction::StopSharing)),
            ];
            let volume = (!tile.yours && !tile.id.slot.is_second())
                .then(|| self.render_share_volume_button(tile.id.user, cx));
            self.render_on_large(OnLarge {
                name: title.clone(),
                // Not of your own: it is drawn at the size shown here.
                size: (self.share_videos.size(tile.id, cx)).filter(|_| !tile.yours),
                watched_by: (watched_by.as_ref())
                    .and_then(|by| render_beside(by, tile.yours, Detail::All, &t)),
                buttons: (closer.into_iter().chain(volume).chain(pops_out))
                    .chain(buttons)
                    .collect(),
                ends: ends.into_iter().flatten().collect(),
            })
        });
        view.role(Role::Region)
            .aria_label(SharedString::from(title.clone()))
            .when_some(described, |d, words| d.aria_description(words))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .child(
                div()
                    .id("large-picture")
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::large_pressed))
                    .debug_selector(|| "large-picture".into())
                    .flex_1()
                    .min_h_0()
                    .when(!alone, |d| d.p(Theme::space(3)))
                    .child(
                        room.child(self.over_picture(TileId::Share(tile.id), Fit::Whole, cx))
                            .children(on_it.into_iter().flatten())
                            .children(said),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use yapp_client_core::call::ShareTarget;
    use yapp_protocol::share::ShareDto;

    use super::*;

    fn seat(user: UserId, sharing: Option<Option<ShareKind>>) -> VoiceStateDto {
        VoiceStateDto {
            user_id: user,
            channel_id: ChannelId::new(),
            self_mute: false,
            self_deaf: false,
            sharing: sharing.map(|kind| ShareDto {
                kind,
                since: time::OffsetDateTime::UNIX_EPOCH,
                sound: false,
            }),
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }
    }

    const ON: ScreenShare = ScreenShare::On(ShareTarget::Screen(1));
    const SCREEN: Option<ShareKind> = Some(ShareKind::Screen);

    #[test]
    fn what_you_share_is_known_by_what_you_picked_or_by_its_sound() {
        let (films, computer) = (SoundOf::App(Some("Films".into())), SoundOf::Computer);
        let window = Some(ShareKind::Window);
        let picked = ShareTarget::SystemPicker;
        for (target, sound, sounds, kind) in [
            // Whatever its sound, or none: a screen is never called a window.
            (ShareTarget::Screen(1), None, true, SCREEN),
            (ShareTarget::Window(1), Some(&computer), true, window),
            (picked, Some(&computer), true, SCREEN),
            (picked, Some(&films), true, window),
            (picked, None, true, window),
            (picked, None, false, None),
        ] {
            assert_eq!(
                kind_of_yours(target, sound, sounds),
                kind,
                "{target:?} {sound:?}"
            );
        }
    }

    #[test]
    fn your_own_share_gets_a_tile_while_it_is_on_unless_you_hid_it() {
        let me = UserId::new();
        assert_eq!(
            your_tile(&ON, SCREEN, me.into(), false),
            Some(ShareTile {
                id: me.into(),
                kind: Some(ShareKind::Screen),
                watching: true,
                yours: true,
                blocked: false,
                picking: false,
                with_sound: false,
            })
        );
        let hidden =
            your_tile(&ON, SCREEN, me.into(), true).expect("hidden, it stays in its place");
        assert!(hidden.yours && !hidden.watching, "grey: {hidden:?}");
        let starting = ScreenShare::Starting(ShareTarget::Window(3));
        assert_eq!(
            your_tile(&starting, None, me.into(), false),
            None,
            "nothing captured yet"
        );
        assert_eq!(your_tile(&ScreenShare::Off, None, me.into(), false), None);
        assert_eq!(
            your_tile(&ScreenShare::Off, None, me.into(), true),
            None,
            "no tile to show"
        );
    }

    #[test]
    fn your_own_share_is_named_as_yours() {
        assert_eq!(
            your_share_name(Some(ShareKind::Screen), ShareSlot::First),
            "Your screen"
        );
        assert_eq!(
            your_share_name(Some(ShareKind::Window), ShareSlot::First),
            "Your window"
        );
        assert_eq!(your_share_name(None, ShareSlot::First), "Your share");
    }

    #[test]
    fn your_share_is_drawn_at_the_size_and_rate_it_shows_and_not_off_screen() {
        assert_eq!(
            your_preview(Some(Drawn::Tile(311.0, 175.0)), false, 2.0),
            Some(PreviewSize {
                width: 622,
                height: 350,
                fps: 15,
            }),
            "its tile on a Retina screen"
        );
        assert_eq!(
            your_preview(Some(Drawn::Tile(969.0, 545.0)), false, 2.0),
            Some(PreviewSize {
                width: 1280,
                height: 720,
                fps: 15,
            }),
            "a tile is for seeing that it goes out: no more than that, in its shape"
        );
        assert_eq!(
            your_preview(Some(Drawn::Enlarged(1200.0, 700.0)), false, 1.5),
            Some(PreviewSize {
                width: 1800,
                height: 1050,
                fps: 30,
            })
        );
        assert_eq!(your_preview(None, false, 2.0), None, "off screen");
        assert_eq!(
            your_preview(Some(Drawn::Tile(311.0, 175.0)), true, 2.0),
            None,
            "it would show itself"
        );
    }

    #[test]
    fn your_camera_moves_as_smoothly_on_its_tile_as_it_is_sent() {
        for drawn in [Drawn::Tile(311.0, 175.0), Drawn::Enlarged(1200.0, 700.0)] {
            let share = your_preview(Some(drawn), false, 2.0).unwrap();
            let camera = your_camera_preview(Some(drawn), 2.0).unwrap();
            assert_eq!((camera.width, camera.height), (share.width, share.height));
            assert_eq!(camera.fps, 30);
        }
        assert_eq!(your_camera_preview(None, 2.0), None, "off screen");
    }

    #[test]
    fn your_tile_says_why_it_shows_nothing() {
        assert_eq!(
            your_tile_note(true, false),
            Some("Others see it. Not shown here, where it would show itself over and over.")
        );
        assert_eq!(your_tile_note(false, true), None);
    }

    #[test]
    fn everyone_sharing_but_you_gets_a_tile_and_only_opened_ones_play() {
        let (me, ada, bob, cy) = (UserId::new(), UserId::new(), UserId::new(), UserId::new());
        let people = [
            seat(me, Some(Some(ShareKind::Screen))),
            seat(ada, Some(Some(ShareKind::Window))),
            seat(bob, None),
            seat(cy, Some(None)),
        ];
        let tiles = share_tiles(&people, me, &HashSet::from([cy.into(), bob.into()]), |_| {
            false
        });
        assert_eq!(
            tiles,
            [
                ShareTile {
                    id: ada.into(),
                    kind: Some(ShareKind::Window),
                    watching: false,
                    yours: false,
                    blocked: false,
                    picking: false,
                    with_sound: false,
                },
                ShareTile {
                    id: cy.into(),
                    kind: None,
                    watching: true,
                    yours: false,
                    blocked: false,
                    picking: false,
                    with_sound: false,
                },
            ],
            "your own share's tile is drawn from what you capture; bob shares nothing"
        );
    }

    #[test]
    fn an_enlarged_share_fills_the_main_area_only_while_you_watch_it() {
        let (ada, bob) = (ShareId::from(UserId::new()), ShareId::from(UserId::new()));
        let tile = |id, watching| ShareTile {
            id,
            kind: Some(ShareKind::Screen),
            watching,
            yours: false,
            blocked: false,
            picking: false,
            with_sound: false,
        };
        let tiles = [tile(ada, true), tile(bob, false)];
        assert_eq!(enlarged(Some(ada), &tiles), Some(ada));
        assert_eq!(enlarged(None, &tiles), None);
        assert_eq!(enlarged(Some(bob), &tiles), None, "not opened");
        assert_eq!(
            enlarged(Some(ada), &[tile(bob, true)]),
            None,
            "ada stopped sharing or left"
        );
    }

    #[test]
    fn a_share_is_drawn_only_while_its_call_is_on_screen() {
        let (call, other, ada, bob) = (
            ChannelId::new(),
            ChannelId::new(),
            ShareId::from(UserId::new()),
            ShareId::from(UserId::new()),
        );
        let here = Some(call);
        assert!(
            in_view(ada, Some(call), here, None, None),
            "the call's stage is open"
        );
        assert!(
            !in_view(ada, Some(other), here, None, None),
            "you're reading elsewhere"
        );
        assert!(
            !in_view(ada, Some(call), None, None, None),
            "your call is on another device"
        );
        assert!(
            !in_view(ada, Some(call), here, Some(call), None),
            "the stage is folded away"
        );
        assert!(
            in_view(ada, Some(call), here, Some(call), Some(ada)),
            "enlarged, it shows folded or not"
        );
        assert!(!in_view(ada, Some(call), here, Some(call), Some(bob)));
        assert!(
            in_view(ada, Some(call), here, Some(other), None),
            "another stage is folded, not this one"
        );
        assert!(!in_view(ada, None, here, None, None), "nothing open");
    }

    #[test]
    fn a_share_is_named_by_whose_it_is() {
        let name = |kind, slot| share_name("Ada", kind, slot);
        for (kind, first, second) in [
            (Some(ShareKind::Screen), "screen", "second screen"),
            (Some(ShareKind::Window), "window", "second window"),
            (Some(ShareKind::Other), "share", "second share"),
            (None, "share", "second share"),
        ] {
            assert_eq!(name(kind, ShareSlot::First), format!("Ada's {first}"));
            assert_eq!(name(kind, ShareSlot::Second), format!("Ada's {second}"));
            assert_eq!(
                your_share_name(kind, ShareSlot::Second),
                format!("Your {second}")
            );
        }
    }

    #[test]
    fn two_of_one_person_get_a_tile_each_and_only_the_opened_one_plays() {
        let (me, ada) = (UserId::new(), UserId::new());
        let both = VoiceStateDto {
            second_share: seat(ada, Some(Some(ShareKind::Window))).sharing,
            asking: None,
            ..seat(ada, Some(Some(ShareKind::Screen)))
        };
        let second = ShareId::new(ada, ShareSlot::Second);
        let tiles = share_tiles(&[both], me, &HashSet::from([second]), |_| false);
        let of = |tile: &ShareTile| (tile.id, tile.kind, tile.watching);
        assert_eq!(
            tiles.iter().map(of).collect::<Vec<_>>(),
            [
                (ada.into(), Some(ShareKind::Screen), false),
                (second, Some(ShareKind::Window), true),
            ]
        );
        assert_eq!(enlarged(Some(ada.into()), &tiles), None, "not opened");
        assert_eq!(enlarged(Some(second), &tiles), Some(second));
    }
}
