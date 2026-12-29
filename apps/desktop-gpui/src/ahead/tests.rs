use std::sync::{Arc, Mutex};

use gpui::{Modifiers, TestAppContext, point, px, size};
use serde_json::json;
use yapp_client_core::ClientEvent;
use yapp_domain::{Role, Standing};
use yapp_protocol::apps::WorkspaceAppDto;

use super::*;
use crate::form::testing::{Asked as Request, run_jobs_until};
use crate::profile_card::Opener;
use crate::shell_fixture::{Opened, message, open_served, person, seq, workspace};

#[derive(Default)]
struct Told {
    asked: Vec<String>,
    under_way: usize,
    most: usize,
    /// Every answer to asking who reads a channel is a failure.
    broken: bool,
    /// Who reads each channel now, if it's no longer Ida.
    reads: Option<UserDto>,
    /// The apps of the workspace.
    apps: Vec<WorkspaceAppDto>,
}

/// What the server was asked, and how many questions were under way at once.
#[derive(Clone, Default)]
struct Server(Arc<Mutex<Told>>);

impl Server {
    /// What was asked since the last time, each as its last word.
    fn asked(&self) -> Vec<String> {
        let asked = std::mem::take(&mut self.0.lock().unwrap().asked);
        let last = |path: String| path.rsplit('/').next().unwrap_or_default().to_owned();
        asked.into_iter().map(last).collect()
    }

    fn answer(&self, path: &str, ida: &UserDto) -> (u16, Vec<u8>) {
        let (broken, reads, apps) = {
            let told = self.0.lock().unwrap();
            let reads = told.reads.clone().unwrap_or_else(|| ida.clone());
            (told.broken, reads, told.apps.clone())
        };
        let answer = match path.rsplit('/').next().unwrap() {
            "members" if broken => return (500, b"{}".to_vec()),
            "members" => json!({ "members": [reads] }),
            "panels" => json!({ "panels": [] }),
            "widgets" => json!({ "widgets": [] }),
            "summary" => json!({ "apps": apps, "official_bots": [] }),
            "profile" => json!(yapp_protocol::http::ProfileDto {
                bio: "Paints boats.".into(),
                banner: Some(yapp_domain::ProfileImageId::new()),
                ..yapp_protocol::http::ProfileDto::default_for(ida.clone())
            }),
            _ => return (500, b"{}".to_vec()),
        };
        (200, answer.to_string().into_bytes())
    }
}

struct Here<'a> {
    o: Opened<'a>,
    server: Server,
    channels: Vec<ChannelId>,
    ida: UserDto,
}

const NAMES: [&str; 6] = ["home", "boats", "trees", "birds", "stars", "rocks"];

fn here(cx: &mut TestAppContext) -> Here<'_> {
    let mut place = workspace("Home", Role::Member, &NAMES);
    for channel in &mut place.channels {
        channel.latest_seq = seq(1);
    }
    let channels: Vec<_> = place.channels.iter().map(|c| c.id).collect();
    let (server, ida) = (Server::default(), person("Ida"));
    let (at, who) = (server.clone(), ida.clone());
    let mut o = open_served(cx, vec![place], move |request: Request| {
        let (at, who) = (at.clone(), who.clone());
        async move {
            assert_eq!(request.method, "GET", "{}", request.path);
            {
                let mut told = at.0.lock().unwrap();
                told.asked.push(request.path.clone());
                told.under_way += 1;
                told.most = told.most.max(told.under_way);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            at.0.lock().unwrap().under_way -= 1;
            at.answer(&request.path, &who)
        }
    });
    let said = channels.iter().map(|c| message(*c, 1, &ida, "Hello"));
    (o.rt.block_on(o.cache.apply_messages(said.collect()))).expect("kept");
    o.cx.simulate_resize(size(px(1400.0), px(900.0)));
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_panels(true);
        s.left_at.details_open = true;
        s.select_channel(s.workspaces[0].channels[0].id, cx);
        s.reload_workspaces();
        s.refresh_list();
        cx.notify();
    });
    o.run_jobs();
    server.0.lock().unwrap().most = 0;
    server.asked();
    Here {
        o,
        server,
        channels,
        ida,
    }
}

impl Here<'_> {
    /// The pointer goes to the row of the `n`th channel.
    fn point_at(&mut self, n: usize) {
        let row: &'static str = Box::leak(format!("row-{}", NAMES[n]).into_boxed_str());
        let row = self.o.cx.debug_bounds(row).expect("its row");
        let none = Modifiers::default();
        self.o.cx.simulate_mouse_move(row.center(), None, none);
    }

    fn point_away(&mut self) {
        let none = Modifiers::default();
        let away = point(px(700.0), px(5.0));
        self.o.cx.simulate_mouse_move(away, None, none);
    }

    fn after(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    fn open(&mut self, n: usize) {
        let channel = self.channels[n];
        self.o.shell(|s, _, cx| s.select_channel(channel, cx));
    }

    /// The questions about a channel or person that are asked ahead, of all since last time.
    fn asked(&mut self) -> Vec<String> {
        self.o.run_jobs();
        let mut asked = self.server.asked();
        asked.retain(|a| ["members", "panels", "widgets", "profile"].contains(&a.as_str()));
        asked.sort();
        asked
    }

    /// All about one channel is asked, and nothing else. However long the last of it takes to
    /// arrive: on a busy machine that's been more than the second `asked` waits.
    #[track_caller]
    fn asks_for_all(&mut self) {
        let server = self.server.clone();
        run_jobs_until(&self.o.rt, self.o.cx, |_| {
            let told = server.0.lock().unwrap();
            let came = |what: &&str| told.asked.iter().any(|path| path.ends_with(*what));
            ALL.iter().all(came)
        });
        assert_eq!(self.asked(), ALL);
    }
}

const ALL: [&str; 3] = ["members", "panels", "widgets"];

#[gpui::test]
fn resting_on_a_channel_asks_once_and_opening_it_not_again(cx: &mut TestAppContext) {
    let mut h = here(cx);
    h.point_at(1);
    h.after(RESTS / 2);
    assert!(h.asked().is_empty(), "too soon");
    h.after(RESTS);
    h.asks_for_all();
    h.point_away();
    h.point_at(1);
    h.after(RESTS);
    assert!(h.asked().is_empty(), "it was only just asked");
    h.open(1);
    assert!(h.asked().is_empty(), "it's all here");

    // The one after it wasn't rested on.
    h.open(2);
    assert!(h.asked().len() >= ALL.len());
}

/// Nothing but what the click asks for, and nothing says you looked.
#[gpui::test]
fn it_asks_only_what_opening_asks_and_marks_nothing(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let unread = |h: &mut Here<'_>| {
        h.o.shell(|s, _, _| {
            s.reload_workspaces();
            s.workspaces[0].channels[1].unread
        })
    };
    assert_eq!(unread(&mut h), 1);
    h.point_at(1);
    h.after(RESTS);
    h.o.run_jobs();
    let ahead = std::mem::take(&mut h.server.0.lock().unwrap().asked);
    assert_eq!(ahead.len(), ALL.len());
    assert_eq!(unread(&mut h), 1);
    let open = h.o.shell(|s, _, _| s.channel);
    assert_eq!(open, Some(h.channels[0]));
    h.o.shell(|s, _, _| s.ahead.changed(None));
    h.open(1);
    h.o.run_jobs();
    let clicked = std::mem::take(&mut h.server.0.lock().unwrap().asked);
    assert!(ahead.iter().all(|path| clicked.contains(path)));
}

#[gpui::test]
fn a_pointer_that_passes_over_the_list_asks_for_nothing(cx: &mut TestAppContext) {
    let mut h = here(cx);
    for n in [1, 2, 3, 4, 5, 4, 3, 2, 1] {
        h.point_at(n);
        // A fixed time, so a shorter rest shows here.
        h.after(Duration::from_millis(80));
    }
    h.point_away();
    h.after(RESTS * 2);
    assert!(h.asked().is_empty());
}

#[gpui::test]
fn no_more_than_two_at_once_and_the_rest_is_dropped_when_you_move_on(cx: &mut TestAppContext) {
    let mut h = here(cx);
    for n in 1..6 {
        h.point_at(n);
        h.after(RESTS);
        // Its question goes out.
        let a_moment = Duration::from_millis(5);
        h.o.rt
            .block_on(async { tokio::time::sleep(a_moment).await });
    }
    h.point_away();
    let asked = h.asked();
    let most = h.server.0.lock().unwrap().most;
    assert!((1..=2).contains(&most), "{most} at once");
    assert!(asked.len() < 2 * ALL.len(), "asked for {asked:?}");
}

/// The button is down on the row, and hasn't come up.
#[gpui::test]
fn a_press_asks_at_once_and_the_click_waits_for_that(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let row = h.o.cx.debug_bounds("row-boats").expect("its row").center();
    let none = Modifiers::default();
    h.o.cx.simulate_mouse_down(row, MouseButton::Left, none);
    let open = |h: &mut Here<'_>| h.o.shell(|s, _, _| s.channel);
    assert_eq!(open(&mut h), Some(h.channels[0]), "not clicked yet");
    h.asks_for_all();
    h.o.cx.simulate_mouse_up(row, MouseButton::Left, none);
    assert_eq!(open(&mut h), Some(h.channels[1]));
    assert!(h.asked().is_empty(), "the press asked");

    // It comes up while the first answer is still on its way.
    let row = h.o.cx.debug_bounds("row-trees").expect("its row").center();
    h.o.cx.simulate_click(row, none);
    assert_eq!(open(&mut h), Some(h.channels[2]));
    h.asks_for_all();
}

#[gpui::test]
fn what_changed_since_is_asked_for_again(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let channel_id = h.channels[1];
    h.point_at(1);
    h.after(RESTS);
    h.asks_for_all();
    let changed = ClientEvent::WidgetsChanged { channel_id };
    h.o.shell(|s, _, cx| s.on_event(Some(changed), cx));
    h.open(1);
    assert!(h.asked().contains(&"widgets".to_owned()));

    // While it's on its way, too.
    let channel = h.channels[2];
    h.o.shell(|s, _, cx| s.channel_ahead(channel, cx));
    h.o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    h.open(2);
    let asked = h.asked();
    let panels = asked.iter().filter(|a| *a == "panels");
    assert_eq!(panels.count(), 2, "{asked:?}");
}

/// The channel opened after a change, with the answer from before it still on its way.
#[gpui::test]
fn an_answer_from_before_a_change_never_stands_for_the_new_one(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let channel = h.channels[1];
    h.o.shell(|s, _, cx| {
        let before = |ask: &Asked| ask.number;
        s.ask_part(channel, Part::People, cx);
        let first = s.ahead.asked.get(&(channel, Part::People)).map(before);
        s.ahead.changed(None);
        s.ask_part(channel, Part::People, cx);
        let gone = person("Tom");
        let old = Ok(Answer::People(vec![gone]));
        s.part_came((channel, Part::People), first.expect("asked"), old, cx);
        assert_eq!(s.channel_people.get(&channel), None);
        let ready = s
            .ahead
            .ready(channel, Part::People, cx.background_executor().now());
        assert_eq!(ready, Ready::Coming);
    });
    h.o.run_jobs();
    let people = h.o.shell(|s, _, _| s.channel_people.get(&channel).cloned());
    assert_eq!(people, Some(vec![h.ida.clone()]));
}

/// Something changed while the one question about it was on its way.
#[gpui::test]
fn an_answer_from_before_a_change_is_not_kept(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let channel = h.channels[1];
    h.o.shell(|s, _, cx| {
        s.ask_part(channel, Part::People, cx);
        s.ahead.changed(Some(channel));
    });
    assert_eq!(h.asked(), ["members"], "and it came");
    h.o.shell(|s, _, cx| {
        assert!(s.ahead.asked.is_empty());
        assert_eq!(s.channel_people.get(&channel), None);
        let now = cx.background_executor().now();
        assert_eq!(s.ahead.ready(channel, Part::People, now), Ready::No);
    });
}

/// While you try out a role the client remembers nothing, so what it has is from before.
#[gpui::test]
fn trying_out_a_role_the_details_show_who_reads_it_now(cx: &mut TestAppContext) {
    let mut h = here(cx);
    h.open(1);
    h.o.run_jobs();
    h.open(0);
    h.after(AGAIN);
    h.o.run_jobs();
    h.server.0.lock().unwrap().reads = Some(person("Tom"));
    h.o.shell(|s, _, _| {
        let standing = Standing::before_roles(Role::Member);
        (s.client).try_out(s.workspaces[0].id, standing, Vec::new());
    });
    h.asked();
    h.point_at(1);
    h.after(RESTS);
    h.asks_for_all();
    h.open(1);
    let shown = |h: &mut Here<'_>, who: &'static str| h.o.cx.debug_bounds(who).is_some();
    assert!(shown(&mut h, "details-person-tom"));
    assert!(!shown(&mut h, "details-person-ida"));
}

/// Somebody took another name after they were fetched, and before the click.
#[gpui::test]
fn a_name_changed_since_is_asked_for_again(cx: &mut TestAppContext) {
    let mut h = here(cx);
    h.point_at(1);
    h.after(RESTS);
    h.asks_for_all();
    let changed = ClientEvent::UserChanged { user_id: h.ida.id };
    h.o.shell(|s, _, cx| s.on_event(Some(changed), cx));
    h.asked();
    h.open(1);
    assert!(h.asked().contains(&"members".to_owned()));
}

/// Someone's profile changes while the answer about them is on its way, with no card open.
#[gpui::test]
fn a_profile_that_changed_meanwhile_is_asked_for_again(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let ida = h.ida.clone();
    let profiles = |h: &mut Here<'_>| h.asked().iter().filter(|a| *a == "profile").count();
    for other in [true, false] {
        let user_id = match other {
            true => UserId::new(),
            false => ida.id,
        };
        h.o.shell(|s, _, cx| {
            s.card_ahead(&ida, cx);
            s.on_event(Some(ClientEvent::UserChanged { user_id }), cx);
            // Pressed again meanwhile.
            s.card_ahead(&ida, cx);
        });
        assert_eq!(profiles(&mut h), if other { 1 } else { 2 });
        h.after(JUST_NOW);
    }
    // Once you've moved on, it's left.
    h.after(AGAIN);
    let named = Place::Person(ida.clone());
    h.o.shell(|s, _, cx| s.points_at(named.clone(), true, cx));
    h.after(RESTS);
    h.o.shell(|s, _, cx| {
        let user_id = ida.id;
        s.on_event(Some(ClientEvent::UserChanged { user_id }), cx);
        s.points_at(named, false, cx);
    });
    assert_eq!(profiles(&mut h), 1);
    // And what came doesn't pass for the newest.
    h.o.shell(|s, _, cx| s.card_ahead(&ida, cx));
    assert_eq!(profiles(&mut h), 1);
}

/// The name of YAPP's own bot opens its app's card, which needs no profile. Another bot's
/// opens its profile.
#[gpui::test]
fn an_official_bots_name_asks_for_nothing(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let bot = |name| UserDto {
        bot: true,
        ..person(name)
    };
    let (ours, other) = (bot("Quizzer"), bot("Helper"));
    let app = |bot: &UserDto, official| WorkspaceAppDto {
        app_id: None,
        bot: bot.clone(),
        name: bot.display_name.clone(),
        description: None,
        added_by: None,
        added_at: time::macros::datetime!(2026-12-22 10:00 UTC),
        commands: Vec::new(),
        scopes: Vec::new(),
        official,
        made_by_you: false,
    };
    h.server.0.lock().unwrap().apps = vec![app(&ours, true), app(&other, false)];
    let home = h.channels[0];
    let said = vec![
        message(home, 2, &ours, "Ready?"),
        message(home, 3, &other, "Hi"),
    ];
    (h.o.rt.block_on(h.o.cache.apply_messages(said))).expect("kept");
    h.o.shell(|s, _, cx| {
        s.client.pretend_server_has_official_apps(true);
        s.workspace_apps.forget();
        s.refresh_list();
        cx.notify();
    });
    h.asked();
    for (name, asks) in [("Quizzer's profile", 0), ("Helper's profile", 1)] {
        h.o.tab_to(name);
        // Down, and not up: nothing opens yet.
        h.o.cx.simulate_keystrokes("enter");
        assert_eq!(h.asked().len(), asks, "{name}");
    }
}

/// What was asked ahead failed after the channel opened: it's asked for as if it hadn't been.
#[gpui::test]
fn an_answer_that_fails_leaves_nothing_out(cx: &mut TestAppContext) {
    let mut h = here(cx);
    h.server.0.lock().unwrap().broken = true;
    let channel = h.channels[1];
    h.point_at(1);
    h.after(RESTS);
    h.asks_for_all();
    h.server.0.lock().unwrap().broken = false;
    h.open(1);
    h.o.run_jobs();
    let people = h.o.shell(|s, _, _| s.channel_people.get(&channel).cloned());
    assert_eq!(people, Some(vec![h.ida.clone()]));
}

#[gpui::test]
fn the_keys_on_a_row_do_as_the_pointer_does(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let channel = h.channels[1];
    h.o.shell(|s, window, cx| {
        let keys = s.channel_list.row_keys(channel).expect("drawn").clone();
        window.focus(&keys, cx);
    });
    h.after(RESTS);
    h.asks_for_all();
}

#[gpui::test]
fn nothing_is_asked_without_a_connection_or_over_a_slow_one(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let away = ConnectionState::Connecting;
    h.o.shell(|s, _, _| s.client.pretend_connection(away));
    h.point_at(1);
    h.after(RESTS);
    assert!(h.asked().is_empty());
    h.o.shell(|s, _, _| s.client.pretend_online());

    // This answer takes longer than it should.
    h.point_at(2);
    h.after(RESTS);
    h.point_away();
    h.after(SLOW);
    assert_eq!(h.asked().len(), 1);
    h.point_at(3);
    h.after(RESTS);
    assert!(h.asked().is_empty(), "the connection is slow");
    h.point_away();
    h.after(LEAVE_IT);
    h.point_at(3);
    h.after(RESTS);
    h.asks_for_all();
}

#[gpui::test]
fn resting_on_someone_brings_their_card(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let ida = h.ida.clone();
    let named = Place::Person(ida.clone());
    h.o.shell(|s, _, cx| s.points_at(named.clone(), true, cx));
    h.after(RESTS / 2);
    h.o.shell(|s, _, cx| s.points_at(named.clone(), false, cx));
    h.after(RESTS);
    assert!(h.asked().is_empty(), "only passed over");
    h.o.shell(|s, _, cx| s.points_at(named.clone(), true, cx));
    h.after(RESTS);
    assert_eq!(h.asked(), ["profile"]);
    h.o.shell(|s, window, cx| {
        s.card_ahead(&ida, cx);
        s.open_profile_card(ida.clone(), Opener::Author, Default::default(), window, cx);
    });
    let tree = crate::a11y_tree::tree(h.o.cx);
    assert!(tree.has("Label", "Paints boats."), "in the first frame");
    let asked = h.asked();
    assert!(!asked.contains(&"profile".to_owned()), "{asked:?}");
}

/// The pointer on their name in the details; and once it's gone, their banner isn't fetched.
#[gpui::test]
fn moving_on_from_someone_leaves_their_pictures(cx: &mut TestAppContext) {
    let mut h = here(cx);
    let banners = |h: &mut Here<'_>| {
        h.o.run_jobs();
        let asked = std::mem::take(&mut h.server.0.lock().unwrap().asked);
        let count = |what: &str| asked.iter().filter(|a| a.contains(what)).count();
        (count("/profile"), count("/profile-images/"))
    };
    let point = |h: &mut Here<'_>| {
        let name = h.o.cx.debug_bounds("details-person-ida").expect("listed");
        let none = Modifiers::default();
        h.o.cx.simulate_mouse_move(name.center(), None, none);
        h.after(RESTS);
    };
    point(&mut h);
    h.point_away();
    assert_eq!(banners(&mut h), (1, 0));
    h.after(AGAIN);
    point(&mut h);
    assert_eq!(
        banners(&mut h),
        (2, 1),
        "with the banner, whose path has both"
    );
}
