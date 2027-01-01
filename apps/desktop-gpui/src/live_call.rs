//! Your call, wherever you are (idea 3). Its box at the foot of the sidebar (`call_box.rs`)
//! has who's in it (`call_faces.rs`), and while you look at something else also the screen you
//! were watching, as a little picture, and a line for whoever else shares one, with Watch. A press
//! on that or on the call's name goes back to it, from another workspace too. The picture folds
//! to the line, and stays so for as long as that share goes on.
//!
//! The picture costs little: it takes a new one twice a second at most (every few
//! seconds with less motion asked for), and none folded, as it is at first in a short window.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, relative,
};
use time::OffsetDateTime;
use yapp_client_core::call::{ShareFrame, ShareId};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::ShareDto;

use crate::call_box::bar_ground;
use crate::form;
use crate::icons::{Icon, icon};
use crate::room_row::all_of;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::stage::{TileAction, TileId};
use crate::theme::Theme;
use crate::ui::cut;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::note::note;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::watchers::SHOWS_SHORT;
use crate::watching::share_name;

#[cfg(test)]
mod tests;

/// A window shorter than this has the picture folded at first.
const FOLDS_UNDER: f32 = 640.0;
/// The little picture's height; its width is the card's.
const PICTURE_HEIGHT: f32 = 112.0;
/// And the line's in its place.
const LINE_HEIGHT: f32 = 28.0;
/// How many shares you don't watch have a line each; more are on one.
const MOST_LINES: usize = 2;
/// How often the picture is a new one, and with less motion asked for.
const PICTURE_EVERY: Duration = Duration::from_millis(500);
const STILL_EVERY: Duration = Duration::from_secs(5);

/// A share, and when it began.
pub(crate) type Begun = (ShareId, OffsetDateTime);

/// Whether the picture may be a new one now, the last having come at `last`.
fn picture_due(last: Option<Instant>, now: Instant, reduce_motion: bool) -> bool {
    let every = match reduce_motion {
        true => STILL_EVERY,
        false => PICTURE_EVERY,
    };
    last.is_none_or(|last| now.duration_since(last) >= every)
}

impl Shell {
    /// Your call on this device, while something else is on screen.
    pub(crate) fn call_elsewhere(&self) -> Option<ChannelId> {
        let call = self.client.voice_here()?;
        let looking = self.channel == Some(call) && !self.page_open();
        (!looking).then_some(call)
    }

    /// Which share the card shows: the one you had large, else the first you watch. None while
    /// the sidebar, which has the card, is away.
    pub(crate) fn share_on_card(&self) -> Option<ShareId> {
        self.call_elsewhere()?;
        // The corner of the page has it then (`call_in_view.rs`).
        if self.sidebar_is() == Sits::Away || self.call_is_in_corner() {
            return None;
        }
        let shares = self.shares_you_watch();
        let large = (self.enlarged_share).filter(|share| shares.contains(share));
        large.or_else(|| shares.first().copied())
    }

    /// The shares of others that you watch in your call, while that isn't on screen.
    pub(crate) fn shares_you_watch(&self) -> Vec<ShareId> {
        let Some(call) = self.call_elsewhere() else {
            return Vec::new();
        };
        let watched = self.client.watched_shares();
        let people = self.client.voice_in(call);
        let shares = people.iter().flat_map(|p| {
            let both = ShareId::both(p.user_id).into_iter();
            both.filter(|share| p.share(share.slot).is_some())
        });
        shares
            .filter(|share| watched.contains(share) && share.user != self.client.user_id())
            // One that is popped out is drawn there.
            .filter(|share| !self.popped_out(crate::pop_out::Target::Share(*share)))
            .collect()
    }

    /// The waiting picture of `share`, if it goes on the card and is due.
    pub(crate) fn picture_for_card(&mut self, share: ShareId, cx: &App) -> Option<ShareFrame> {
        let now = Instant::now();
        let takes = !self.call_card_folded
            && self.share_on_card() == Some(share)
            && picture_due(self.call_card_pictured, now, cx.reduce_motion());
        let frame = takes.then(|| self.client.share_frame(share)).flatten()?;
        self.call_card_pictured = Some(now);
        Some(frame)
    }

    /// Back to your call, whatever is open.
    pub(crate) fn back_to_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(call) = self.client.voice_here() {
            self.select_channel(call, cx);
            self.focus_composer(window, cx);
        }
    }

    /// The press on the call's name in its box, while your call isn't on screen: what it says
    /// and that it leads back.
    pub(crate) fn way_back_to_call(&self) -> Option<SharedString> {
        let call = self.call_elsewhere()?;
        let name = self.call_name(call);
        // How many is said once everyone is known: not while the server is away.
        let back = match self.client.voice_complete() {
            true => {
                let people = self.client.voice_in(call).len();
                format!("Back to the call in {name}, {people} in it")
            }
            false => format!("Back to the call in {name}"),
        };
        Some(back.into())
    }

    /// What the box has of the call under its name: what someone shares, while the call isn't
    /// on screen, and who's in it.
    pub(crate) fn render_live_call(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let call = self.client.my_voice_channel()?;
        let short = f32::from(window.viewport_size().height) < FOLDS_UNDER;
        let shared = self.render_shares_in_box(short, cx);
        let unknown = self.client.voice_in(call).is_empty() && self.call_elsewhere().is_some();
        let people = match unknown {
            true => Some(self.render_nobody_shown(call)),
            false => self.render_call_faces(call, cx),
        };
        if shared.is_empty() && people.is_none() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .children(shared)
                .children(people)
                .into_any_element(),
        )
    }

    /// The screen you were watching, and under it what others share that you don't watch.
    fn render_shares_in_box(&mut self, short: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let watched = self.share_on_card();
        self.call_card_folded = true;
        let watched = watched.map(|share| self.render_watched_share(share, short, cx));
        let mut shares: Vec<AnyElement> = watched.into_iter().collect();
        shares.extend(self.render_shares_to_watch(cx));
        shares
    }

    /// `share`, which you were watching, small, or folded to a line that says whose. A `short`
    /// window begins with it folded.
    fn render_watched_share(
        &mut self,
        share: ShareId,
        short: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = (self.call_share_fold).filter(|(which, _)| Some(*which) == self.begun(share));
        self.call_card_folded = chosen.map_or(short, |(_, folded)| folded);
        let picture = match self.call_card_folded {
            true => None,
            false => self.render_card_picture(share, cx),
        };
        // Until its first picture is there, it's the line as well.
        picture.unwrap_or_else(|| {
            let says = format!("Watching {}", self.name_in_call(share.user));
            let fold = self.render_fold_picture(share, self.call_card_folded, cx);
            self.render_share_line("watched", says, fold, cx)
        })
    }

    /// A line for each share you don't watch, with Watch. Many are on one, and you choose in
    /// the call.
    fn render_shares_to_watch(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open = self.shares_to_watch();
        if open.len() > MOST_LINES {
            let t = self.theme;
            let choose = form::link("choose-share", "Choose", t.colors.accent_text, &t)
                .aria_label("Choose what to watch")
                .flex_none()
                .mr(px(8.0))
                .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)));
            return vec![self.render_share_line("many", self.who_shares(&open), choose, cx)];
        }
        let line = |share: &ShareId| {
            // Someone who has two on: which of them it is.
            let two = ShareId::both(share.user).map(|share| self.shared(share).is_some());
            let says = match two == [true, true] {
                true => self.whose_share(*share),
                false => self.who_shares(&[*share]),
            };
            let watch = self.render_watch(*share, cx);
            self.render_share_line(&key(*share), says, watch, cx)
        };
        open.iter().map(line).collect()
    }

    /// "Ines's screen".
    pub(crate) fn whose_share(&self, share: ShareId) -> String {
        let kind = self.shared(share).and_then(|shared| shared.kind);
        share_name(&self.name_in_call(share.user), kind, share.slot)
    }

    /// What the server says of `share`, in your call.
    fn shared(&self, share: ShareId) -> Option<ShareDto> {
        let people = self.client.voice_in(self.client.my_voice_channel()?);
        let seat = people.iter().find(|p| p.user_id == share.user)?;
        seat.share(share.slot)
    }

    /// `share` as it is now: another by the same person begins at another time.
    fn begun(&self, share: ShareId) -> Option<Begun> {
        Some((share, self.shared(share)?.since))
    }

    /// What others share in your call that you could watch and don't, while it isn't on screen.
    /// A sound alone has a line of its own (`listen_together.rs`).
    fn shares_to_watch(&self) -> Vec<ShareId> {
        let Some(call) = self.call_elsewhere() else {
            return Vec::new();
        };
        let sounds = self.sharers();
        let sound = |user| sounds.iter().any(|sharer| sharer.user == user);
        let tiles = self.share_tiles_in(&self.client.voice_in(call)).into_iter();
        let open = tiles
            .filter(|tile| !(tile.yours || tile.watching || tile.blocked || sound(tile.id.user)));
        open.map(|tile| tile.id).collect()
    }

    /// "Ines shares", "Ines and Kofi share".
    fn who_shares(&self, shares: &[ShareId]) -> String {
        let mut who: Vec<UserId> = shares.iter().map(|share| share.user).collect();
        // Both of one person's are beside each other.
        who.dedup();
        let names: Vec<String> = who.iter().map(|user| self.name_in_call(*user)).collect();
        match names.len() {
            1 => format!("{} shares", names[0]),
            _ => format!("{} share", all_of(&names)),
        }
    }

    /// The line in the picture's place, the one for `key`: a press on what it `says` goes to
    /// the call.
    fn render_share_line(
        &self,
        key: &str,
        says: String,
        does: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let back = reachable(div().id(SharedString::from(format!("share-line-back-{key}"))))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{says}. Back to the call")))
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(6.0))
            .flex()
            .items_center()
            .gap(px(7.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.bg(c.hover))
            .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)))
            .child(icon(Icon::Share, 14.0, c.accent_text))
            .child(div().min_w_0().truncate().child(says));
        let line = div()
            .debug_selector(|| "share-line".into())
            .h(px(LINE_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.sidebar)
            .text_size(px(t.size.small))
            .child(back)
            .child(does);
        (div().px(px(5.0)).py(px(2.0)).child(line)).into_any_element()
    }

    /// Watch `share`, large in the call; its little picture comes along when you leave that.
    fn render_watch(&self, share: ShareId, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let id = SharedString::from(format!("watch-share-{}", key(share)));
        let says = SharedString::from(format!("Watch {}", self.whose_share(share)));
        let watch = form::link(id, "Watch", t.colors.accent_text, &t)
            .aria_label(says)
            .debug_selector(|| "watch-share".into())
            .flex_none()
            .mr(px(8.0))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.back_to_call(window, cx);
                this.tile_does(TileId::Share(share), TileAction::Watch, window, cx);
            }));
        match self.client.says_who_watches() {
            true => watch.tip(Tooltip::builder(SHOWS_SHORT, t)),
            false => watch,
        }
    }

    /// Fold the picture of `share` away for as long as that goes on, or have it back.
    fn render_fold_picture(
        &self,
        share: ShareId,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (glyph, name) = match folded {
            true => (Icon::Unfold, "Show the picture"),
            false => (Icon::Fold, "Fold the picture away"),
        };
        IconButton::new("fold-share", glyph, name)
            .build(&self.theme)
            // The same keys on the picture and on the line: it goes from one to the other.
            .track_focus(&self.call_fold_keys.clone().tab_stop(true))
            .size(px(LINE_HEIGHT - 4.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.call_share_fold = this.begun(share).map(|share| (share, !folded));
                this.call_card_folded = !folded;
                // The picture that waited: a still screen sends no other for a long time.
                this.share_frame_came(share, cx);
                cx.notify();
            }))
    }

    /// The screen you were watching, small, with whose it is.
    fn render_card_picture(&self, share: ShareId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let video = self.share_videos.draw(share, Fit::Whole, cx)?;
        let t = self.theme;
        let c = t.colors;
        let whose = div()
            .absolute()
            .left(px(4.0))
            .bottom(px(4.0))
            .max_w(relative(0.9))
            .px(px(6.0))
            .rounded(px(t.radius.sm))
            .bg(c.panel.opacity(0.85))
            .text_size(px(t.size.caption))
            .text_color(c.text)
            .truncate()
            .child(self.whose_share(share));
        let fold = self
            .render_fold_picture(share, false, cx)
            .bg(c.panel.opacity(0.85));
        let picture = div()
            .debug_selector(|| "live-call-picture".to_owned())
            .relative()
            .w_full()
            .h(px(PICTURE_HEIGHT))
            .rounded(px(t.radius.md))
            .overflow_hidden()
            .bg(c.rail)
            .child(video)
            .children(rounded_off(t.radius.md, bar_ground(&t), &t))
            .child(whose)
            .child(div().absolute().top(px(4.0)).right(px(4.0)).child(fold));
        Some(
            div()
                .id("live-call")
                .debug_selector(|| "live-call".to_owned())
                .px(px(5.0))
                .py(Theme::space(1))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)))
                .child(picture)
                .into_any_element(),
        )
    }

    /// Why there are no faces: the server is away, most likely.
    fn render_nobody_shown(&self, call: ChannelId) -> AnyElement {
        let t = self.theme;
        note(self.nobody_shown(call), &t)
            .debug_selector(|| "live-call-nobody-shown".to_owned())
            .px(px(8.0))
            .min_w_0()
            .text_size(px(t.size.caption))
            .into_any_element()
    }
}

/// Which of the lines is `share`'s.
fn key(share: ShareId) -> String {
    format!("{}-{:?}", share.user, share.slot)
}

/// Over a video with `corner`s: the system draws one with square ones, so what's `under` it
/// covers them, and a line goes round it.
pub(crate) fn rounded_off(corner: f32, under: Hsla, t: &Theme) -> [Div; 2] {
    const COVER: f32 = 4.0;
    let over = || div().absolute();
    let cover = (over().inset(px(-COVER)).border(px(COVER)))
        .border_color(under)
        .rounded(px(corner + COVER));
    let line = (over().inset_0().border_1())
        .border_color(t.colors.line)
        .rounded(px(corner));
    [cut::from(cover, under, COVER), line]
}
