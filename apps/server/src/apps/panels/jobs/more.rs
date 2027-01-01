//! What's kept of a job beside its page, so that an app can draw it better ([`JobDto`]). It's stored
//! with the page and raises the same `rev`. Apps that don't know it have the page alone.
//!
//! **What came of the job** is named by the agent and stored as that: which page, which picture, and
//! its word on it. Nothing says there that somebody may see it. Who reads the tab is told of a page
//! what Docs tells them, asked anew at each request ([`More::shown`]). An agent may name more, or another
//! picture, for as long as the job goes on. That's another `rev`, as any word of it.

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use yapp_app_manifest::Scope;
use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::agent_tabs::{
    JobDto, JobMade, JobMadeDto, JobPage, JobStep, JobStepDto, MadePageDto, StepStands,
};

use super::page::step_stands;
use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::docs::{named, pictures};
use crate::error::AppError;

/// As it's stored in `app_panels.job`, which takes 16 KB. What [`check`](super::page::check) lets
/// through is never longer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::apps::panels) struct More {
    #[serde(default)]
    steps: Vec<JobStepDto>,
    #[serde(default)]
    made: Vec<JobMade>,
}

impl More {
    pub(super) fn of(job: &JobPage) -> More {
        let step = |step: &JobStep| JobStepDto {
            how: step_stands(step, job.how),
            title: step.title.trim().to_owned(),
            by: step.by,
        };
        let made = |one: &JobMade| JobMade {
            says: one.says.as_ref().map(|says| says.trim().to_owned()),
            ..one.clone()
        };
        More {
            steps: job.steps.iter().map(step).collect(),
            made: job.made.iter().map(made).collect(),
        }
    }

    /// The job ended without a word from the agent, and not because it was done: as
    /// [`ended`](super::page::ended) does with the page.
    pub(super) fn ended(&mut self) {
        for step in &mut self.steps {
            if step.how == StepStands::Now {
                step.how = StepStands::Unfinished;
            }
        }
    }

    /// For `reader`, who reads the tab in `workspace`.
    pub(in crate::apps::panels) async fn shown(
        self,
        state: &AppState,
        db: &mut PgConnection,
        reader: (UserId, WorkspaceId),
    ) -> Result<JobDto, AppError> {
        Ok(JobDto {
            steps: self.steps,
            made: made_for(state, db, reader, self.made).await?,
        })
    }
}

/// What `reader` sees of `made` now.
async fn made_for(
    state: &AppState,
    db: &mut PgConnection,
    (reader, workspace): (UserId, WorkspaceId),
    made: Vec<JobMade>,
) -> Result<JobMadeDto, AppError> {
    if made.is_empty() {
        return Ok(JobMadeDto::default());
    }
    // Without docs nobody can open one.
    let titles = match state.config.docs {
        true => named::titles(db, reader, workspace, made.iter().map(|one| one.doc)).await?,
        false => Default::default(),
    };
    let mut shown = JobMadeDto::default();
    // Of those whose picture is gone the page is left, once, if nothing else shows it.
    let mut without = Vec::new();
    for JobMade { doc, picture, says } in made {
        let Some(title) = titles.get(&doc).cloned() else {
            shown.hidden += 1;
            continue;
        };
        let is_gone = match picture {
            Some(picture) => !pictures::is_on(db, doc, picture).await?,
            None => false,
        };
        if is_gone {
            without.push(shown.pages.len());
        }
        shown.pages.push(MadePageDto {
            doc,
            title,
            picture: picture.filter(|_| !is_gone),
            // It was about what somebody took out.
            says: says.filter(|_| !is_gone),
        });
    }
    for at in without.into_iter().rev() {
        let doc = shown.pages[at].doc;
        if shown.pages.iter().filter(|page| page.doc == doc).count() > 1 {
            shown.pages.remove(at);
        }
    }
    Ok(shown)
}

/// The agent `bot` may read each page of `made` now, and the picture is on it. What its tab names
/// `already` was asked when it came. It isn't asked again, or a page that somebody deletes would keep
/// the job from saying that it's done; and were it left out instead, whoever can't see the page would
/// hear from the number that it's gone.
///
/// All refusals are one, so none says that there's such a page.
pub(super) async fn ensure_may_name(
    state: &AppState,
    db: &mut PgConnection,
    bot: &BotPrincipal,
    made: &[JobMade],
    already: Option<&More>,
) -> Result<(), AppError> {
    let already = already.map_or(&[][..], |more| &more.made);
    let is_new = |one: &&JobMade| {
        let is_it = |was: &JobMade| (was.doc, was.picture) == (one.doc, one.picture);
        !already.iter().any(is_it)
    };
    let new: Vec<&JobMade> = made.iter().filter(is_new).collect();
    if new.is_empty() {
        return Ok(());
    }
    let no = || {
        AppError::InvalidRequest(
            "made: a page that the agent can't read, or a picture that isn't on it".into(),
        )
    };
    if !state.config.docs || !bot.scopes.contains(&Scope::DocsRead) {
        return Err(no());
    }
    let pages = new.iter().map(|one| one.doc);
    let seen = named::titles(db, bot.user.id, bot.workspace, pages).await?;
    for one in new {
        let is_there = seen.contains_key(&one.doc)
            && match one.picture {
                Some(picture) => pictures::is_on(db, one.doc, picture).await?,
                None => true,
            };
        if !is_there {
            return Err(no());
        }
    }
    Ok(())
}
