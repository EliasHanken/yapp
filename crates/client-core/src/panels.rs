//! The panels bots keep in channels (`panels.v1`, docs/plans/2026-12-23-app-panels.md): which
//! a channel has, and their pages. A page is fetched while someone looks at it and held only
//! in the app's memory. Its buttons are pressed as a widget's are (`interactions.rs`).

use std::sync::atomic::Ordering;
use std::time::Duration;

use reqwest::Method;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InstallationId, Known as _};
use yapp_protocol::agent_tabs::{
    AllowTabsRequest, JobDto, KeepTabRequest, TabAgentDto, TabAgentsResponse,
};
use yapp_protocol::panels::{
    AddPanelRequest, AvailablePanelsResponse, ChangePanelRequest, PanelAnswer, PanelDto, PanelState,
};
use yapp_protocol::widgets::WidgetNode;

use crate::client::ClientHandle;
use crate::error::Result;

/// The longest [`a_moment`] is, in milliseconds.
const A_MOMENT: u64 = 700;

/// How long to wait before fetching a page the server told of: everyone who looks at it is
/// told in the same instant.
pub fn a_moment() -> Duration {
    Duration::from_millis(fastrand::u64(0..=A_MOMENT))
}

/// Which panel of a channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PanelKey {
    pub installation: InstallationId,
    /// Its id in the app's manifest.
    pub panel: String,
}

impl From<&PanelDto> for PanelKey {
    fn from(panel: &PanelDto) -> Self {
        PanelKey {
            installation: panel.installation_id,
            panel: panel.panel_id.clone(),
        }
    }
}

/// A page as it was last heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelPage {
    /// Only says whether another page is the same.
    pub rev: u64,
    pub content: Vec<WidgetNode>,
    pub changed_at: OffsetDateTime,
    /// When its bot last sent it, also if nothing on it was new.
    pub sent_at: OffsetDateTime,
    /// Since when nothing was heard of its bot, if that's too long.
    pub quiet_since: Option<OffsetDateTime>,
    /// How far the server's clock was ahead of this one's when the page came.
    pub ahead: time::Duration,
    /// What else is known of an agent's job. Nothing if the server doesn't say: then the page's
    /// blocks are all there is. What came of the job can be another for the same `rev`: it's what
    /// one may see now.
    pub job: Option<JobDto>,
}

impl PanelPage {
    /// How old it is: since when, and of what. Of something measured it matters when that was,
    /// so a page with a chart goes by when its bot was heard, also if nothing changed. Of the
    /// rest, by when it became so.
    pub fn age(&self) -> (&'static str, OffsetDateTime) {
        let measured = |node: &WidgetNode| matches!(node, WidgetNode::Chart(_));
        match self.content.iter().any(measured) {
            true => ("heard", self.sent_at),
            false => ("changed", self.changed_at),
        }
    }
}

/// What a panel has to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelShows {
    Page(PanelPage),
    /// Its bot has put nothing there yet, or took it back.
    Nothing,
    /// Something this app is too old for.
    NeedsNewer,
}

impl PanelShows {
    /// What it shows after `answer`, having shown `before`. Nothing: the server says it's as
    /// it was, but it isn't here, so ask for all of it. It's `here` on this clock.
    pub fn after(
        answer: PanelAnswer,
        before: Option<PanelShows>,
        here: OffsetDateTime,
    ) -> Option<PanelShows> {
        match answer {
            PanelAnswer::Page {
                rev,
                content,
                changed_at,
                sent_at,
                quiet_since,
                now,
                job,
            } => Some(PanelShows::Page(PanelPage {
                rev,
                content,
                changed_at,
                sent_at,
                quiet_since,
                ahead: now.map_or(time::Duration::ZERO, |now| now - here),
                job,
            })),
            PanelAnswer::Unchanged {
                rev,
                sent_at,
                quiet_since,
                made,
            } => match before {
                Some(PanelShows::Page(page)) if page.rev == rev => {
                    Some(PanelShows::Page(PanelPage {
                        sent_at,
                        quiet_since,
                        job: page.job.map(|job| JobDto { made, ..job }),
                        ..page
                    }))
                }
                _ => None,
            },
            PanelAnswer::Nothing { .. } => Some(PanelShows::Nothing),
            PanelAnswer::Unknown => Some(PanelShows::NeedsNewer),
        }
    }

    pub fn page(&self) -> Option<&PanelPage> {
        match self {
            PanelShows::Page(page) => Some(page),
            PanelShows::Nothing | PanelShows::NeedsNewer => None,
        }
    }
}

impl ClientHandle {
    /// Whether the server has panels: ask for them only then.
    pub fn server_has_panels(&self) -> bool {
        self.shared.server_panels.load(Ordering::Relaxed)
    }

    /// The panels in `channel`, in the order of their tabs. One in a state this app doesn't
    /// know isn't among them: it may be one not everyone should see.
    pub async fn panels(&self, channel: ChannelId) -> Result<Vec<PanelDto>> {
        let mut panels = self.shared.api.panels(channel).await?;
        panels.retain(|panel| panel.state.is_known());
        Ok(panels)
    }

    /// The page of `panel` in `channel`, or that it's still the one of `rev`.
    pub async fn panel(
        &self,
        channel: ChannelId,
        panel: &PanelKey,
        rev: Option<u64>,
    ) -> Result<PanelAnswer> {
        Ok(self.shared.api.panel(channel, panel, rev).await?)
    }

    /// What someone who manages channels could add to `channel`.
    pub async fn available_panels(&self, channel: ChannelId) -> Result<AvailablePanelsResponse> {
        Ok(self.shared.api.available_panels(channel).await?)
    }

    /// Put `panel` in `channel` to try it: only you see its page.
    pub async fn try_panel(&self, channel: ChannelId, panel: &PanelKey) -> Result<PanelDto> {
        let req = AddPanelRequest {
            installation_id: panel.installation,
            panel_id: panel.panel.clone(),
            state: PanelState::Trying,
        };
        Ok(self.shared.api.add_panel(channel, &req).await?)
    }

    /// Show `panel`, which you're trying in `channel`, to everyone there.
    pub async fn show_panel(&self, channel: ChannelId, panel: &PanelKey) -> Result<PanelDto> {
        let req = ChangePanelRequest {
            state: PanelState::Shown,
        };
        Ok(self.shared.api.change_panel(channel, panel, &req).await?)
    }

    /// Take `panel` out of `channel`, with its page.
    pub async fn remove_panel(&self, channel: ChannelId, panel: &PanelKey) -> Result<()> {
        Ok(self.shared.api.remove_panel(channel, panel).await?)
    }

    /// Whether agents make tabs for their jobs there (`agents.tab.v1`).
    pub fn server_agents_make_tabs(&self) -> bool {
        self.shared.server_agents_tab.load(Ordering::Relaxed)
    }

    /// The agents in `channel`, which you manage, and whether each may make tabs there.
    pub async fn tab_agents(&self, channel: ChannelId) -> Result<Vec<TabAgentDto>> {
        let path = format!("/v1/channels/{channel}/agent-tabs");
        let all: TabAgentsResponse = self.shared.api.get_json(&path).await?;
        Ok(all.agents)
    }

    /// Say that `agent` may make tabs in `channel`, or take it back, and its tabs with it.
    pub async fn allow_tabs(
        &self,
        channel: ChannelId,
        agent: InstallationId,
        allowed: bool,
    ) -> Result<TabAgentDto> {
        let path = format!("/v1/channels/{channel}/agent-tabs/{agent}");
        let yes = AllowTabsRequest { allowed };
        Ok(self.shared.api.ask_json(Method::PUT, &path, &yes).await?)
    }

    /// Keep the agent's tab `panel` of `channel` once its job is over, or let it go again.
    pub async fn keep_tab(
        &self,
        channel: ChannelId,
        panel: &PanelKey,
        kept: bool,
    ) -> Result<PanelDto> {
        let (installation, panel) = (panel.installation, &panel.panel);
        let path = format!("/v1/channels/{channel}/panels/{installation}/{panel}/kept");
        let kept = KeepTabRequest { kept };
        Ok(self.shared.api.ask_json(Method::PUT, &path, &kept).await?)
    }

    /// Pretend agents make tabs there, or not.
    #[cfg(feature = "testing")]
    pub fn pretend_agents_make_tabs(&self, has: bool) {
        self.shared.server_agents_tab.store(has, Ordering::Relaxed);
    }

    /// Pretend the server has panels, or not.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_panels(&self, has: bool) {
        self.shared.server_panels.store(has, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;
    use yapp_domain::DocId;
    use yapp_protocol::agent_tabs::{JobMadeDto, JobStepDto, MadePageDto, StepStands};

    const THEN: OffsetDateTime = datetime!(2026-12-24 20:41 UTC);

    fn job() -> JobDto {
        JobDto {
            steps: vec![JobStepDto {
                title: "Run the tests".into(),
                how: StepStands::Past,
                failed: false,
                instead: None,
                by: None,
                count: None,
            }],
            made: made(),
        }
    }

    fn sent(rev: u64) -> PanelAnswer {
        PanelAnswer::Page {
            rev,
            content: vec![WidgetNode::text(format!("page {rev}"))],
            changed_at: THEN,
            sent_at: THEN,
            quiet_since: None,
            now: Some(THEN + time::Duration::minutes(2)),
            job: Some(job()),
        }
    }

    fn after(answer: PanelAnswer, before: Option<PanelShows>) -> Option<PanelShows> {
        PanelShows::after(answer, before, THEN)
    }

    fn unchanged(rev: u64, quiet_since: Option<OffsetDateTime>) -> PanelAnswer {
        PanelAnswer::Unchanged {
            rev,
            sent_at: THEN,
            quiet_since,
            made: made(),
        }
    }

    fn made() -> JobMadeDto {
        JobMadeDto {
            pages: vec![MadePageDto {
                doc: DocId::from_uuid(uuid::Uuid::from_u128(4)),
                title: "The settings".into(),
                picture: None,
                says: None,
            }],
            hidden: 0,
        }
    }

    /// Somebody may have taken the page away from whoever looks.
    #[test]
    fn what_came_of_a_job_is_what_one_sees_now() {
        let page = after(sent(7), None);
        assert_eq!(after(unchanged(7, None), page.clone()), page);
        let mut lost = unchanged(7, None);
        if let PanelAnswer::Unchanged { made, .. } = &mut lost {
            *made = JobMadeDto {
                pages: Vec::new(),
                hidden: 1,
            };
        }
        let now = after(lost, page).unwrap().page().unwrap().clone();
        let job = now.job.unwrap();
        assert!(job.made.pages.is_empty() && job.made.hidden == 1);
        assert_eq!(job.steps, self::job().steps);
    }

    #[test]
    fn the_same_page_stays_and_may_have_gone_quiet() {
        let page = after(sent(7), None);
        let content = page.as_ref().unwrap().page().unwrap().content.clone();
        let quiet = after(unchanged(7, Some(THEN)), page).unwrap();
        let quiet = quiet.page().unwrap();
        assert_eq!((quiet.rev, quiet.quiet_since), (7, Some(THEN)));
        assert_eq!(quiet.content, content);
        assert_eq!(quiet.job, Some(job()));
        assert_eq!(quiet.ahead, time::Duration::minutes(2), "as when it came");
        let heard = after(unchanged(7, None), Some(PanelShows::Page(quiet.clone())));
        assert_eq!(heard.unwrap().page().unwrap().quiet_since, None);
    }

    #[test]
    fn a_page_with_a_chart_is_as_old_as_its_bots_last_word() {
        let mut page = after(sent(7), None).unwrap().page().unwrap().clone();
        page.sent_at = THEN + time::Duration::minutes(4);
        assert_eq!(page.age(), ("changed", THEN));
        let chart = serde_json::json!({"type": "chart", "label": "Wind", "every_seconds": 60,
            "from": "2026-12-24T17:00:00Z", "series": [{"name": "Wind", "values": [1, 2]}]});
        page.content.push(serde_json::from_value(chart).unwrap());
        assert_eq!(page.age(), ("heard", page.sent_at));
        // Heard again, with nothing new.
        let mut again = unchanged(7, None);
        if let PanelAnswer::Unchanged { sent_at, .. } = &mut again {
            *sent_at = THEN + time::Duration::minutes(9);
        }
        let page = after(again, Some(PanelShows::Page(page))).unwrap();
        let heard = THEN + time::Duration::minutes(9);
        assert_eq!(page.page().unwrap().age(), ("heard", heard));
    }

    /// The answer was to a page we no longer hold.
    #[test]
    fn unchanged_from_another_page_asks_for_all_of_it() {
        assert_eq!(after(unchanged(7, None), None), None);
        let other = after(sent(8), None);
        assert_eq!(after(unchanged(7, None), other), None);
    }

    #[test]
    fn a_page_taken_back_and_an_answer_from_a_newer_server_leave_nothing_old() {
        let page = after(sent(7), None);
        let nothing = after(PanelAnswer::Nothing { rev: 8 }, page.clone());
        assert_eq!(nothing, Some(PanelShows::Nothing));
        let newer = after(PanelAnswer::Unknown, page);
        assert_eq!(newer, Some(PanelShows::NeedsNewer));
    }
}
