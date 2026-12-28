//! A limit on how fast what you've seen before opens (#838): whole in the first frame drawn
//! after the click, while the server hasn't answered anything yet. It's counted in frames
//! and requests, not in milliseconds, so a slow computer doesn't fail it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gpui::{Context, TestAppContext, Window, px, size};
use serde_json::json;
use yapp_domain::{ChannelId, Role, Switch};
use yapp_protocol::http::{MemberDto, MessageDto, ProfileDto, UserDto};
use yapp_protocol::roles::RoleDto;

use crate::a11y_tree;
use crate::form::testing::Asked;
use crate::profile_card::Opener;
use crate::role_look::tests::{a_member, a_role, built_ins};
use crate::running::RunPage;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open_served, seq, workspace};

/// What the server has, and what it was asked. It runs only while a test lets it, so in the
/// first frame no answer can be there, however fast the computer is.
#[derive(Clone)]
struct Server {
    asked: Arc<Mutex<Vec<String>>>,
    has: Arc<Mutex<Has>>,
}

#[derive(Default)]
struct Has {
    /// You, once it's known who that is.
    you: Option<UserDto>,
    members: Vec<MemberDto>,
    roles: Vec<RoleDto>,
    pinned: Vec<MessageDto>,
}

impl Server {
    fn new(has: Has) -> Server {
        Server {
            asked: Arc::default(),
            has: Arc::new(Mutex::new(has)),
        }
    }

    /// What was asked since the last time, and how often each.
    fn asked(&self) -> BTreeMap<String, usize> {
        let mut asked = BTreeMap::new();
        for path in self.asked.lock().unwrap().drain(..) {
            *asked.entry(path).or_default() += 1;
        }
        asked
    }

    fn answer(&self, path: &str) -> (u16, Vec<u8>) {
        let has = self.has.lock().unwrap();
        let path = path.split('?').next().unwrap();
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let answer = match parts[..] {
            ["v1", "channels", _, "members"] => {
                let people: Vec<_> = has.members.iter().map(|m| &m.user).collect();
                json!({ "members": people })
            }
            ["v1", "channels", channel, "panels"] => json!({ "panels": [{
                "installation_id": channel, "panel_id": "board", "title": "Board",
                "bot": has.members[0].user, "state": "shown", "rev": 1,
            }] }),
            ["v1", "channels", _, "widgets"] => json!({ "widgets": [] }),
            ["v1", "channels", _, "commands"] => json!({ "commands": [] }),
            ["v1", "channels", channel, "pins"] => {
                let here = |m: &&MessageDto| m.channel_id.to_string() == channel;
                json!({ "messages": has.pinned.iter().filter(here).collect::<Vec<_>>() })
            }
            ["v1", "workspaces", _, "members"] => json!({ "members": has.members }),
            ["v1", "workspaces", _, "roles"] => json!({ "roles": has.roles }),
            ["v1", "users", who, "profile"] => {
                let people = has.members.iter().map(|m| &m.user).chain(&has.you);
                let user = people.into_iter().find(|u| u.id.to_string() == who);
                json!(ProfileDto {
                    bio: "Paints boats.".into(),
                    ..ProfileDto::default_for(user.expect("someone here").clone())
                })
            }
            _ => return (500, b"{}".to_vec()),
        };
        (200, answer.to_string().into_bytes())
    }
}

/// A window wide enough for the details, over a workspace with two channels Ida and Tom
/// write in. Ida has a role.
fn window(cx: &mut TestAppContext) -> (Opened<'_>, Server, Vec<ChannelId>) {
    let captain = a_role("Captain", &[Switch::TimeOut]);
    let ida = a_member("Ida", Role::Member, &[captain.id]);
    let tom = a_member("Tom", Role::Member, &[]);
    let mut place = workspace("Home", Role::Owner, &["boats", "trees"]);
    for channel in &mut place.channels {
        (channel.latest_seq, channel.last_read_seq) = (seq(1), seq(1));
    }
    let channels: Vec<_> = place.channels.iter().map(|c| c.id).collect();
    let said = [
        message(channels[0], 1, &ida.user, "The blue one floats"),
        message(channels[1], 1, &tom.user, "The oak has leaves"),
    ];
    let server = Server::new(Has {
        you: None,
        members: vec![ida, tom],
        roles: built_ins().into_iter().chain([captain]).collect(),
        pinned: said.to_vec(),
    });
    let at = server.clone();
    let mut o = open_served(cx, vec![place], move |asked: Asked| {
        let at = at.clone();
        async move {
            at.asked.lock().unwrap().push(asked.path.clone());
            at.answer(&asked.path)
        }
    });
    let you = o.shell(|s, _, _| s.client.user());
    server.has.lock().unwrap().you = Some(you);
    (o.rt.block_on(o.cache.apply_messages(said.into()))).expect("kept");
    ready(&mut o);
    (o, server, channels)
}

/// What each start needs before anything is looked at.
fn ready(o: &mut Opened<'_>) {
    o.cx.simulate_resize(size(px(1400.0), px(900.0)));
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_roles();
        s.client.pretend_server_has_panels(true);
        s.left_at.details_open = true;
        s.refresh_list();
        cx.notify();
    });
    a11y_tree::tree(o.cx);
}

/// Everything the frame drawn last says, in its order.
fn says(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::last(o.cx);
    let said = tree.nodes.into_iter().filter_map(|n| {
        let words = [n.label, n.value].into_iter().flatten();
        let words = words.collect::<Vec<_>>().join(": ");
        (!words.is_empty()).then(|| format!("{} {words}", n.role))
    });
    let mut said: Vec<_> = said.collect();
    said.sort();
    said
}

/// `open` something, and what the first frame after it says.
fn first_frame<R>(
    o: &mut Opened<'_>,
    open: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
) -> Vec<String> {
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| open(s, window, cx)));
    says(o)
}

type Does = Box<dyn Fn(&mut Shell, &mut Window, &mut Context<Shell>)>;

/// Something that opens, and the limit for it.
struct Opens {
    open: Does,
    close: Does,
    /// What only shows once the server has said so: what you may do.
    waits: &'static [&'static str],
    /// What isn't kept from one start to the next yet.
    not_after_a_start: &'static [&'static str],
    /// How often it may ask the server. Raise it only for something worth it.
    asks: usize,
}

/// It's opened once until everything's there, and then looked at before the server gets to
/// answer: opened again, and after the app was started anew.
fn opens_at_once(cx: &mut TestAppContext, what: impl Fn(&Server, &[ChannelId]) -> Opens) {
    let (mut o, server, channels) = window(cx);
    let it = what(&server, &channels);
    o.run_jobs();
    first_frame(&mut o, &it.open);
    o.run_jobs();
    let whole = says(&mut o);
    o.shell(&it.close);
    o.run_jobs();
    for started_anew in [false, true] {
        if started_anew {
            o.restart();
            ready(&mut o);
            o.run_jobs();
        }
        server.asked();
        let first = first_frame(&mut o, &it.open);
        let later = match started_anew {
            true => it.not_after_a_start,
            false => &[],
        };
        let waits = |line: &str| it.waits.iter().chain(later).any(|w| line.contains(w));
        let missing: Vec<_> = (whole.iter())
            .filter(|line| !first.contains(line) && !waits(line))
            .collect();
        let wrong: Vec<_> = first.iter().filter(|line| !whole.contains(line)).collect();
        assert!(
            missing.is_empty() && wrong.is_empty(),
            "the first frame, started anew: {started_anew}, is without {missing:#?} and has \
             {wrong:#?}, which isn't so"
        );
        o.run_jobs();
        let asked = server.asked();
        assert!(
            asked.values().sum::<usize>() <= it.asks,
            "asks for {asked:#?}"
        );
        assert_eq!(says(&mut o), whole);
        o.shell(&it.close);
        o.run_jobs();
    }
}

#[gpui::test]
fn a_card_seen_before(cx: &mut TestAppContext) {
    opens_at_once(cx, |server, _| {
        let ida = server.has.lock().unwrap().members[0].user.clone();
        Opens {
            open: Box::new(move |s, window, cx| {
                let at = gpui::point(px(40.0), px(40.0));
                s.open_profile_card(ida.clone(), Opener::Author, at, window, cx)
            }),
            close: Box::new(|s, window, cx| s.close_profile_card(window, cx)),
            waits: &["Set roles"],
            not_after_a_start: &[],
            asks: 4,
        }
    });
}

#[gpui::test]
fn a_channel_seen_before(cx: &mut TestAppContext) {
    opens_at_once(cx, |_, channels| {
        let (first, other) = (channels[0], channels[1]);
        Opens {
            open: Box::new(move |s, _, cx| s.select_channel(other, cx)),
            close: Box::new(move |s, _, cx| s.select_channel(first, cx)),
            waits: &[],
            not_after_a_start: &["Board", "Chat", "Pinned", "Show the message"],
            asks: 10,
        }
    });
}

#[gpui::test]
fn the_people_seen_before(cx: &mut TestAppContext) {
    opens_at_once(cx, |_, _| Opens {
        open: Box::new(|s, window, cx| {
            s.open_run(0, RunPage::People, window, cx);
        }),
        close: Box::new(|s, window, cx| s.close_modal(window, cx)),
        waits: &["Actions for"],
        not_after_a_start: &[],
        asks: 8,
    });
}

#[gpui::test]
fn the_settings_seen_before(cx: &mut TestAppContext) {
    opens_at_once(cx, |_, _| Opens {
        open: Box::new(|s, window, cx| s.toggle_settings(window, cx)),
        close: Box::new(|s, window, cx| s.close_modal(window, cx)),
        waits: &[],
        not_after_a_start: &[],
        asks: 7,
    });
}
