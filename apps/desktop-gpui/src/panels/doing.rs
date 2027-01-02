//! What an agent does on its job, as its ball shows it over the job's page. The page says it
//! in words.

use time::{Duration, OffsetDateTime};
use yapp_client_core::panels::PanelPage;
use yapp_protocol::panels::{PanelDto, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::ball::State;

/// For so long after its page said so, a job is just done. Later that's no news, however late
/// it's heard: the connection was lost, or nobody looked.
const JUST_DONE: Duration = Duration::MINUTE;

/// What the agent does on the job that `panel` is the tab of, going by its `page`; nothing if
/// that isn't known. Only what's sure: an agent nobody has heard from is at rest here, and not at
/// work.
pub(super) fn doing(
    panel: &PanelDto,
    page: Option<&PanelPage>,
    yours: bool,
    now: OffsetDateTime,
) -> Option<State> {
    let (job, page) = panel.job.as_ref().zip(page)?;
    // The server writes the first line of a job's page, which says how it stands.
    let stands = match page.content.first() {
        Some(WidgetNode::Rows { rows }) => rows.first().and_then(|row| row.tone),
        _ => None,
    };
    Some(match (job.over, stands?) {
        (true, RowTone::Good) if now + page.ahead < page.changed_at + JUST_DONE => State::Done,
        (true, RowTone::Bad) => State::Stuck,
        (false, _) if page.quiet_since.is_some() => State::Idle,
        (false, RowTone::Busy) => State::Working,
        (false, RowTone::Warning) if yours => State::YourYes,
        (false, RowTone::Warning) => State::Waiting,
        _ => State::Idle,
    })
}
