//! Asking about people for their card (#835): one question about each at a time, whoever
//! wants to know, and the answer goes to their card alone. What was seen before is on the
//! card meanwhile, so this only brings what changed. Your own card is ready before you open
//! it, and someone else's is begun as you rest or press on them (`ahead.rs`).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::Context;
use yapp_client_core::ClientError;
use yapp_domain::UserId;
use yapp_protocol::http::{ProfileDto, UserDto};

use super::PICTURE;
use crate::shell::Shell;

/// A press held longer than this isn't what an answer was for.
const JUST_NOW: Duration = Duration::from_secs(5);

/// The questions under way.
#[derive(Default)]
pub(super) struct Asks {
    /// Whose profile is asked for, and whether it changed since: then it's asked again.
    profiles: HashMap<UserId, bool>,
    in_common: HashSet<UserId>,
    /// Whom you pressed or rested on last, and once the answer about them is here, since when.
    pressed: Option<(UserId, Option<Instant>)>,
    /// The display your own card's pictures were made for, by its scale.
    ready_at: f32,
}

impl Shell {
    /// Ask for `who`'s profile, unless that's under way; `changed`: an answer on its way may
    /// be from before.
    pub(super) fn ask_profile(&mut self, who: UserId, changed: bool, cx: &mut Context<Self>) {
        let asks = &mut self.profile_card.asks.profiles;
        if let Some(again) = asks.get_mut(&who) {
            *again |= changed;
            return;
        }
        asks.insert(who, false);
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.profile(who).await });
        cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| this.profile_answered(who, answer, cx));
        })
        .detach();
    }

    fn profile_answered(
        &mut self,
        who: UserId,
        answer: Result<ProfileDto, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let again = self.profile_card.asks.profiles.remove(&who) == Some(true);
        let wanted = !self.ahead.moved_on_from(who) || self.card_of(who).is_some();
        if let Some((pressed, here)) = &mut self.profile_card.asks.pressed
            && *pressed == who
        {
            *here = (answer.is_ok() && !again).then(|| cx.background_executor().now());
        }
        if let Ok(profile) = &answer
            && wanted
        {
            self.make_card_pictures(profile, cx);
        }
        if let Some(card) = self.card_of(who) {
            let failed = answer.is_err();
            card.profile.answered(answer);
            card.not_refreshed = failed && card.profile.value().is_some();
            cx.notify();
        }
        if again && wanted {
            self.ask_profile(who, false, cx);
        }
    }

    /// Which of your workspaces `who` is in, unless that's being asked.
    pub(super) fn ask_in_common(&mut self, who: UserId, cx: &mut Context<Self>) {
        if !self.profile_card.asks.in_common.insert(who) {
            return;
        }
        let client = self.client.clone();
        let workspaces = self.workspaces.iter().map(|w| w.id).collect();
        let job = (self.rt).spawn(async move { client.in_common(who, workspaces).await });
        cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                this.profile_card.asks.in_common.remove(&who);
                if let Some(known) = this.card_of(who).and_then(|c| c.in_common.as_mut()) {
                    known.answered(answer);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The pointer went down on `user`: by the time it comes up and their card opens, what
    /// it shows is on its way.
    pub(crate) fn card_ahead(&mut self, user: &UserDto, cx: &mut Context<Self>) {
        // Pressed again, the card closes.
        if self.fixture || self.card_of(user.id).is_some() {
            return;
        }
        self.ahead.stop();
        self.ahead.pressed(user.id);
        let seen = self.client.remembered_profile(user.id);
        let seen = seen.unwrap_or_else(|| ProfileDto::default_for(user.clone()));
        self.make_card_pictures(&seen, cx);
        // Resting on them may have brought it.
        if !self.just_came(user.id, cx) {
            self.profile_card.asks.pressed = Some((user.id, None));
            self.ask_profile(user.id, false, cx);
        }
    }

    /// The pointer rests on `user`: ask for their profile, unless their card is open.
    pub(crate) fn person_ahead(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        let asks = !self.just_came(user, cx) && self.card_of(user).is_none();
        if asks {
            self.profile_card.asks.pressed = Some((user, None));
            self.ask_profile(user, false, cx);
        }
        asks
    }

    /// How many profiles, pictures and banners are on their way.
    pub(crate) fn profiles_under_way(&self) -> usize {
        self.profile_card.asks.profiles.len() + self.profile_images.under_way()
    }

    fn just_came(&self, who: UserId, cx: &Context<Self>) -> bool {
        let now = cx.background_executor().now();
        (self.profile_card.asks.pressed).is_some_and(|(pressed, here)| {
            pressed == who && here.is_some_and(|at| now.duration_since(at) < JUST_NOW)
        })
    }

    /// Whether the answer to the press that opens `who`'s card is here already.
    pub(super) fn came_with_the_press(&mut self, who: UserId, cx: &Context<Self>) -> bool {
        let came = self.just_came(who, cx);
        self.profile_card.asks.pressed = None;
        came
    }

    /// Someone changed (`None`: anyone may have): what the press brought may be from before,
    /// and an answer on its way too, so that's asked for again.
    pub(super) fn asked_may_be_old(&mut self, whose: Option<UserId>) {
        let is = |who: &UserId| whose.is_none_or(|whose| whose == *who);
        let asks = &mut self.profile_card.asks;
        let profiles = asks.profiles.iter_mut().filter(|(who, _)| is(who));
        profiles.for_each(|(_, again)| *again = true);
        (asks.pressed).take_if(|(who, here)| here.is_some() && is(who));
    }

    /// Your own card is opened most: its pictures are there before, made for a display of
    /// this `scale`.
    pub(crate) fn ready_your_card(&mut self, scale: f32, cx: &mut Context<Self>) {
        let made_for = std::mem::replace(&mut self.profile_card.asks.ready_at, scale);
        if self.fixture || made_for == scale {
            return;
        }
        let me = self.client.user_id();
        if let Some(yours) = self.client.remembered_profile(me) {
            self.make_card_pictures(&yours, cx);
        }
    }

    /// Something of yours changed, perhaps on another device.
    pub(crate) fn you_changed(&mut self, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let me = self.client.user_id();
        // The client asks for it as it connects.
        match self.client.remembered_profile(me) {
            Some(yours) if self.client.your_profile_is_new() => self.make_card_pictures(&yours, cx),
            _ => self.ask_profile(me, true, cx),
        }
    }

    fn make_card_pictures(&mut self, profile: &ProfileDto, cx: &mut Context<Self>) {
        if let Some(id) = profile.user.avatar {
            (self.profile_images).picture(id, PICTURE, &self.client, &self.rt, cx, |s| {
                &mut s.profile_images
            });
        }
        if let Some(id) = profile.banner {
            self.banner_for_card(id, cx);
        }
    }

    /// Whether `who`'s profile is being asked for.
    #[cfg(test)]
    pub(super) fn is_asking(&self, who: UserId) -> bool {
        self.profile_card.asks.profiles.contains_key(&who)
    }
}
