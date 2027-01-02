//! The agents in the panel: what's said of each, how it's got to, and that it keeps still.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{TestAppContext, px, size};
use serde_json::json;
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, ChannelMedium, MessageId, Role, Status, UserId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind as Kind};
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use super::AgentsBeside;
use crate::a11y_tree;
use crate::agents_here::{ASKED_AGAIN, AgentsHere};
use crate::ai_field::made_up::agent;
use crate::form::testing::run_jobs_until;
use crate::motion::frames::a_second;
use crate::shell_fixture::{Opened, open, person, workspace};

/// #general in a window with room for the panel, read by Mika, a bot called Poll and `agents`.
fn with<'a>(cx: &'a mut TestAppContext, agents: &[AgentDto]) -> (Opened<'a>, ChannelId) {
    let mut home = workspace("Home", Role::Member, &["general", "Studio"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let general = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    o.cx.simulate_resize(size(px(1400.0), px(900.0)));
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        s.connection = ConnectionState::Online;
        s.client.pretend_online();
        s.select_channel(general, cx);
        s.pretend_beside(readers(agents), agents.to_vec(), cx);
    });
    o.bring_to_front();
    a_second(o.cx);
    (o, general)
}

fn readers(agents: &[AgentDto]) -> Vec<UserDto> {
    let poll = UserDto {
        bot: true,
        ..person("Poll")
    };
    let agents = agents.iter().map(|agent| agent.bot.clone());
    [person("Mika"), poll].into_iter().chain(agents).collect()
}

/// What the lines of the list `name` say.
fn lines(o: &mut Opened<'_>, name: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let id = match name {
        "Agents" => "(agent)",
        "Apps" => "(bot)",
        _ => "@mika",
    };
    let lines = tree.with_role("ListItem").into_iter();
    let lines = lines.filter_map(|line| line.label.clone());
    lines.filter(|line| line.contains(id)).collect()
}

fn says(o: &mut Opened<'_>, channel: ChannelId, agent: UserId, now: Option<(Kind, Option<u32>)>) {
    o.shell(|s, _, cx| {
        let doing = now.map(|(kind, helpers)| AgentDoingDto {
            kind,
            helpers,
            since: time::OffsetDateTime::now_utc(),
        });
        s.client.pretend_agent_doing(AgentDoing {
            channel_id: channel,
            agent_id: agent,
            order: MessageId::from_uuid(uuid::Uuid::nil()),
            doing,
        });
        cx.notify();
    });
}

#[gpui::test]
fn each_agent_says_in_a_word_what_it_does(cx: &mut TestAppContext) {
    let (mine, theirs) = (UserId::new(), UserId::new());
    let agents = [agent("Atlas", mine, true), agent("Bolt", theirs, true)];
    let (mut o, general) = with(cx, &agents);
    let me = o.shell(|s, _, _| s.client.user_id());
    let agents = [
        AgentDto {
            owner: UserDto {
                id: me,
                ..agents[0].owner.clone()
            },
            ..agents[0].clone()
        },
        agents[1].clone(),
    ];
    o.shell(|s, _, cx| s.pretend_beside(readers(&agents), agents.to_vec(), cx));
    assert_eq!(
        lines(&mut o, "Agents"),
        [
            "Atlas (agent) (@atlas-bot), Ready",
            "Bolt (agent) (@bolt-bot), Ready"
        ]
    );
    assert_eq!(lines(&mut o, "Apps"), ["Poll (bot) (@poll)"]);
    for (kind, helpers, word) in [
        (Kind::Reading, None, "Reading"),
        (Kind::Running, None, "Running a command"),
        (Kind::LookingUp, None, "Looking something up"),
        (Kind::Helpers, Some(3), "3 helpers at work"),
        (Kind::Helpers, Some(9), "9 or more helpers at work"),
        (Kind::WaitingForYes, None, "Needs your yes"),
    ] {
        says(&mut o, general, agents[0].bot.id, Some((kind, helpers)));
        assert_eq!(
            lines(&mut o, "Agents")[0],
            format!("Atlas (agent) (@atlas-bot), {word}")
        );
    }
    says(
        &mut o,
        general,
        agents[1].bot.id,
        Some((Kind::WaitingForYes, None)),
    );
    assert!(lines(&mut o, "Agents")[1].ends_with(", Waits for Ida"));
    says(&mut o, general, agents[0].bot.id, None);
    assert!(lines(&mut o, "Agents")[0].ends_with(", Ready"));
}

/// Nothing is said of what isn't known: not that it's ready without a connection, and not what it
/// does in another channel.
#[gpui::test]
fn what_isnt_known_isnt_said(cx: &mut TestAppContext) {
    let owner = UserId::new();
    let agents = [
        agent("Atlas", owner, true),
        agent("Bolt", owner, false),
        AgentDto {
            off: true,
            ..agent("Reviewer", owner, true)
        },
    ];
    let (mut o, _) = with(cx, &agents);
    let ends = |o: &mut Opened<'_>| {
        let lines = lines(o, "Agents").into_iter();
        let end = |line: String| line.split_once("-bot)").expect("its name").1.to_owned();
        lines.map(end).collect::<Vec<_>>()
    };
    assert_eq!(
        ends(&mut o),
        [", Ready", ", Not connected", ", Switched off"]
    );
    let studio = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    says(
        &mut o,
        studio,
        agents[0].bot.id,
        Some((Kind::Reading, None)),
    );
    assert_eq!(ends(&mut o)[0], ", Ready");
    o.shell(|s, _, cx| {
        s.connection = ConnectionState::Offline {
            retry_in_ms: 60_000,
        };
        cx.notify();
    });
    assert_eq!(ends(&mut o), ["", "", ""]);
}

/// Until the server said who is an agent, no bot is listed as something it may not be.
#[gpui::test]
fn bots_wait_until_its_known_which_are_agents(cx: &mut TestAppContext) {
    let (mut o, _) = with(cx, &[]);
    let agents = [agent("Atlas", UserId::new(), true)];
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_agents(true);
        s.agents_here = AgentsHere::default();
        s.channel_members.members = crate::remote::Known::Here(readers(&agents));
        cx.notify();
    });
    assert!(lines(&mut o, "Apps").is_empty() && lines(&mut o, "Agents").is_empty());
    assert!(!lines(&mut o, "People").is_empty());
    // It couldn't be asked: they're bots, which is all that's known.
    let shell = o.shell.clone();
    let asked = run_jobs_until(&o.rt, o.cx, |cx| {
        shell.read_with(cx, |s, _| s.agents_here.asks > 0 && !s.agents_here.waits())
    });
    assert!(asked, "the answer never came");
    assert_eq!(lines(&mut o, "Apps").len(), 2);
    let home = o.shell(|s, _, _| s.workspaces[0].id);
    o.shell(|s, _, cx| s.agents_are(home, Ok(agents.to_vec()), cx));
    assert_eq!(lines(&mut o, "Apps"), ["Poll (bot) (@poll)"]);
    assert_eq!(lines(&mut o, "Agents").len(), 1);
    // Later it can't be asked again: who they are is still known.
    o.shell(|s, _, cx| s.agents_are(home, Err(ClientError::Closed), cx));
    assert_eq!(lines(&mut o, "Agents").len(), 1);
}

/// It's asked again each minute, and the same answer draws nothing.
#[gpui::test]
fn the_same_answer_draws_nothing(cx: &mut TestAppContext) {
    let agents = [agent("Atlas", UserId::new(), true)];
    let (mut o, _) = with(cx, &agents);
    let (home, shell) = (o.shell(|s, _, _| s.workspaces[0].id), o.shell.clone());
    let drawn = Rc::new(Cell::new(0));
    let count = drawn.clone();
    let _seen =
        o.cx.update(|_, cx| cx.observe(&shell, move |_, _| count.set(count.get() + 1)));
    let heard = AgentDto {
        heard_at: Some(time::OffsetDateTime::now_utc()),
        ..agents[0].clone()
    };
    o.shell(|s, _, cx| s.agents_are(home, Ok(vec![heard.clone()]), cx));
    assert_eq!(drawn.get(), 0);
    let gone = AgentDto {
        connected: false,
        ..heard
    };
    o.shell(|s, _, cx| s.agents_are(home, Ok(vec![gone]), cx));
    assert_eq!(drawn.get(), 1);
    assert!(lines(&mut o, "Agents")[0].ends_with("Not connected"));
}

/// By keyboard: the list is one Tab stop, Enter opens the card, and the next Tab stop is the way
/// to the job's tab, only while it's at that job.
#[gpui::test]
fn the_keys_get_to_its_card_and_to_its_job(cx: &mut TestAppContext) {
    let agents = [
        agent("Atlas", UserId::new(), true),
        agent("Bolt", UserId::new(), true),
    ];
    let (mut o, general) = with(cx, &agents);
    let order = MessageId::from_uuid(uuid::Uuid::nil());
    let tab = serde_json::from_value(json!({
        "installation_id": uuid::Uuid::now_v7(), "panel_id": "job", "title": "Dark theme",
        "bot": agents[1].bot, "state": "shown", "rev": 1,
        "job": { "order": order, "owner": UserId::new() },
    }));
    let tab = tab.expect("a job's tab");
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_panels(true);
        s.panels_listed(general, vec![tab], cx);
    });
    let has_way = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        tree.has("Button", "Open the tab Dark theme")
    };
    assert!(!has_way(&mut o), "it isn't at work");
    says(
        &mut o,
        general,
        agents[1].bot.id,
        Some((Kind::Editing, None)),
    );
    assert!(has_way(&mut o));

    o.tab_to("Agents");
    o.cx.simulate_keystrokes("home down enter");
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.profile_card.is_of(agents[1].bot.id)));
    o.cx.simulate_keystrokes("escape tab");
    o.press("enter");
    o.cx.run_until_parked();
    let open = o.shell(|s, _, _| s.open_panel().map(|panel| panel.title.clone()));
    assert_eq!(open.as_deref(), Some("Dark theme"));
}

/// Those that were there when the channel opened stand still; one that comes or goes doesn't.
#[test]
fn only_what_changes_while_you_look_comes_and_goes() {
    let (general, design) = (ChannelId::new(), ChannelId::new());
    let (atlas, bolt) = (person("Atlas"), person("Bolt"));
    let mut beside = AgentsBeside::default();
    let moves = |beside: &AgentsBeside| {
        let now = super::time();
        let came = [&atlas, &bolt].map(|one| beside.came.has(&one.id, now));
        (came, beside.left.all(now).cloned().collect::<Vec<_>>())
    };
    beside.follow(general, std::slice::from_ref(&atlas));
    assert_eq!(moves(&beside), ([false, false], vec![]));
    beside.follow(general, &[atlas.clone(), bolt.clone()]);
    assert_eq!(moves(&beside), ([false, true], vec![]));
    beside.follow(general, std::slice::from_ref(&bolt));
    assert_eq!(
        moves(&beside),
        ([false, true], vec![(0, atlas.id, "Atlas".to_owned())])
    );
    beside.follow(design, &[]);
    assert_eq!(moves(&beside), ([false, false], vec![]));
}

/// People have a word too where there's something to say: the call they're in before how they are.
#[gpui::test]
fn a_person_s_line_says_what_theyre_at(cx: &mut TestAppContext) {
    let (mut o, _) = with(cx, &[]);
    let mika = o.shell(|s, _, _| {
        let crate::remote::Known::Here(all) = &s.channel_members.members else {
            panic!("they're here");
        };
        all[0].id
    });
    o.shell(|s, _, cx| {
        s.client.pretend_statuses(&[(mika, Status::Idle)]);
        cx.notify();
    });
    // Once: the word at the end says the same as the mark.
    assert_eq!(lines(&mut o, "People"), ["Mika (@mika), Idle"]);
    o.shell(|s, _, cx| {
        let studio = s.workspaces[0].channels[1].id;
        let seat = json!({ "user_id": mika, "channel_id": studio, "self_mute": false,
            "self_deaf": false });
        let seat = serde_json::from_value(seat).expect("a seat");
        s.client.pretend_voice(vec![seat]);
        cx.notify();
    });
    assert_eq!(lines(&mut o, "People"), ["Mika (@mika), Idle, In Studio"]);
    let me = o.shell(|s, _, cx| {
        s.client.pretend_my_sentence("Fixing the build");
        let me = s.client.user();
        s.pretend_beside(vec![me.clone()], Vec::new(), cx);
        me
    });
    let tree = a11y_tree::tree(o.cx);
    let mine = tree.with_role("ListItem").into_iter();
    let mine = mine.filter_map(|line| line.label.clone());
    let mut mine = mine.filter(|line| line.contains(&format!("@{})", me.username)));
    assert!(mine.any(|line| line.ends_with(", Fixing the build")));
}

/// Whatever somebody writes, their name keeps its room: what they wrote is cut.
#[gpui::test]
fn a_long_status_never_pushes_the_name_away(cx: &mut TestAppContext) {
    let (mut o, _) = with(cx, &[]);
    let name = |o: &mut Opened<'_>, name: &str, status: &str| {
        o.shell(|s, _, cx| {
            s.client.pretend_my_sentence(status);
            let mut me = s.client.user();
            me.display_name = name.to_owned();
            s.pretend_beside(vec![me], Vec::new(), cx);
        });
        a_second(o.cx);
        let name = o.cx.debug_bounds("row-name").expect("the name");
        let end = o.cx.debug_bounds("row-end").expect("the words");
        assert!(name.right() < end.left(), "{status}");
        (name.size.width, end)
    };
    let (whole, short) = name(&mut o, "Kimberley Atlas", "Here");
    let long = "Fixing the build that broke last night, back after lunch";
    let (beside, end) = name(&mut o, "Kimberley Atlas", long);
    assert_eq!(beside, whole);
    assert_eq!(
        end.right(),
        short.right(),
        "the words end where all others do"
    );
    // A name that's longer than the line leaves the words a little.
    let (_, end) = name(&mut o, &"Kimberley ".repeat(8), long);
    assert!(end.size.width >= px(64.0) && end.right() == short.right());
}

/// Once a minute, and only while the panel is drawn: not with it closed, or with a thread in its
/// place.
#[gpui::test]
fn its_asked_again_only_while_the_panel_is_drawn(cx: &mut TestAppContext) {
    let agents = [agent("Atlas", UserId::new(), true)];
    let (mut o, _) = with(cx, &agents);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_agents(true);
        s.agents_here.may_be_old();
        cx.notify();
    });
    let asks = |o: &mut Opened<'_>| {
        o.run_jobs();
        o.shell(|s, _, _| s.agents_here.asks)
    };
    let a_minute = |o: &mut Opened<'_>| {
        o.cx.executor().advance_clock(ASKED_AGAIN);
        asks(o)
    };
    let first = asks(&mut o);
    assert_eq!(a_minute(&mut o), first + 1);
    assert_eq!(a_minute(&mut o), first + 2);
    o.shell(|s, _, cx| {
        s.left_at.details_open = false;
        cx.notify();
    });
    assert_eq!(a_minute(&mut o), first + 2);
    assert_eq!(a_minute(&mut o), first + 2);
    // It's drawn again, with what was asked too long ago.
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    assert_eq!(asks(&mut o), first + 3);
}
