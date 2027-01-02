//! Whom the field asks: the one it was turned to, until you choose another. Whatever else
//! happens between the first letter and Enter, an order goes to nobody else, and never out
//! without a name.

use gpui::TestAppContext;
use yapp_domain::MessageId;
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::{ThreadDto, UserDto};

use super::*;

/// What's known of the agents here changes.
fn now_there_are(o: &mut Opened<'_>, agents: &[AgentDto]) {
    let agents = agents.to_vec();
    o.shell(|s, _, cx| s.pretend_agents(agents, cx));
    o.cx.run_until_parked();
}

/// Atlas and Forge in #general, both connected, and "fix the page" written to Atlas.
fn writing_to_atlas(cx: &mut TestAppContext) -> (Opened<'_>, [AgentDto; 2]) {
    let (mut o, _) = with_agents(cx, &[]);
    let me = o.shell(|s, _, _| s.client.user_id());
    let agents = ["Atlas", "Forge"].map(|name| agent(name, me, true));
    now_there_are(&mut o, &agents);
    o.press(AI);
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
    o.cx.simulate_input("fix the page");
    (o, agents)
}

fn says(o: &mut Opened<'_>, what: &str) -> bool {
    a11y_tree::tree(o.cx).times_said(what) > 0
}

#[gpui::test]
fn another_that_connects_first_isnt_asked_instead(cx: &mut TestAppContext) {
    let (mut o, [mut atlas, forge]) = writing_to_atlas(cx);
    atlas.connected = false;
    now_there_are(&mut o, &[forge, atlas]);
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix the page"));
}

#[gpui::test]
fn one_asked_elsewhere_isnt_asked_here(cx: &mut TestAppContext) {
    let (mut o, [_, forge]) = writing_to_atlas(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.set_asked_last(forge.bot.id))
        .expect("kept");
    o.run_jobs();
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix the page"));
}

/// Off, or no longer here: your words stay and it says why. Once it's back they go to it.
#[gpui::test]
fn without_it_nothing_is_sent(cx: &mut TestAppContext) {
    let (mut o, [atlas, forge]) = writing_to_atlas(cx);
    let off = AgentDto {
        off: true,
        ..atlas.clone()
    };
    for (left, why) in [
        (vec![off, forge.clone()], "Atlas is switched off"),
        (vec![forge.clone()], "Atlas doesn't read #general now"),
        (vec![], "Atlas doesn't read #general now"),
    ] {
        now_there_are(&mut o, &left);
        assert_eq!(asks(&mut o).as_deref(), Some("Atlas"), "{why}");
        o.press("enter");
        assert_eq!(sent(&mut o), None, "{why}");
        assert_eq!(text(&mut o), "fix the page", "{why}");
        assert!(says(&mut o, &format!("Not sent: {why}")), "{why}");
    }
    now_there_are(&mut o, &[forge, atlas]);
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix the page"));
}

/// The chat stays the chat too.
#[gpui::test]
fn one_that_comes_back_takes_nothing_from_the_chat(cx: &mut TestAppContext) {
    let (mut o, [atlas, forge]) = writing_to_atlas(cx);
    now_there_are(&mut o, &[]);
    click(&mut o, "field-chat");
    now_there_are(&mut o, &[atlas, forge]);
    assert_eq!(asks(&mut o), None);
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("fix the page"));
}

#[gpui::test]
fn a_draft_is_for_the_same_one_after_a_restart(cx: &mut TestAppContext) {
    let (mut o, [atlas, forge]) = writing_to_atlas(cx);
    o.shell(|s, _, cx| s.keep_drafts_now(cx));
    o.run_jobs();
    let channel = o.shell(|s, _, _| s.channel);
    o.restart();
    o.shell(|s, _, cx| s.select_channel(channel.expect("open"), cx));
    now_there_are(&mut o, &[forge, atlas]);
    assert_eq!(text(&mut o), "fix the page");
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
    o.shell(|s, window, cx| s.submit(window, cx));
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix the page"));
}

/// Back in AI after a look at the chat, it's the one you were writing to.
#[gpui::test]
fn from_the_chat_back_its_the_same_one(cx: &mut TestAppContext) {
    let (mut o, [mut atlas, forge]) = writing_to_atlas(cx);
    o.press(AI);
    atlas.connected = false;
    now_there_are(&mut o, &[forge, atlas]);
    o.press(AI);
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
}

/// No agent reads a thread: with AI on an answer goes into the channel, whatever the message
/// has under it, and there's nothing to choose.
#[gpui::test]
fn an_answer_goes_where_the_agent_reads(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann: UserDto = person("Ann");
    let mut said = message(channel, 1, &ann, "The page is broken");
    said.thread = Some(ThreadDto {
        root_id: said.id,
        channel_id: channel,
        last_seq: crate::shell_fixture::seq(2),
        reply_count: 2,
        last_reply_at: time::OffsetDateTime::UNIX_EPOCH,
        repliers: vec![ann],
        rev: 1,
    });
    let answered: MessageId = said.id;
    let mut o = open(cx, vec![home], vec![said]);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let me = s.client.user_id();
        s.pretend_agents(vec![agent("Atlas", me, true)], cx);
        let row = s.list.as_mut().expect("open").row(0).expect("a message");
        s.start_reply(ComposeTarget::Channel, &row, window, cx);
    });
    o.bring_to_front();
    assert!(o.cx.debug_bounds("reply-in-thread").is_some(), "a choice");
    o.press(AI);
    assert!(o.cx.debug_bounds("reply-in-thread").is_none());
    o.cx.simulate_input("fix it");
    o.press("cmd-shift-t");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix it"));
    let (quotes, thread) = o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel).expect("open");
        let last = list.row(list.len() - 1).expect("sent");
        (last.reply_to.map(|to| to.id), last.thread_root)
    });
    assert_eq!((quotes, thread), (Some(answered), None));
}

/// What's asked is said to who can't see it, as it changes and where it stands.
#[gpui::test]
fn a_screen_reader_hears_whom_it_asks(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    assert!(!says(&mut o, "Ask Atlas. Your agents"));
    o.press(AI);
    assert!(says(&mut o, "Asking Atlas"), "once");
    assert!(says(&mut o, "Ask Atlas. Your agents"), "on the pill");
    o.press(AI);
    assert!(says(&mut o, "Writing to people"));
}
