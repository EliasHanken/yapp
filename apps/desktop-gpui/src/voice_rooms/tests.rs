//! The page, from Details, against a server on this computer: who gets it, what a switch asks for,
//! how it goes back, and how the bot is let into a private room. By keyboard, and as a screen
//! reader gets it.

use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext};
use time::macros::datetime;
use yapp_domain::{
    AppId, ChannelId, ChannelKind, ChannelMedium, InstallationId, Level, Role, Switch,
};
use yapp_protocol::apps::{
    BotTokenResponse, InstallationDto, ListInstallationsResponse, WorkspaceAppDto,
    WorkspaceAppsResponse,
};
use yapp_protocol::bot_voice::{AppVoiceRoomDto, AppVoiceRoomsResponse};
use yapp_protocol::http::{ListChannelMembersResponse, UserDto, WorkspaceDto};
use yapp_protocol::roles::StandingDto;

use super::*;
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::Asked;
use crate::shell_fixture::{Opened, open_served, person, workspace};

const OPENS: &str = "Voice rooms for Music";
const LOUNGE: &str = "Lounge. Everyone can come in";
const NEW_TOKEN: &str = "New token for Music…";
const PLANNING: &str = "Planning. Private. Music isn't in this room";

/// What the server has, and was asked to change.
struct Place {
    app: InstallationDto,
    rooms: Vec<AppVoiceRoomDto>,
    changes: Vec<(String, String)>,
    /// It says this to every change.
    refuses: Option<&'static str>,
    /// Whoever holds the token, if they're gone.
    holder_gone: Option<UserDto>,
    /// A new token takes this password.
    password: Option<&'static str>,
    /// What still keeps the bot from playing once it's let in.
    behind: Option<CantPlay>,
    /// It does what the next so many changes of a room ask, and the answer never arrives.
    loses: usize,
}

fn json(value: &impl serde::Serialize) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(value).expect("written"))
}

impl Place {
    fn answer(&mut self, asked: &Asked) -> (u16, Vec<u8>) {
        let bot = self.app.bot.clone();
        if asked.method == "GET" {
            return match asked.path.rsplit('/').next() {
                Some("summary") => json(&WorkspaceAppsResponse {
                    apps: vec![summary(&self.app)],
                    official_bots: Vec::new(),
                }),
                Some("apps") => json(&ListInstallationsResponse {
                    installations: vec![self.app.clone()],
                }),
                Some("voice-rooms") => json(&AppVoiceRoomsResponse {
                    rooms: self.rooms.clone(),
                    token_holder_gone: self.holder_gone.clone(),
                }),
                Some("members") => json(&ListChannelMembersResponse { members: vec![bot] }),
                _ => (404, Vec::new()),
            };
        }
        if asked.path.ends_with("/token") {
            (self.changes).push((asked.method.clone(), asked.path.clone()));
            if self
                .password
                .is_some_and(|right| !asked.body.contains(right))
            {
                let said = r#"{"error":{"code":"wrong_password","message":"-"}}"#;
                return (403, said.into());
            }
            let token = "made-up".to_owned();
            return json(&BotTokenResponse { token });
        }
        let lets_in = asked.path.contains("/members/");
        if !lets_in && !asked.path.contains("/voice-rooms/") {
            return (404, Vec::new());
        }
        (self.changes).push((asked.method.clone(), asked.path.clone()));
        if let Some(why) = self.refuses {
            let said = format!(r#"{{"error":{{"code":"conflict","message":"{why}"}}}}"#);
            return (409, said.into_bytes());
        }
        let named = |room: &&mut AppVoiceRoomDto| asked.path.contains(&room.channel_id.to_string());
        let room = self.rooms.iter_mut().find(named).expect("a room it has");
        match lets_in {
            true => (room.bot_can_enter, room.why_not) = (self.behind.is_none(), self.behind),
            false => room.allowed = asked.method == "PUT",
        }
        if self.loses > 0 {
            self.loses -= 1;
            return (502, b"the proxy gave up".to_vec());
        }
        (204, Vec::new())
    }
}

fn music(scopes: &[&str]) -> InstallationDto {
    InstallationDto {
        id: InstallationId::new(),
        app_id: AppId::new(),
        workspace_id: WorkspaceId::new(),
        bot: UserDto {
            bot: true,
            ..person("Music")
        },
        manifest: serde_json::json!({}),
        version: "1.0.0".into(),
        scopes: scopes.iter().map(|s| s.to_string()).collect(),
        enabled: true,
        killed: false,
        paused: false,
        pending_upgrade: None,
        installed_at: datetime!(2026-12-30 10:00 UTC),
        last_delivery: None,
        needs_newer_server: false,
        official: false,
        needs_token: false,
        sends_to: None,
        games: Vec::new(),
        made_by: None,
    }
}

/// The app as members are told of it.
fn summary(app: &InstallationDto) -> WorkspaceAppDto {
    WorkspaceAppDto {
        app_id: Some(app.app_id),
        bot: app.bot.clone(),
        name: app.bot.display_name.clone(),
        description: None,
        added_by: None,
        added_at: app.installed_at,
        commands: Vec::new(),
        scopes: app.scopes.clone(),
        official: false,
        made_by_you: false,
    }
}

/// #general open with Details beside it, where Music is and you're a `role`. The voice rooms are
/// Lounge, and Planning, which is private and without Music.
fn general<'a>(
    cx: &'a mut TestAppContext,
    role: Role,
    scopes: &[&str],
) -> (Opened<'a>, Arc<Mutex<Place>>, [ChannelId; 2]) {
    general_as(cx, (role, None), scopes)
}

/// [`general`], where you may do what the server says and not what your role alone gives.
fn general_as<'a>(
    cx: &'a mut TestAppContext,
    (role, standing): (Role, Option<StandingDto>),
    scopes: &[&str],
) -> (Opened<'a>, Arc<Mutex<Place>>, [ChannelId; 2]) {
    let mut home: WorkspaceDto = workspace("Home", role, &["general", "Lounge", "Planning"]);
    for room in &mut home.channels[1..] {
        room.medium = ChannelMedium::Voice;
    }
    home.channels[2].kind = ChannelKind::Private;
    home.standing = standing;
    let ids = [home.channels[1].id, home.channels[2].id];
    let room = |channel_id, why_not: Option<CantPlay>| AppVoiceRoomDto {
        channel_id,
        allowed: false,
        bot_can_enter: why_not.is_none(),
        why_not,
    };
    let place = Arc::new(Mutex::new(Place {
        app: music(scopes),
        rooms: vec![room(ids[0], None), room(ids[1], Some(CantPlay::Private))],
        changes: Vec::new(),
        refuses: None,
        holder_gone: None,
        password: None,
        behind: None,
        loses: 0,
    }));
    let at = place.clone();
    let mut o = open_served(cx, vec![home], move |asked: Asked| {
        let said = at.lock().expect("whole").answer(&asked);
        async move { said }
    });
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_bot_voice(true);
        s.left_at.details_open = true;
        cx.notify();
    });
    let bot = place.lock().expect("whole").app.bot.id;
    assert!(o.until(|s| s.workspace_apps.of_bot(bot).is_some()));
    (o, place, ids)
}

/// [`general`] with the rooms open, as someone who manages apps.
fn rooms<'a>(
    cx: &'a mut TestAppContext,
    scopes: &[&str],
) -> (Opened<'a>, Arc<Mutex<Place>>, [ChannelId; 2]) {
    let (mut o, place, ids) = general(cx, Role::Admin, scopes);
    show(&mut o);
    (o, place, ids)
}

/// The same as someone whose own role has only these `switches`.
fn rooms_with<'a>(
    cx: &'a mut TestAppContext,
    switches: &[Switch],
) -> (Opened<'a>, Arc<Mutex<Place>>, [ChannelId; 2]) {
    let standing = StandingDto {
        level: Level::Staff,
        switches: switches.to_vec(),
        roles: Vec::new(),
    };
    let me = (Role::Member, Some(standing));
    let (mut o, place, ids) = general_as(cx, me, &["voice:speak"]);
    show(&mut o);
    (o, place, ids)
}

fn show(o: &mut Opened<'_>) {
    o.bring_to_front();
    o.tab_to(OPENS);
    o.press("enter");
    settled(o);
}

/// The server is asked again.
fn asked_again(o: &mut Opened<'_>) {
    let open = page(o);
    open.update(o.cx, |p, cx| p.try_again(cx));
    settled(o);
}

fn page(o: &mut Opened<'_>) -> Entity<VoiceRooms> {
    let page = o.shell(|s, _, cx| s.run_panel()?.read(cx).voice_rooms(cx));
    page.expect("open")
}

/// What has the keys.
fn on(tree: &A11yTree) -> Option<String> {
    let focused = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    focused.and_then(|n| n.label.clone())
}

/// Everything asked was answered.
fn settled(o: &mut Opened<'_>) {
    let page = page(o);
    let done = |cx: &mut gpui::VisualTestContext| {
        page.read_with(cx, |p, _| {
            !matches!(p.here, Remote::Loading) && p.wanted.is_empty() && !p.letting_in
        })
    };
    assert!(crate::form::testing::run_jobs_until(&o.rt, o.cx, done));
    // And what was asked for once more after that.
    o.run_jobs();
}

fn tree(o: &mut Opened<'_>) -> A11yTree {
    o.cx.run_until_parked();
    a11y_tree::tree(o.cx)
}

/// How the switch called `label` stands.
fn is_on(o: &mut Opened<'_>, label: &str) -> bool {
    let tree = tree(o);
    let switches = tree.with_role("Switch");
    let switch = switches.iter().find(|n| n.label.as_deref() == Some(label));
    let said = switches.iter().map(|n| &n.label).collect::<Vec<_>>();
    let switch = switch.unwrap_or_else(|| panic!("no switch {label}, only {said:?}"));
    switch.toggled.as_deref() == Some("True")
}

fn changes(place: &Arc<Mutex<Place>>) -> Vec<(String, String)> {
    place.lock().expect("whole").changes.clone()
}

#[gpui::test]
fn only_who_manages_apps_gets_the_rooms_and_only_of_an_app_that_plays(cx: &mut TestAppContext) {
    let (mut o, _, _) = general(cx, Role::Admin, &["voice:speak"]);
    assert!(tree(&mut o).has("Button", OPENS));
    // An older server has no such thing.
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_bot_voice(false);
        cx.notify();
    });
    assert!(!tree(&mut o).has("Button", OPENS));
}

#[gpui::test]
fn a_member_isnt_offered_them(cx: &mut TestAppContext) {
    let (mut o, _, _) = general(cx, Role::Member, &["voice:speak"]);
    assert!(!tree(&mut o).has("Button", OPENS));
}

#[gpui::test]
fn an_app_that_doesnt_play_has_none(cx: &mut TestAppContext) {
    let (mut o, _, _) = general(cx, Role::Admin, &["commands"]);
    assert!(!tree(&mut o).has("Button", OPENS));
}

#[gpui::test]
fn all_are_off_at_first_under_what_it_can_do(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    let said = tree(&mut o);
    for line in [
        "It can play sound in the rooms you turn on. Each person chooses to listen.",
        "It can see who's in the room and when they talk.",
        "It can't hear anybody.",
    ] {
        assert!(said.has("Note", line), "{line}");
    }
    assert!(!is_on(&mut o, LOUNGE) && !is_on(&mut o, PLANNING));
    assert!(changes(&place).is_empty());
}

/// Back is the list of apps, with the keys on the button that leads here again.
#[gpui::test]
fn the_way_back_is_to_the_app_on_the_apps_page(cx: &mut TestAppContext) {
    let (mut o, _, _) = rooms(cx, &["voice:speak"]);
    assert!(tree(&mut o).has("Heading", OPENS));
    o.tab_to("Back to Apps");
    o.press("enter");
    let apps = tree(&mut o);
    assert!(apps.with_role("Switch").is_empty());
    assert!(apps.has("ListItem", "Music (bot), version 1.0.0, On"));
    assert_eq!(on(&apps).as_deref(), Some(OPENS));
    o.press("enter");
    settled(&mut o);
    assert!(!is_on(&mut o, LOUNGE));
}

#[gpui::test]
fn a_switch_turns_at_once_and_tells_the_server(cx: &mut TestAppContext) {
    let (mut o, place, [lounge, _]) = rooms(cx, &["voice:speak"]);
    let app = place.lock().expect("whole").app.id;
    let path = format!("/v1/installations/{app}/voice-rooms/{lounge}");
    o.tab_to(LOUNGE);
    o.press("space");
    assert!(is_on(&mut o, LOUNGE), "before the server answered");
    settled(&mut o);
    assert!(is_on(&mut o, LOUNGE));
    o.press("space");
    assert!(!is_on(&mut o, LOUNGE), "the keys stayed on it");
    settled(&mut o);
    let told = [
        ("PUT".to_owned(), path.clone()),
        ("DELETE".to_owned(), path),
    ];
    assert_eq!(changes(&place), told);
}

#[gpui::test]
fn pressed_twice_before_an_answer_it_ends_as_last_pressed(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    o.tab_to(LOUNGE);
    o.press("space");
    o.press("space");
    assert!(!is_on(&mut o, LOUNGE));
    settled(&mut o);
    assert!(!is_on(&mut o, LOUNGE));
    let methods: Vec<String> = changes(&place).into_iter().map(|(m, _)| m).collect();
    assert_eq!(methods, ["PUT", "DELETE"], "one after the other");
}

/// What went wrong with the lounge, as it's said.
fn told_of_lounge(o: &mut Opened<'_>) -> Vec<String> {
    let said = tree(o);
    let alerts = said.with_role("Alert").into_iter();
    let alerts = alerts.filter_map(|n| n.label.clone());
    alerts.filter(|label| label.contains("Lounge")).collect()
}

/// The first change is made and its answer lost: the last press still goes out, or the room you
/// just turned off would be on.
#[gpui::test]
fn the_last_press_goes_out_though_the_first_answer_got_lost(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    place.lock().expect("whole").loses = 1;
    o.tab_to(LOUNGE);
    o.press("space");
    o.press("space");
    settled(&mut o);
    let methods: Vec<String> = changes(&place).into_iter().map(|(m, _)| m).collect();
    assert_eq!(methods, ["PUT", "DELETE"]);
    assert!(!place.lock().expect("whole").rooms[0].allowed);
    assert!(!is_on(&mut o, LOUNGE));
    assert!(told_of_lounge(&mut o).is_empty(), "it's as you asked");
}

/// Then it isn't said that it failed, for nobody knows.
#[gpui::test]
fn a_lost_answer_says_that_the_room_may_be_on(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    place.lock().expect("whole").loses = 1;
    o.tab_to(LOUNGE);
    o.press("space");
    settled(&mut o);
    let says = told_of_lounge(&mut o);
    let may = "Lounge may be on, so Music may play there. ";
    assert!(
        matches!(&says[..], [one] if one.starts_with(may)),
        "{says:?}"
    );
    assert!(is_on(&mut o, LOUNGE), "as the server has it, asked again");
}

#[gpui::test]
fn a_refused_switch_goes_back_and_says_why(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    place.lock().expect("whole").refuses = Some("this app doesn't play sound");
    o.tab_to(LOUNGE);
    o.press("space");
    assert!(is_on(&mut o, LOUNGE));
    settled(&mut o);
    assert!(!is_on(&mut o, LOUNGE));
    let why = "Couldn't turn on Lounge. This app doesn't play sound.";
    assert!(tree(&mut o).has("Alert", why));
    // The next press starts over.
    place.lock().expect("whole").refuses = None;
    o.press("space");
    assert!(!tree(&mut o).has("Alert", why));
}

#[gpui::test]
fn a_private_room_asks_before_the_bot_is_let_in(cx: &mut TestAppContext) {
    let (mut o, place, [_, planning]) = rooms(cx, &["voice:speak", "commands"]);
    o.tab_to(PLANNING);
    o.press("space");
    let asks = tree(&mut o);
    assert!(asks.has("Group", "Let Music into Planning?"));
    assert_eq!(on(&asks).as_deref(), Some("Let it in and turn on"));
    assert!(changes(&place).is_empty() && !is_on(&mut o, PLANNING));

    o.tab_to("Not now");
    o.press("enter");
    let after = tree(&mut o);
    assert!(!after.has("Group", "Let Music into Planning?"));
    assert_eq!(
        on(&after).as_deref(),
        Some(PLANNING),
        "back where it was asked"
    );

    o.press("space");
    o.press("enter");
    settled(&mut o);
    assert!(is_on(&mut o, "Planning. Private. Music is in this room"));
    let (app, bot) = {
        let place = place.lock().expect("whole");
        (place.app.id, place.app.bot.id)
    };
    let told = [
        (
            "PUT".to_owned(),
            format!("/v1/channels/{planning}/members/{bot}"),
        ),
        (
            "PUT".to_owned(),
            format!("/v1/installations/{app}/voice-rooms/{planning}"),
        ),
    ];
    assert_eq!(changes(&place), told);
}

#[gpui::test]
fn not_let_in_it_stays_off_and_the_question_stays(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    place.lock().expect("whole").refuses = Some("a moderator is keeping them out");
    o.tab_to(PLANNING);
    o.press("space");
    o.press("enter");
    settled(&mut o);
    let said = tree(&mut o);
    let why = "Couldn't let Music into Planning. A moderator is keeping them out.";
    assert!(said.has("Alert", why));
    assert!(said.has("Group", "Let Music into Planning?"));
    assert!(!is_on(&mut o, PLANNING));
    assert_eq!(changes(&place).len(), 1, "it isn't turned on either");
}

/// Being let in was only the first of two things in the way: the page says the other.
#[gpui::test]
fn let_in_it_says_what_else_is_in_the_way(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    place.lock().expect("whole").behind = Some(CantPlay::Role);
    o.tab_to(PLANNING);
    o.press("space");
    o.press("enter");
    settled(&mut o);
    let roles = "Planning. Only some roles can join or speak here, and Music has none of them, \
                 so it plays nothing here";
    assert!(is_on(&mut o, roles));
    assert!(!tree(&mut o).has("Button", "Let Music into Planning…"));
}

#[gpui::test]
fn a_room_its_on_in_but_cant_play_in_says_why(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    let reasons = [Some(CantPlay::KeptOut), Some(CantPlay::Private)];
    let set = |reasons: [Option<CantPlay>; 2]| {
        let mut place = place.lock().expect("whole");
        for (room, why_not) in place.rooms.iter_mut().zip(reasons) {
            (room.allowed, room.bot_can_enter, room.why_not) = (true, false, why_not);
        }
    };
    set(reasons);
    let open = page(&mut o);
    open.update(o.cx, |p, cx| p.try_again(cx));
    settled(&mut o);
    let kept_out = "Lounge. Music, or someone who runs it, is kept out of this room or banned, so it plays nothing here";
    assert!(is_on(&mut o, kept_out));
    let outside = "Planning. Private. Music isn't in this room, so it plays nothing here";
    assert!(is_on(&mut o, outside));
    assert!(tree(&mut o).has("Button", "Let Music into Planning…"));

    // Without a reason, or with one from a later server, nothing is guessed.
    set([None, Some(CantPlay::Unknown)]);
    open.update(o.cx, |p, cx| p.try_again(cx));
    settled(&mut o);
    assert!(is_on(&mut o, "Lounge. Music can't play here now"));
    assert!(is_on(&mut o, "Planning. Music can't play here now"));
    assert!(!tree(&mut o).has("Button", "Let Music into Planning…"));
}

#[gpui::test]
fn an_app_thats_off_plays_nowhere_and_says_so(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    let says = "Music is switched off, so it plays nowhere now.";
    assert!(!tree(&mut o).has("Note", says));
    place.lock().expect("whole").app.enabled = false;
    let open = page(&mut o);
    open.update(o.cx, |p, cx| p.try_again(cx));
    settled(&mut o);
    assert!(tree(&mut o).has("Note", says));
}

/// A ban is for those to know who may see bans of both kinds: the server doesn't say which it is.
#[gpui::test]
fn who_may_not_know_of_a_ban_isnt_told_of_one(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms_with(cx, &[Switch::ManageApps, Switch::KeepOut]);
    for room in &mut place.lock().expect("whole").rooms {
        (room.bot_can_enter, room.why_not) = (false, Some(CantPlay::KeptOut));
    }
    // Nor is a reason that isn't said: somebody else can see it.
    place.lock().expect("whole").rooms[1].why_not = None;
    asked_again(&mut o);
    let elsewhere = "Music can't play here now. An owner or admin can see why.";
    assert!(!is_on(&mut o, &format!("Lounge. {elsewhere}")));
    assert!(!is_on(&mut o, &format!("Planning. {elsewhere}")));
    let said = tree(&mut o);
    let tells = |label: &str| label.contains("kept out") || label.contains("banned");
    let told = said.nodes.iter().filter_map(|n| n.label.as_deref());
    assert_eq!(told.filter(|label| tells(label)).count(), 0);
}

#[gpui::test]
fn who_sees_both_kinds_of_bans_is_told(cx: &mut TestAppContext) {
    let bans = [Switch::ManageApps, Switch::KeepOut, Switch::RemovePeople];
    let (mut o, place, _) = rooms_with(cx, &bans);
    {
        let first = &mut place.lock().expect("whole").rooms[0];
        (first.bot_can_enter, first.why_not) = (false, Some(CantPlay::KeptOut));
    }
    asked_again(&mut o);
    let kept_out = "Lounge. Music, or someone who runs it, is kept out of this room or banned";
    assert!(!is_on(&mut o, kept_out));
}

/// They still see the page: the server takes no change from them.
#[gpui::test]
fn timed_out_you_can_look_and_change_nothing(cx: &mut TestAppContext) {
    let (mut o, place, [_, planning]) = rooms(cx, &["voice:speak"]);
    {
        let mut place = place.lock().expect("whole");
        place.rooms[1].allowed = true;
        place.holder_gone = Some(person("Ada"));
    }
    asked_again(&mut o);
    let offers = |said: &A11yTree| {
        ["Let Music into Planning…", NEW_TOKEN].map(|label| said.has("Button", label))
    };
    assert_eq!(offers(&tree(&mut o)), [true, true]);
    o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        s.client.pretend_timed_out(home, planning);
        cx.notify();
    });
    let open = page(&mut o);
    open.update(o.cx, |_, cx| cx.notify());
    let said = tree(&mut o);
    let note = said.nodes.iter().filter_map(|n| n.label.as_deref());
    let note = note.filter(|l| l.starts_with("You're timed out until "));
    assert_eq!(note.count(), 1);
    assert_eq!(offers(&said), [false, false]);
    let row = o.cx.debug_bounds("voice-room-Lounge").expect("drawn");
    o.cx.simulate_click(row.center(), Default::default());
    o.run_jobs();
    assert!(!is_on(&mut o, LOUNGE));
    assert!(changes(&place).is_empty(), "nothing is asked");

    // The keys go through the rooms all the same, and change nothing.
    let planning = "Planning. Private. Music isn't in this room, so it plays nothing here";
    for (room, stands) in [(LOUNGE, false), (planning, true)] {
        o.tab_to(room);
        o.press("space");
        o.press("enter");
        assert_eq!(on(&tree(&mut o)).as_deref(), Some(room));
        assert_eq!(is_on(&mut o, room), stands);
    }
    assert!(changes(&place).is_empty());
}

#[gpui::test]
fn who_cant_take_it_out_again_reads_so_before_letting_it_in(cx: &mut TestAppContext) {
    for (manages, says) in [
        (
            true,
            "until someone takes it out under “People in #Planning”.",
        ),
        (false, "You can't take it out again yourself"),
    ] {
        let mut switches = vec![Switch::ManageApps];
        switches.extend(manages.then_some(Switch::ManageChannels));
        let (mut o, _, _) = rooms_with(cx, &switches);
        o.tab_to(PLANNING);
        o.press("space");
        let said = tree(&mut o);
        let mut notes = said.nodes.iter().filter_map(|n| n.label.as_deref());
        assert!(notes.any(|label| label.contains(says)), "{says}");
    }
}

/// Whoever holds the token and left can still use the bot: it says who, and leads to a new one,
/// which is handed over on the page around.
#[gpui::test]
fn a_token_whose_holder_is_gone_says_who_and_leads_to_a_new_one(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    assert!(!tree(&mut o).has("Group", "Its token"));
    let app = {
        let mut place = place.lock().expect("whole");
        place.holder_gone = Some(person("Ada"));
        place.app.id
    };
    asked_again(&mut o);
    let says = "Ada (@ada) holds Music's token, and isn't in this workspace any more. They can \
                still use Music with it, until it gets a new token.";
    assert!(tree(&mut o).has("Note", says));
    o.tab_to(NEW_TOKEN);
    o.press("enter");
    assert!(changes(&place).is_empty(), "asked about first");
    assert!(tree(&mut o).has("Heading", OPENS), "still here meanwhile");
    o.tab_to("Make new token");
    o.press("enter");
    let made = |o: &mut Opened<'_>| tree(o).has("Button", "Copy token");
    for _ in 0..50 {
        o.run_jobs();
        if made(&mut o) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(made(&mut o));
    let told = ("POST".to_owned(), format!("/v1/installations/{app}/token"));
    assert_eq!(changes(&place), [told]);
    assert!(!tree(&mut o).has("Heading", OPENS), "back on Apps");
}

/// While the sheet asks for the password again, the page under it stays where it was.
#[gpui::test]
fn a_wrong_password_for_a_new_token_leaves_the_rooms_open(cx: &mut TestAppContext) {
    let (mut o, place, _) = rooms(cx, &["voice:speak"]);
    {
        let mut place = place.lock().expect("whole");
        place.holder_gone = Some(person("Ada"));
        place.password = Some("right one");
    }
    asked_again(&mut o);
    o.shell(|s, _, _| s.client.pretend_server_has_keys(true));
    o.tab_to(NEW_TOKEN);
    o.press("enter");
    o.cx.run_until_parked();
    let says = |o: &mut Opened<'_>, what: &str| {
        for _ in 0..50 {
            o.run_jobs();
            let tree = tree(o);
            if (tree.nodes.iter()).any(|n| n.label.as_deref().is_some_and(|l| l.contains(what))) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    };
    o.cx.simulate_input("not it");
    o.press("enter");
    assert!(says(&mut o, "That password is wrong."));
    let rooms_open = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            s.run_panel()
                .is_some_and(|p| p.read(cx).voice_rooms(cx).is_some())
        })
    };
    assert!(rooms_open(&mut o));
    o.cx.simulate_input("right one");
    o.press("enter");
    assert!(says(&mut o, "Copy token"));
    assert!(!rooms_open(&mut o), "back on Apps");
    assert_eq!(changes(&place).len(), 2);
}
