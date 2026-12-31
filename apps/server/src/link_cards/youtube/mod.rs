//! Videos on YouTube (#597): a link to one gets a card with its picture, title and channel.
//! YouTube is asked by this server, on its own account and apart from GitHub: what either
//! allows or refuses says nothing about the other.

mod ask;
mod links;
mod picture;
mod serve;
pub(super) mod store;

use std::time::Duration;

use time::OffsetDateTime;
use tokio::sync::Notify;
use uuid::Uuid;
use yapp_domain::{LinkPictureId, UserId};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState};

use self::ask::{About, Asking, Said, TooMuch};
pub use self::ask::{PICTURES_URL, SITE_URL};
pub(super) use self::links::{Video, may_hold_videos};
pub use self::serve::picture;
use super::budget::Budget;
use super::{Cause, Shares, tell_all};
use crate::app::AppState;
use crate::error::AppError;

/// How long YouTube is left alone once it says this server asked too much.
const PAUSE: time::Duration = time::Duration::HOUR;

/// How links to videos get their cards. YouTube names no limit, so these are ours.
#[derive(Debug, Clone)]
pub struct YouTubeConfig {
    /// [`SITE_URL`], or a stand-in on this machine.
    pub site_url: String,
    /// [`PICTURES_URL`], or a stand-in on this machine.
    pub pictures_url: String,
    /// Requests this server makes in an hour.
    pub per_hour: u32,
    /// Videos one person's links may have looked at.
    pub looks_per_person: (usize, Duration),
    /// And those of everyone in a workspace together.
    pub looks_per_workspace: (usize, Duration),
    /// Videos looked at again because of the channels one person opens. Apart from their
    /// links' share, which opening channels must never use up.
    pub visits_per_person: (usize, Duration),
    /// And those of everyone in a workspace together.
    pub visits_per_workspace: (usize, Duration),
}

impl Default for YouTubeConfig {
    fn default() -> Self {
        let hour = Duration::from_secs(60 * 60);
        YouTubeConfig {
            site_url: SITE_URL.to_owned(),
            pictures_url: PICTURES_URL.to_owned(),
            per_hour: 120,
            // With two requests a video, the second for its picture, links and visits
            // together are under 15 requests an hour for a person, and 30 for a workspace.
            looks_per_person: (5, hour),
            looks_per_workspace: (10, hour),
            visits_per_person: (2, hour),
            visits_per_workspace: (5, hour),
        }
    }
}

/// Cards for videos, as part of [`super::LinkCards`].
pub(super) struct YouTube {
    asking: Asking,
    per_hour: u32,
    for_links: Shares,
    for_visits: Shares,
    /// Rung when a video starts waiting to be looked at.
    wanted: Notify,
}

impl YouTube {
    pub(super) fn new(config: &YouTubeConfig) -> anyhow::Result<Self> {
        Ok(YouTube {
            asking: Asking::new(&config.site_url, &config.pictures_url)?,
            per_hour: config.per_hour,
            for_links: Shares::new(config.looks_per_person, config.looks_per_workspace),
            for_visits: Shares::new(config.visits_per_person, config.visits_per_workspace),
            wanted: Notify::new(),
        })
    }

    /// Whether whoever asked for `wanted` may cause one more look now.
    fn may_ask(&self, wanted: &store::Wanted) -> bool {
        let shares = match wanted.cause {
            Cause::Link => &self.for_links,
            Cause::Visit | Cause::Number => &self.for_visits,
        };
        shares.take(wanted.person, wanted.workspace)
    }

    /// Queue `videos` to be looked at, for what `person` did.
    pub(super) async fn ask(
        &self,
        state: &AppState,
        person: UserId,
        cause: Cause,
        videos: &[Uuid],
    ) -> Result<(), AppError> {
        if !videos.is_empty() {
            let mut conn = state.pool.acquire().await?;
            store::want(&mut conn, videos, person, cause).await?;
            self.wanted.notify_one();
        }
        Ok(())
    }

    /// Look at the videos that wait, until shutdown; besides when a new one does, `every` so
    /// often.
    pub(super) async fn run(&self, state: &AppState, every: Duration) {
        let mut budget = Budget::new(self.per_hour, OffsetDateTime::now_utc());
        loop {
            tokio::select! {
                () = self.wanted.notified() => {}
                () = tokio::time::sleep(every) => {}
            }
            if let Err(e) = self.look_at_wanted(state, &mut budget).await {
                tracing::warn!(error = %e, "looking at YouTube's videos failed");
            }
        }
    }

    /// Look at each video that waits, one after the other, as far as `budget` goes.
    async fn look_at_wanted(&self, state: &AppState, budget: &mut Budget) -> Result<(), AppError> {
        while let Some(wanted) = store::next_wanted(&state.pool).await? {
            // New ones come first, so once one may not be asked about, none may.
            if !budget.allows(wanted.need(), OffsetDateTime::now_utc()) {
                break;
            }
            if !self.may_ask(&wanted) {
                tracing::debug!(person = %wanted.person, "a video isn't looked at: too many lately");
                store::give_up(&state.pool, &wanted).await?;
                continue;
            }
            budget.spend();
            let now = OffsetDateTime::now_utc();
            let said = self.asking.about(&wanted.video).await;
            let found = match said {
                Said::Shows(about) => {
                    budget.spend();
                    let picture = self.asking.picture(&wanted.video).await;
                    picture.map(|picture| Some(Found::of(&wanted.video, about, picture, now)))
                }
                Said::Nothing => Ok(None),
                Said::NoAnswer => {
                    store::unanswered(&state.pool, wanted.id).await?;
                    continue;
                }
                Said::TooMuch => Err(TooMuch),
            };
            let Ok(found) = found else {
                tracing::info!("YouTube has had enough requests for now: cards wait");
                budget.pause(Some(now + PAUSE), now);
                store::unanswered(&state.pool, wanted.id).await?;
                return Ok(());
            };
            if store::answered(&state.pool, wanted.id, found.as_ref()).await? {
                tell_all(state, wanted.id).await?;
            }
        }
        Ok(())
    }
}

/// What a look at a video brought.
struct Found {
    card: LinkCardDto,
    /// The one its card names.
    picture: Option<(LinkPictureId, Vec<u8>)>,
}

impl Found {
    fn of(video: &Video, about: About, picture: Option<Vec<u8>>, now: OffsetDateTime) -> Found {
        let picture = picture.map(|bytes| (LinkPictureId::new(), bytes));
        Found {
            card: card(video, about, picture.as_ref().map(|(id, _)| *id), now),
            picture,
        }
    }
}

/// The card YouTube's answer makes. An app that knows no videos skips it, but has to read it:
/// what only GitHub's items have is there and says nothing.
fn card(
    video: &Video,
    about: About,
    picture: Option<LinkPictureId>,
    now: OffsetDateTime,
) -> LinkCardDto {
    LinkCardDto {
        url: video.page(),
        kind: LinkCardKind::YouTube,
        repo: String::new(),
        number: 0,
        title: about.title,
        state: LinkCardState::Plain,
        assignees: Vec::new(),
        workflow: None,
        branch: None,
        name: None,
        author: Some(about.channel).filter(|c| !c.is_empty()),
        lines: None,
        picture,
        as_of: now,
    }
}
