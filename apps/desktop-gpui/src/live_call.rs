//! Your call, wherever you are (idea 3). While you look at something else, its box at the
//! foot of the sidebar (`call_box.rs`) also has the faces, lit as people speak, and the
//! screen you were watching as a little picture. A press on them or on the call's name goes
//! back to it, from another workspace too.
//!
//! The picture costs little: it takes a new one twice a second at most (every few
//! seconds with less motion asked for), and none while the card is folded, which a short
//! window does to it.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{ShareFrame, ShareId};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;

use crate::lit_faces::Face;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::theme::Theme;
use crate::voice::{describe, speaking_ring};

#[cfg(test)]
mod tests;

/// A face on the card.
pub(crate) const FACE: f32 = 28.0;
/// The most faces, open and folded; the rest are a number.
const MOST_FACES: usize = 6;
const MOST_FOLDED: usize = 4;
/// A window shorter than this folds the card to its faces.
const FOLDS_UNDER: f32 = 640.0;
/// The little picture's height; its width is the card's.
const PICTURE_HEIGHT: f32 = 112.0;
/// How often the picture is a new one, and with less motion asked for.
const PICTURE_EVERY: Duration = Duration::from_millis(500);
const STILL_EVERY: Duration = Duration::from_secs(5);

/// How the card is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    /// Faces, and the picture if there is one.
    Open,
    /// The faces alone.
    Folded,
}

fn card(window_height: f32) -> Card {
    match window_height < FOLDS_UNDER {
        true => Card::Folded,
        false => Card::Open,
    }
}

/// How many of `people` show a face, and how many are only counted.
fn faces(people: usize, card: Card) -> (usize, usize) {
    let most = match card {
        Card::Open => MOST_FACES,
        Card::Folded => MOST_FOLDED,
    };
    // A number in place of one face would say less than the face.
    match people <= most {
        true => (people, 0),
        false => (most - 1, people - (most - 1)),
    }
}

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
    /// the sidebar, which has the card, is away or has the settings' list in its place.
    pub(crate) fn share_on_card(&self) -> Option<ShareId> {
        if self.sidebar_is() == Sits::Away || self.settings_page().is_some() {
            return None;
        }
        let people = self.client.voice_in(self.call_elsewhere()?);
        let watched = self.client.watched_shares();
        let mut shares = people
            .iter()
            .flat_map(|p| {
                let both = ShareId::both(p.user_id).into_iter();
                both.filter(|share| p.share(share.slot).is_some())
            })
            .filter(|share| watched.contains(share))
            // One that is popped out is drawn there.
            .filter(|share| !self.popped_out(crate::pop_out::Target::Share(*share)));
        let large = (self.enlarged_share).filter(|share| shares.clone().any(|s| s == *share));
        large.or_else(|| shares.next())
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
        if self.settings_page().is_some() {
            return None;
        }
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

    /// What the box has of the call besides while it isn't on screen, or nothing: the screen
    /// you were watching, and who's in it, unless this sidebar lists them at the room itself.
    pub(crate) fn render_live_call(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let call = self.call_elsewhere()?;
        let people = self.client.voice_in(call);
        let card = card(f32::from(window.viewport_size().height));
        self.call_card_folded = card == Card::Folded;
        let picture = match card {
            Card::Open => self.render_card_picture(cx),
            Card::Folded => None,
        };
        let here = self.workspaces.get(self.ws_ix);
        let listed = !self.in_your_place()
            && here.is_some_and(|ws| ws.channels.iter().any(|c| c.id == call));
        let faces = match (people.is_empty(), listed) {
            (true, _) => Some(self.render_nobody_shown(call)),
            (false, true) => None,
            (false, false) => Some(self.render_card_faces(&people, card, cx)),
        };
        if picture.is_none() && faces.is_none() {
            return None;
        }
        Some(
            div()
                .id("live-call")
                .debug_selector(|| "live-call".to_owned())
                .px(px(5.0))
                .py(Theme::space(1))
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)))
                .children(picture)
                .children(faces)
                .into_any_element(),
        )
    }

    /// The screen you were watching, small.
    fn render_card_picture(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let video = self
            .share_videos
            .draw(self.share_on_card()?, Fit::Whole, cx)?;
        let t = self.theme;
        let picture = div()
            .debug_selector(|| "live-call-picture".to_owned())
            .w_full()
            .h(px(PICTURE_HEIGHT))
            .rounded(px(t.radius.sm))
            .overflow_hidden()
            .bg(t.colors.rail)
            .child(video);
        Some(picture.into_any_element())
    }

    /// Why there are no faces: the server is away, most likely.
    fn render_nobody_shown(&self, call: ChannelId) -> AnyElement {
        let t = self.theme;
        div()
            .debug_selector(|| "live-call-nobody-shown".to_owned())
            .px(Theme::space(1))
            .min_w_0()
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child(self.nobody_shown(call))
            .into_any_element()
    }

    /// Who's in it: their faces, lit over the sidebar as they speak (`lit_faces.rs`), and
    /// how many more there are.
    fn render_card_faces(
        &mut self,
        people: &[VoiceStateDto],
        card: Card,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (shown, more) = faces(people.len(), card);
        let faces: Vec<AnyElement> = people
            .iter()
            .take(shown)
            .map(|state| {
                let person = self.person_in_call(state.user_id);
                let picture = self.render_avatar(&person, FACE, cx);
                div()
                    .id(SharedString::from(format!("live-call-{}", person.id)))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(describe(&person.display_name, state)))
                    // Room for the ring.
                    .m(px(3.0))
                    .child(self.lit_faces.note(Face::OnCard(person.id), picture))
                    .into_any_element()
            })
            .collect();
        div()
            .id("live-call-people")
            .role(Role::List)
            .aria_label("In the call")
            .flex()
            .items_center()
            .children(faces)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .pl(Theme::space(1))
                        .text_size(px(t.size.caption))
                        .text_color(t.colors.muted)
                        .child(format!("+{more}")),
                )
            })
            .into_any_element()
    }

    /// `user`'s face on the card, lit, while they speak.
    pub(crate) fn render_lit_card_face(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let level = self.speaking_level(user, cx)?;
        let person = self.person_in_call(user);
        let picture = self.render_avatar(&person, FACE, cx);
        let lit = speaking_ring(picture, FACE, Some(level), self.voice_ring(user));
        let lit = div().size_full().child(lit);
        Some(
            lit.debug_selector(|| "lit-on-card".to_owned())
                .into_any_element(),
        )
    }
}
