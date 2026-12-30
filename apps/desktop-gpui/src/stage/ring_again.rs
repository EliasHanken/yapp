//! Ringing one person of your call again (`calls.again.v1`, #60): the button on the tile of
//! someone who isn't in it, and what a screen reader is told of it. The server says whether
//! it rings them, and how long they're left in peace in between; the button waits as long as
//! this device knows of, so that it's not pressed in vain.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Task, div, px,
};
use yapp_client_core::{ClientError, Elsewhere};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::calls::REST_UNANSWERED;
use yapp_protocol::http::UserDto;

use super::ringing::{Ghost, RING_FOR};
use super::{Detail, TileId, TileSize};
use crate::blocking::shown_name;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;

/// How it stands with ringing someone again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Again {
    Now,
    /// It rings them now, or was asked to.
    Rings,
    /// They're left in peace for so much longer after nobody answered.
    Rests(Duration),
    /// And much longer, as they declined.
    Declined(Duration),
}

/// Up to here a wait is a moment, and a minute.
const A_MOMENT: Duration = Duration::from_secs(20);
const A_MINUTE: Duration = Duration::from_secs(70);

fn soon(wait: Duration) -> &'static str {
    match wait {
        _ if wait <= A_MOMENT => "in a moment",
        _ if wait <= A_MINUTE => "in a minute",
        _ => "in a few minutes",
    }
}

impl Again {
    /// Why they can't be rung this moment.
    fn why_not(self, name: &str) -> Option<String> {
        match self {
            Again::Now => None,
            Again::Rings => Some(format!("Ringing {name}")),
            Again::Rests(wait) => Some(format!("You can ring {name} again {}", soon(wait))),
            Again::Declined(_) => Some(format!(
                "{name} declined. You can ring them again in a few minutes"
            )),
        }
    }

    /// The same in a menu, after what it would do.
    pub(crate) fn when(self) -> Option<&'static str> {
        match self {
            Again::Now => None,
            Again::Rings => Some("Ringing"),
            Again::Rests(wait) if wait <= A_MOMENT => Some("In a moment"),
            Again::Rests(wait) if wait <= A_MINUTE => Some("In a minute"),
            Again::Rests(_) => Some("In a few minutes"),
            Again::Declined(_) => Some("In a few minutes"),
        }
    }

    fn wait(self) -> Option<Duration> {
        match self {
            Again::Rests(wait) | Again::Declined(wait) => Some(wait),
            Again::Now | Again::Rings => None,
        }
    }
}

/// How it stands for someone who shows as `ghost`, if there's anything to offer: not while
/// the call's own first ring goes on. `rests` is how much longer they're left in peace.
fn again(ghost: Ghost, rung_again: bool, rests: Duration) -> Option<Again> {
    match ghost {
        Ghost::Ringing => rung_again.then_some(Again::Rings),
        _ if rests.is_zero() => Some(Again::Now),
        Ghost::Declined => Some(Again::Declined(rests)),
        Ghost::NoAnswer(_) | Ghost::Away(_) => Some(Again::Rests(rests)),
    }
}

/// Someone you rang again, until it's told what came of it.
#[derive(Debug)]
struct Asked {
    channel: ChannelId,
    user: UserId,
    at: Instant,
    /// The server said that it rings them.
    rings: bool,
}

/// What there is to tell of [`Asked`].
#[derive(Debug, PartialEq, Eq)]
enum News {
    None,
    Rings,
    /// What came of it, which ends it.
    Declined,
    NoAnswer(Option<Elsewhere>),
    /// It's over with nothing to tell: they came in, or it was long ago.
    Over,
}

impl Asked {
    /// They show as `ghost` now, or not at all.
    fn see(&mut self, ghost: Option<Ghost>, now: Instant) -> News {
        let age = now.saturating_duration_since(self.at);
        match ghost {
            None => News::Over,
            // The stage wasn't there to say so in time.
            Some(_) if age > RING_FOR + REST_UNANSWERED[0] => News::Over,
            Some(Ghost::Ringing) if self.rings => News::None,
            Some(Ghost::Ringing) => {
                self.rings = true;
                News::Rings
            }
            // As before you asked: the server hasn't answered yet.
            Some(_) if !self.rings => News::None,
            Some(Ghost::Declined) => News::Declined,
            Some(Ghost::NoAnswer(at) | Ghost::Away(at)) => News::NoAnswer(at),
        }
    }
}

/// What's kept of it between draws.
#[derive(Default)]
pub(super) struct RingingAgain {
    asked: Option<Asked>,
    /// Draws the stage again once the next of its rings, or rests, is over.
    looks: Option<(Instant, Task<()>)>,
}

impl Shell {
    /// How it stands with ringing `user` again, who shows as `ghost` in the call in `channel`.
    /// None where it isn't offered: an older server, or someone you blocked, whom it wouldn't
    /// ring.
    fn again_for(&self, channel: ChannelId, user: UserId, ghost: Ghost) -> Option<Again> {
        let client = &self.client;
        if !client.server_rings_again() || client.is_blocked(user) {
            return None;
        }
        let (now, asked) = (Instant::now(), &self.stage_look.ringing_again.asked);
        if (asked.as_ref()).is_some_and(|a| a.user == user && a.channel == channel && !a.rings) {
            return Some(Again::Rings);
        }
        let known = client.in_peace_until(channel, user);
        let rests = match known {
            Some(until) => until.saturating_duration_since(now),
            // Nothing was said of them: your call's first ring, if you started it.
            None => (self.ring_clock.rung_for(channel, now))
                .map(|rung| (RING_FOR + REST_UNANSWERED[0]).saturating_sub(rung))
                .unwrap_or_default(),
        };
        again(ghost, known.is_some(), rests)
    }

    /// The same for whoever is open in a menu, wherever they are.
    pub(crate) fn may_ring_again(&self, user: UserId) -> Option<Again> {
        let channel = self.client.voice_here()?;
        let ghosts = self.ghosts_in(channel, &self.client.voice_in(channel));
        let (_, ghost) = ghosts.into_iter().find(|(who, _)| *who == user)?;
        self.again_for(channel, user, ghost)
    }

    /// Ring `person` again in your call: only them.
    pub(crate) fn ring_again(&mut self, person: &UserDto, cx: &mut Context<Self>) {
        let (user, name) = (person.id, shown_name(person).to_owned());
        let Some(channel) = self.client.voice_here() else {
            return;
        };
        if self.may_ring_again(user) != Some(Again::Now) {
            return;
        }
        self.stage_look.ringing_again.asked = Some(Asked {
            channel,
            user,
            at: Instant::now(),
            rings: false,
        });
        cx.notify();
        #[cfg(test)]
        if tests::asks_nobody(channel, user, cx) {
            return;
        }
        let client = self.client.clone();
        let job = async move { client.ring_again(channel, user).await };
        let failed = move |this: &mut Self, e: &ClientError, cx: &mut Context<Self>| {
            this.stage_look.ringing_again.asked = None;
            this.show_failure(Some(&format!("Couldn't ring {name}")), e, cx)
        };
        self.voice_job_or(job, failed, cx);
    }

    /// The stage is about to be drawn with `ghosts`, who aren't in your call in `channel`: say
    /// what came of ringing one of them again, once, and look again when it next changes by
    /// itself.
    pub(super) fn follow_ghosts(
        &mut self,
        channel: ChannelId,
        ghosts: &[(UserId, Ghost)],
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let of = |user| ghosts.iter().find(|(who, _)| *who == user).map(|(_, g)| *g);
        let asked = &mut self.stage_look.ringing_again.asked;
        if let Some(asked) = asked.as_mut().filter(|asked| asked.channel == channel) {
            let user = asked.user;
            let news = asked.see(of(user), now);
            let name = shown_name(&self.ghost_person(user)).to_owned();
            let (words, over) = match news {
                News::None => (None, false),
                News::Rings => (Some(format!("Ringing {name}.")), false),
                News::Declined => (Some(format!("{name} declined.")), true),
                News::NoAnswer(at) => {
                    let at = match at {
                        None => "",
                        Some(Elsewhere::Offline) => " They're offline.",
                        Some(Elsewhere::InAnotherCall) => " They're in another call.",
                    };
                    (Some(format!("{name} didn't answer.{at}")), true)
                }
                News::Over => (Some(String::new()), true),
            };
            if let Some(words) = words {
                self.stage_look.say(words);
            }
            if over {
                self.stage_look.ringing_again.asked = None;
            }
        }

        let again = self.client.rung_again_in(channel);
        let first = self.ring_clock.rung_for(channel, now);
        let ends = ghosts.iter().filter_map(|(user, ghost)| match ghost {
            Ghost::Ringing => {
                let since = again.iter().find(|(who, _)| who == user);
                let rung = since.map(|(_, at)| now.saturating_duration_since(*at));
                Some(RING_FOR.saturating_sub(rung.or(first)?))
            }
            _ => self.again_for(channel, *user, *ghost)?.wait(),
        });
        let Some(next) = ends.min().map(|wait| now + wait) else {
            self.stage_look.ringing_again.looks = None;
            return;
        };
        let looks = &self.stage_look.ringing_again.looks;
        if (looks.as_ref()).is_some_and(|(at, _)| *at > now && *at <= next) {
            return;
        }
        let timer = cx.background_executor().timer(next - now);
        let look = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.stage_look.ringing_again.looks = None;
                cx.notify();
            });
        });
        self.stage_look.ringing_again.looks = Some((next, look));
    }

    /// `tile`, of `person` who shows as `ghost`, with the button that rings them again over
    /// its corner, where there's room for one: not faded with their face. It stays while it
    /// rings, so that the keys do too.
    pub(super) fn with_ring_again(
        &self,
        tile: AnyElement,
        person: UserDto,
        ghost: Ghost,
        size: TileSize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let channel = self.client.voice_here();
        let again = channel.and_then(|channel| self.again_for(channel, person.id, ghost));
        let Some(again) = again.filter(|_| size.detail() != Detail::Sign) else {
            return tile;
        };
        let t = self.theme;
        let id = TileId::Person(person.id);
        let name = shown_name(&person);
        let button = IconButton::new(id.part("ring"), Icon::Call, format!("Ring {name} again"));
        let button = match size.roomy() {
            true => button.words("Ring again"),
            false => button,
        };
        let button = match again.why_not(name) {
            Some(why) => button.hint(why).not_yet(),
            None => button,
        };
        let button = button
            .build(&t)
            .tab_stop(self.stage_look.is_stop(id))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.ring_again(&person, cx)
            }));
        let over = div()
            .absolute()
            .top(Theme::space(1))
            .right(Theme::space(1))
            .rounded(px(t.radius.sm))
            .bg(t.colors.bg.opacity(0.9))
            // Pressed, not dragged.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button);
        div().relative().child(tile).child(over).into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests;
