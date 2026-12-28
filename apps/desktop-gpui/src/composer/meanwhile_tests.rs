//! What you write while something of yours is still on its way, against a server on this
//! computer that answers when the test says so: it stays, and only what was sent goes.

use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use tokio::sync::oneshot;
use yapp_domain::{ChannelKind, InstallationId, InteractionId};
use yapp_protocol::interactions::{CommandDto, InteractRequest, InteractResponse};

use super::*;
use crate::form::testing::{Asked, client_served};
use crate::rooms::shell_tests::{Opened, channel, two_workspaces};
use crate::shell_fixture::{composing, person, to_copy};

/// What the commands' server was asked, and how it answers.
#[derive(Default)]
struct Bots {
    /// The text after each command's name.
    asked: Vec<String>,
    /// It refuses them.
    refuses: bool,
    /// The next answer waits until the other end is dropped.
    late: Option<oneshot::Receiver<()>>,
}

impl Bots {
    fn answer(&mut self, asked: &Asked) -> (u16, String) {
        if !asked.path.ends_with("/interactions") {
            return (500, "{}".into());
        }
        let InteractRequest::Command { text, .. } = serde_json::from_str(&asked.body).unwrap()
        else {
            panic!("only commands are used here");
        };
        self.asked.push(text);
        if self.refuses {
            return (403, "{}".into());
        }
        let started = InteractResponse {
            interaction_id: InteractionId::new(),
            expires_at: time::OffsetDateTime::now_utc(),
        };
        (200, serde_json::to_string(&started).unwrap())
    }
}

/// #plans, open, with a bot's `/daily`.
struct Plans<'a> {
    o: Opened<'a>,
    bots: Arc<Mutex<Bots>>,
}

fn plans(cx: &mut TestAppContext) -> Plans<'_> {
    let bots = Arc::<Mutex<Bots>>::default();
    let at = bots.clone();
    let served = client_served(move |asked| {
        let mut bots = at.lock().unwrap();
        let answer = bots.answer(&asked);
        let late = bots.late.take_if(|_| asked.path.ends_with("/interactions"));
        async move {
            if let Some(go) = late {
                let _ = go.await;
            }
            answer
        }
    });
    let (o, _) = Opened::with(cx, served, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    });
    let mut p = Plans { o, bots };
    p.shell(|s, _, cx| {
        let daily = CommandDto {
            installation_id: InstallationId::new(),
            name: "daily".into(),
            description: "Say what you do today".into(),
            usage: None,
            options: Vec::new(),
            bot: person("Daily"),
        };
        s.commands_came(s.channel.expect("open"), Some(vec![daily]), cx)
    });
    p
}

impl Plans<'_> {
    fn shell<R>(&mut self, f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R) -> R {
        let shell = self.o.shell.clone();
        let done = (self.o.cx).update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.o.cx.run_until_parked();
        done
    }

    fn draft(&mut self) -> String {
        self.shell(|s, _, cx| s.composer.draft_text(cx))
    }

    fn until(&mut self, mut done: impl FnMut(&Bots, &Shell, &App) -> bool) {
        let (shell, bots) = (self.o.shell.clone(), self.bots.clone());
        let came = crate::form::testing::run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            shell.read_with(cx, |s, cx| done(&bots.lock().unwrap(), s, cx))
        });
        assert!(came);
    }

    /// Run `/daily today`; its answer comes once what this returns is dropped.
    fn run_the_first(&mut self) -> oneshot::Sender<()> {
        let (go, late) = oneshot::channel();
        self.bots.lock().unwrap().late = Some(late);
        self.o.cx.simulate_input("/daily today");
        self.o.cx.simulate_keystrokes("enter");
        self.until(|bots, _, _| bots.asked == ["today"]);
        go
    }

    /// Wait until it shows that a command waits for its bot, or was refused.
    fn told(&mut self) {
        self.until(|_, s, _| s.render_command_state().is_some());
    }
}

#[gpui::test]
fn the_next_command_runs_while_the_first_is_on_its_way(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    let first = p.run_the_first();
    p.o.cx.simulate_input("/daily hello");
    p.o.cx.simulate_keystrokes("enter");
    p.until(|bots, _, _| bots.asked.len() == 2);
    drop(first);
    p.told();
    assert_eq!(p.bots.lock().unwrap().asked, ["today", "hello"]);
    assert_eq!(p.draft(), "");
}

#[gpui::test]
fn what_you_write_while_a_command_is_on_its_way_stays(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    let first = p.run_the_first();
    p.o.cx.simulate_input("/daily hel");
    drop(first);
    p.told();
    assert_eq!(p.draft(), "/daily hel");
}

#[gpui::test]
fn a_refused_command_comes_back_before_what_you_wrote_since(cx: &mut TestAppContext) {
    for (since, left) in [
        ("", "/daily today"),
        ("lunch?", "/daily today\nlunch?"),
        ("/daily hello", "/daily today\n/daily hello"),
    ] {
        let mut p = plans(cx);
        p.bots.lock().unwrap().refuses = true;
        let first = p.run_the_first();
        p.o.cx.simulate_input(since);
        drop(first);
        p.told();
        assert_eq!(p.draft(), left);
        assert!(p.o.says("Not sent to the app"));
    }
}

/// It had gone out, so it isn't there when you come back.
#[gpui::test]
fn a_command_isnt_kept_as_the_draft_of_a_channel_you_left(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    let first = p.run_the_first();
    let plans = p.shell(|s, _, cx| {
        let plans = s.channel.expect("open");
        s.select_channel(s.workspaces[1].channels[0].id, cx);
        plans
    });
    drop(first);
    p.shell(|s, _, cx| s.select_channel(plans, cx));
    p.told();
    assert_eq!(p.draft(), "");
}

/// A message with files stays in the box until it's sent; then only what was sent goes.
#[gpui::test]
fn what_you_add_while_files_are_on_their_way_stays(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    let sent = || Sent {
        text: "look".into(),
        files: Vec::new(),
        gif: None,
        answered: None,
    };
    for (now, left) in [
        ("look", ""),
        ("look and this", "and this"),
        ("look\nand this", "and this"),
        ("looks good", "looks good"),
        ("something else", "something else"),
        ("/daily hello", "/daily hello"),
    ] {
        for moved_on in [false, true] {
            p.shell(|s, window, cx| {
                s.composer.drop_command(cx);
                s.composer.input.update(cx, |i, cx| i.clear(window, cx));
                s.composer.input.update(cx, |i, cx| i.set_text(now, cx));
            });
            p.shell(|s, window, cx| {
                let plans = s.timeline_of(ComposeTarget::Channel).expect("open");
                if moved_on {
                    s.select_channel(s.workspaces[1].channels[0].id, cx);
                }
                s.clear_sent(plans, sent(), window, cx);
                if moved_on {
                    s.select_channel(plans.channel(), cx);
                }
            });
            assert_eq!(p.draft(), left, "{now}, moved on: {moved_on}");
        }
    }
}

/// This device couldn't keep it: it comes back, and what you wrote since stays.
#[gpui::test]
fn a_message_that_wasnt_queued_comes_back(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    p.o.cx.simulate_input("lunch?");
    let cache = p.shell(|s, _, _| s.client.cache_for_tests());
    p.o.rt.block_on(cache.close());
    p.o.cx.simulate_keystrokes("enter");
    assert_eq!(p.draft(), "");
    p.o.cx.simulate_input("at noon");
    p.until(|_, s, _| s.composer_notice.is_some());
    assert_eq!(p.draft(), "lunch?\nat noon");
}

/// The word you're writing is as it was, and a notice has `wrote`, which wasn't sent, to copy.
fn only_to_copy(p: &mut Plans<'_>, wrote: &str) {
    assert_eq!(p.draft(), "ni");
    let (said, buttons) = to_copy(p.o.cx).expect("a notice");
    let says = "Not sent, and not back in the message box.";
    assert_eq!(said, format!("{says} You had written: “{wrote}”"));
    assert_eq!(buttons, ["Copy", "Close"]);
    p.shell(|s, _, cx| s.copy_lost_edits(cx));
    let clip = p.o.cx.update(|_, cx| cx.read_from_clipboard());
    assert_eq!(clip.and_then(|c| c.text()).as_deref(), Some(wrote));
    assert_eq!(to_copy(p.o.cx), None);
}

/// An input method is in the middle of a word as you take the message back: the box can't
/// be changed then.
#[gpui::test]
fn a_send_undone_while_you_compose_is_there_to_copy(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    p.o.cx.simulate_input("lunch?");
    p.o.cx.simulate_keystrokes("enter");
    let toast = |s: &Shell| s.toasts.showing();
    p.until(|_, s, _| toast(s).is_some_and(|(_, undo)| undo));
    composing(&p.o.shell, p.o.cx);
    p.shell(|s, window, cx| s.undo_toast(window, cx));
    p.until(|_, s, _| s.lost_edits.is_some() || toast(s).is_some());
    assert_eq!(p.shell(|s, _, _| toast(s)), None, "not said to be back");
    only_to_copy(&mut p, "lunch?");
}

#[gpui::test]
fn a_message_that_wasnt_queued_while_you_compose_is_there_to_copy(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    p.o.cx.simulate_input("lunch?");
    let cache = p.shell(|s, _, _| s.client.cache_for_tests());
    p.o.rt.block_on(cache.close());
    p.o.cx.simulate_keystrokes("enter");
    composing(&p.o.shell, p.o.cx);
    p.until(|_, s, _| s.composer_notice.is_some());
    assert!(p.o.says("Not queued"));
    only_to_copy(&mut p, "lunch?");
}

#[gpui::test]
fn a_command_refused_while_you_compose_is_there_to_copy(cx: &mut TestAppContext) {
    let mut p = plans(cx);
    p.bots.lock().unwrap().refuses = true;
    let first = p.run_the_first();
    composing(&p.o.shell, p.o.cx);
    drop(first);
    p.told();
    assert!(p.o.says("Not sent to the app"));
    only_to_copy(&mut p, "/daily today");
}
