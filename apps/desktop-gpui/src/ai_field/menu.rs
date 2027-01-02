//! What the agent's pill opens: your agents here, each as its ball, its name, and how it is, and
//! what there is of the one that's asked. Only what works is in it.

use gpui::{AnyElement, Context, SharedString, Window};
use yapp_client_core::panels::PanelKey;
use yapp_domain::UserId;
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use super::BALL;
use crate::ball::State;
use crate::blocking::shown_name;
use crate::icons::Icon;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::ui::menu::{Edge, Menu, MenuEvent, MenuItem};

/// How to get an agent: the app itself can't make one yet.
const HOW_TO_CONNECT: &str =
    "https://github.com/EliasHanken/yapp/blob/main/docs/guides/your-agent.md";

#[derive(Debug, Clone, PartialEq)]
enum Does {
    Ask(UserId),
    /// The tab of its newest job here.
    OpenPage(PanelKey),
    /// Its card: what it may see and do, and for who manages apps the way to its settings.
    About(UserId),
    Connect,
}

impl Shell {
    /// How `agent` is, in a word.
    fn agent_is(&self, agent: &AgentDto) -> &'static str {
        match self.agent_does(agent.bot.id) {
            Some((State::YourYes, _)) => "Needs you",
            Some(_) => "At work",
            None if agent.connected => "Ready",
            None => "Not connected",
        }
    }

    /// The tab that `agent` has in this channel: that of what it's at, or else the newest.
    fn page_of_agent(&self, agent: UserId) -> Option<(PanelKey, String)> {
        let tabs = self.panels_here().iter();
        let tabs = tabs.filter(|tab| tab.bot.id == agent && tab.job.is_some());
        let now = self.client.agent_doing(self.channel?, agent);
        let now = now.first().map(|doing| doing.order);
        let tab = tabs.max_by_key(|tab| {
            let job = tab.job.as_ref().expect("filtered");
            (Some(job.order) == now, job.order)
        })?;
        Some((PanelKey::from(tab), tab.title.clone()))
    }

    pub(super) fn render_agents_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ai_field.menu.target()?;
        let asked = self.asks_agent()?.clone();
        let mut menu = Menu::new("agents-menu", "Your agents").width(260.0);
        for agent in self.agents_to_ask() {
            let id = agent.bot.id;
            let mut item = MenuItem::new(Does::Ask(id), shown_name(&agent.bot).to_owned())
                .lead(self.agents_ball("to-ask", id, BALL))
                .hint(self.agent_is(agent))
                .checked(id == asked.id);
            // What the word doesn't say yet.
            let does = self.agent_does(id);
            let does = does.filter(|(state, _)| !matches!(state, State::YourYes | State::Working));
            if let Some((_, does)) = does {
                item = item.detail(does);
            }
            menu = menu.item(item);
        }
        menu = menu.separator();
        if let Some((page, title)) = self.page_of_agent(asked.id) {
            let item = MenuItem::new(Does::OpenPage(page), "Open its page");
            menu = menu.item(item.icon(Icon::Details).detail(title));
        }
        let about = SharedString::from(format!("About {}", shown_name(&asked)));
        let about = MenuItem::new(Does::About(asked.id), about).icon(Icon::Info);
        let connect = MenuItem::new(Does::Connect, "Connect another agent")
            .icon(Icon::OpenExternally)
            .detail("How to, in your browser");
        menu = menu.item(about).item(connect);
        self.ai_field.menu.render_along(
            Edge::LeftAbove,
            menu,
            |this: &mut Self| &mut this.ai_field.menu,
            |this, event, window, cx| {
                cx.notify();
                this.ai_field.menu.close(window, cx);
                if let MenuEvent::Chose(does) = event {
                    this.chose_of_agents(does, window, cx);
                }
            },
            &self.theme,
            cx,
        )
    }

    fn chose_of_agents(&mut self, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        match does {
            Does::Ask(agent) => {
                if let Some(agent) = self.one_to_ask(agent) {
                    self.chose_agent(agent, window, cx);
                }
            }
            Does::OpenPage(page) => self.go_to_panel(page, window, cx),
            Does::About(agent) => {
                let Some(agent) = self.one_to_ask(agent) else {
                    return;
                };
                let Some(at) = self.ai_field.home.get().map(|home| home.origin) else {
                    return;
                };
                match self.workspace_apps.of_bot(agent.id).cloned() {
                    Some(app) => self.open_app_card(app, Opener::MessageField, at, window, cx),
                    None => self.open_profile_card(agent, Opener::MessageField, at, window, cx),
                }
            }
            Does::Connect => cx.open_url(HOW_TO_CONNECT),
        }
    }

    /// As a press on the pill does.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn open_agents_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let click = gpui::ClickEvent::default();
        self.ai_field.menu.button_clicked((), &click, window, cx);
        cx.notify();
    }

    fn one_to_ask(&self, agent: UserId) -> Option<UserDto> {
        let mut here = self.agents_to_ask().into_iter();
        let one = here.find(|one| one.bot.id == agent)?;
        Some(one.bot.clone())
    }
}
