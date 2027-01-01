//! A job of a made-up agent in the real window, for `drawing ball`.

use gpui::{Context, Window};
use time::OffsetDateTime;
use yapp_client_core::ConnectionState;
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId};
use yapp_protocol::agent_tabs::PanelJobDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::{PanelAnswer, PanelDto, PanelRow, PanelState, RowIcon, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::shell::Shell;

impl Shell {
    /// Opens the tab of a job in `channel`, and gives back its tab.
    pub(crate) fn job_for_bench(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelDto {
        let tab = PanelDto {
            installation_id: InstallationId::new(),
            panel_id: "job".into(),
            title: "Dark theme".into(),
            bot: UserDto {
                id: UserId::new(),
                username: "forge".into(),
                display_name: "Forge".into(),
                avatar: None,
                bot: true,
            },
            state: PanelState::Shown,
            why: None,
            rev: 1,
            added_by: None,
            quiet_since: None,
            open_sheets: Vec::new(),
            job: Some(PanelJobDto {
                order: MessageId::new(),
                owner: self.client.user_id(),
                over: false,
                kept: false,
                goes_at: None,
            }),
        };
        self.connection = ConnectionState::Online;
        self.client.pretend_server_has_panels(true);
        self.select_channel(channel, cx);
        self.panels_listed(channel, vec![tab.clone()], cx);
        self.go_to_panel(PanelKey::from(&tab), window, cx);
        tab
    }

    /// The server says that the job on `tab` stands as `says`, and whether it's over.
    pub(crate) fn job_stands_for_bench(
        &mut self,
        (channel, tab): (ChannelId, &PanelDto),
        (says, tone, over): (&str, RowTone, bool),
        cx: &mut Context<Self>,
    ) {
        let mut tab = tab.clone();
        if let Some(job) = &mut tab.job {
            job.over = over;
        }
        self.panels_listed(channel, vec![tab], cx);
        let step = |n: usize, title: &str, says: Option<(&str, RowTone)>| PanelRow {
            lead: Some(n.to_string()),
            title: Some(title.into()),
            value: says.map(|(says, _)| says.into()),
            tone: says.map(|(_, tone)| tone),
            ..PanelRow::new(format!("step-{n}"))
        };
        let top = PanelRow {
            icon: Some(RowIcon::Code),
            title: Some("Dark theme".into()),
            note: Some("You asked for it".into()),
            value: Some(says.into()),
            tone: Some(tone),
            ..PanelRow::new("job")
        };
        let done = Some(("Done", RowTone::Good));
        let plan = vec![
            step(1, "Read how colours are chosen", done),
            step(
                2,
                "Add the dark ones",
                if over { done } else { Some((says, tone)) },
            ),
            step(3, "Look at every page", done.filter(|_| over)),
        ];
        let now = OffsetDateTime::now_utc();
        self.panels.asked += 1;
        let ask = self.panels.asked;
        if let Some(open) = &mut self.panels.open {
            open.asking = Some(ask);
        }
        let answer = PanelAnswer::Page {
            rev: ask,
            content: vec![
                WidgetNode::Rows { rows: vec![top] },
                WidgetNode::Rows { rows: plan },
            ],
            changed_at: now,
            sent_at: now,
            quiet_since: None,
            now: Some(now),
            job: None,
        };
        self.page_answered(ask, Ok(answer), cx);
    }
}
