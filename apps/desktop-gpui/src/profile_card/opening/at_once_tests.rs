//! A card is complete in its first frame when it was seen before, and what isn't known is
//! never drawn as if there were none (#835). The server here takes its time.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::TestAppContext;
use yapp_domain::{ProfileImageId, Role as WorkspaceRole, UserId};
use yapp_protocol::http::{ErrorCode, MemberDto, WorkspaceDto};
use yapp_rendition::samples::png;

use super::*;
use crate::a11y_tree;
use crate::form::testing::Asked;
use crate::shell_fixture::{Opened, open_served, person, workspace};

/// How long the server takes for a profile.
const SLOW: Duration = Duration::from_millis(100);

/// The server's side: whose profile is what, and what it was asked.
#[derive(Clone, Default)]
struct Server(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    profiles: HashMap<UserId, ProfileDto>,
    /// How long each takes, if not [`SLOW`].
    takes: HashMap<UserId, Duration>,
    /// Everyone in every workspace.
    members: Vec<MemberDto>,
    asked: Vec<String>,
    /// It answers nobody.
    broken: bool,
}

impl Server {
    fn has(&self, profile: &ProfileDto) {
        let mut held = self.0.lock().unwrap();
        held.profiles.insert(profile.user.id, profile.clone());
    }

    /// How often `who`'s profile was asked for.
    fn asks_for(&self, who: UserId) -> usize {
        let path = format!("/v1/users/{who}/profile");
        let held = self.0.lock().unwrap();
        held.asked.iter().filter(|p| **p == path).count()
    }

    fn answer(&self, asked: &Asked) -> (Duration, u16, Vec<u8>) {
        let mut held = self.0.lock().unwrap();
        held.asked.push(asked.path.clone());
        if held.broken {
            return (SLOW, 500, b"{}".to_vec());
        }
        let parts: Vec<&str> = asked.path.trim_start_matches('/').split('/').collect();
        match parts[..] {
            ["v1", "users", who, "profile"] => {
                let who = who.parse().unwrap();
                let takes = held.takes.get(&who).copied().unwrap_or(SLOW);
                match held.profiles.get(&who) {
                    Some(profile) => (takes, 200, serde_json::to_vec(profile).unwrap()),
                    None => {
                        let gone = serde_json::json!({
                            "error": { "code": ErrorCode::NotFound, "message": "" },
                        });
                        (takes, 404, gone.to_string().into_bytes())
                    }
                }
            }
            ["v1", "account", "profile"] => {
                let yours = held.profiles.values().next().expect("yours");
                (Duration::ZERO, 200, serde_json::to_vec(yours).unwrap())
            }
            ["v1", "profile-images", _] => {
                let blue = image::Rgba([20, 40, 200, 255]);
                let picture = image::RgbaImage::from_pixel(676, 248, blue);
                (Duration::ZERO, 200, png(&picture))
            }
            ["v1", "workspaces", _, members] if members.starts_with("members") => {
                let listed = serde_json::json!({ "members": held.members });
                (SLOW, 200, listed.to_string().into_bytes())
            }
            _ => (Duration::ZERO, 500, b"{}".to_vec()),
        }
    }
}

fn home() -> WorkspaceDto {
    workspace("Home", WorkspaceRole::Member, &["general"])
}

/// The window over `place`, its client's folder kept from last time if there was one.
fn window<'a>(cx: &'a mut TestAppContext, server: &Server, place: WorkspaceDto) -> Opened<'a> {
    let server = server.clone();
    open_served(cx, vec![place], move |asked: Asked| {
        let (takes, status, body) = server.answer(&asked);
        async move {
            tokio::time::sleep(takes).await;
            (status, body)
        }
    })
}

/// Ida, with a picture, a banner and a bio.
fn ida() -> ProfileDto {
    let user = UserDto {
        avatar: Some(ProfileImageId::new()),
        ..person("Ida")
    };
    ProfileDto {
        bio: "Paints boats.".into(),
        banner: Some(ProfileImageId::new()),
        ..ProfileDto::default_for(user)
    }
}

fn show(o: &mut Opened<'_>, user: &UserDto) {
    let at = gpui::point(gpui::px(40.0), gpui::px(40.0));
    let user = user.clone();
    o.shell(|s, window, cx| s.open_profile_card(user, Opener::Author, at, window, cx));
}

fn close(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| s.close_profile_card(window, cx));
}

fn drawn(o: &mut Opened<'_>, selector: &'static str) -> bool {
    o.cx.debug_bounds(selector).is_some()
}

/// Run what's under way until `selector` is drawn.
fn comes(o: &mut Opened<'_>, selector: &'static str) {
    assert!(comes_in(o, selector).is_some(), "{selector} never came");
}

fn comes_in(o: &mut Opened<'_>, selector: &'static str) -> Option<Duration> {
    let start = std::time::Instant::now();
    let came =
        crate::form::testing::run_jobs_until(&o.rt, o.cx, |cx| cx.debug_bounds(selector).is_some());
    came.then(|| start.elapsed())
}

/// Run what's under way until every profile asked for is here, with its picture and banner.
fn all_here(o: &mut Opened<'_>) {
    assert!(o.until(|s| s.profiles_under_way() == 0), "still on its way");
}

/// Whether the open card says `bio`.
fn says(o: &mut Opened<'_>, bio: &str) -> bool {
    a11y_tree::tree(o.cx).has("Label", bio)
}

#[gpui::test]
fn a_card_seen_before_is_whole_in_its_first_frame(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    let first = comes_in(&mut o, "banner-filled").expect("it comes");
    close(&mut o);

    show(&mut o, &ida.user);
    let whole = drawn(&mut o, "banner-filled") && says(&mut o, "Paints boats.");
    let again = comes_in(&mut o, "banner-filled").expect("it comes");
    println!("from the press to a whole card: {first:?} the first time, {again:?} after");
    assert!(whole, "in the first frame");
}

#[gpui::test]
fn what_isnt_known_yet_is_never_drawn_as_none(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    assert!(!drawn(&mut o, "banner-drawn"), "she may have one");
    assert!(!drawn(&mut o, "card-initials"), "she has a picture");
    assert!(!a11y_tree::tree(o.cx).has("Label", "Loading…"), "too soon");
    let before =
        o.cx.debug_bounds("banner-coming")
            .expect("its place is kept");
    comes(&mut o, "banner-filled");
    assert_eq!(o.cx.debug_bounds("banner-filled"), Some(before));
}

#[gpui::test]
fn someone_without_a_banner_gets_their_band_once_thats_known(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ProfileDto {
        banner: None,
        ..ida.clone()
    });
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    assert!(!drawn(&mut o, "banner-drawn"), "not known yet");
    comes(&mut o, "banner-drawn");
}

#[gpui::test]
fn after_a_start_the_card_is_as_it_was_last_seen(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    comes(&mut o, "banner-filled");
    o.restart();
    show(&mut o, &ida.user);
    assert!(says(&mut o, "Paints boats."), "in the first frame");
    assert!(!drawn(&mut o, "banner-drawn"), "she has one");
    assert!(!drawn(&mut o, "card-initials"), "she has a picture");
}

#[gpui::test]
fn a_banner_taken_away_elsewhere_goes(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    comes(&mut o, "banner-filled");
    close(&mut o);
    server.has(&ProfileDto {
        banner: None,
        ..ida.clone()
    });
    show(&mut o, &ida.user);
    assert!(drawn(&mut o, "banner-filled"), "as last seen");
    comes(&mut o, "banner-drawn");
    close(&mut o);
    show(&mut o, &ida.user);
    assert!(drawn(&mut o, "banner-drawn"), "and stays gone");
}

#[gpui::test]
fn a_slow_answer_goes_to_nobody_elses_card(cx: &mut TestAppContext) {
    let (server, ida, tom) = (Server::default(), ida(), person("Tom"));
    server.has(&ida);
    server.has(&ProfileDto {
        bio: "Sails them.".into(),
        ..ProfileDto::default_for(tom.clone())
    });
    server.0.lock().unwrap().takes = [
        (ida.user.id, Duration::from_millis(400)),
        (tom.id, Duration::ZERO),
    ]
    .into();
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    show(&mut o, &tom);
    o.run_jobs();
    assert!(says(&mut o, "Sails them."));
    assert!(!says(&mut o, "Paints boats."));
    assert!(drawn(&mut o, "banner-drawn"), "Tom has no banner");
}

#[gpui::test]
fn someone_is_asked_about_once_at_a_time(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    for _ in 0..3 {
        show(&mut o, &ida.user);
        close(&mut o);
    }
    show(&mut o, &ida.user);
    comes(&mut o, "banner-filled");
    assert_eq!(server.asks_for(ida.user.id), 1);
}

#[gpui::test]
fn your_own_card_is_ready_before_you_open_it(cx: &mut TestAppContext) {
    let server = Server::default();
    let mut o = window(cx, &server, home());
    let me = o.shell(|s, _, _| s.client.user_id());
    let yours = ida();
    let yours = ProfileDto {
        user: UserDto {
            id: me,
            ..yours.user.clone()
        },
        ..yours
    };
    server.has(&yours);
    show(&mut o, &yours.user);
    comes(&mut o, "banner-filled");
    o.restart();
    all_here(&mut o);
    show(&mut o, &yours.user);
    assert!(drawn(&mut o, "banner-filled"), "in the first frame");
}

/// Ida's roles in the open workspace, as the card says them.
fn roles_said(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
    labels.filter(|l| l.contains("Admin")).collect()
}

#[gpui::test]
fn roles_seen_before_are_there_at_once_and_allow_nothing(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let member = |role| MemberDto {
        user: ida.user.clone(),
        role,
        roles: Vec::new(),
        level: None,
        given_by_you: Vec::new(),
    };
    server.0.lock().unwrap().members = vec![member(WorkspaceRole::Admin)];
    let mut o = window(
        cx,
        &server,
        workspace("Home", WorkspaceRole::Owner, &["general"]),
    );
    let place = o.shell(|s, _, _| s.workspaces[0].id);
    show(&mut o, &ida.user);
    assert!(roles_said(&mut o).is_empty(), "never seen");
    let here = |s: &mut Shell| s.member_roles.member(place, ida.user.id).is_some();
    assert!(o.until(here));
    assert!(!roles_said(&mut o).is_empty());

    o.restart();
    // Taken away meanwhile.
    server.0.lock().unwrap().members = vec![member(WorkspaceRole::Member)];
    show(&mut o, &ida.user);
    assert!(!roles_said(&mut o).is_empty(), "as last seen, at once");
    let who = ida.user.id;
    let known = o.shell(|s, _, _| s.member_roles.member(place, who).is_some());
    let settable = o.shell(|s, _, _| s.settable_on_card(who).is_some());
    assert!(!known && !settable, "nothing goes by what was seen");
    let tree = a11y_tree::tree(o.cx);
    assert!(!tree.has("Button", "Roles…"), "nor is a button there");
    assert!(o.until(here));
    assert!(
        roles_said(&mut o).is_empty(),
        "and gone as soon as that's known"
    );
    o.restart();
    show(&mut o, &ida.user);
    assert!(roles_said(&mut o).is_empty(), "also from what's remembered");
}

#[gpui::test]
fn pressing_on_someone_asks_before_their_card_opens(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    o.shell(|s, _, cx| s.card_ahead(&ida.user, cx));
    all_here(&mut o);
    assert_eq!(server.asks_for(ida.user.id), 1);
    show(&mut o, &ida.user);
    assert!(drawn(&mut o, "banner-filled") && says(&mut o, "Paints boats."));
    o.run_jobs();
    assert_eq!(server.asks_for(ida.user.id), 1, "the answer had just come");

    // What changed between the press and the card is asked for.
    close(&mut o);
    o.shell(|s, _, cx| s.card_ahead(&ida.user, cx));
    all_here(&mut o);
    let changed = yapp_client_core::ClientEvent::UserChanged {
        user_id: ida.user.id,
    };
    o.shell(|s, _, cx| s.on_event(Some(changed), cx));
    show(&mut o, &ida.user);
    all_here(&mut o);
    o.run_jobs();
    assert_eq!(server.asks_for(ida.user.id), 3);
}

/// The client asks for your profile as it connects, and says when it's here.
#[gpui::test]
fn your_profile_isnt_asked_for_again_after_the_client_did(cx: &mut TestAppContext) {
    use yapp_client_core::{ClientEvent, ConnectionState};
    let server = Server::default();
    let mut o = window(cx, &server, home());
    let (me, client) = o.shell(|s, _, _| (s.client.user_id(), s.client.clone()));
    let yours = ProfileDto::default_for(UserDto {
        id: me,
        ..person("Me")
    });
    server.has(&yours);
    o.shell(|s, _, cx| s.connection_is(ConnectionState::Online, cx));
    o.run_jobs();
    assert_eq!(server.asks_for(me), 0, "the client does that");

    client.pretend_server_has_profile_extras(true);
    o.rt.block_on(client.set_colour(None)).expect("answered");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::UserChanged { user_id: me }), cx));
    o.run_jobs();
    assert_eq!(server.asks_for(me), 0, "it's here already");
}

/// How long something was awaited is counted for each person.
#[gpui::test]
fn the_next_persons_card_waits_before_it_says_its_loading(cx: &mut TestAppContext) {
    let (server, ida, tom) = (Server::default(), ida(), person("Tom"));
    let long = Duration::from_secs(60);
    server.0.lock().unwrap().takes = [(ida.user.id, long), (tom.id, long)].into();
    let mut o = window(cx, &server, home());
    let loading = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let said = tree.with_role("Status").into_iter();
        said.filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Loading")))
            .count()
    };
    show(&mut o, &ida.user);
    assert_eq!(loading(&mut o), 0);
    o.cx.executor().advance_clock(Duration::from_millis(200));
    o.cx.run_until_parked();
    assert!(loading(&mut o) > 0);
    show(&mut o, &tom);
    assert_eq!(loading(&mut o), 0, "Tom's was only just asked for");
}

/// Offline, what's on a card is from last time, and it says so.
#[gpui::test]
fn a_card_that_couldnt_be_refreshed_says_so(cx: &mut TestAppContext) {
    let (server, ida) = (Server::default(), ida());
    server.has(&ida);
    let mut o = window(cx, &server, home());
    show(&mut o, &ida.user);
    comes(&mut o, "banner-filled");
    close(&mut o);
    server.0.lock().unwrap().broken = true;
    show(&mut o, &ida.user);
    assert!(!drawn(&mut o, "card-from-before"), "not known yet");
    comes(&mut o, "card-from-before");
    assert!(says(&mut o, "Paints boats."));
    close(&mut o);
    server.0.lock().unwrap().broken = false;
    show(&mut o, &ida.user);
    o.run_jobs();
    assert!(!drawn(&mut o, "card-from-before"));
}
