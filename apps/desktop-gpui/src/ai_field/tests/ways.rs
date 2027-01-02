//! Ask, Plan and Build, how fast, and "Build it": what's lit is what's sent.

use yapp_client_core::cache::Timeline;
use yapp_client_core::{AgentChoice, ChosenFor, UndoSend};
use yapp_domain::{AttachmentId, MessageId};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::{AttachmentDto, MessageDto, ReplyRef, UserDto};

use super::*;
use crate::ai_field::made_up::offering;
use crate::shell_fixture::{composing, open_served};

/// Atlas offers all in #general, as `change` has it.
fn with_offer<'a>(
    cx: &'a mut TestAppContext,
    change: impl FnOnce(&mut AgentDto),
) -> (Opened<'a>, [ChannelId; 2]) {
    let (mut o, channels) = with_agents(cx, &["Atlas", "Forge"]);
    offers(&mut o, channels[0], change);
    o.press(AI);
    settles(&mut o);
    (o, channels)
}

fn offers(o: &mut Opened<'_>, channel: ChannelId, change: impl FnOnce(&mut AgentDto)) {
    o.shell(|s, _, cx| {
        s.client.pretend_server_agents_ways(true);
        let mut all: Vec<_> = s.agents_to_ask().into_iter().cloned().collect();
        let atlas = all.iter_mut().find(|one| one.bot.display_name == "Atlas");
        let atlas = atlas.expect("here");
        *atlas = offering(atlas.clone(), channel);
        change(atlas);
        s.pretend_agents(all, cx);
    });
    settles(o);
}

fn has(o: &mut Opened<'_>, what: &'static str) -> bool {
    o.cx.debug_bounds(what).is_some()
}

fn choice(way: Option<AgentWay>, model: Option<&str>, effort: Option<&str>) -> AgentChoice {
    AgentChoice {
        way,
        model: model.map(Into::into),
        effort: effort.map(Into::into),
    }
}

/// What goes with `text` when it's sent as the field is, and the words that the others get.
fn sends(o: &mut Opened<'_>, text: &str) -> (Option<String>, Option<AgentChoice>) {
    o.cx.simulate_input(text);
    o.press("enter");
    (sent(o), o.shell(|s, _, _| s.client.last_choice()))
}

#[gpui::test]
fn whats_lit_is_sent_beside_the_words(cx: &mut TestAppContext) {
    let (mut o, _) = with_offer(cx, |_| {});
    let (words, chosen) = sends(&mut o, "fix the page");
    assert_eq!(words.as_deref(), Some("@atlas-bot fix the page"));
    let fast = |way| Some(choice(Some(way), Some("swift"), Some("low")));
    assert_eq!(chosen, fast(AgentWay::Build));

    click(&mut o, "way-plan");
    assert!(has_keys(&mut o), "you go on writing");
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.times_said("Plan: Shows you the steps first. Nothing changes.") > 0);
    let (words, chosen) = sends(&mut o, "a start page");
    assert_eq!(words.as_deref(), Some("@atlas-bot a start page"));
    assert_eq!(chosen, fast(AgentWay::Plan));

    // To people it's a message and nothing else.
    o.press(AI);
    assert_eq!(
        sends(&mut o, "thanks all"),
        (Some("thanks all".into()), None)
    );
}

/// By keyboard alone.
#[gpui::test]
fn the_keys_choose_a_way_and_a_speed(cx: &mut TestAppContext) {
    let (mut o, _) = with_offer(cx, |_| {});
    o.tab_to("Ask");
    o.press("enter");
    o.tab_to("Fast. How fast it is");
    o.press("enter");
    settles(&mut o);
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("MenuItemRadio", "Fast") && tree.has("MenuItemRadio", "Deep"));
    assert!(tree.times_said("Grand, high. Big or tricky work. Takes longer") > 0);
    // Nothing is lit before the first key.
    o.press("down");
    o.press("down");
    o.press("enter");
    settles(&mut o);
    assert!(a11y_tree::tree(o.cx).has("Button", "Deep. How fast it is"));
    o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
    let deep = choice(Some(AgentWay::Ask), Some("grand"), Some("high"));
    assert_eq!(sends(&mut o, "why is it blue?").1, Some(deep));
}

/// It's the owner's alone, where the agent takes orders, and what it offers. Nothing else is drawn
/// or sent.
#[gpui::test]
fn what_isnt_offered_isnt_there(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = with_offer(cx, |_| {});
    assert!(has(&mut o, "way-ask") && has(&mut o, "speed"));

    offers(&mut o, general, |atlas| atlas.ways.truncate(2));
    assert!(has(&mut o, "way-plan") && !has(&mut o, "way-build"));
    let (_, chosen) = sends(&mut o, "fix it");
    assert_eq!(chosen.and_then(|c| c.way), Some(AgentWay::Ask), "the least");

    offers(&mut o, general, |atlas| {
        atlas.models.clear();
        (atlas.usual_model, atlas.quick_model, atlas.deep_model) = (None, None, None);
    });
    assert!(has(&mut o, "way-ask") && !has(&mut o, "speed"));

    for older in 0..3 {
        offers(&mut o, general, |atlas| match older {
            0 => atlas.channel = Some(plans),
            1 => atlas.ways.clear(),
            _ => {}
        });
        o.shell(|s, _, cx| {
            s.client.pretend_server_agents_ways(older != 2);
            cx.notify();
        });
        settles(&mut o);
        assert!(!has(&mut o, "way-ask") && !has(&mut o, "speed"), "{older}");
        assert_eq!(sends(&mut o, "fix it").1, None, "{older}");
    }
}

/// Before its owner said which is which, it's the models by their names, and how to say it.
#[gpui::test]
fn without_fast_and_deep_its_the_models(cx: &mut TestAppContext) {
    let (mut o, _) = with_offer(cx, |atlas| {
        (atlas.quick_model, atlas.deep_model) = (None, None);
    });
    assert!(a11y_tree::tree(o.cx).has("Button", "Swift. How fast it is"));
    assert_eq!(
        sends(&mut o, "one").1,
        Some(choice(Some(AgentWay::Build), None, None))
    );
    click(&mut o, "speed");
    settles(&mut o);
    let tree = a11y_tree::tree(o.cx);
    assert!(!tree.has("MenuItemRadio", "Fast"));
    assert!(tree.has("MenuItemRadio", "Grand"));
    click(&mut o, "menu: Grand");
    settles(&mut o);
    o.tab_to("Grand. How fast it is");
    o.press("enter");
    settles(&mut o);
    // Down to how hard it thinks, and as hard as it may.
    o.press("end");
    o.press("right");
    o.press("right");
    assert!(
        o.shell(|s, _, _| s.ai_field.speeds.target().is_some()),
        "it stays open"
    );
    o.press("escape");
    o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
    let grand = choice(Some(AgentWay::Build), Some("grand"), Some("high"));
    assert_eq!(sends(&mut o, "two").1, Some(grand));
}

/// A choice is for one agent: with two named nothing goes, and what was written stays.
#[gpui::test]
fn with_two_agents_named_nothing_is_sent(cx: &mut TestAppContext) {
    let (mut o, _) = with_offer(cx, |_| {});
    click(&mut o, "way-ask");
    let text_of_both = "what does @forge-bot think?";
    assert_eq!(sends(&mut o, text_of_both).0, None);
    assert_eq!(text(&mut o), text_of_both);
    let says = "Atlas and Forge can't be asked in one message. Ask one of them";
    assert!(a11y_tree::tree(o.cx).times_said(says) > 0);
}

/// One whose program says nothing of it any more would build: that's said first.
#[gpui::test]
fn an_ask_never_quietly_becomes_more(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_offer(cx, |_| {});
    click(&mut o, "way-ask");
    offers(&mut o, general, |atlas| {
        atlas.ways.clear();
        atlas.channel = None;
    });
    assert_eq!(sends(&mut o, "is it blue?").0, None, "not sent");
    assert_eq!(text(&mut o), "is it blue?");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot is it blue?"));

    // And so is one that isn't known yet, as right after a start.
    offers(&mut o, general, |_| {});
    click(&mut o, "way-ask");
    o.shell(|s, _, cx| {
        s.agents_here = Default::default();
        cx.notify();
    });
    settles(&mut o);
    let before = sent(&mut o);
    assert_eq!(sends(&mut o, "and green?").0, before);
    assert_eq!(text(&mut o), "and green?");
}

fn lit(o: &mut Opened<'_>) -> Option<String> {
    settles(o);
    o.shell(|s, _, _| s.what_it_does())
}

const ASKS: &str = "Ask: Reads and answers. Nothing changes.";
const BUILDS: &str = "Build: Does it, and asks you when it matters.";

/// Atlas offers Ask and Plan alone, and nothing was pressed or only Build: Ask is lit by itself.
fn lit_by_itself<'a>(
    cx: &'a mut TestAppContext,
    build_was_pressed: bool,
) -> (Opened<'a>, [ChannelId; 2]) {
    let (mut o, channels) = with_offer(cx, |_| {});
    if build_was_pressed {
        click(&mut o, "way-build");
    }
    offers(&mut o, channels[0], |atlas| atlas.ways.truncate(2));
    assert_eq!(lit(&mut o).as_deref(), Some(ASKS));
    (o, channels)
}

fn way_sent(o: &mut Opened<'_>) -> Option<AgentWay> {
    let last = o.shell(|s, _, _| s.client.last_choice());
    last.and_then(|choice| choice.way)
}

/// The light doesn't move to Build under your words. Once they're gone it's as it would be.
#[gpui::test]
fn whats_begun_as_an_ask_stays_one(cx: &mut TestAppContext) {
    for build_was_pressed in [false, true] {
        let (mut o, [general, _]) = lit_by_itself(cx, build_was_pressed);
        o.cx.simulate_input("is it blue?");
        offers(&mut o, general, |_| {});
        assert_eq!(lit(&mut o).as_deref(), Some(ASKS), "{build_was_pressed}");
        assert!(goes_out(&mut o, ""));
        assert_eq!(way_sent(&mut o), Some(AgentWay::Ask), "{build_was_pressed}");
        assert_eq!(lit(&mut o).as_deref(), Some(BUILDS), "it's empty again");

        // A way that you press counts for more.
        offers(&mut o, general, |atlas| atlas.ways.truncate(2));
        o.cx.simulate_input("paint it");
        offers(&mut o, general, |_| {});
        click(&mut o, "way-build");
        assert!(goes_out(&mut o, ""));
        assert_eq!(way_sent(&mut o), Some(AgentWay::Build));
    }
}

/// And where there's no Ask any more, that's said before it goes as more.
#[gpui::test]
fn whats_begun_as_an_ask_isnt_more_unsaid(cx: &mut TestAppContext) {
    for build_was_pressed in [false, true] {
        for gone in GONE {
            let (mut o, channels) = lit_by_itself(cx, build_was_pressed);
            o.cx.simulate_input("is it blue?");
            goes(&mut o, channels, gone);
            let which = format!("{build_was_pressed} {gone:?}");
            assert!(!goes_out(&mut o, ""), "{which}: it's said");
            assert!(goes_out(&mut o, ""), "{which}: a yes");
            settles(&mut o);
            assert!(goes_out(&mut o, "and now?"), "{which}: no Ask was lit");
        }
    }
}

/// It's kept beside the draft, in another channel meanwhile and over a restart.
#[gpui::test]
fn a_draft_begun_as_an_ask_stays_one(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = lit_by_itself(cx, false);
    o.cx.simulate_input("is it blue?");
    settles(&mut o);
    for restarts in [false, true] {
        o.shell(|s, _, cx| s.select_channel(plans, cx));
        settles(&mut o);
        o.run_jobs();
        if restarts {
            o.shell(|s, _, _| s.ai_field.begun = Default::default());
        }
        o.shell(|s, _, cx| s.select_channel(general, cx));
        offers(&mut o, general, |_| {});
        assert_eq!(text(&mut o), "is it blue?", "{restarts}");
        assert_eq!(lit(&mut o).as_deref(), Some(ASKS), "{restarts}");
    }
    o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
    assert!(goes_out(&mut o, ""));
    assert_eq!(way_sent(&mut o), Some(AgentWay::Ask));
    settles(&mut o);
    o.run_jobs();
    let kept = o.shell(|s, _, _| s.client.begun_in(general));
    assert_eq!(kept, [], "it went out");
}

/// Words that come back bring theirs back, also where more is offered by now, and where something
/// else was begun meanwhile.
#[gpui::test]
fn whats_taken_back_stays_an_ask(cx: &mut TestAppContext) {
    for meanwhile in ["", "a start page"] {
        let (mut o, [general, _]) = lit_by_itself(cx, false);
        offers(&mut o, general, |_| {});
        if !meanwhile.is_empty() {
            click(&mut o, "way-plan");
            o.cx.simulate_input(meanwhile);
            settles(&mut o);
        }
        o.shell(|s, _, cx| {
            let words = "@atlas-bot why is it blue?";
            let asked = choice(Some(AgentWay::Ask), None, None);
            s.comes_back(Timeline::Channel(general), words, Some(asked), None, cx);
        });
        assert_eq!(lit(&mut o).as_deref(), Some(ASKS), "{meanwhile}");
        assert!(text(&mut o).starts_with("why is it blue?"));
        o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
        assert!(goes_out(&mut o, ""));
        assert_eq!(way_sent(&mut o), Some(AgentWay::Ask), "{meanwhile}");
    }
}

/// So do words that this device couldn't keep for sending.
#[gpui::test]
fn what_couldnt_be_queued_stays_an_ask(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = lit_by_itself(cx, false);
    o.cx.simulate_input("is it blue?");
    let cache = o.shell(|s, _, _| s.client.cache_for_tests());
    o.rt.block_on(cache.close());
    o.press("enter");
    offers(&mut o, general, |_| {});
    assert!(o.until(|s| s.composer_notice.is_some()));
    assert_eq!(text(&mut o), "is it blue?");
    assert_eq!(lit(&mut o).as_deref(), Some(ASKS));
}

/// Something was begun as an Ask, which was lit by itself, and by now Atlas offers Build too.
fn begun_as_an_ask(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 2]) {
    let (mut o, channels) = lit_by_itself(cx, false);
    o.cx.simulate_input("is it blue?");
    offers(&mut o, channels[0], |_| {});
    (o, channels)
}

/// What's written is there as it was, and goes as an Ask.
fn is_still_an_ask(o: &mut Opened<'_>, after: &str) {
    assert_eq!(lit(o).as_deref(), Some(ASKS), "{after}");
    assert_eq!(text(o), "is it blue?", "{after}");
    o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
    assert!(goes_out(o, ""), "{after}");
    assert_eq!(way_sent(o), Some(AgentWay::Ask), "{after}");
}

/// The words wait under a form, whose own field is empty.
#[gpui::test]
fn a_form_between_changes_nothing(cx: &mut TestAppContext) {
    let (mut o, _) = begun_as_an_ask(cx);
    o.shell(|s, _, cx| {
        let purpose = crate::command_form::FormFor::Remind {
            message: MessageId::new(),
            unless_replied: false,
        };
        let form = yapp_client_core::reminders::form::remind_form();
        s.open_form(ComposeTarget::Channel, form, purpose, cx);
    });
    settles(&mut o);
    assert_eq!(text(&mut o), "");
    o.shell(|s, _, cx| s.close_form(ComposeTarget::Channel, cx));
    is_still_an_ask(&mut o, "a form");
}

#[gpui::test]
fn the_chat_between_changes_nothing(cx: &mut TestAppContext) {
    let (mut o, _) = begun_as_an_ask(cx);
    o.press(AI);
    settles(&mut o);
    assert_eq!(asks(&mut o), None);
    o.press(AI);
    is_still_an_ask(&mut o, "the chat");
}

/// Each agent has its own, also if the other one offers something too.
#[gpui::test]
fn another_agent_between_changes_nothing(cx: &mut TestAppContext) {
    for other_offers in [false, true] {
        let (mut o, [general, _]) = begun_as_an_ask(cx);
        if other_offers {
            o.shell(|s, _, cx| {
                let all = s.agents_to_ask().into_iter().cloned();
                let all = all.map(|agent| offering(agent, general)).collect();
                s.pretend_agents(all, cx);
            });
        }
        for name in ["Forge", "Atlas"] {
            o.shell(|s, window, cx| {
                let all = s.agents_to_ask();
                let one = all.iter().find(|one| one.bot.display_name == name);
                let one = one.expect("here").bot.clone();
                s.chose_agent(one, window, cx);
            });
            settles(&mut o);
            if other_offers && name == "Forge" {
                // Chosen for that one alone.
                click(&mut o, "way-plan");
            }
        }
        is_still_an_ask(
            &mut o,
            if other_offers {
                "one with ways"
            } else {
                "one without"
            },
        );
    }
}

/// Not knowing any more how it was begun, it's the least.
#[gpui::test]
fn a_draft_whose_way_cant_be_read_is_an_ask(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = begun_as_an_ask(cx);
    o.shell(|s, _, cx| s.select_channel(plans, cx));
    settles(&mut o);
    o.shell(|s, _, cx| {
        s.client.pretend_begun_unreadable(general);
        s.ai_field.begun = Default::default();
        s.select_channel(general, cx);
    });
    is_still_an_ask(&mut o, "unreadable");
}

/// Taken out and back by ⌘Z they're the same words.
#[gpui::test]
fn taken_out_and_undone_it_stays_an_ask(cx: &mut TestAppContext) {
    let (mut o, _) = begun_as_an_ask(cx);
    o.press("cmd-a");
    o.press("backspace");
    settles(&mut o);
    assert_eq!(text(&mut o), "");
    o.press("cmd-z");
    is_still_an_ask(&mut o, "undone");
}

/// Words that find no room, as an input method is in the middle of a word, wait to be copied. They're
/// in the draft as YAPP closes, and still no more than an Ask.
#[gpui::test]
fn what_waits_to_be_copied_stays_an_ask(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = with_offer(cx, |_| {});
    composing(&o.shell.clone(), o.cx);
    o.shell(|s, _, cx| {
        let (words, asked) = (
            "@atlas-bot is it blue?",
            choice(Some(AgentWay::Ask), None, None),
        );
        s.comes_back(Timeline::Channel(general), words, Some(asked), None, cx);
        assert!(s.lost_edits.is_some(), "to copy");
    });
    // You give the word up.
    o.shell(|s, window, cx| {
        (s.composer.input).update(cx, |input, cx| {
            gpui::EntityInputHandler::replace_text_in_range(input, None, "", window, cx);
            input.set_text("", cx);
        });
    });
    settles(&mut o);
    assert_eq!(text(&mut o), "");
    o.shell(|s, _, cx| s.keep_drafts_now(cx));
    o.run_jobs();
    o.shell(|s, _, cx| {
        s.select_channel(plans, cx);
        s.ai_field.begun = Default::default();
        s.select_channel(general, cx);
    });
    is_still_an_ask(&mut o, "to copy");
}

fn attaches(o: &mut Opened<'_>, path: std::path::PathBuf) {
    o.shell(|s, _, cx| {
        let file = yapp_client_core::composer::Attachment {
            path,
            name: "page.txt".into(),
            bytes: 4,
            image: false,
            approved: None,
        };
        s.composer.model_mut().attach(file, 10);
        cx.notify();
    });
    settles(o);
}

/// What's asked about a file goes as what's lit, once that has gone up.
#[gpui::test]
fn with_a_file_it_goes_as_whats_lit(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let mut o = open_served(cx, vec![home], |_| async {
        let up = AttachmentDto {
            id: AttachmentId::new(),
            name: "page.txt".into(),
            size: 4,
            content_type: "application/octet-stream".into(),
            image: None,
            sticker: false,
            voice: None,
            video: None,
        };
        (200, serde_json::to_vec(&up).expect("written"))
    });
    shows_agents(&mut o, general, &["Atlas"]);
    offers(&mut o, general, |_| {});
    o.press(AI);
    settles(&mut o);
    click(&mut o, "way-ask");
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("page.txt");
    std::fs::write(&path, "blue").expect("written");
    attaches(&mut o, path);
    o.cx.simulate_input("why is it blue?");
    o.press("enter");
    assert!(o.until(|s| s.sending.is_empty()));
    let asks = choice(Some(AgentWay::Ask), Some("swift"), Some("low"));
    assert_eq!(o.shell(|s, _, _| s.client.last_choice()), Some(asks));
    assert_eq!(text(&mut o), "", "it went");
}

/// A yes was to the order without the file.
#[gpui::test]
fn a_yes_isnt_for_a_file_that_was_added(cx: &mut TestAppContext) {
    let (mut o, channels) = with_offer(cx, |_| {});
    click(&mut o, "way-ask");
    goes(&mut o, channels, Gone::All);
    assert!(!goes_out(&mut o, "is it blue?"));
    attaches(&mut o, "/nowhere/page.txt".into());
    o.press("enter");
    assert!(o.shell(|s, _, _| s.sending.is_empty()), "said anew");
    o.press("enter");
    assert!(o.shell(|s, _, _| !s.sending.is_empty()), "now it goes");
}

/// What's offered no longer, and back again.
#[derive(Clone, Copy, Debug)]
enum Gone {
    /// Its program says nothing of it any more.
    All,
    /// It takes its orders in another channel, as far as the app heard.
    Elsewhere,
    /// Only Build is left.
    ButBuild,
}

const GONE: [Gone; 3] = [Gone::All, Gone::Elsewhere, Gone::ButBuild];

fn goes(o: &mut Opened<'_>, [general, plans]: [ChannelId; 2], gone: Gone) {
    offers(o, general, |atlas| match gone {
        Gone::All => {
            atlas.ways.clear();
            atlas.channel = None;
        }
        Gone::Elsewhere => atlas.channel = Some(plans),
        Gone::ButBuild => atlas.ways.retain(|way| *way == AgentWay::Build),
    });
}

/// Whether `text` goes out, in a field that's empty.
fn goes_out(o: &mut Opened<'_>, text: &str) -> bool {
    let rows = |o: &mut Opened<'_>| {
        o.run_jobs();
        o.shell(|s, _, _| s.list_of(ComposeTarget::Channel).map(|list| list.len()))
    };
    let before = rows(o);
    o.cx.simulate_input(text);
    o.press("enter");
    rows(o) > before
}

/// The yes is for that order alone. What was chosen stays, and holds once it's offered again.
#[gpui::test]
fn a_yes_to_more_is_for_one_order(cx: &mut TestAppContext) {
    let (mut o, channels) = with_offer(cx, |_| {});
    click(&mut o, "way-ask");
    for gone in GONE {
        goes(&mut o, channels, gone);
        assert!(!goes_out(&mut o, "is it blue?"), "{gone:?}: said first");
        assert!(goes_out(&mut o, ""), "{gone:?}: the same one again");
        assert!(!goes_out(&mut o, "is it blue?"), "{gone:?}: a new order");
        offers(&mut o, channels[0], |_| {});
        assert!(goes_out(&mut o, ""), "{gone:?}: it can be an Ask again");
        let chosen = o.shell(|s, _, _| s.client.last_choice());
        assert_eq!(chosen.and_then(|c| c.way), Some(AgentWay::Ask), "{gone:?}");
    }
}

/// It's another order once anything of it changed, also if it was changed back.
#[gpui::test]
fn a_changed_order_is_said_anew(cx: &mut TestAppContext) {
    let (mut o, channels) = with_offer(cx, |_| {});
    click(&mut o, "way-ask");
    for gone in GONE {
        goes(&mut o, channels, gone);
        assert!(!goes_out(&mut o, "is it blue?"), "{gone:?}");
        assert!(!goes_out(&mut o, "?"), "{gone:?}: more words");
        o.cx.simulate_input("!");
        o.press("backspace");
        assert!(!goes_out(&mut o, ""), "{gone:?}: changed back");

        // To another channel and back.
        for channel in [channels[1], channels[0]] {
            o.shell(|s, _, cx| s.select_channel(channel, cx));
            settles(&mut o);
        }
        o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Channel, window, cx));
        assert!(!goes_out(&mut o, ""), "{gone:?}: from elsewhere");

        // To another agent and back.
        for name in ["Forge", "Atlas"] {
            o.shell(|s, _, cx| {
                let all = s.agents_to_ask();
                let one = all.iter().find(|one| one.bot.display_name == name);
                let one = one.expect("here").bot.clone();
                s.ask_this_one(one, cx);
            });
        }
        assert!(!goes_out(&mut o, ""), "{gone:?}: another agent between");

        // Offered for a moment, and gone again.
        offers(&mut o, channels[0], |_| {});
        goes(&mut o, channels, gone);
        assert!(!goes_out(&mut o, ""), "{gone:?}: it was back");
        assert!(goes_out(&mut o, ""), "{gone:?}: and now it's said");
    }
}

/// Each agent has its own, also after a restart.
#[gpui::test]
fn its_kept_for_each_agent(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_offer(cx, |_| {});
    click(&mut o, "way-plan");
    o.run_jobs();
    let (atlas, forge) = o.shell(|s, _, _| {
        let id = |name: &str| {
            let all = s.agents_to_ask();
            let one = all.iter().find(|one| one.bot.display_name == name);
            one.expect("here").bot.id
        };
        (id("Atlas"), id("Forge"))
    });
    o.shell(|s, _, _| {
        assert_eq!(s.client.chosen_for(atlas).way, Some(AgentWay::Plan));
        assert_eq!(s.client.chosen_for(forge), ChosenFor::default());
        s.ai_field.chosen.clear();
    });
    offers(&mut o, general, |_| {});
    let (_, chosen) = sends(&mut o, "a start page");
    assert_eq!(chosen.and_then(|c| c.way), Some(AgentWay::Plan));
}

/// #general, where you asked Atlas for a plan, and it wrote `plan`.
fn with_plan<'a>(cx: &'a mut TestAppContext, plan: &str) -> (Opened<'a>, MessageId) {
    let home = workspace("Home", Role::Member, &["general", "plans"]);
    let general = home.channels[0].id;
    let atlas = agent("Atlas", UserId::new(), true);
    let you = person("Ida");
    let order = message(general, 1, &you, "@atlas-bot a start page");
    let answer = says_back(general, &atlas.bot, &order, plan);
    let (order, answer_id) = (order.clone(), answer.id);
    let asked = order.id;
    let mut o = open(cx, vec![home], vec![order, answer]);
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    let (rt, client) = o.shell(|s, _, _| (s.rt.clone(), s.client.clone()));
    let plan = choice(Some(AgentWay::Plan), None, None);
    rt.block_on(client.pretend_chosen(asked, plan));
    o.shell(|s, _, cx| {
        s.select_channel(general, cx);
        s.client.pretend_server_agents_ways(true);
        let mut atlas = offering(atlas, general);
        atlas.owner.id = s.client.user_id();
        s.pretend_agents(vec![atlas], cx);
    });
    o.bring_to_front();
    settles(&mut o);
    (o, answer_id)
}

fn says_back(channel: ChannelId, who: &UserDto, to: &MessageDto, text: &str) -> MessageDto {
    MessageDto {
        reply_to: Some(ReplyRef {
            id: to.id,
            seq: to.seq,
            thread_seq: None,
        }),
        ..message(channel, 2, who, text)
    }
}

/// One press sends it as your answer to the plan, once: while the field is for the chat, and while
/// Plan is lit in it.
#[gpui::test]
fn build_it_answers_the_plan(cx: &mut TestAppContext) {
    for plan_is_lit in [false, true] {
        let (mut o, plan) = with_plan(
            cx,
            "I'd make one page.\n\n1. Read\n2. Write\n\nShall I build this?",
        );
        assert!(a11y_tree::tree(o.cx).has("Button", "Build it"));
        if plan_is_lit {
            o.press(AI);
            settles(&mut o);
            click(&mut o, "way-plan");
        }
        click(&mut o, "build-it");
        o.run_jobs();
        settles(&mut o);
        let build = choice(Some(AgentWay::Build), Some("swift"), Some("low"));
        assert_eq!(o.shell(|s, _, _| s.client.last_choice()), Some(build));
        let (body, answers) = o.shell(|s, _, _| {
            let list = s.list_of(ComposeTarget::Channel).expect("open");
            let last = list.row(list.len() - 1).expect("there");
            (last.body, last.reply_to.map(|to| to.id))
        });
        assert_eq!(
            (body.as_str(), answers),
            ("@atlas-bot Build it", Some(plan))
        );
        assert!(!has(&mut o, "build-it"), "it was said");
    }
}

/// However fast the next press comes, and however late.
#[gpui::test]
fn build_it_is_told_once(cx: &mut TestAppContext) {
    let (mut o, plan) = with_plan(cx, "1. Read\n2. Write\n\nShall I build this?");
    let rows = |o: &mut Opened<'_>| {
        o.run_jobs();
        o.shell(|s, _, _| s.list_of(ComposeTarget::Channel).map(|list| list.len()))
    };
    let (atlas, asked) = o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel).expect("open");
        let asked = list.row(0).and_then(|order| order.id).expect("there");
        (s.agents_to_ask()[0].bot.id, asked)
    });
    assert_eq!(rows(&mut o), Some(2));
    o.shell(|s, _, cx| {
        s.build_it(atlas, asked, plan, cx);
        s.build_it(atlas, asked, plan, cx);
    });
    assert_eq!(rows(&mut o), Some(3), "at once");
    o.shell(|s, _, cx| {
        assert!(s.ai_field.building.is_empty(), "it was told");
        s.build_it(atlas, asked, plan, cx);
    });
    assert_eq!(rows(&mut o), Some(3), "later");
}

/// A plan that was deleted is none, also under a press that was on its way.
#[gpui::test]
fn a_deleted_plan_isnt_built(cx: &mut TestAppContext) {
    let (mut o, plan) = with_plan(cx, "1. Read\n2. Write\n\nShall I build this?");
    let (atlas, asked, general) = o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel).expect("open");
        let asked = list.row(0).and_then(|order| order.id).expect("there");
        let atlas = s.agents_to_ask()[0].bot.clone();
        (atlas, asked, s.channel.expect("open"))
    });
    let deleted = MessageDto {
        id: plan,
        deleted: true,
        rev: 9,
        ..message(general, 2, &atlas, "")
    };
    let cache = o.shell(|s, _, _| s.client.cache_for_tests());
    (o.rt.block_on(cache.apply_messages(vec![deleted]))).expect("kept");
    o.shell(|s, _, cx| {
        assert!(!s.client.is_open_plan(asked, plan));
        s.build_it(atlas.id, asked, plan, cx);
    });
    o.run_jobs();
    assert_eq!(way_sent(&mut o), None);
}

#[gpui::test]
fn a_question_is_no_plan(cx: &mut TestAppContext) {
    let (mut o, _) = with_plan(cx, "Which page do you mean?");
    assert!(!has(&mut o, "build-it"));
}

/// One that can't build any more has no such button.
#[gpui::test]
fn what_cant_be_built_has_no_button(cx: &mut TestAppContext) {
    let (mut o, _) = with_plan(cx, "1. Read\n2. Write\n\nShall I build this?");
    assert!(has(&mut o, "build-it"));
    o.shell(|s, _, cx| {
        let mut all: Vec<_> = s.agents_to_ask().into_iter().cloned().collect();
        all[0].ways.pop();
        s.pretend_agents(all, cx);
    });
    settles(&mut o);
    assert!(!has(&mut o, "build-it"));
}

#[gpui::test]
fn the_ways_are_at_the_right_and_nothing_leaves_the_field(cx: &mut TestAppContext) {
    let (mut o, _) = with_offer(cx, |atlas| {
        atlas.computer = Some("The big computer under the stairs".into());
    });
    let (mut whole, mut named) = (None, None);
    for wide in [1300.0, 900.0, 700.0] {
        o.cx.simulate_resize(size(px(wide), px(800.0)));
        settles(&mut o);
        let field = o.cx.debug_bounds("composer-box").expect("drawn");
        let last = o.cx.debug_bounds("way-build").expect("drawn");
        let gap = f32::from(field.right() - last.right());
        assert!((9.0..=15.0).contains(&gap), "{wide}: {gap}");
        let first = o.cx.debug_bounds("way-ask").expect("drawn");
        let speed = o.cx.debug_bounds("speed").expect("drawn");
        assert!(speed.right() < first.left(), "{wide}");
        // The computer gives way first and then the name, and not what you choose.
        let word = o.cx.debug_bounds("speed-word").expect("drawn").size.width;
        assert_eq!(*whole.get_or_insert(word), word, "{wide}");
        let name = o.cx.debug_bounds("asked-name").map(|name| name.size.width);
        if let Some(name) = name {
            assert_eq!(*named.get_or_insert(name), name, "{wide}");
        }
        assert_eq!(name.is_some(), field.size.width > px(340.0), "{wide}");
        assert!(a11y_tree::tree(o.cx).has("Button", "Ask Atlas. Your agents"));
    }
}

/// Undo Send is on, as in Settings.
fn holds_what_you_send(o: &mut Opened<'_>) {
    o.shell(|s, _, _| {
        let holds = s.client.set_undo_send(UndoSend::Seconds10);
        s.rt.block_on(holds).expect("kept");
    });
}

fn offers_undo(o: &mut Opened<'_>) -> bool {
    o.run_jobs();
    settles(o);
    o.shell(|s, _, _| s.undo_offered.is_some())
}

/// What's taken back comes back as words alone, and an Ask could go again as a Build. So no order
/// can be taken back, and Stop is there instead: in the channel, from another one, and with another
/// agent chosen.
#[gpui::test]
fn an_order_cant_come_back_without_its_choice(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = with_offer(cx, |_| {});
    holds_what_you_send(&mut o);
    click(&mut o, "way-ask");
    let (_, chosen) = sends(&mut o, "why is it blue?");
    assert_eq!(chosen.and_then(|c| c.way), Some(AgentWay::Ask));
    assert!(!offers_undo(&mut o), "in the channel");

    sends(&mut o, "and the page?");
    o.shell(|s, _, cx| s.select_channel(plans, cx));
    assert!(!offers_undo(&mut o), "from another channel");

    o.shell(|s, _, cx| s.select_channel(general, cx));
    settles(&mut o);
    sends(&mut o, "and the chart?");
    o.shell(|s, _, cx| {
        let all = s.agents_to_ask();
        let forge = all.iter().find(|one| one.bot.display_name == "Forge");
        let forge = forge.expect("here").bot.clone();
        s.ask_this_one(forge, cx);
    });
    assert!(!offers_undo(&mut o), "with another agent chosen");

    // To people it's held as ever.
    o.press(AI);
    sends(&mut o, "thanks all");
    assert!(offers_undo(&mut o));
}

/// "Build it" is a reply, and goes at once too.
#[gpui::test]
fn build_it_cant_be_taken_back(cx: &mut TestAppContext) {
    let (mut o, _) = with_plan(cx, "1. Read\n2. Write\n\nShall I build this?");
    holds_what_you_send(&mut o);
    click(&mut o, "build-it");
    assert!(!offers_undo(&mut o));
}

/// Words that come back bring what was chosen with them, and whom they were for: also once another
/// agent and another way were chosen, and from another channel.
#[gpui::test]
fn an_order_that_comes_back_does_no_more(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = with_offer(cx, |_| {});
    let asks_why = choice(Some(AgentWay::Ask), Some("grand"), Some("high"));
    for elsewhere in [false, true] {
        click(&mut o, "way-build");
        o.shell(|s, _, cx| {
            let all = s.agents_to_ask();
            let forge = all.iter().find(|one| one.bot.display_name == "Forge");
            let forge = forge.expect("here").bot.clone();
            s.ask_this_one(forge, cx);
            if elsewhere {
                s.select_channel(plans, cx);
            }
            let (words, chosen) = ("@atlas-bot why is it blue?", Some(asks_why.clone()));
            s.comes_back(Timeline::Channel(general), words, chosen, None, cx);
            s.select_channel(general, cx);
        });
        settles(&mut o);
        assert_eq!(text(&mut o), "why is it blue?", "{elsewhere}");
        let (words, chosen) = sends(&mut o, "");
        assert_eq!(words.as_deref(), Some("@atlas-bot why is it blue?"));
        assert_eq!(chosen, Some(asks_why.clone()), "{elsewhere}");
    }
}

/// Without the agent there's nothing to choose for, and that is said.
#[gpui::test]
fn a_choice_that_cant_come_back_is_said(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_offer(cx, |_| {});
    let asked = choice(Some(AgentWay::Ask), None, None);
    o.shell(|s, _, cx| {
        let words = "@gone-bot why is it blue?";
        s.comes_back(Timeline::Channel(general), words, Some(asked), None, cx);
    });
    settles(&mut o);
    let says = "Not sent: back in the composer, without what you chose for the agent";
    assert!(a11y_tree::tree(o.cx).times_said(says) > 0);
}
