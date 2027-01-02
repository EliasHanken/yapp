//! What the server answered can't be written down: the disk is full, or somebody holds the store.
#![allow(clippy::unwrap_used)]

use yapp_domain::UserId;
use yapp_protocol::http::{DirectDto, UserDto};

use super::*;
use crate::inbox::testing::FakeServer;

const SPAN: Duration = Duration::from_secs(2);
/// A loop without a pause asks this often long before [`SPAN`] is over.
const TIGHT: usize = 40;

/// A client that only sends its reactions, to a server that answers with one thing.
struct Sends {
    client: ClientHandle,
    server: FakeServer,
    channel: ChannelId,
    disk: rusqlite::Connection,
    _dir: tempfile::TempDir,
    sends: tokio::task::JoinHandle<()>,
}

impl Drop for Sends {
    fn drop(&mut self) {
        self.sends.abort();
    }
}

impl Sends {
    async fn to(status: u16, body: &'static str) -> Sends {
        let server = FakeServer::start(move |_| (status, body.to_owned())).await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let client = ClientHandle::without_tasks(&path, UserId::new(), server.origin.clone());
        let client = client.unwrap();
        let channel = ChannelId::new();
        let json = serde_json::json!({ "id": channel, "members": Vec::<UserDto>::new(),
            "latest_seq": 0 });
        let direct = serde_json::from_value::<DirectDto>(json).unwrap();
        let kept = client
            .shared
            .cache
            .upsert_directory(Vec::new(), vec![direct]);
        kept.await.unwrap();
        let sends = tokio::spawn(send_loop(client.shared.clone()));
        Sends {
            client,
            server,
            channel,
            disk: rusqlite::Connection::open(path).unwrap(),
            _dir: dir,
            sends,
        }
    }

    /// From now on nothing that's answered can be written down, until [`Self::has_room`].
    fn is_full(&self) {
        let refuse = "CREATE TRIGGER no_delete BEFORE DELETE ON waiting_changes
                      BEGIN SELECT raise(ABORT, 'full'); END;
                      CREATE TRIGGER no_update BEFORE UPDATE ON waiting_changes
                      BEGIN SELECT raise(ABORT, 'full'); END;";
        self.disk.execute_batch(refuse).unwrap();
    }

    fn has_room(&self) {
        let again = "DROP TRIGGER no_delete; DROP TRIGGER no_update;";
        self.disk.execute_batch(again).unwrap();
    }

    async fn reacts(&self) {
        let yes = ReactionEmoji::parse("👍").unwrap();
        let on = MessageId::new();
        let kept = self.client.react(self.channel, on, &yes, true);
        kept.await.unwrap();
    }

    fn asked(&self) -> usize {
        self.server.asked().len()
    }

    /// How often it has asked once it asked `many` times, or after [`SPAN`].
    async fn asked_until(&self, many: usize) -> usize {
        let many = async {
            while self.asked() < many {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = tokio::time::timeout(SPAN, many).await;
        self.asked()
    }
}

const TAKEN: &str = r#"{"reactions": [], "rev": 1}"#;
const NO: &str = r#"{"error": {"code": "forbidden", "message": "no"}}"#;

/// Whatever the answer, the change is still due. It isn't asked again at once, over and over.
#[tokio::test]
async fn an_answer_that_cant_be_written_down_isnt_asked_for_without_a_pause() {
    for (status, body) in [(200, TAKEN), (403, NO), (408, NO), (500, NO), (429, NO)] {
        let s = Sends::to(status, body).await;
        s.is_full();
        s.reacts().await;
        let asked = s.asked_until(TIGHT).await;
        assert!((1..TIGHT).contains(&asked), "{status}: asked {asked} times");
    }
}

/// With room again it goes on by itself, and a new change doesn't wait for the pause to be over.
#[tokio::test]
async fn once_there_is_room_all_of_it_arrives() {
    let s = Sends::to(200, TAKEN).await;
    s.is_full();
    s.reacts().await;
    assert!(s.asked_until(1).await >= 1);
    s.has_room();
    s.reacts().await;
    let all = async {
        while s.client.changes_waiting().unwrap() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), all)
        .await
        .expect("it all arrived");
}

/// Each new change may have it tried once more, and no more than that.
#[tokio::test]
async fn new_changes_dont_make_it_hurry() {
    let s = Sends::to(200, TAKEN).await;
    s.is_full();
    for _ in 0..8 {
        s.reacts().await;
    }
    let asked = s.asked_until(TIGHT).await;
    assert!((1..TIGHT).contains(&asked), "asked {asked} times");
}

/// The server said how long to wait: a new change doesn't shorten that, and nobody hangs on it.
#[tokio::test]
async fn what_the_server_told_to_wait_waits_without_the_disk_too() {
    let s = Sends::to(429, NO).await;
    s.is_full();
    let began = std::time::Instant::now();
    s.reacts().await;
    assert!(s.asked_until(1).await >= 1);
    for _ in 0..8 {
        s.reacts().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Once a second, as a server that gives no time means.
    let asked = s.asked();
    let most = began.elapsed().as_secs() as usize + 1;
    assert!(asked <= most, "asked {asked} times, not {most}");
}
