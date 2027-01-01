//! What's kept of a job beside its page, so that an app can draw it better ([`JobDto`]). It's stored
//! with the page and raises the same `rev`. Apps that don't know it have the page alone.

use serde::{Deserialize, Serialize};
use yapp_protocol::agent_tabs::{JobDto, JobPage, JobStepDto, StepStands};

use super::page::step_stands;

/// As it's stored in `app_panels.job`, which takes 16 KB. What [`check`](super::page::check) lets
/// through is never longer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::apps::panels) struct More {
    #[serde(default)]
    steps: Vec<JobStepDto>,
}

impl More {
    pub(super) fn of(job: &JobPage) -> More {
        let step = |step| JobStepDto {
            how: step_stands(step, job.how),
            title: step.title.trim().to_owned(),
        };
        More {
            steps: job.steps.iter().map(step).collect(),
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

    /// For whoever reads the tab.
    pub(in crate::apps::panels) fn shown(self) -> JobDto {
        JobDto { steps: self.steps }
    }
}
