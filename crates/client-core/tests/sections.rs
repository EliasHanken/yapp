//! Channels in sections in the app's core (`sections.v1`,
//! docs/plans/2026-12-22-channel-sections.md): against the real server, and in the cache
//! what's only this device's, folding and Quiet.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::cache::Cache;
use yapp_client_core::{ChannelListPrefs, ClientError, ClientHandle, ConnectionState};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, Level, Power, Role, SectionId, Switch, UserId,
    WorkspaceId,
};
use yapp_protocol::http::{ChannelDto, WorkspaceDto};
use yapp_protocol::roles::StandingDto;
use yapp_protocol::sections::{ArrangeRequest, ArrangedChannel, ArrangedSection, SectionDto};

async fn online(c: &ClientHandle) {
    let up = eventually(support::PATIENCE, || async {
        c.connection() == ConnectionState::Online
    });
    assert!(up.await);
}

/// Each section's name with its channels' names.
fn sections(c: &ClientHandle, ws: WorkspaceId) -> Vec<(String, Vec<String>)> {
    let all = c.workspaces().unwrap();
    let channels = &all.iter().find(|w| w.id == ws).unwrap().channels;
    let name = |id: &ChannelId| {
        let channel = channels.iter().find(|ch| ch.id == *id);
        channel.unwrap().name.clone()
    };
    let held = c.sections(ws).unwrap();
    let named = |s: yapp_client_core::cache::SectionView| {
        (s.name.clone(), s.channels.iter().map(name).collect())
    };
    held.into_iter().map(named).collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sections_are_arranged_here_and_show_up_elsewhere(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let (ws, general) = (env.s.ws_a, env.s.a_general);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_has_sections());
    let design = alice
        .create_channel(ws, "design", ChannelKind::Public, ChannelMedium::Text)
        .await
        .unwrap();

    let work = alice.create_section(ws, " Work ").await.unwrap();
    alice
        .place_channel(general, Some(work), None)
        .await
        .unwrap();
    alice
        .place_channel(design, Some(work), Some(general))
        .await
        .unwrap();
    let expected = [("Work".to_owned(), vec!["design".into(), "general".into()])];
    assert_eq!(sections(&alice, ws), expected, "at once here");
    let there = eventually(support::PATIENCE, || async {
        sections(&bob, ws) == expected
    });
    assert!(there.await, "live elsewhere");

    let fun = alice.create_section(ws, "Fun").await.unwrap();
    alice.place_section(fun, Some(work)).await.unwrap();
    alice.rename_section(work, "Projects").await.unwrap();
    let names: Vec<_> = sections(&alice, ws).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["Fun", "Projects"]);
    alice.delete_section(work).await.unwrap();
    assert_eq!(sections(&alice, ws), [("Fun".to_owned(), Vec::new())]);
    assert!(alice.workspaces().unwrap()[0].channels.len() >= 3);

    assert!(matches!(
        alice.create_section(ws, "two\nlines").await,
        Err(ClientError::InvalidName(_))
    ));
    assert!(matches!(
        bob.create_section(ws, "Mine").await,
        Err(ClientError::Forbidden)
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn channels_are_arranged_in_one_step_unless_someone_was_quicker(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let (ws, general, private) = (env.s.ws_a, env.s.a_general, env.s.a_private);
    online(&alice).await;
    online(&bob).await;
    assert!(alice.server_arranges_at_once());
    let work = alice.create_section(ws, "Work").await.unwrap();
    // A temporary room is listed, and has no place to choose.
    let room = alice.start_room(ws, false).await.unwrap();
    assert!(alice.room(room).is_some());
    let from = alice.listed_order(ws).unwrap();
    assert_eq!(from.channels, [general, private]);

    let wanted = ArrangeRequest {
        from,
        channels: vec![ArrangedChannel::Id(private)],
        sections: vec![ArrangedSection {
            id: work,
            channels: vec![ArrangedChannel::Id(general)],
        }],
    };
    let refused = bob.arrange(ws, &wanted).await;
    assert!(matches!(refused, Err(ClientError::Forbidden)));
    alice.arrange(ws, &wanted).await.unwrap();
    let expected = [("Work".to_owned(), vec!["general".to_owned()])];
    assert_eq!(sections(&alice, ws), expected, "at once here");
    let there = eventually(support::PATIENCE, || async {
        sections(&bob, ws) == expected
    });
    assert!(there.await, "live elsewhere");

    // What was begun before that isn't saved over it, and the list here says why.
    let refused = alice.arrange(ws, &wanted).await.unwrap_err();
    assert!(
        matches!(&refused, ClientError::Refused(why) if why.contains("changed since you began")),
        "{refused:?}"
    );
    assert_ne!(alice.listed_order(ws).unwrap(), wanted.from);
    assert_eq!(sections(&alice, ws), expected);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_that_was_made_is_no_failure_if_the_list_cant_be_read_after_it(pool: PgPool) {
    let env = Env::new(pool.clone()).await;
    let alice = env.client("alice").await;
    let (ws, general) = (env.s.ws_a, env.s.a_general);
    online(&alice).await;
    // The list needs this table; no change to a section does.
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&pool)
            .await
            .unwrap()
    };
    rename("read_states", "read_states_away").await;
    let work = alice.create_section(ws, "Work").await.unwrap();
    let fun = alice.create_section(ws, "Fun").await.unwrap();
    let old = alice.create_section(ws, "Old").await.unwrap();
    alice
        .place_channel(general, Some(work), None)
        .await
        .unwrap();
    alice.place_section(fun, Some(work)).await.unwrap();
    alice.rename_section(work, "Projects").await.unwrap();
    alice.delete_section(old).await.unwrap();
    assert!(sections(&alice, ws).is_empty(), "not read again yet");

    rename("read_states_away", "read_states").await;
    alice.rename_section(fun, "Games").await.unwrap();
    let expected = [
        ("Games".to_owned(), Vec::new()),
        ("Projects".to_owned(), vec!["general".to_owned()]),
    ];
    assert_eq!(sections(&alice, ws), expected, "each change once");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn quiet_is_off_until_you_turn_it_on_and_stays_here(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert_eq!(alice.channel_list_prefs(), ChannelListPrefs::default());
    assert!(!alice.channel_list_prefs().quiet);
    let on = ChannelListPrefs {
        quiet: true,
        quiet_open: false,
    };
    alice.set_channel_list_prefs(on).unwrap();
    let kept = eventually(support::PATIENCE, || async {
        alice.channel_list_prefs() == on
    });
    assert!(kept.await);
    // Everything here is new to this device, so nothing is quiet yet.
    assert!(alice.quiet_channels(env.s.ws_a).unwrap().is_empty());
}

// ---- the cache alone ------------------------------------------------------------------

struct Held {
    dir: tempfile::TempDir,
    ws: WorkspaceDto,
}

impl Held {
    /// A workspace with `general`, `design` and a voice channel, in that order.
    fn new() -> Held {
        let id = WorkspaceId::new();
        let channel = |name: &str, medium| {
            let channel = serde_json::json!({
                "id": ChannelId::new(), "workspace_id": id, "name": name, "kind": "public",
                "medium": medium, "latest_seq": 0, "last_read_seq": 0,
            });
            serde_json::from_value::<ChannelDto>(channel).unwrap()
        };
        let ws = serde_json::json!({
            "id": id, "name": "W", "role": Role::Member, "channels": [
                channel("general", "text"), channel("design", "text"), channel("lounge", "voice"),
            ],
        });
        Held {
            dir: tempfile::tempdir().unwrap(),
            ws: serde_json::from_value(ws).unwrap(),
        }
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("c.sqlite3")
    }

    fn ids(&self) -> Vec<ChannelId> {
        self.ws.channels.iter().map(|c| c.id).collect()
    }

    /// Put channels number `channels` in a new section, last.
    fn section(&mut self, name: &str, channels: &[usize]) -> SectionId {
        let id = SectionId::new();
        let ids = self.ids();
        self.ws.sections.push(SectionDto {
            id,
            name: name.into(),
            channels: channels.iter().map(|n| ids[*n]).collect(),
        });
        id
    }

    async fn store(&self, cache: &Cache) {
        let list = vec![self.ws.clone()];
        cache.upsert_directory(list, vec![]).await.unwrap();
    }
}

fn change(path: &Path, sql: &str) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(sql).unwrap();
}

#[tokio::test]
async fn sections_are_held_as_last_listed_and_stay_folded() {
    let mut held = Held::new();
    let cache = Cache::open(&held.path()).unwrap();
    let work = held.section("Work", &[1]);
    let voice = held.section("Voice", &[2]);
    // One this build left out is no reason to refuse the rest.
    held.ws.sections[1].channels.push(ChannelId::new());
    held.store(&cache).await;
    let id = held.ws.id;
    let got = cache.sections(id).unwrap();
    let ids = held.ids();
    assert_eq!(
        got.iter()
            .map(|s| (s.id, s.folded, s.channels.clone()))
            .collect::<Vec<_>>(),
        [(work, false, vec![ids[1]]), (voice, false, vec![ids[2]])]
    );

    change(&held.path(), "UPDATE channel_sections SET folded = 1");
    held.ws.sections.swap(0, 1);
    held.ws.sections[1].name = "Projects".into();
    held.ws.sections[1].channels = vec![ids[0], ids[1]];
    held.store(&cache).await;
    let got = cache.sections(id).unwrap();
    assert_eq!((got[0].id, got[0].folded), (voice, true));
    assert_eq!((got[1].name.as_str(), got[1].folded), ("Projects", true));
    assert_eq!(got[1].channels, [ids[0], ids[1]]);

    // A server from before sections, or one with none left: a flat list.
    held.ws.sections.clear();
    held.store(&cache).await;
    assert!(cache.sections(id).unwrap().is_empty());
    cache.upsert_directory(vec![], vec![]).await.unwrap();
}

/// From before roles (35), and from before sections (37), which keeps where you stand.
#[tokio::test]
async fn an_older_cache_gains_sections_and_knows_when_you_were_last_there() {
    let before_sections = "DROP TABLE section_channels; DROP TABLE channel_sections;
         DROP TABLE channel_opened;
         DROP TABLE doc_unsent; DROP TABLE doc_copies;
         ALTER TABLE messages DROP COLUMN play; ALTER TABLE messages DROP COLUMN play_rev;
         ALTER TABLE messages DROP COLUMN agent_choice; PRAGMA user_version = 37;";
    let before_roles = "ALTER TABLE messages DROP COLUMN event;
         ALTER TABLE messages DROP COLUMN event_rev;
         ALTER TABLE workspaces DROP COLUMN standing; PRAGMA user_version = 35;";
    for (version, older) in [
        (37, before_sections.to_owned()),
        (35, format!("{before_sections} {before_roles}")),
    ] {
        let mut held = Held::new();
        held.ws.standing = Some(StandingDto {
            level: Level::Staff,
            switches: vec![Switch::ManageChannels],
            roles: Vec::new(),
        });
        let path = held.path();
        {
            let cache = Cache::open(&path).unwrap();
            held.store(&cache).await;
            cache.close().await;
        }
        change(&path, &older);
        let work = held.section("Work", &[0]);
        let cache = Cache::open(&path).unwrap_or_else(|e| panic!("from {version}: {e}"));
        let arranges = |cache: &Cache| {
            let me = cache.workspaces(UserId::new(), "me", |_| false).unwrap()[0].standing;
            me.may(Power::ManageChannels)
        };
        assert_eq!(arranges(&cache), version == 37, "from {version}");
        let opened: i64 = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("SELECT count(*) FROM channel_opened", [], |r| r.get(0))
            .unwrap();
        assert_eq!(opened, 3, "counted from now");
        held.store(&cache).await;
        assert_eq!(cache.sections(held.ws.id).unwrap()[0].id, work);
        assert!(arranges(&cache));
    }
}
