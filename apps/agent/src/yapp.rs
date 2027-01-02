//! The way to YAPP: reads the agent's one channel, and posts there. It decides nothing.
//!
//! It asks every two seconds. The server tells an agent's connection of no messages, and a
//! third of the reads it may do a minute is enough for this.

use std::time::Duration;

use anyhow::{Result, bail};
use panel_helper::shown;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};
use url::Url;
use yapp_bot::types::{
    AGENTS_STOP, AGENTS_WAYS, AgentStopId, BOT_FORWARDED, BotMessageDto, BotSelfDto, BotStopDto,
    ClientMessageId, ErrorCode, MESSAGE_CARDS_2,
};
use yapp_bot::{BotToken, Card, Client, Error, Message, Page};
use yapp_domain::{DocId, MessageId, Seq};

use crate::config::Config;
use crate::job_page::Not;
use crate::pace::Request;
use crate::pages::{self, Ask, Got};
use crate::words::Me;

const EVERY: Duration = Duration::from_secs(2);
/// After a failure, so that a server that comes back isn't met by all at once.
const AFTER_A_FAILURE: Duration = Duration::from_secs(5);
pub const AT_ONCE: u16 = 50;
/// How long the start of a console waits for YAPP.
pub const AT_THE_START: Duration = Duration::from_secs(3);
/// How often it's said that something still runs after a stop. People read that it doesn't answer if
/// they hear nothing for half a minute.
const STILL_STOPPING: Duration = Duration::from_secs(8);
/// How often a post is tried while the server can't be reached.
const TRIES: u32 = 3;

/// What comes from YAPP.
#[derive(Debug)]
pub enum Heard {
    /// The way is open. What's said from now on counts; these were there before, oldest first. It comes
    /// once more after a [`Heard::Stop`] that was there from the start, with what nobody could read
    /// until then.
    Open(Me, Vec<BotMessageDto>),
    /// What was said since, maybe nothing: it also shows that YAPP is there.
    Words(Vec<BotMessageDto>),
    /// All agents are stopped, and this one with them. It comes again until the server knows that
    /// it's over, and for as long as it lasts.
    Stop(BotStopDto),
    /// What became of a [`Post`] with this `id`.
    Posted(u64, Result<MessageId, String>),
    /// The message with this id as it stands now, or nothing if it's gone.
    Looked(MessageId, Result<Option<BotMessageDto>, String>),
    /// What came of a [`pages::Ask`] with this `id`, in words for the AI: a page, or the channel. With
    /// what was sent for it after the first time.
    Page(u64, Result<Got, String>, Vec<Request>),
    /// What became of the [`Write`](crate::job_page::Write) with this `id`: the page, if it made one.
    /// With what was sent for it after the first time.
    Wrote(u64, Result<Option<DocId>, Not>, Vec<Request>),
    /// It's over until the console is started again, and why.
    Closed(String),
}

impl Heard {
    /// Whether a Stop would have come along with it. What became of our own posts says nothing of
    /// that: it comes too while the server can't be reached, as a failure.
    pub fn brings_words(&self) -> bool {
        matches!(self, Heard::Open(..) | Heard::Words(_) | Heard::Stop(_))
    }
}

/// What the console wants of YAPP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// Show it as typing. If that fails, nobody misses it.
    Typing,
    Post(Post),
    /// Read this message once more.
    Look(MessageId, Seq),
    /// Say that it heard this stop, and whether everything ended.
    Stop(AgentStopId, bool),
}

/// What the console wants.
pub struct Wishes {
    pub channel: mpsc::Receiver<Wish>,
    pub pages: mpsc::Receiver<Ask>,
    /// What never leaves this computer.
    pub secrets: Vec<String>,
}

/// Something to say in the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub id: u64,
    pub answers: Option<MessageId>,
    /// The message of ours that gets this text, in place of a new one.
    pub changes: Option<MessageId>,
    pub text: String,
    /// What stands under it, if there's anything.
    pub card: Card,
}

/// The way to YAPP with this agent's `token`. It says that this program goes by what's chosen with an
/// order, as the server keeps such an order from one that doesn't, and that it knows of stops.
pub fn client(server: &Url, token: BotToken) -> yapp_bot::Result<Client> {
    Client::knowing(server.as_str(), token, &[AGENTS_WAYS, AGENTS_STOP])
}

/// For whoever starts the console: why their words won't get through now, if that's so.
pub async fn word_at_the_start(client: &Client, config: &Config) -> Option<String> {
    let why = match timeout(AT_THE_START, look(client, config)).await {
        Ok(Ok(_)) => return None,
        Ok(Err(e)) if !e.downcast_ref().is_some_and(passes) => {
            return Some(format!(
                "Note: this console won't hear you from YAPP. {e:#}"
            ));
        }
        Ok(Err(_)) | Err(_) => "Note: YAPP can't be reached right now",
    };
    Some(format!(
        "{why}, at {}. The console opens all the same, and hears you once it can.",
        shown(&config.server)
    ))
}

/// Ask the server who the agent is, and refuse what doesn't fit what its owner set up.
pub async fn look(client: &Client, config: &Config) -> Result<Me> {
    let me = fits(client.me().await?, config)?;
    client.history(config.channel, Page::Latest, 1).await?;
    Ok(me)
}

/// Whether the server says enough to tell whose word is an order: whose agent it is, by the
/// account that was set up, and that it marks what's passed on. If not, there's no way in.
fn fits(me: BotSelfDto, config: &Config) -> Result<Me> {
    let Some(owner) = me.owner.filter(|owner| owner.id == config.owner) else {
        bail!("The server names another owner for this agent than the one it was set up for.");
    };
    let has = |feature: &str| me.features.iter().any(|f| f == feature);
    // Without it a message that the owner only passed on looks like their own.
    if !has(BOT_FORWARDED) {
        bail!(
            "This YAPP server is too old for an agent: it doesn't say which messages were passed \
             on. It has to be updated first."
        );
    }
    let shows_charts = has(MESSAGE_CARDS_2);
    Ok(Me {
        shows_charts,
        agent: me.user.id,
        username: me.user.username,
        owner: owner.id,
        owner_name: owner.display_name,
        channel: config.channel,
        partner: config.works_with.clone(),
        pages_in: config.pages_in.clone(),
    })
}

/// Go between YAPP and the console, until one of the two ends.
pub async fn run(client: Client, config: Config, heard: mpsc::Sender<Heard>, mut wishes: Wishes) {
    if let Err(why) = go_between(&client, &config, &heard, &mut wishes).await {
        let _ = heard.send(Heard::Closed(format!("{why:#}"))).await;
    }
}

async fn go_between(
    client: &Client,
    config: &Config,
    heard: &mpsc::Sender<Heard>,
    wishes: &mut Wishes,
) -> Result<()> {
    let me = loop {
        match look(client, config).await {
            Err(e) if e.downcast_ref().is_some_and(passes) => sleep(AFTER_A_FAILURE).await,
            looked => break looked?,
        }
    };
    // Side by side: a post that takes long must not hold up a Stop that comes in meanwhile.
    tokio::select! {
        ended = listen(client, config, &me, heard) => ended,
        () = speak(client, config, heard, &mut wishes.channel) => Ok(()),
        // Nor may a page hold up what's said, or the other way round.
        () = pages::serve(client, &me, &wishes.secrets, heard, &mut wishes.pages) => Ok(()),
    }
}

/// Bring in what was there, and what's said after it, until the console is gone.
async fn listen(
    client: &Client,
    config: &Config,
    me: &Me,
    heard: &mpsc::Sender<Heard>,
) -> Result<()> {
    let Some(mut last) = opens(client, config, me, heard).await? else {
        return Ok(());
    };
    let mut ask = interval(EVERY);
    ask.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ask.tick().await;
        // Of an empty channel the first message is the newest.
        let from = last.map_or(Page::Latest, Page::After);
        let page = match client.history(config.channel, from, AT_ONCE).await {
            Err(e) if passes(&e) => {
                ask.reset_after(AFTER_A_FAILURE);
                continue;
            }
            page => page?,
        };
        // Also of an empty channel: what was written before a stop never counts after it.
        let up_to = page.stop.as_ref().map(|stop| stop.up_to);
        last = last.max(up_to).max(newest(&page.messages));
        let came = page.stop.map_or(Heard::Words(page.messages), Heard::Stop);
        if heard.send(came).await.is_err() {
            return Ok(());
        }
    }
}

/// Bring in what was there, and from where on messages count. Nothing if the console is gone.
///
/// A stop that waits comes before that. Whoever's there can answer it, and say what the program before
/// left in the middle.
async fn opens(
    client: &Client,
    config: &Config,
    me: &Me,
    heard: &mpsc::Sender<Heard>,
) -> Result<Option<Option<Seq>>> {
    let mut up_to = None;
    let mut is_open = false;
    loop {
        let page = match client.history(config.channel, Page::Latest, AT_ONCE).await {
            Err(e) if passes(&e) => {
                sleep(AFTER_A_FAILURE).await;
                continue;
            }
            page => page?,
        };
        let is_stopped = page.stop.is_some();
        up_to = up_to.max(page.stop.as_ref().map(|stop| stop.up_to));
        // What was written after the stop counts, and the server leaves out what doesn't.
        let last = up_to.or(newest(&page.messages));
        let open = (!is_stopped || !is_open).then(|| Heard::Open(me.clone(), page.messages));
        is_open = true;
        for came in open.into_iter().chain(page.stop.map(Heard::Stop)) {
            if heard.send(came).await.is_err() {
                return Ok(None);
            }
        }
        if !is_stopped {
            return Ok(Some(last));
        }
        sleep(EVERY).await;
    }
}

/// Do what the console wants, one after the other, until it wants nothing more.
async fn speak(
    client: &Client,
    config: &Config,
    heard: &mpsc::Sender<Heard>,
    wishes: &mut mpsc::Receiver<Wish>,
) {
    let mut said: Option<(AgentStopId, bool, Instant)> = None;
    while let Some(wish) = wishes.recv().await {
        let done = match wish {
            Wish::Typing => {
                let _ = client.typing(config.channel).await;
                continue;
            }
            Wish::Stop(stop, over) => {
                let before = said.filter(|(said, ..)| *said == stop);
                let stands = before
                    .is_some_and(|(_, was, at)| was || !over && at.elapsed() < STILL_STOPPING);
                // If it doesn't get there, the stop comes again, and so does this.
                if !stands && client.says_stop(stop, over).await.is_ok() {
                    said = Some((stop, over, Instant::now()));
                }
                continue;
            }
            Wish::Post(post) => Heard::Posted(post.id, say(client, config, &post).await),
            Wish::Look(id, seq) => Heard::Looked(id, look_again(client, config, id, seq).await),
        };
        if heard.send(done).await.is_err() {
            return;
        }
    }
}

fn newest(page: &[BotMessageDto]) -> Option<Seq> {
    page.iter().filter_map(|message| message.seq).max()
}

/// Say it once, however often it takes.
async fn say(client: &Client, config: &Config, post: &Post) -> Result<MessageId, String> {
    let once = ClientMessageId::new();
    let mut message = Message::text(&*post.text).card(post.card.clone());
    message.reply_to = post.answers;
    let mut tries = 1;
    loop {
        let message = message.clone();
        let posted = match post.changes {
            Some(id) => client.edit(config.channel, id, message).await,
            None => client.post_once(config.channel, once, message).await,
        };
        match posted {
            Ok(posted) => return Ok(posted.id),
            Err(e) => again(e, &mut tries).await?,
        }
    }
}

/// How the message `id` stands there now. A deleted one is still in its place, and says so.
async fn look_again(
    client: &Client,
    config: &Config,
    id: MessageId,
    seq: Seq,
) -> Result<Option<BotMessageDto>, String> {
    let before = Seq::try_from(seq.get() - 1).unwrap_or(Seq::ZERO);
    let mut tries = 1;
    loop {
        match client.history(config.channel, Page::After(before), 1).await {
            Ok(page) => return Ok(page.messages.into_iter().find(|message| message.id == id)),
            Err(e) => again(e, &mut tries).await?,
        }
    }
}

/// Wait before the next of the [`TRIES`], or say why there's none.
async fn again(e: Error, tries: &mut u32) -> Result<(), String> {
    if !passes(&e) || *tries >= TRIES {
        return Err(e.to_string());
    }
    *tries += 1;
    let wait = match &e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => (*wait).min(AFTER_A_FAILURE),
        _ => Duration::from_secs(1),
    };
    sleep(wait).await;
    Ok(())
}

/// Whether the server gave up on a request that took too long (408). That's no answer: it goes on with
/// what was asked, and may be done with it already.
pub(crate) fn took_too_long(e: &Error) -> bool {
    matches!(e, Error::Api { status: 408, .. })
}

/// Whether it's refused because all agents in its community are stopped.
pub(crate) fn is_stopped_here(e: &Error) -> bool {
    matches!(
        e,
        Error::Api {
            code: ErrorCode::AgentsStopped,
            ..
        }
    )
}

/// Whether it may be better in a while.
pub(crate) fn passes(e: &Error) -> bool {
    match e {
        Error::Network(_) => true,
        e if took_too_long(e) => true,
        Error::Api { status, .. } => *status == 429 || *status >= 500,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::List;
    use serde_json::json;
    use yapp_domain::{ChannelId, UserId, WorkspaceId};

    /// An agent that pauses without its server mustn't take its own failures for a sign of it.
    #[test]
    fn only_what_was_read_shows_that_a_stop_could_come() {
        let id = MessageId::new();
        let me = crate::words::tests::me();
        for heard in [Heard::Open(me, Vec::new()), Heard::Words(Vec::new())] {
            assert!(heard.brings_words(), "{heard:?}");
        }
        for heard in [
            Heard::Posted(1, Err("no way there".into())),
            Heard::Posted(1, Ok(id)),
            Heard::Looked(id, Err("no way there".into())),
            Heard::Page(1, Err("no way there".into()), Vec::new()),
            Heard::Closed("gone".into()),
        ] {
            assert!(!heard.brings_words(), "{heard:?}");
        }
    }

    #[test]
    fn whats_said_again_is_what_nobody_refused() {
        let says = |status| Error::Api {
            status,
            code: yapp_bot::types::ErrorCode::Unknown,
            message: String::new(),
            retry_after: None,
        };
        for status in [408, 429, 500, 503] {
            assert!(passes(&says(status)), "{status}");
        }
        for status in [400, 403, 404, 409] {
            assert!(!passes(&says(status)), "{status}");
        }
    }

    #[test]
    fn a_server_that_says_too_little_gets_no_order_through() {
        let config = Config {
            server: "https://yapp.example".parse().unwrap(),
            owner: UserId::new(),
            channel: ChannelId::new(),
            folder: "/shop".into(),
            list: List::default(),
            ai: None,
            works_with: None,
            pages_in: None,
            tabs: true,
        };
        let person = |id: UserId| json!({ "id": id, "username": "mira", "display_name": "Mira" });
        let me = |owner: serde_json::Value, features: &[&str]| {
            let mut me = json!({ "user": person(UserId::new()), "app_id": yapp_bot::types::AppId::new(),
                "workspace_id": WorkspaceId::new(),
                "installation_id": yapp_bot::types::InstallationId::new(), "version": "1.0.0", "scopes": [],
                "features": features });
            if !owner.is_null() {
                me["owner"] = owner;
            }
            fits(serde_json::from_value(me).unwrap(), &config)
        };
        let marks = ["other.v1", BOT_FORWARDED];
        assert_eq!(
            me(person(config.owner), &marks).unwrap().owner,
            config.owner
        );
        // The same name is another account.
        for (owner, features, why) in [
            (person(config.owner), &["other.v1"][..], "too old"),
            (person(config.owner), &[], "too old"),
            (person(UserId::new()), &marks, "another owner"),
            (serde_json::Value::Null, &marks, "another owner"),
        ] {
            let refused = me(owner, features).unwrap_err().to_string();
            assert!(refused.contains(why), "{refused}");
        }
    }
}
