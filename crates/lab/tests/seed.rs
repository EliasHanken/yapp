//! The lab's community seeded on the real server, then looked at as its people see it.
//! When a route the seed uses changes, this fails before the lab does.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;

use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::Method;
use sqlx::PgPool;
use time::macros::offset;
use time::{Duration, OffsetDateTime};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelMedium, LookPictureId, Role, Status};
use yapp_lab::api::{Api, Session};
use yapp_lab::seed::{Outcome, add_rooms, channel_named, community, password, seed, words};
use yapp_lab::story::{Banner, Now, STORIES, Sign, Story};
use yapp_protocol::channel_events::EventsResponse;
use yapp_protocol::forum::ForumPageResponse;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    HistoryResponse, ListMembersResponse, ListWorkspacesResponse, MessageDto, PostMessageRequest,
    WorkspaceDto,
};
use yapp_protocol::inbox::InboxResponse;
use yapp_protocol::look::{BannerDto, IconDto};
use yapp_protocol::soundboard::SoundListResponse;
use yapp_protocol::version::PRESENCE;
use yapp_protocol::welcome::WelcomeDto;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::testing::server_pool;

struct Lab {
    _server: RunningServer,
    address: String,
    story: Story,
    now: Now,
}

/// A server seeded as scripts/lab.sh does it, but for the limits: the test needn't wait.
async fn lab(pool: &PgPool) -> Lab {
    let story = Story::shipped().unwrap();
    let (server, address) = serve(pool, &story).await;
    let now = Now::at(offset!(+1));
    let done = seed(&address, pool, &story, now).await.unwrap();
    assert!(matches!(done, Outcome::Seeded(150..)), "{done:?}");
    Lab {
        _server: server,
        address,
        story,
        now,
    }
}

/// A server with nobody but the story's owner.
async fn serve(pool: &PgPool, story: &Story) -> (RunningServer, String) {
    let owner = story.owner();
    let hash = yapp_server::auth::hash_password(&password(&owner.name)).unwrap();
    yapp_server::seed::insert_user(pool, &owner.name, &owner.name, &hash)
        .await
        .unwrap();
    let name = yapp_domain::Username::parse(&owner.name).unwrap();
    assert!(
        yapp_server::invites::set_instance_admin(pool, &name, true)
            .await
            .unwrap()
    );
    let config = Config {
        sends_per_user: (10_000, std::time::Duration::from_secs(10)),
        // The owner of all places signs in for each and makes all their channels, and waiting
        // out a limit takes as long as a test may.
        login_attempts: (10_000, std::time::Duration::from_secs(60)),
        changes: (10_000, std::time::Duration::from_secs(60)),
        ..Config::default()
    };
    let state = AppState::with_config(server_pool(pool), config);
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let address = format!("http://{}", server.addr);
    (server, address)
}

impl Lab {
    async fn as_person(&self, name: &str) -> (Session, WorkspaceDto) {
        let api = Api::new(&self.address).unwrap();
        let me = api.login(name, &password(name)).await.unwrap();
        let place = community(&me, &self.story).await.unwrap().unwrap();
        (me, place)
    }

    /// All of `channel`'s messages, oldest first.
    async fn history(&self, me: &Session, channel: &str) -> Vec<MessageDto> {
        let id = channel_named(me, &self.story, channel).await.unwrap();
        let path = ["v1", "channels", &id.to_string(), "messages"];
        let page: HistoryResponse = me.get(&path).await.unwrap();
        page.messages
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_community_looks_lived_in_to_its_people(pool: PgPool) {
    let lab = lab(&pool).await;
    let (mira, place) = lab.as_person("mira").await;

    let path = ["v1", "workspaces", &place.id.to_string(), "members"];
    let members: ListMembersResponse = mira.get(&path).await.unwrap();
    assert_eq!(members.members.len(), 10);
    let role = |name: &str| {
        let member = members.members.iter().find(|m| m.user.username == name);
        member.map(|m| (m.role, m.roles.len())).unwrap()
    };
    assert_eq!(role("mira"), (Role::Owner, 0));
    assert_eq!(role("tamsin"), (Role::Admin, 0));
    assert_eq!(role("ines"), (Role::Moderator, 0));
    assert_eq!(role("bram"), (Role::Member, 1));

    let medium = |m| place.channels.iter().filter(|c| c.medium == m).count();
    assert_eq!(medium(ChannelMedium::Voice), 1);
    assert_eq!(medium(ChannelMedium::Forum), 1);
    // A private channel stays its people's, the owner included.
    assert!(!place.channels.iter().any(|c| c.name == "surprise"));
    let (_, seen) = lab.as_person("kofi").await;
    let hidden = ["staff", "control-room", "surprise"];
    assert!(
        !seen
            .channels
            .iter()
            .any(|c| hidden.contains(&c.name.as_str()))
    );

    let sections: Vec<(&str, usize)> = (place.sections.iter())
        .map(|s| (s.name.as_str(), s.channels.len()))
        .collect();
    let expected = [("Hangout", 3), ("Mossgate", 3), ("Behind the scenes", 2)];
    assert_eq!(sections, expected);

    let mossgate = lab.history(&mira, "mossgate").await;
    let poll = mossgate.iter().find_map(|m| m.poll.as_ref()).unwrap();
    assert_eq!(poll.voters, 10);
    assert!(mossgate.iter().any(|m| m.reply_to.is_some()));
    let thread = mossgate.iter().find_map(|m| m.thread.as_ref()).unwrap();
    assert_eq!(thread.reply_count, 6);
    let coming: EventsResponse = mira.get(&["v1", "events"]).await.unwrap();
    assert_eq!(coming.events.len(), 1);
    assert_eq!(coming.events[0].dates[0].going_count, 4);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_weeks_went_by_and_only_the_last_hour_is_new(pool: PgPool) {
    let lab = lab(&pool).await;
    let (mira, place) = lab.as_person("mira").await;
    let now = lab.now.0;

    for channel in ["general", "mossgate", "kitchen", "staff"] {
        let said = lab.history(&mira, channel).await;
        let times: Vec<OffsetDateTime> = said.iter().map(|m| m.created_at).collect();
        assert!(times.is_sorted(), "#{channel} reads in order");
        assert!(times.iter().all(|at| *at < now), "#{channel}");
    }
    let general = lab.history(&mira, "general").await;
    let first = general.first().unwrap().created_at;
    assert_eq!(
        (now.date() - first.to_offset(now.offset()).date()).whole_days(),
        14
    );

    // The place is older than its first message.
    let made: OffsetDateTime = sqlx::query_scalar("SELECT min(created_at) FROM memberships")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(made < first && made > first - Duration::DAY);

    // The forum goes by its last replies, not by when they were seeded.
    let ideas = channel_named(&mira, &lab.story, "ideas").await.unwrap();
    let path = ["v1", "channels", &ideas.to_string(), "posts"];
    let forum: ForumPageResponse = mira.get(&path).await.unwrap();
    let last = |post: &MessageDto| post.forum_post.as_ref().unwrap().last_activity_at;
    assert!(forum.posts.iter().all(|p| last(p) < now - Duration::DAY));
    assert!(forum.posts.is_sorted_by_key(|p| std::cmp::Reverse(last(p))));

    // What's unread was said in the last hour, and one of those names her.
    let unread = place
        .channels
        .iter()
        .map(|c| c.latest_seq.get() - c.last_read_seq.get());
    assert_eq!(unread.sum::<i64>(), 4);
    let inbox: InboxResponse = mira.get(&["v1", "inbox"]).await.unwrap();
    assert_eq!(inbox.items.len(), 2, "{:?}", inbox.items);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn seeding_again_changes_nothing(pool: PgPool) {
    let lab = lab(&pool).await;
    let count = || async {
        let count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM messages");
        count.fetch_one(&pool).await.unwrap()
    };
    let before = count().await;
    let again = seed(&lab.address, &pool, &lab.story, lab.now)
        .await
        .unwrap();
    assert_eq!(again, Outcome::AlreadyThere);
    assert_eq!(count().await, before);
}

/// `scripts/sandbox.sh panels`, on the workspace it's for.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_sandbox_gets_panels_to_look_at(pool: PgPool) {
    use yapp_lab::panels;
    use yapp_protocol::panels::{PanelAnswer, PanelsResponse};

    yapp_server::seed::seed_demo(&pool).await.unwrap();
    let state = AppState::with_config(server_pool(&pool), Config::default());
    let server = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let address = format!("http://{}", server.addr);
    let seed = async || {
        let made = panels::seed(&address, &pool, "alice", "Dev Collective");
        made.await.unwrap()
    };
    assert!(seed().await);
    assert!(!seed().await, "once");

    let api = Api::new(&address).unwrap();
    let alice = api.login("alice", &password("alice")).await.unwrap();
    let all: yapp_protocol::http::ListWorkspacesResponse =
        alice.get(&["v1", "workspaces"]).await.unwrap();
    let place = all.workspaces.iter().find(|w| w.name == "Dev Collective");
    let channel = |name: &str| {
        let mut channels = place.unwrap().channels.iter();
        channels.find(|c| c.name == name).unwrap().id.to_string()
    };
    let shown = async |channel: &str| {
        let path = ["v1", "channels", channel, "panels"];
        let list: PanelsResponse = alice.get(&path).await.unwrap();
        let mut shown = Vec::new();
        for panel in list.panels {
            let app = panel.installation_id.to_string();
            let path = ["v1", "channels", channel, "panels", &app, &panel.panel_id];
            let what = match alice.get::<PanelAnswer>(&path).await {
                Ok(PanelAnswer::Page { content, .. }) => content.len().to_string(),
                Ok(PanelAnswer::Nothing { .. }) => "nothing".to_owned(),
                Ok(other) => panic!("{other:?}"),
                Err(e) if e.to_string().contains(": 500") => "broken".to_owned(),
                Err(e) if e.to_string().contains(": 404") => "gone".to_owned(),
                Err(e) => panic!("{e}"),
            };
            shown.push((panel.title, what));
        }
        shown
    };
    let is = |all: Vec<(String, String)>, want: &[(&str, &str)]| {
        let all: Vec<_> = all.iter().map(|(a, b)| (&**a, &**b)).collect();
        assert_eq!(all, want);
    };
    let good = channel(panels::GOOD);
    is(
        shown(&good).await,
        &[
            ("Scores", "6"),
            ("Thursday", "5"),
            ("Machines", "5"),
            ("Ladder", "4"),
        ],
    );
    is(
        shown(&channel(panels::MOVING)).await,
        &[("Printers", "4"), ("Greenhouse", "6")],
    );
    is(
        shown(&channel(panels::LINES)).await,
        &[("Changes", "3"), ("Game log", "2")],
    );
    is(shown(&channel(panels::LIVE)).await, &[("Server", "2")]);
    is(
        shown(&channel(panels::STATES)).await,
        &[
            ("Nothing sent", "nothing"),
            ("Empty", "0"),
            ("From a newer YAPP", "4"),
            ("Can't load", "broken"),
            ("Stopped", "gone"),
        ],
    );
    // Its bot connects, and what's pressed changes the page.
    let bot = {
        let address = address.clone();
        tokio::spawn(async move { panels::bot::run(&address, "alice", "Dev Collective").await })
    };
    let path = ["v1", "channels", good.as_str(), "panels"];
    let list: PanelsResponse = alice.get(&path).await.unwrap();
    let thursday = list.panels.iter().find(|p| p.title == "Thursday").unwrap();
    let app = thursday.installation_id.to_string();
    let path = [
        "v1",
        "channels",
        good.as_str(),
        "panels",
        &app,
        &thursday.panel_id,
    ];
    let press = yapp_protocol::interactions::InteractRequest::WidgetButton {
        installation_id: thursday.installation_id,
        widget_id: thursday.panel_id.clone(),
        custom_id: "in".into(),
        row: Some("coming".into()),
    };
    let everyone = async || {
        let page = alice.get::<PanelAnswer>(&path).await.unwrap();
        let PanelAnswer::Page { content, .. } = page else {
            panic!("{page:?}")
        };
        content.iter().find_map(|node| match node {
            yapp_protocol::widgets::WidgetNode::People { ids, .. } => {
                Some(ids.contains(&alice.user))
            }
            _ => None,
        })
    };
    assert_eq!(everyone().await, Some(true));
    // One that's added while it runs is filled, once its bot was let in.
    let quiet = channel(panels::PRIVATE);
    let add = yapp_protocol::panels::AddPanelRequest {
        installation_id: thursday.installation_id,
        panel_id: thursday.panel_id.clone(),
        state: yapp_protocol::panels::PanelState::Trying,
    };
    let path = ["v1", "channels", quiet.as_str(), "panels"];
    let refused = alice.post::<yapp_protocol::panels::PanelDto>(&path, &add);
    assert!(refused.await.is_err(), "it can't see the channel");
    let member = thursday.bot.id.to_string();
    let members = ["v1", "channels", quiet.as_str(), "members", &member];
    alice.set(&members).await.unwrap();
    let _: yapp_protocol::panels::PanelDto = alice.post(&path, &add).await.unwrap();
    let mut there = Vec::new();
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        there = shown(&quiet).await;
        if there[0].1 != "nothing" {
            break;
        }
    }
    is(there, &[("Thursday", "5")]);
    let press_path = ["v1", "channels", good.as_str(), "interactions"];
    let mut left = false;
    for _ in 0..10 {
        // Pressed before the bot is there, nobody hears it.
        let sent = alice.send(reqwest::Method::POST, &press_path, Some(&press));
        sent.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        left = everyone().await == Some(false);
        if left {
            break;
        }
    }
    assert!(left, "the bot did nothing");
    bot.abort();

    let gone = panels::take_out(&address, "alice", "Dev Collective", "Thursday");
    gone.await.unwrap();
    is(
        shown(&good).await,
        &[("Scores", "6"), ("Machines", "5"), ("Ladder", "4")],
    );
}

/// How those are shown whom mira sees, once the made-up people came in.
async fn online(address: &str) -> Vec<Status> {
    let dir = tempfile::tempdir().unwrap();
    let live = yapp_lab::people::live(address, dir.path(), true);
    let look = async {
        let api = Api::new(address).unwrap();
        let mira = api.login("mira", &password("mira")).await.unwrap();
        let (gateway, hello) = mira.hello(&[PRESENCE]).unwrap();
        let (mut socket, _) = tokio_tungstenite::connect_async(gateway).await.unwrap();
        socket.send(Message::Text(hello.into())).await.unwrap();
        let mut shown = HashMap::new();
        while shown.len() < 17 {
            let Message::Text(text) = socket.next().await.unwrap().unwrap() else {
                continue;
            };
            let some = match serde_json::from_str(&text) {
                Ok(ServerFrame::PresenceSnapshot { statuses }) => statuses,
                Ok(ServerFrame::PresenceUpdated(one)) => vec![one],
                _ => continue,
            };
            let others = some.into_iter().filter(|s| s.user_id != mira.user);
            shown.extend(others.map(|s| (s.user_id, s.status)));
        }
        shown.into_values().collect()
    };
    tokio::select! {
        ended = live => panic!("they left: {ended:?}"),
        shown = tokio::time::timeout(std::time::Duration::from_secs(60), look) => shown.unwrap(),
    }
}

/// A place that's added to a showcase somebody uses already (`showcase.sh up` of a newer YAPP).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_place_added_later_touches_nothing_that_is_there(pool: PgPool) {
    let lab = lab(&pool).await;
    let (mira, place) = lab.as_person("mira").await;
    // She goes by another name by now, and hasn't read what Wren answered her.
    let name = serde_json::json!({ "display_name": "Mira the Great" });
    let path = ["v1", "account", "profile"];
    mira.send(reqwest::Method::PATCH, &path, Some(&name))
        .await
        .unwrap();
    let general = channel_named(&mira, &lab.story, "general").await.unwrap();
    let general = general.to_string();
    let messages = ["v1", "channels", &general, "messages"];
    let said: MessageDto = mira.post(&messages, &words("Tea?")).await.unwrap();
    let (wren, _) = lab.as_person("wren").await;
    let answer = PostMessageRequest {
        thread_root: Some(said.id),
        ..words("Always.")
    };
    let _: MessageDto = wren.post(&messages, &answer).await.unwrap();

    let id = place.id.to_string();
    let seen = async || {
        let mut seen = Vec::new();
        for path in [
            &["v1", "account", "threads"][..],
            &["v1", "inbox"],
            &["v1", "workspaces", &id, "members"],
            &["v1", "workspaces", &id, "welcome"],
            &messages,
        ] {
            seen.push(mira.get::<serde_json::Value>(path).await.unwrap());
        }
        let (_, place) = lab.as_person("mira").await;
        seen.push(serde_json::to_value(place).unwrap());
        seen
    };
    let before = seen().await;
    let northside = Story::called("northside").unwrap();
    let done = seed(&lab.address, &pool, &northside, lab.now).await;
    assert!(matches!(done.unwrap(), Outcome::Seeded(_)));
    for (now, before) in seen().await.iter().zip(&before) {
        assert_eq!(now, before);
    }
    let added = community(&mira, &northside).await.unwrap().unwrap();
    // In the drawing's order.
    let drawn = [
        ["general", "hangout"].as_slice(),
        &["server-room", "harbor", "code"],
        &["printers", "night-bus", "shop"],
        &["greenhouse", "football", "roof"],
    ];
    let names: Vec<&str> = added.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, drawn.concat());
}

/// Rooms that Northside got later come to one that somebody uses (`showcase.sh up` again).
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn rooms_added_later_touch_nothing_that_is_there(pool: PgPool) {
    let whole = Story::called("northside").unwrap();
    let first_rooms = ["general", "hangout", "server-room", "harbor"];
    let first_people = ["mira", "ada", "bo", "robin", "tove", "sam", "kim"];
    let story = whole.clone().only_in(&first_rooms, &first_people);
    let (_server, address) = serve(&pool, &story).await;
    let now = Now::at(offset!(+1));
    seed(&address, &pool, &story, now).await.unwrap();
    let mira = Api::new(&address).unwrap();
    let mira = mira.login("mira", &password("mira")).await.unwrap();
    let place = async || community(&mira, &whole).await.unwrap().unwrap();

    // What she did in it: a room by another name, one of her own called like one of the
    // new ones, something she said, and Kim is gone.
    let there = place().await;
    let id = there.id.to_string();
    let of = async |name| channel_named(&mira, &whole, name).await.unwrap();
    let (harbor, general) = (of("harbor").await, of("general").await);
    let name = serde_json::json!({ "name": "the-box" });
    let path = ["v1", "channels", &harbor.to_string(), "name"];
    mira.put(&path, &name).await.unwrap();
    let own = serde_json::json!({ "name": "roof", "kind": "public" });
    let path = ["v1", "workspaces", &id, "channels"];
    mira.send(Method::POST, &path, Some(&own)).await.unwrap();
    let general = ["v1", "channels", &general.to_string(), "messages"];
    let _: MessageDto = mira.post(&general, &words("Tea?")).await.unwrap();
    let members = ["v1", "workspaces", &id, "members"];
    let all: ListMembersResponse = mira.get(&members).await.unwrap();
    let kim = all.members.iter().find(|m| m.user.username == "kim");
    let kim = kim.unwrap().user.id.to_string();
    let path = [&members[..], &[&kim]].concat();
    let nothing = None::<&()>;
    mira.send(Method::DELETE, &path, nothing).await.unwrap();

    let rooms = ["code", "printers", "night-bus", "shop", "football", "roof"];
    let made = ["code", "printers", "night-bus", "shop", "football"];
    let seen = async || {
        let mut seen = Vec::new();
        for path in [
            &general[..],
            &["v1", "inbox"],
            &["v1", "account", "threads"],
            &["v1", "workspaces", &id, "welcome"],
        ] {
            seen.push(mira.get::<serde_json::Value>(path).await.unwrap());
        }
        let mut place = place().await;
        place.channels.retain(|c| !made.contains(&c.name.as_str()));
        let ids: Vec<_> = place.channels.iter().map(|c| c.id).collect();
        for section in &mut place.sections {
            section.channels.retain(|c| ids.contains(c));
        }
        place.sections.retain(|s| !s.channels.is_empty());
        seen.push(serde_json::to_value(place).unwrap());
        seen
    };
    let before = seen().await;
    let rooms = rooms.map(str::to_owned);
    let added = add_rooms(&address, &pool, &whole, now, &rooms).await;
    assert_eq!(added.unwrap(), made);
    for (now, before) in seen().await.iter().zip(&before) {
        assert_eq!(now, before);
    }

    let there = place().await;
    let named = |id| there.channels.iter().find(|c| c.id == id).unwrap();
    let sections: Vec<(&str, Vec<&str>)> = (there.sections.iter())
        .map(|s| {
            (
                s.name.as_str(),
                s.channels.iter().map(|c| named(*c).name.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        sections[1..],
        [
            ("Machines", vec!["server-room", "the-box", "code"]),
            ("Making", vec!["printers", "night-bus", "shop"]),
            ("Outside", vec!["football"]),
        ]
    );
    assert_eq!(
        there.channels.iter().filter(|c| c.name == "roof").count(),
        1
    );
    let all: ListMembersResponse = mira.get(&members).await.unwrap();
    let mut names: Vec<&str> = all
        .members
        .iter()
        .map(|m| m.user.username.as_str())
        .collect();
    names.sort_unstable();
    let now_there = [
        "ada", "bo", "lena", "mira", "robin", "sam", "teodor", "tove",
    ];
    assert_eq!(names, now_there, "Kim isn't asked back");

    let printers = channel_named(&mira, &whole, "printers").await.unwrap();
    let path = ["v1", "channels", &printers.to_string(), "messages"];
    let said: HistoryResponse = mira.get(&path).await.unwrap();
    assert!(said.messages.len() >= 3);
    assert!(
        said.messages
            .iter()
            .all(|m| m.silent && m.author.username != "kim")
    );
    assert!(said.messages[0].created_at < now.0 - Duration::days(5));

    // Again, and there's nothing to do.
    let again = add_rooms(&address, &pool, &whole, now, &rooms).await;
    assert_eq!(again.unwrap(), [""; 0]);
}

/// `mira` is shown this picture of a look.
async fn sent(mira: &Session, picture: &LookPictureId) {
    let path = ["v1", "look-pictures", &picture.to_string()];
    let none = None::<&()>;
    let answer = mira.send(reqwest::Method::GET, &path, none).await.unwrap();
    assert!(answer.bytes().await.unwrap().starts_with(b"RIFF"));
}

/// The showcase's: one person owns them all, and each has a face of its own.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_places_have_one_owner_and_each_its_look(pool: PgPool) {
    let stories = STORIES.map(|(name, _)| Story::called(name).unwrap());
    let (_server, address) = serve(&pool, &stories[0]).await;
    let now = Now::at(offset!(+1));
    for story in &stories {
        let done = seed(&address, &pool, story, now).await.unwrap();
        assert!(matches!(done, Outcome::Seeded(_)), "{done:?}");
    }
    for story in &stories {
        let done = seed(&address, &pool, story, now).await.unwrap();
        assert_eq!(done, Outcome::AlreadyThere);
        let api = Api::new(&address).unwrap();
        let mira = api.login("mira", &password("mira")).await.unwrap();
        let place = community(&mira, story).await.unwrap().unwrap();
        let look = place.look;
        match (&story.community.look.sign, &look.icon) {
            (Sign::Emoji(emoji), IconDto::Emoji { emoji: shown }) => assert_eq!(shown, emoji),
            (Sign::Picture(_), IconDto::Picture { picture }) => sent(&mira, picture).await,
            other => panic!("{other:?}"),
        }
        match (story.community.look.banner, &look.banner) {
            (Banner::Drawn, BannerDto::Drawn) => {}
            (Banner::Picture(_), BannerDto::Picture { picture }) => sent(&mira, picture).await,
            other => panic!("{other:?}"),
        }
        let path = ["v1", "workspaces", &place.id.to_string(), "welcome"];
        let welcome: WelcomeDto = mira.get(&path).await.unwrap();
        let suggested = story.community.welcome.suggested.len();
        assert!(suggested >= 2 && welcome.suggested.len() == suggested);
        assert!(welcome.suggested.iter().all(|s| !s.to_do.is_empty()));
        let path = ["v1", "workspaces", &place.id.to_string(), "sounds"];
        let sounds: SoundListResponse = mira.get(&path).await.unwrap();
        assert_eq!(sounds.sounds.len(), story.sounds.len());
        assert!(!sounds.sounds.is_empty(), "nothing to play in a call");
        assert!(place.soundboard, "and it's on");
    }
    let shown = online(&address).await;
    let busy = |status| shown.iter().filter(|s| **s == status).count();
    // One away and one busy in each, and with mira about half of all of them.
    assert_eq!(busy(Status::Idle), 5);
    assert_eq!(busy(Status::DoNotDisturb), 5);
    assert_eq!(busy(Status::Online), 7);
    let all: ListWorkspacesResponse = {
        let api = Api::new(&address).unwrap();
        let mira = api.login("mira", &password("mira")).await.unwrap();
        mira.get(&["v1", "workspaces"]).await.unwrap()
    };
    let names: Vec<&str> = all.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names.len(), stories.len());
    assert_eq!(names[0], "Northside", "the one to begin with");
}
