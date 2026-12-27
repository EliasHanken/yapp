//! Asking about people for their card (#835): one question about each at a time, whoever
//! wants to know, and the answer goes to their card alone. What was seen before is on the
//! card meanwhile, so this only brings what changed. Your own card is ready before you open
//! it, and someone else's is begun as you press on them.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use yapp_client_core::ClientError;
use yapp_domain::UserId;
use yapp_protocol::http::{ProfileDto, UserDto};

use super::PICTURE;
use crate::shell::Shell;

/// The questions under way.
#[derive(Default)]
pub(super) struct Asks {
    /// Whose profile is asked for, and whether it changed since: then it's asked again.
    profiles: HashMap<UserId, bool>,
    in_common: HashSet<UserId>,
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
        let again = self.profile_card.asks.profiles.remove(&who);
        if let Ok(profile) = &answer {
            self.make_card_pictures(profile, cx);
        }
        if let Some(card) = self.card_of(who) {
            card.profile.answered(answer);
            cx.notify();
        }
        if again == Some(true) {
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
        let seen = self.client.remembered_profile(user.id);
        let seen = seen.unwrap_or_else(|| ProfileDto::default_for(user.clone()));
        self.make_card_pictures(&seen, cx);
        self.ask_profile(user.id, false, cx);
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
        if !self.fixture {
            self.ask_profile(self.client.user_id(), true, cx);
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
