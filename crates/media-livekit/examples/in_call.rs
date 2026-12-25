//! Made-up people in a call, for practising a server update (scripts/lab/update.sh): each says
//! a tone, and the log says when their app lost the server, the call or somebody's voice. No
//! microphone and no speakers.
//!
//! It's built again inside the older release's tree, to be that release's app: so it uses
//! only what both have.
//!
//! ```sh
//! in_call <server> <folder> <room> <name>:<hz>[:muted|:out] ...
//! ```
//!
//! Each says a tone of `<hz>`, by which they're known. `:muted` joins muted, and `:out` has the
//! app open and is in no call. Everyone's password is `password-<name>-dev`. Each line is
//! `<milliseconds> <name> <what>`.
//!
//! Once `<folder>/again` is there, whoever fell out joins again; once `<folder>/end` is,
//! everyone leaves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use yapp_client_core::call::{CallState, NoiseSuppression};
use yapp_client_core::{ClientConfig, ClientError, ClientHandle, ConnectionState};
use yapp_domain::ChannelId;
use yapp_media_livekit::{Headless, LiveKitEngine, Pace};

/// Louder than this is a voice, not silence or comfort noise.
const LOUD: u16 = 2_000;
/// Silence shorter than this isn't told.
const GAP: Duration = Duration::from_millis(250);
/// How often everything is looked at.
const LOOK: Duration = Duration::from_millis(20);

fn tell(name: &str, what: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    println!("{} {name} {what}", now.as_millis());
}

/// When each tone was last heard, and under whose name. A voice is known by its tone: after
/// people left and came back, what the engine hands on can come under another's name too.
type Heard = Arc<Mutex<HashMap<u32, (Instant, String)>>>;

/// So many frames of 10 ms tell a tone.
const FRAMES: u32 = 10;

/// What one name's sound was like in the frames so far: how many, and how often it went up
/// through zero.
#[derive(Default)]
struct Ear {
    frames: u32,
    ups: u32,
}

impl Ear {
    /// The tone, to the nearest 100 Hz, once there's enough of it.
    fn hears(&mut self, samples: &[i16]) -> Option<u32> {
        if samples.iter().all(|s| s.unsigned_abs() <= LOUD) {
            *self = Ear::default();
            return None;
        }
        let ups = samples.windows(2).filter(|s| s[0] < 0 && s[1] >= 0);
        self.ups += ups.count() as u32;
        self.frames += 1;
        if self.frames < FRAMES {
            return None;
        }
        let Ear { ups, frames } = std::mem::take(self);
        Some((ups * 100 / frames + 50) / 100 * 100)
    }
}

struct Person {
    name: String,
    client: ClientHandle,
    heard: Heard,
    /// What was told last, by its first word.
    told: HashMap<&'static str, String>,
    /// Of each tone, whether it was told as heard.
    voices: HashMap<u32, bool>,
}

impl Person {
    async fn sign_in(server: &str, folder: &Path, name: &str, hz: f64) -> Person {
        let heard = Heard::default();
        let ear = heard.clone();
        let ears = Mutex::new(HashMap::<String, Ear>::new());
        let engine = LiveKitEngine::headless(Headless {
            say: Headless::tone(hz),
            hear: Some(Arc::new(move |who, samples| {
                let mut ears = ears.lock().unwrap();
                if let Some(tone) = ears.entry(who.to_owned()).or_default().hears(samples) {
                    let heard = (Instant::now(), who.to_owned());
                    ear.lock().unwrap().insert(tone, heard);
                }
            })),
            pace: Pace::Queued,
        });
        let config = ClientConfig {
            call_engine: Some(Arc::new(engine)),
            ..ClientConfig::new(server.parse().unwrap(), folder.join(name))
        };
        let password = format!("password-{name}-dev");
        let client = ClientHandle::login(config, name, &password, None)
            .await
            .unwrap();
        // It would take a steady tone for noise.
        client.set_noise_suppression(NoiseSuppression::Off);
        Person {
            name: name.to_owned(),
            client,
            heard,
            told: HashMap::new(),
            voices: HashMap::new(),
        }
    }

    /// Say `what` is `now`, if it was something else.
    fn say(&mut self, what: &'static str, now: String) {
        if self.told.get(what) != Some(&now) {
            tell(&self.name, &format!("{what} {now}"));
            self.told.insert(what, now);
        }
    }

    fn look(&mut self) {
        let yes = |yes: bool| if yes { "yes" } else { "no" }.to_owned();
        self.say(
            "server",
            yes(self.client.connection() == ConnectionState::Online),
        );
        self.say("call", format!("{:?}", self.client.call_state()));
        self.say("seat", yes(self.client.voice_here().is_some()));
        self.say("mic", yes(self.client.mic_open()));
        let heard = self.heard.lock().unwrap().clone();
        for (tone, (at, who)) in heard {
            let hears = at.elapsed() <= GAP;
            if self.voices.insert(tone, hears) == Some(hears) {
                continue;
            }
            let how = if hears { "heard" } else { "silent" };
            let id = who.parse().ok();
            let known = id.and_then(|id| self.client.known_user(id));
            let label = known.map_or(who, |user| user.username);
            tell(&self.name, &format!("{how} {tone} {label}"));
        }
    }
}

async fn join(client: &ClientHandle, channel: ChannelId, how: &str) -> Result<(), ClientError> {
    match how {
        "muted" => client.join_voice_muted(channel).await,
        _ => client.join_voice(channel).await,
    }
}

async fn until(mut done: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not in 30 s");
        tokio::time::sleep(LOOK).await;
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [server, folder, room, names @ ..] = args.as_slice() else {
        panic!("in_call <server> <folder> <room> <name>:<hz>[:muted|:out] ...");
    };
    let folder = Path::new(folder);
    let mut people = Vec::new();
    for person in names {
        let mut parts = person.split(':');
        let name = parts.next().unwrap();
        let hz = parts.next().expect("a tone").parse().unwrap();
        let how = parts.next().unwrap_or("");
        let person = Person::sign_in(server, folder, name, hz).await;
        tell(name, &format!("tone {hz}"));
        let client = &person.client;
        until(|| client.connection() == ConnectionState::Online, "online").await;
        let channels = client.workspaces().unwrap().into_iter();
        let mut channels = channels.flat_map(|w| w.channels);
        let channel = channels.find(|c| c.name == *room).expect("no such room").id;
        if how != "out" {
            join(client, channel, how).await.unwrap();
            let connected = || client.call_state() == CallState::Connected;
            until(connected, "in the call").await;
        }
        people.push((person, channel, how));
    }
    let mut again = false;
    while !folder.join("end").exists() {
        for (person, ..) in &mut people {
            person.look();
        }
        if !again && folder.join("again").exists() {
            again = true;
            for (person, channel, how) in &people {
                if *how == "out" || person.client.voice_here().is_some() {
                    continue;
                }
                let joined = join(&person.client, *channel, how).await;
                tell(&person.name, &format!("joins again: {joined:?}"));
            }
        }
        if !folder.join("again").exists() {
            again = false;
        }
        tokio::time::sleep(LOOK).await;
    }
    for (person, ..) in people {
        let _ = person.client.leave_voice().await;
        person.client.shutdown().await;
    }
}
