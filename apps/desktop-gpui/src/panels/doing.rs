//! What an agent does on its job, as its ball shows it over the job's page. The page says it
//! in words.

use yapp_client_core::panels::PanelPage;
use yapp_protocol::panels::{PanelDto, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::ball::State;

/// What the agent does on the job that `panel` is the tab of, going by its `page`. Only what's
/// sure: an agent nobody has heard from is at rest here, and not at work.
pub(super) fn doing(panel: &PanelDto, page: Option<&PanelPage>, yours: bool) -> State {
    let Some((job, page)) = panel.job.as_ref().zip(page) else {
        return State::Idle;
    };
    // The server writes the first line of a job's page, which says how it stands.
    let stands = match page.content.first() {
        Some(WidgetNode::Rows { rows }) => rows.first().and_then(|row| row.tone),
        _ => None,
    };
    match (job.over, stands) {
        (true, Some(RowTone::Good)) => State::Done,
        (true, Some(RowTone::Bad)) => State::Stuck,
        (false, _) if page.quiet_since.is_some() => State::Idle,
        (false, Some(RowTone::Busy)) => State::Working,
        (false, Some(RowTone::Warning)) if yours => State::YourYes,
        (false, Some(RowTone::Warning)) => State::Waiting,
        _ => State::Idle,
    }
}
