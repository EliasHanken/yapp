//! Watching shares in your call (M2b slice 3), as plain decisions the stage draws:
//! which shares get a tile, which one fills the main area, and how a share is named.
//! Watching is on demand (M2b decision 1): a share's tile shows who shares, and its
//! video starts only once you open it. Then the views: the tiles, and an opened share
//! enlarged to fill the main area. The frames themselves are `share_video.rs`'s.
//!
//! Your own share has a tile too (issue #113), drawn from what you capture (never
//! received back), at the size and rate it is shown and only while it is on screen
//! ([`your_preview`]). You can hide it; that's kept on this device, and the tile stays in
//! its place, grey, with Show and Stop sharing on it. A share that captures this app
//! itself isn't drawn: it would show itself, smaller and smaller, without end.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{PreviewSize, ScreenShare};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareKind;

use crate::icons::{Icon, icon};
use crate::keys;
use crate::share_sound::{SoundSwitch, sound_switch};
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::stage::{Detail, TileSize, tile_label};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};

/// The most pixels your own share is drawn with on its tile, each way: a tile is for
/// seeing that it goes out, and what. Enlarged, it's drawn at the size it has there.
const MOST_ON_A_TILE: (f32, f32) = (1280.0, 720.0);

/// A share in your call, as its tile on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShareTile {
    pub user: UserId,
    pub kind: Option<ShareKind>,
    /// You opened it: its video is received and shown. Your own is open unless you hid it.
    pub watching: bool,
    /// Your own share, drawn from what you capture.
    pub yours: bool,
    /// You blocked them: it can't be opened.
    pub blocked: bool,
}

/// Others' shares on your call's stage: everyone in it who shares but you (yours is
/// [`your_tile`]), in the call's order.
pub(crate) fn share_tiles(
    people: &[VoiceStateDto],
    me: UserId,
    watched: &HashSet<UserId>,
    blocked: impl Fn(UserId) -> bool,
) -> Vec<ShareTile> {
    people
        .iter()
        .filter(|seat| seat.user_id != me)
        .filter_map(|seat| {
            let share = seat.sharing?;
            Some(ShareTile {
                user: seat.user_id,
                kind: share.kind,
                watching: watched.contains(&seat.user_id),
                yours: false,
                blocked: blocked(seat.user_id),
            })
        })
        .collect()
}

/// Your own share's tile on your call's stage, while it is on: not drawn if you've
/// `hidden` it, but still there.
pub(crate) fn your_tile(share: &ScreenShare, me: UserId, hidden: bool) -> Option<ShareTile> {
    let ScreenShare::On(target) = share else {
        return None;
    };
    Some(ShareTile {
        user: me,
        kind: target.kind(),
        watching: !hidden,
        yours: true,
        blocked: false,
    })
}

/// What your own share's tile says while you've hidden it.
pub(crate) const HIDDEN_FOR_YOU: &str = "Hidden for you. Others still see it.";

/// How your own share is shown to you while its menu is open: once that changes, the menu
/// closes, as what it offered is no longer so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum YourLook {
    Hidden,
    /// On its tile.
    Small,
    /// Filling the main area; `alone`: with nothing else in the window.
    Large {
        alone: bool,
    },
}

/// What your own share offers, on its buttons and in its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum YourShareDoes {
    Show,
    Enlarge,
    Back,
    /// Leave only the picture in the window, or bring the rest back.
    OnlyPicture,
    Hide,
    /// Send its sound along, or no longer.
    Sound(bool),
    StopSharing,
}

/// The rows of your own share's menu, the last of them ending it. `sound`: whether its sound
/// goes along, if it has one to share.
fn your_share_rows(look: YourLook, sound: Option<bool>) -> Vec<YourShareDoes> {
    let shown: &[YourShareDoes] = match look {
        YourLook::Hidden => &[YourShareDoes::Show],
        YourLook::Small => &[YourShareDoes::Enlarge, YourShareDoes::Hide],
        YourLook::Large { .. } => &[
            YourShareDoes::Back,
            YourShareDoes::OnlyPicture,
            YourShareDoes::Hide,
        ],
    };
    (shown.iter().copied())
        .chain(sound.map(|on| YourShareDoes::Sound(!on)))
        .chain([YourShareDoes::StopSharing])
        .collect()
}

/// What a grey tile has room for: narrow ones lose the second button first, then the
/// sentence, the icon and the name. Under the smallest size with a button, a press on
/// the tile is that button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GreyTile {
    pub icon: bool,
    pub name: bool,
    pub sentence: bool,
    /// How many of its buttons.
    pub buttons: usize,
}

impl GreyTile {
    pub(crate) fn in_tile(size: TileSize) -> GreyTile {
        let (detail, high) = (size.detail(), size.height);
        let labelled = detail != Detail::Sign;
        GreyTile {
            icon: match labelled {
                true => high >= 96.0,
                false => high > 40.0,
            },
            name: labelled && high >= 62.0,
            sentence: detail == Detail::All && high > 150.0,
            buttons: match (labelled, size.width >= 250.0) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            },
        }
    }
}

/// Your own share, as its tile is named.
pub(crate) fn your_share_name(kind: Option<ShareKind>) -> &'static str {
    match kind {
        Some(ShareKind::Screen) => "Your screen",
        Some(ShareKind::Window) => "Your window",
        Some(ShareKind::Other) | None => "Your share",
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

/// What your tile says in place of the picture: why it shows none, if it doesn't draw
/// your share.
pub(crate) fn your_tile_note(shows_this_app: bool) -> Option<&'static str> {
    shows_this_app
        .then_some("Others see it. Not shown here, where it would show itself over and over.")
}

/// The button that puts a share's picture away: Stop watching, or for your own, hiding
/// it for yourself.
pub(crate) fn put_away_label(tile: ShareTile) -> &'static str {
    match tile.yours {
        true => "Hide for me",
        false => "Stop watching",
    }
}

/// The share filling the main area: the one you enlarged (`wanted`), while it is still
/// on the stage and watched. Otherwise none, and the stage is back in its place.
pub(crate) fn enlarged(wanted: Option<UserId>, tiles: &[ShareTile]) -> Option<UserId> {
    let wanted = wanted?;
    tiles
        .iter()
        .any(|tile| tile.user == wanted && tile.watching)
        .then_some(wanted)
}

/// A share by whose it is: "Ada's screen", "Ada's window", or "Ada's share" when they
/// picked in the system's picker, which doesn't say.
pub(crate) fn share_name(name: &str, kind: Option<ShareKind>) -> String {
    let what = match kind {
        Some(ShareKind::Screen) => "screen",
        Some(ShareKind::Window) => "window",
        Some(ShareKind::Other) | None => "share",
    };
    format!("{name}'s {what}")
}

/// Whether `user`'s share is on the call's own screen: the conversation `open` is your
/// call on this device (`here`), and its stage isn't `folded` away, or the share is
/// `enlarged`.
pub(crate) fn in_view(
    user: UserId,
    open: Option<ChannelId>,
    here: Option<ChannelId>,
    folded: Option<ChannelId>,
    enlarged: Option<UserId>,
) -> bool {
    open.is_some_and(|open| here == Some(open) && (folded != Some(open) || enlarged == Some(user)))
}

impl Shell {
    /// The shares on the stage of `people`'s call, which is yours: your own first.
    pub(crate) fn share_tiles_in(&self, people: &[VoiceStateDto]) -> Vec<ShareTile> {
        let me = self.client.user_id();
        let blocked = |user| self.client.is_blocked(user);
        let others = share_tiles(people, me, &self.client.watched_shares(), blocked);
        self.your_tile().into_iter().chain(others).collect()
    }

    /// Your own share's tile, while it is on.
    fn your_tile(&self) -> Option<ShareTile> {
        your_tile(
            &self.client.screen_share(),
            self.client.user_id(),
            self.your_share_hidden,
        )
    }

    /// The shares whose pictures are kept: those you watch, and your own unless you've
    /// hidden it.
    fn drawn_shares(&self) -> HashSet<UserId> {
        let mut drawn = self.client.watched_shares();
        let yours = self.your_tile().filter(|tile| tile.watching);
        drawn.extend(yours.map(|tile| tile.user));
        drawn
    }

    /// Have your own share drawn at the size and rate it is shown now, or not at all
    /// while it is off screen: so nothing while the window can't be seen either.
    pub(crate) fn follow_your_preview(&self, window: &Window) {
        if !window.visibility().is_visible() {
            return self.client.show_your_share(None);
        }
        let me = self.client.user_id();
        let drawn = match self.enlarged_share_here() {
            Some(tile) if tile.yours => {
                let size = window.viewport_size();
                Some(Drawn::Enlarged(
                    f32::from(size.width),
                    f32::from(size.height),
                ))
            }
            Some(_) => None,
            None => {
                let in_view = in_view(
                    me,
                    self.channel,
                    self.client.voice_here(),
                    self.stage_folded,
                    None,
                );
                let shown = self.your_tile().is_some_and(|tile| tile.watching);
                let tile = self.stage_look.shown.told().filter(|_| in_view && shown);
                tile.map(|(width, height)| Drawn::Tile(width, height))
            }
        };
        let preview = your_preview(
            drawn,
            self.client.your_share_shows_this_app(),
            window.scale_factor(),
        );
        self.client.show_your_share(preview);
    }

    /// Hide your own share from yourself, or show it again (from its grey tile); kept on
    /// this device. Showing it only draws it for you again: what's captured is as it was.
    pub(crate) fn hide_your_share(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.your_share_hidden = hidden;
        self.client.hide_your_share(hidden);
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
        let user = enlarged(self.enlarged_share, &tiles)?;
        tiles.into_iter().find(|tile| tile.user == user)
    }

    /// A share by whose it is ("Ada's screen", "Your screen").
    fn share_title(&self, tile: ShareTile) -> String {
        if tile.yours {
            return your_share_name(tile.kind).to_owned();
        }
        let name = crate::calls::person_name(self.client.known_user(tile.user).as_ref());
        share_name(&name, tile.kind)
    }

    /// Start receiving `user`'s share: its video plays in its tile.
    /// Start receiving `user`'s share. It opens on its tile, showing nothing old: what
    /// was left of an earlier share of theirs goes (client-core may not have said yet
    /// that it ended).
    fn open_share(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.enlarged_share == Some(user) {
            self.enlarged_share = None;
        }
        self.share_videos.forget(user, cx);
        self.client.watch_share(user);
        cx.notify();
    }

    /// Stop receiving `user`'s share, and let go of its last picture.
    fn close_share(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.client.unwatch_share(user);
        if self.enlarged_share == Some(user) {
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
            .is_some_and(|user| !watched.contains(&user))
        {
            self.enlarged_share = None;
        }
        self.share_videos.keep_only(&watched, cx);
    }

    /// A new picture of `user`'s share is waiting. Taken and drawn only while the share
    /// is on screen: otherwise it waits, and the app isn't redrawn for every frame of a
    /// share nobody is looking at (client-core says so again now and then, so it shows
    /// up to date once you look).
    pub(crate) fn share_frame_came(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.take_share_frame(user, cx) {
            cx.notify();
        }
    }

    /// Take the pictures that waited while their shares were out of view, now that they
    /// may be in it again (a still screen may send no new one for a long time).
    /// Also lets go of shares no longer watched: client-core stops watching an ended
    /// share on its own, without an event of its own.
    pub(crate) fn catch_up_share_videos(&mut self, cx: &mut Context<Self>) {
        self.forget_unwatched_videos(cx);
        for user in self.drawn_shares() {
            self.take_share_frame(user, cx);
        }
    }

    /// Take the waiting picture of `user`'s share if the share is on screen: on the
    /// stage of your call, open here and not folded away, or enlarged. Its video draws
    /// it; returns whether the shell must draw too, as it's the share's first.
    fn take_share_frame(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        let in_view = in_view(
            user,
            self.channel,
            self.client.voice_here(),
            self.stage_folded,
            self.enlarged_share,
        );
        let frame = match in_view {
            true => self.client.share_frame(user),
            // The card of your call takes one now and then while you look elsewhere.
            false => self.picture_for_card(user, cx),
        };
        let Some(frame) = frame else {
            return false;
        };
        self.share_videos.put(user, frame, cx)
    }

    /// Fill the main area with `user`'s share (`None`: back to the stage).
    fn enlarge_share(&mut self, user: Option<UserId>, cx: &mut Context<Self>) {
        self.enlarged_share = user;
        self.large_press = Default::default();
        // One thing fills the main area at a time.
        if user.is_some() {
            self.enlarged_camera = None;
            self.terminals.opened = None;
        }
        cx.notify();
    }

    /// The video of `tile`, or what's showing until it arrives.
    fn render_share_video(
        &self,
        tile: ShareTile,
        title: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let shows_this_app = tile.yours && self.client.your_share_shows_this_app();
        let video = self.share_videos.draw(tile.user, Fit::Whole, cx);
        let waiting = match (video, tile.yours) {
            (Some(video), _) if !shows_this_app => return video.into_any_element(),
            (_, true) => your_tile_note(shows_this_app)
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
            .text_center()
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(waiting)
            .into_any_element()
    }

    /// Put a share's picture away: stop watching someone's, or hide your own.
    fn put_away(&mut self, tile: ShareTile, cx: &mut Context<Self>) {
        match tile.yours {
            true => self.hide_your_share(true, cx),
            false => self.close_share(tile.user, cx),
        }
    }

    /// A share on the stage: who shares, and Watch (or that you blocked them); once opened,
    /// its video, with Enlarge and Stop watching (for your own, Hide for me). Your own
    /// stays in its place while you've hidden it, grey ([`Self::render_hidden_share`]).
    pub(crate) fn render_share_tile(
        &self,
        tile: ShareTile,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if tile.yours && !tile.watching {
            return self.render_hidden_share(tile, size, cx);
        }
        let detail = size.detail();
        let t = self.theme;
        let c = t.colors;
        let title = self.share_title(tile);
        let user = tile.user;
        let out = crate::pop_out::Target::Share(user);
        if self.popped_out(out) {
            let name = div().min_w_0().truncate().child(title.clone());
            let label = (size.detail() != Detail::Sign).then(|| tile_label(size, &t).child(name));
            let place = self.render_popped_out(out, &title, size, label, cx);
            return self.with_place_menu(place, out, &title, cx);
        }
        let frame = div()
            .id(SharedString::from(format!("share-{user}")))
            .relative()
            .debug_selector(|| "share-tile".into())
            .w(px(size.width))
            .h(px(size.height))
            .overflow_hidden()
            .rounded(px(t.radius.md))
            .bg(c.rail)
            .border_1()
            .border_color(c.line);
        let frame = match tile.blocked {
            true => frame,
            false => frame
                .role(Role::Button)
                .map(reachable)
                .hover(|s| s.border_color(c.accent))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .cursor_pointer(),
        };
        let instead = |sign, words: &'static str| {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(Theme::space(2))
                .when(detail != Detail::Sign, |d| d.pb(Theme::space(4)))
                .child(icon(sign, if size.roomy() { 28.0 } else { 16.0 }, c.muted))
                .when(size.roomy(), |d| {
                    d.child(
                        div()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text)
                            .child(words),
                    )
                })
        };
        let enlarge = || {
            icon_button(
                SharedString::from(format!("share-enlarge-{user}")),
                Icon::Enlarge,
                "Enlarge",
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.enlarge_share(Some(user), cx)
            }))
        };
        let put_away = || {
            icon_button(
                SharedString::from(format!("share-stop-watching-{user}")),
                Icon::StopWatching,
                put_away_label(tile),
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.put_away(tile, cx)
            }))
        };
        let pop_out = || {
            icon_button(
                SharedString::from(format!("share-pop-out-{user}")),
                Icon::OpenExternally,
                "Pop out",
                &t,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.pop_out(out, cx)
            }))
        };
        // A press on the tile enlarges it, so where there's room for one button it's the
        // other one; smaller than that, it's put away from where it's enlarged.
        let buttons = match detail {
            Detail::Sign => None,
            Detail::Label => Some(vec![put_away()]),
            Detail::All => {
                let out = self.can_pop_out(out).then(pop_out);
                let all = std::iter::once(enlarge()).chain(out);
                Some(all.chain([put_away()]).collect())
            }
        };
        let frame = match tile.watching {
            _ if tile.blocked => frame
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{title}, blocked")))
                .child(instead(Icon::Block, "You blocked them")),
            false => frame
                .aria_label(SharedString::from(format!("{title}, watch")))
                .on_click(cx.listener(move |this, _, _, cx| this.open_share(user, cx)))
                .child(instead(Icon::Share, "Watch")),
            true => frame
                .aria_label(SharedString::from(format!("{title}, enlarge")))
                .on_click(cx.listener(move |this, _, _, cx| this.enlarge_share(Some(user), cx)))
                .child(self.render_share_video(tile, &title, cx))
                .children(buttons.map(|buttons| {
                    div()
                        .absolute()
                        .top(Theme::space(1))
                        .right(Theme::space(1))
                        .flex()
                        .gap(px(2.0))
                        .rounded(px(t.radius.sm))
                        .bg(c.bg.opacity(0.9))
                        .children(buttons)
                })),
        };
        let frame = match tile.watching {
            true if tile.yours => self
                .opens_your_share_menu(frame, YourLook::Small, cx)
                .children(self.render_your_share_menu(cx)),
            true => self.share_with_menu(frame, user, cx),
            false => frame,
        };
        frame
            .children((detail != Detail::Sign).then(|| {
                let name = div().min_w_0().truncate().child(title);
                let sign = self.connection_sign("share-connection", user);
                tile_label(size, &t).child(name).children(sign)
            }))
            .into_any_element()
    }

    /// Your own share's tile while you've hidden it from yourself: grey, in its place,
    /// saying that others still see it, with Show and Stop sharing. A right-click, or the
    /// Menu key, offers the same two in words. Show only draws it for you again.
    fn render_hidden_share(
        &self,
        tile: ShareTile,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let has = GreyTile::in_tile(size);
        let title = self.share_title(tile);
        let small = |button: gpui::Stateful<gpui::Div>| {
            button
                .flex_none()
                .px(px(11.0))
                .py(px(3.0))
                .text_size(px(t.size.caption))
        };
        let show = small(primary_button("hidden-share-show", "Show", true, &t)).on_click(
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.your_share_does(YourShareDoes::Show, cx)
            }),
        );
        let stop = small(danger_button("hidden-share-stop", "Stop sharing", &t)).on_click(
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.your_share_does(YourShareDoes::StopSharing, cx)
            }),
        );
        let buttons = [show, stop].into_iter().take(has.buttons);
        let frame = div()
            .id(SharedString::from(format!("share-{}", tile.user)))
            .relative()
            .debug_selector(|| "share-tile".into())
            .w(px(size.width))
            .h(px(size.height))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(Theme::space(1))
            .p(px(6.0))
            .rounded(px(t.radius.md))
            .bg(c.hover)
            .border_1()
            .border_dashed()
            .border_color(c.line)
            .text_center();
        let frame = self.opens_your_share_menu(frame, YourLook::Hidden, cx);
        let frame = match has.buttons {
            // Too small for a button: the tile is Show.
            0 => frame
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{title}, hidden for you. Show")))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.border_color(c.accent))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(
                    cx.listener(|this, _, _, cx| this.your_share_does(YourShareDoes::Show, cx)),
                ),
            _ => frame
                .role(Role::Group)
                .aria_label(SharedString::from(format!("{title}. {HIDDEN_FOR_YOU}"))),
        };
        frame
            .children(has.icon.then(|| icon(Icon::StopWatching, 22.0, c.muted)))
            .children(has.name.then(|| {
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(title)
            }))
            .children(has.sentence.then(|| {
                div()
                    .max_w_full()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(HIDDEN_FOR_YOU)
            }))
            .children((has.buttons > 0).then(|| {
                div()
                    .flex()
                    .justify_center()
                    .gap(Theme::space(2))
                    .pt(px(2.0))
                    .children(buttons)
            }))
            .children(self.render_your_share_menu(cx))
            .into_any_element()
    }

    /// `drawn`, your own share as it's shown now: a right-click, the Menu key or ⇧F10 opens
    /// its menu.
    fn opens_your_share_menu(
        &self,
        drawn: Stateful<Div>,
        look: YourLook,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        drawn
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.your_share_menu.right_clicked(look, press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.your_share_menu.keyed(look, window, cx);
                cx.notify();
            }))
    }

    /// The menu of your own share, while it's open: what its buttons do, in words.
    fn render_your_share_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let look = *self.your_share_menu.target()?;
        let sound = self.client.your_share_sound();
        let sound = sound.map(|sound| sound_switch(&sound));
        let rows = your_share_rows(look, sound.as_ref().map(|sound| sound.on));
        let mut menu = Menu::new("your-share-menu", "Your share");
        for action in rows {
            let row = |glyph, label: &str| MenuItem::new(action, label.to_owned()).icon(glyph);
            menu = menu.item(match action {
                YourShareDoes::Show => row(Icon::Show, "Show"),
                YourShareDoes::Enlarge => row(Icon::Enlarge, "Enlarge"),
                YourShareDoes::Back => {
                    let back = row(Icon::Shrink, "Back to the call");
                    match look {
                        // Escape brings the rest back first.
                        YourLook::Large { alone: true } => back,
                        _ => back.shortcut(keys::CLOSE.shown()),
                    }
                }
                YourShareDoes::OnlyPicture => {
                    let label = match look {
                        YourLook::Large { alone: true } => "Show everything",
                        _ => "Only the picture",
                    };
                    row(Icon::Screen, label).shortcut(keys::ONLY_PICTURE.shown())
                }
                YourShareDoes::Hide => row(Icon::Hide, "Hide for me"),
                YourShareDoes::Sound(on) => {
                    let label = sound.as_ref().map(SoundSwitch::in_menu);
                    let label = label.unwrap_or_else(|| "Its sound".to_owned());
                    row(Icon::Voice, &label).checked(!on)
                }
                YourShareDoes::StopSharing => row(Icon::StopSharing, "Stop sharing").danger(),
            });
        }
        self.your_share_menu.render(
            menu,
            |this: &mut Self| &mut this.your_share_menu,
            |this, event, window, cx| {
                cx.notify();
                this.your_share_menu.close(window, cx);
                if let MenuEvent::Chose(action) = event {
                    this.your_share_does(action, cx);
                }
            },
            &self.theme,
            cx,
        )
    }

    /// What your own share offers, chosen in its menu or by a button on its grey tile.
    fn your_share_does(&mut self, action: YourShareDoes, cx: &mut Context<Self>) {
        match action {
            YourShareDoes::Show => self.hide_your_share(false, cx),
            YourShareDoes::Enlarge => self.enlarge_share(Some(self.client.user_id()), cx),
            YourShareDoes::Back => self.enlarge_share(None, cx),
            YourShareDoes::OnlyPicture => self.toggle_only_picture(cx),
            YourShareDoes::Hide => self.hide_your_share(true, cx),
            YourShareDoes::Sound(on) => self.turn_share_sound(on, cx),
            YourShareDoes::StopSharing => self.stop_share(cx),
        }
    }

    /// How your own share is shown to you now, if it is in view.
    fn your_look(&self) -> Option<YourLook> {
        if self.enlarged_share_here().is_some_and(|tile| tile.yours) {
            let alone = self.picture_alone();
            return Some(YourLook::Large { alone });
        }
        let tile = self.your_tile().filter(|_| self.call_stage_in_view())?;
        Some(match tile.watching {
            true => YourLook::Small,
            false => YourLook::Hidden,
        })
    }

    /// The Menu key or ⇧F10 with the keys on nothing that has a menu, as when your share is
    /// alone in the window: its menu. Whether there is one.
    pub(crate) fn large_share_keyed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let alone = YourLook::Large { alone: true };
        let is_alone = self.your_look() == Some(alone);
        if is_alone {
            self.your_share_menu.keyed(alone, window, cx);
            cx.notify();
        }
        is_alone
    }

    /// Before each draw: the menu of your share closes once it's gone, shown another way, or
    /// out of view.
    pub(crate) fn settle_your_share_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.your_share_menu.target().copied();
        if open.is_some() && open != self.your_look() {
            self.your_share_menu.dismiss();
        }
        self.your_share_menu.settle(window, cx);
    }

    /// An opened share filling the main area: its video, whose it is, and Shrink (or
    /// Escape) and Stop watching.
    pub(crate) fn render_enlarged_share(
        &self,
        tile: ShareTile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let title = self.share_title(tile);
        let user = tile.user;
        let view = div().id("enlarged-share");
        let alone = self.picture_alone();
        let view = match tile.yours {
            true => self
                .opens_your_share_menu(view, YourLook::Large { alone }, cx)
                .relative()
                .children(self.render_your_share_menu(cx).map(|menu| {
                    // By the keys it hangs from where its buttons are.
                    div().absolute().top(px(40.0)).right(px(12.0)).child(menu)
                })),
            false => self.with_right_click(view, user, cx),
        };
        view.role(Role::Region)
            .aria_label(SharedString::from(title.clone()))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .children((!self.picture_alone()).then(|| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(4))
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .child(icon(Icon::Share, 16.0, c.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                    // The size it arrives at, so a blurry picture can be told from a
                    // small one. Not for your own: it is drawn at the size shown here.
                    .children(
                        self.share_videos
                            .size(user, cx)
                            .filter(|_| !tile.yours)
                            .map(|(width, height)| {
                                div()
                                    .flex_none()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(format!("{width} × {height}"))
                            }),
                    )
                    .children((!tile.yours).then(|| self.render_share_volume_button(user, cx)))
                    .child(self.render_only_picture_button(cx))
                    .child(
                        icon_button("share-shrink", Icon::Shrink, "Back to the call (Esc)", &t)
                            .on_click(cx.listener(|this, _, _, cx| this.enlarge_share(None, cx))),
                    )
                    .child(
                        icon_button("share-close", Icon::StopWatching, put_away_label(tile), &t)
                            .on_click(cx.listener(move |this, _, _, cx| this.put_away(tile, cx))),
                    )
            }))
            .child(
                div()
                    .id("large-picture")
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::large_pressed))
                    .debug_selector(|| "large-picture".into())
                    .flex_1()
                    .min_h_0()
                    .p(Theme::space(3))
                    .child(
                        div()
                            .size_full()
                            .rounded(px(t.radius.md))
                            .overflow_hidden()
                            .bg(c.rail)
                            .child(self.render_share_video(tile, &title, cx)),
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
            }),
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
        }
    }

    const ON: ScreenShare = ScreenShare::On(ShareTarget::Screen(1));

    #[test]
    fn your_own_share_gets_a_tile_while_it_is_on_unless_you_hid_it() {
        let me = UserId::new();
        assert_eq!(
            your_tile(&ON, me, false),
            Some(ShareTile {
                user: me,
                kind: Some(ShareKind::Screen),
                watching: true,
                yours: true,
                blocked: false,
            })
        );
        let hidden = your_tile(&ON, me, true).expect("hidden, it stays in its place");
        assert!(hidden.yours && !hidden.watching, "grey: {hidden:?}");
        let starting = ScreenShare::Starting(ShareTarget::Window(3));
        assert_eq!(
            your_tile(&starting, me, false),
            None,
            "nothing captured yet"
        );
        assert_eq!(your_tile(&ScreenShare::Off, me, false), None);
        assert_eq!(
            your_tile(&ScreenShare::Off, me, true),
            None,
            "no tile to show"
        );
    }

    #[test]
    fn a_grey_tile_keeps_its_buttons_longest() {
        let tile = |width, height| GreyTile::in_tile(TileSize { width, height });
        let all = GreyTile {
            icon: true,
            name: true,
            sentence: true,
            buttons: 2,
        };
        assert_eq!(tile(311.0, 175.0), all);
        // Lower: the sentence goes first.
        let lower = tile(260.0, 146.0);
        assert_eq!((lower.sentence, lower.buttons), (false, 2));
        // Narrower: Stop sharing is in the menu and the bar, Show stays on the tile.
        assert_eq!(tile(201.0, 113.0).buttons, 1);
        let small = tile(120.0, 68.0);
        assert_eq!((small.icon, small.name, small.buttons), (false, true, 1));
        assert!(!tile(100.0, 56.0).name);
        // Too small for a button: the tile is pressed instead.
        let tiny = tile(72.0, 44.0);
        assert_eq!((tiny.icon, tiny.buttons), (true, 0));
        assert!(!tile(24.0, 18.0).icon);
    }

    #[test]
    fn your_own_share_is_hidden_where_others_are_stopped_watching() {
        let tile = |yours| ShareTile {
            user: UserId::new(),
            kind: None,
            watching: true,
            yours,
            blocked: false,
        };
        assert_eq!(put_away_label(tile(false)), "Stop watching");
        assert_eq!(put_away_label(tile(true)), "Hide for me");
    }

    #[test]
    fn your_own_share_is_named_as_yours() {
        assert_eq!(your_share_name(Some(ShareKind::Screen)), "Your screen");
        assert_eq!(your_share_name(Some(ShareKind::Window)), "Your window");
        assert_eq!(your_share_name(None), "Your share");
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
    fn your_tile_says_why_it_shows_nothing() {
        assert_eq!(
            your_tile_note(true),
            Some("Others see it. Not shown here, where it would show itself over and over.")
        );
        assert_eq!(your_tile_note(false), None);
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
        let tiles = share_tiles(&people, me, &HashSet::from([cy, bob]), |_| false);
        assert_eq!(
            tiles,
            [
                ShareTile {
                    user: ada,
                    kind: Some(ShareKind::Window),
                    watching: false,
                    yours: false,
                    blocked: false,
                },
                ShareTile {
                    user: cy,
                    kind: None,
                    watching: true,
                    yours: false,
                    blocked: false,
                },
            ],
            "your own share's tile is drawn from what you capture; bob shares nothing"
        );
    }

    #[test]
    fn an_enlarged_share_fills_the_main_area_only_while_you_watch_it() {
        let (ada, bob) = (UserId::new(), UserId::new());
        let tile = |user, watching| ShareTile {
            user,
            kind: Some(ShareKind::Screen),
            watching,
            yours: false,
            blocked: false,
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
            UserId::new(),
            UserId::new(),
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
        assert_eq!(share_name("Ada", Some(ShareKind::Screen)), "Ada's screen");
        assert_eq!(share_name("Ada", Some(ShareKind::Window)), "Ada's window");
        assert_eq!(share_name("Ada", None), "Ada's share");
        assert_eq!(share_name("Ada", Some(ShareKind::Other)), "Ada's share");
    }
}
