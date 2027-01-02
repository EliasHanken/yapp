//! A job of a made-up agent in the real window, for `drawing ball`.

use gpui::{Context, Window};
use time::OffsetDateTime;
use yapp_client_core::ConnectionState;
use yapp_client_core::panels::{PanelKey, PanelPage, PanelShows};
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId};
use yapp_protocol::agent_tabs::{JobDto, PanelJobDto};
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::{PanelAnswer, PanelDto, PanelRow, PanelState, RowIcon, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::shell::Shell;

impl Shell {
    /// `channel` is open, with `tab` beside its chat.
    pub(crate) fn job_tab_for_bench(
        &mut self,
        channel: ChannelId,
        tab: PanelDto,
        cx: &mut Context<Self>,
    ) {
        self.tabs_for_bench(channel, vec![tab], cx);
    }

    /// `channel` is open, with these `tabs` beside its chat.
    pub(crate) fn tabs_for_bench(
        &mut self,
        channel: ChannelId,
        tabs: Vec<PanelDto>,
        cx: &mut Context<Self>,
    ) {
        self.connection = ConnectionState::Online;
        self.client.pretend_server_has_panels(true);
        self.select_channel(channel, cx);
        self.panels_listed(channel, tabs, cx);
    }

    /// The first tab beside the chat is open.
    pub(crate) fn open_job_for_bench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_tab(1, window, cx);
    }

    /// Nothing is beside the page, and these `people` are known in `channel`.
    pub(crate) fn only_the_page_for_bench(&mut self, channel: ChannelId, people: Vec<UserDto>) {
        self.left_at.details_open = false;
        self.channel_people.insert(channel, people);
    }

    /// What's called `which` on the job's page is unfolded, and nothing else.
    pub(crate) fn unfold_job_for_bench(&mut self, which: Option<&str>, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.panels.open {
            open.work.later_open = which == Some("job-steps-later");
            open.work.files_open = which == Some("job-files");
        }
        cx.notify();
    }

    /// The server answers with a page of this `content` for the open tab of `channel`, which is
    /// `tab` now.
    pub(crate) fn job_page_for_bench(
        &mut self,
        channel: ChannelId,
        tab: PanelDto,
        content: Vec<WidgetNode>,
        cx: &mut Context<Self>,
    ) {
        self.panels_listed(channel, vec![tab], cx);
        let now = OffsetDateTime::now_utc();
        self.panels.asked += 1;
        let ask = self.panels.asked;
        if let Some(open) = &mut self.panels.open {
            open.asking = Some(ask);
        }
        let answer = PanelAnswer::Page {
            rev: ask,
            content,
            changed_at: now,
            sent_at: now,
            quiet_since: None,
            now: Some(now),
            job: None,
        };
        self.page_answered(ask, Ok(answer), cx);
    }

    /// The page of `tab`'s job is here for the chat of `channel`: this `content`, and what else the
    /// server says of the job.
    pub(crate) fn job_in_chat_for_bench(
        &mut self,
        channel: ChannelId,
        tab: PanelDto,
        (content, job): (Vec<WidgetNode>, JobDto),
        cx: &mut Context<Self>,
    ) {
        let now = OffsetDateTime::now_utc();
        self.panels.asked += 1;
        let page = PanelPage {
            rev: self.panels.asked,
            content,
            changed_at: now,
            sent_at: now,
            quiet_since: None,
            ahead: time::Duration::ZERO,
            job: Some(job),
        };
        let key = PanelKey::from(&tab);
        self.panels.held.insert(key, PanelShows::Page(page));
        self.panels_listed(channel, vec![tab], cx);
        cx.notify();
    }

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
        self.job_tab_for_bench(channel, tab.clone(), cx);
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
        let content = vec![
            WidgetNode::Rows { rows: vec![top] },
            WidgetNode::Rows { rows: plan },
        ];
        self.job_page_for_bench(channel, tab, content, cx);
    }
}
