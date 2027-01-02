//! What the agent's pill opens.

use super::lives::job_tab;
use super::*;
use crate::a11y_tree::A11yTree;

const PILL: &str = "ask-agent";

fn opened(o: &mut Opened<'_>) -> A11yTree {
    click(o, PILL);
    settles(o);
    a11y_tree::tree(o.cx)
}

fn is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.ai_field.menu.target().is_some())
}

/// Also with one agent there's what there is of it, and nothing that leads nowhere.
#[gpui::test]
fn it_opens_with_one_agent_too(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    settles(&mut o);
    let tree = opened(&mut o);
    assert!(tree.has("MenuItemRadio", "Atlas"));
    assert!(tree.times_said("Ready") > 0);
    for item in ["About Atlas", "Connect another agent"] {
        assert!(tree.has("MenuItem", item), "{item}");
    }
    for not_yet in ["Skills", "Tools", "Open its page"] {
        assert!(!tree.has("MenuItem", not_yet), "{not_yet}");
    }
}

#[gpui::test]
fn each_says_how_it_is(cx: &mut TestAppContext) {
    use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
    let (mut o, [general, _]) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    o.shell(|s, _, cx| {
        let me = s.client.user_id();
        let forge = s
            .agents_to_ask()
            .into_iter()
            .find(|one| one.bot.display_name == "Forge");
        let forge = forge.expect("here").bot.id;
        let mut all: Vec<_> = s.agents_to_ask().into_iter().cloned().collect();
        all.push(agent("Northlight", me, false));
        s.pretend_agents(all, cx);
        s.client.pretend_agent_doing(AgentDoing {
            channel_id: general,
            agent_id: forge,
            order: yapp_domain::MessageId::new(),
            doing: Some(AgentDoingDto {
                kind: AgentDoingKind::Running,
                helpers: None,
                since: time::OffsetDateTime::now_utc(),
            }),
        });
        cx.notify();
    });
    settles(&mut o);
    let tree = opened(&mut o);
    for says in ["Ready", "At work. Running a command", "Not connected"] {
        assert!(tree.times_said(says) > 0, "{says}");
    }
}

/// By keyboard alone: to the pill, down to the last, and back to what was written.
#[gpui::test]
fn the_keys_do_it_all(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    o.cx.simulate_input("half a thought");
    settles(&mut o);
    o.tab_to("Ask Atlas. Your agents");
    o.press("enter");
    settles(&mut o);
    assert!(is_open(&mut o));
    o.press("escape");
    settles(&mut o);
    assert!(!is_open(&mut o));
    assert!(asks(&mut o).is_some(), "only the menu closed");
    o.press("enter");
    settles(&mut o);
    o.press("up");
    o.press("enter");
    settles(&mut o);
    let opened = o.cx.opened_url().expect("the guide");
    assert!(opened.ends_with("docs/guides/your-agent.md"), "{opened}");
    assert_eq!(text(&mut o), "half a thought");
}

/// The guide that it opens is in this repository.
#[test]
fn the_guide_is_there() {
    let guide = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/guides/your-agent.md"
    );
    assert!(std::path::Path::new(guide).exists());
}

#[gpui::test]
fn about_opens_its_card(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    settles(&mut o);
    opened(&mut o);
    click(&mut o, "menu: About Atlas");
    settles(&mut o);
    let atlas = o.shell(|s, _, _| s.asks_agent().expect("asked").id);
    assert!(o.shell(|s, _, _| s.profile_card.is_of(atlas)));
    o.press("escape");
    settles(&mut o);
    assert!(!o.shell(|s, _, _| s.profile_card.is_of(atlas)));
    assert!(asks(&mut o).is_some());
}

/// Its page is there once it has one here: the one of what it's at.
#[gpui::test]
fn its_page_opens_beside_the_chat(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    o.shell(|s, _, cx| {
        let atlas = s.asks_agent().expect("asked").clone();
        let tab = job_tab(&atlas, yapp_domain::MessageId::new(), false);
        s.pretend_tabs(general, vec![tab], None, cx);
    });
    settles(&mut o);
    let tree = opened(&mut o);
    assert!(tree.has("MenuItem", "Open its page") && tree.times_said("Start page") > 0);
    click(&mut o, "menu: Open its page");
    settles(&mut o);
    assert!(o.shell(|s, _, _| s.open_panel().is_some()));
}
