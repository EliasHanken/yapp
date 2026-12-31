//! Radio stations: MP3 over the web, from the addresses in the owner's settings and nowhere
//! else. Nothing is kept, and what waits in memory is never much.

mod public;
mod tags;

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::header::{CONTENT_TYPE, HeaderMap, LOCATION};
use reqwest::redirect::Policy;
use reqwest::{Response, Url};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use yapp_bot_voice::{PipeSource, PipeWriter, pipe};

use crate::settings::Station;
use crate::sound::{Mp3, Reader, pump};
use public::{OnTheInternet, may_go_to};
use tags::Tags;

/// How much sound is kept against a bad connection.
const AHEAD: Duration = Duration::from_secs(3);
/// Without a word from the station for this long, it's tried again.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often in a row, with a longer wait each time.
const TRIES: u32 = 5;
/// Playing for this long counts as working: the tries begin anew.
const WORKED: Duration = Duration::from_secs(60);
/// The most redirects and lists on the way to the sound.
const MOST_HOPS: usize = 4;
/// The longest list of addresses.
const LONGEST_LIST: usize = 64 * 1024;
/// How long and for how many bytes there may be no sound from a station that sends something. The
/// bytes are more than what waits in memory, which isn't the station's fault.
const FIRST_SOUND: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const MOST_WITHOUT_SOUND: usize = 1024 * 1024;
/// The largest piece that's passed on at once, and how many wait: 256 KB.
const PIECE: usize = 16 * 1024;
const PIECES: usize = 16;

/// How it goes with a station.
#[derive(Debug, Clone, Default)]
pub struct News {
    /// What plays there, as the station says.
    pub title: Option<String>,
    /// Why it ended.
    pub ended: Option<String>,
}

/// `text` as a station's address.
pub fn address(text: &str) -> Result<Url> {
    let url = Url::parse(text).context("that isn't a web address")?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.has_host(),
        "a station's address begins with https:// or http://"
    );
    Ok(url)
}

/// Plays `station` until nobody takes its sound any more, or it doesn't answer.
pub fn play(station: Arc<Station>) -> (PipeSource, watch::Receiver<News>) {
    let (to, sound) = pipe(AHEAD);
    let (tell, news) = watch::channel(News::default());
    tokio::spawn(async move {
        // Whatever it's doing: a station that sends no sound writes nothing, and wouldn't notice.
        let unplayed = to.unplayed();
        let kept = tokio::select! {
            () = unplayed => return,
            kept = keep(&station, to, &tell) => kept,
        };
        if let Err(e) = kept {
            tracing::warn!("{}: {e:#}", station.name);
            tell.send_modify(|news| news.ended = Some(format!("{} doesn't answer.", station.name)));
        }
    });
    (sound.live(), news)
}

/// Keeps the station's sound coming. Fine once nobody wants it any more.
async fn keep(station: &Station, mut to: PipeWriter, news: &watch::Sender<News>) -> Result<()> {
    let mut tries = 0;
    loop {
        let mut worked = false;
        let why = match connect(station).await {
            Ok(answer) => {
                let began = Instant::now();
                match listen(answer, to, news).await? {
                    Some(back) => to = back,
                    None => return Ok(()),
                }
                worked = began.elapsed() > WORKED;
                anyhow!("it stopped, or sent no sound")
            }
            Err(e) => e,
        };
        tries = if worked { 1 } else { tries + 1 };
        if tries >= TRIES {
            return Err(why);
        }
        tracing::info!("{}: {why:#}, trying again", station.name);
        sleep(Duration::from_secs(1 << tries)).await;
        if to.write(&[]).await.is_err() {
            return Ok(());
        }
    }
}

/// Passes on what comes until it stops. Gives `to` back, or nothing if nobody wants it.
async fn listen(
    mut answer: Response,
    mut to: PipeWriter,
    news: &watch::Sender<News>,
) -> Result<Option<PipeWriter>> {
    let mut tags = Tags::new(number(answer.headers(), "icy-metaint"));
    let (pass, pieces) = mpsc::channel(PIECES);
    let silent = Arc::new(Silent::default());
    let noticed = Arc::clone(&silent);
    let reading = tokio::task::spawn_blocking(move || {
        let sound = Mp3::new(Pieces::of(pieces));
        let read = sound.and_then(|sound| pump(&mut Noticed { sound, noticed }, &mut to));
        // What's broken is tried again, as is a station that ends.
        let wanted = read.unwrap_or(true);
        wanted.then_some(to)
    });
    let first_by = Instant::now() + FIRST_SOUND;
    loop {
        let mut by = Instant::now() + PATIENCE;
        if !silent.sounded.load(Relaxed) {
            by = by.min(first_by);
        }
        // Looked at first: a station that always has something ready would never be late.
        if by <= Instant::now() {
            break;
        }
        let Ok(Ok(Some(bytes))) = timeout_at(by, answer.chunk()).await else {
            break;
        };
        if silent.bytes.fetch_add(bytes.len(), Relaxed) > MOST_WITHOUT_SOUND {
            break;
        }
        let sound = tags.take(&bytes, |title| {
            news.send_if_modified(|news| {
                let new = news.title.as_deref() != Some(title);
                news.title = Some(title.to_owned());
                new
            });
        });
        let mut wanted = true;
        for piece in sound.chunks(PIECE) {
            wanted = wanted && pass.send(piece.to_vec()).await.is_ok();
        }
        if !wanted {
            break;
        }
    }
    drop(pass);
    reading.await.context("its sound couldn't be read")
}

/// How much came from a station since there was sound in it.
#[derive(Default)]
struct Silent {
    bytes: AtomicUsize,
    /// There was sound at all.
    sounded: AtomicBool,
}

/// A station's sound, which notices that there is some.
struct Noticed {
    sound: Mp3,
    noticed: Arc<Silent>,
}

impl Reader for Noticed {
    fn rate(&self) -> u32 {
        self.sound.rate()
    }

    fn length(&self) -> Option<Duration> {
        self.sound.length()
    }

    fn read(&mut self, to: &mut Vec<f32>) -> Result<bool> {
        let had = to.len();
        let more = self.sound.read(to)?;
        if to.len() > had {
            self.noticed.bytes.store(0, Relaxed);
            self.noticed.sounded.store(true, Relaxed);
        }
        Ok(more)
    }
}

/// The station's sound, after the redirects and lists on the way there.
async fn connect(station: &Station) -> Result<Response> {
    let own = address(&station.address)?;
    let mut at = own.clone();
    for _ in 0..=MOST_HOPS {
        // At home there's only the one door that the owner wrote down, not what it leads to.
        let at_home = station.at_home && door(&at) == door(&own);
        ensure!(
            at_home || !names_home(&at),
            "it leads into a network at home"
        );
        let asked = http(at_home)?
            .get(at.clone())
            .header("Icy-MetaData", "1")
            .send();
        let answer = timeout(PATIENCE, asked)
            .await
            .context("it doesn't answer")?
            .map_err(|e| broken(&e))?;
        let status = answer.status();
        if status.is_redirection() {
            let to = answer.headers().get(LOCATION).context("it leads nowhere")?;
            at = address(at.join(to.to_str()?)?.as_str())?;
            continue;
        }
        ensure!(status.is_success(), "it answers {}", status.as_u16());
        let kind = answer.headers().get(CONTENT_TYPE);
        let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
        match kind
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_lowercase()
            .as_str()
        {
            "audio/mpeg" | "audio/mp3" => return Ok(answer),
            "audio/x-mpegurl" | "audio/mpegurl" | "audio/x-scpls" | "application/pls+xml" => {
                let list = timeout(PATIENCE, list(answer))
                    .await
                    .context("it doesn't answer")??;
                at = address(first_of(&list).context("its list is empty")?)?;
            }
            // Not what it says it is: these words are a stranger's.
            _ => bail!("it sends something else, and only MP3 is played"),
        }
    }
    bail!("it leads on and on")
}

/// What went wrong, without what the library says: the address is in it, with the key that some
/// have in theirs.
fn broken(e: &reqwest::Error) -> anyhow::Error {
    anyhow!(match e {
        e if e.is_timeout() => "it doesn't answer",
        e if e.is_connect() => "it can't be reached",
        _ => "the connection broke off",
    })
}

/// The host and the port of `url`.
fn door(url: &Url) -> (Option<&str>, Option<u16>) {
    (url.host_str(), url.port_or_known_default())
}

/// Goes to checked addresses only, unless it's the one that the owner wrote as being at home. Certificates
/// are checked as the SDK does.
fn http(at_home: bool) -> Result<reqwest::Client> {
    let tls = yapp_bot::tls::client_config()?;
    let http = reqwest::Client::builder()
        .tls_backend_preconfigured(rustls::ClientConfig::clone(&tls))
        // Each is looked at first.
        .redirect(Policy::none())
        // A proxy would look names up by itself.
        .no_proxy()
        .user_agent(concat!("yapp-music/", env!("CARGO_PKG_VERSION")));
    Ok(match at_home {
        true => http,
        false => http.dns_resolver(Arc::new(OnTheInternet)),
    }
    .build()?)
}

/// Whether `url` has the number of an address at home in it. That isn't looked up as a name is.
fn names_home(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let ip = host.trim_matches(['[', ']']).parse();
    ip.is_ok_and(|ip| !may_go_to(ip))
}

fn number(headers: &HeaderMap, name: &str) -> Option<usize> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

async fn list(mut answer: Response) -> Result<String> {
    let mut list = Vec::new();
    while let Some(bytes) = answer.chunk().await.map_err(|e| broken(&e))? {
        list.extend_from_slice(&bytes);
        ensure!(list.len() <= LONGEST_LIST, "its list is too long");
    }
    Ok(String::from_utf8_lossy(&list).into_owned())
}

/// The first address in an M3U or PLS list.
fn first_of(list: &str) -> Option<&str> {
    let lines = list.lines().map(str::trim);
    let mut addresses = lines.map(|line| match line.split_once('=') {
        Some((key, address)) if key.to_lowercase().starts_with("file") => address.trim(),
        _ => line,
    });
    addresses.find(|line| address(line).is_ok())
}

/// The pieces of a station's sound as one long file.
struct Pieces {
    from: mpsc::Receiver<Vec<u8>>,
    now: io::Cursor<Vec<u8>>,
}

impl Pieces {
    fn of(from: mpsc::Receiver<Vec<u8>>) -> Pieces {
        let now = io::Cursor::default();
        Pieces { from, now }
    }
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = self.now.read(buf)?;
            if read > 0 || buf.is_empty() {
                return Ok(read);
            }
            match self.from.blocking_recv() {
                Some(piece) => self.now = io::Cursor::new(piece),
                None => return Ok(0),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;
    use yapp_bot_voice::{FRAME, Fill, Source as _};

    use super::*;

    const SONG: &[u8] =
        include_bytes!("../../../../crates/media-livekit/src/soundboard/samples/plain.mp3");

    /// A web server that gives each path of `answers` its answer.
    async fn serve(answers: Vec<(&'static str, Vec<u8>)>) -> String {
        serve_at(0, answers).await
    }

    async fn serve_at(port: u16, answers: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut tcp, _) = listener.accept().await.unwrap();
                let mut asked = vec![0; 4_096];
                let n = tcp.read(&mut asked).await.unwrap();
                let asked = String::from_utf8_lossy(&asked[..n]).into_owned();
                let path = asked.split(' ').nth(1).unwrap_or_default();
                let answer = answers.iter().find(|(at, _)| *at == path);
                let _ = tcp.write_all(&answer.unwrap().1).await;
            }
        });
        at
    }

    fn answer(head: &str, body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 {head}\r\nconnection: close\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    fn station(address: String, at_home: bool) -> Station {
        let name = "Harbour FM".to_owned();
        Station {
            name,
            address,
            at_home,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_station_is_heard_behind_a_redirect_and_a_list_with_its_words() {
        let words = b"StreamTitle='Ada - Low tide';\0\0\0";
        let sound = [&SONG[..4_000], &[2], words, &SONG[4_000..]].concat();
        let at = serve(vec![
            ("/", answer("302 Found\r\nlocation: /list", b"")),
            (
                "/list",
                answer(
                    "200 OK\r\ncontent-type: audio/x-scpls",
                    b"[playlist]\nFile1=/no\n",
                ),
            ),
            (
                "/song",
                answer(
                    "200 OK\r\ncontent-type: audio/mpeg\r\nicy-metaint: 4000",
                    &sound,
                ),
            ),
        ])
        .await;
        // A list needs whole addresses.
        assert!(connect(&station(at.clone(), true)).await.is_err());
        let (mut sound, mut news) = play(Arc::new(station(format!("{at}/song"), true)));
        assert!(sound.is_live());
        let said = news.wait_for(|news| news.title.is_some());
        let said = timeout(Duration::from_secs(20), said)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(said.title.as_deref(), Some("Ada - Low tide"));
        drop(said);
        // It ends and is tried again, so there's more than one time of it.
        let mut loud = 0;
        while loud < 100 {
            let mut frame = [0; FRAME];
            match sound.fill(&mut frame) {
                Fill::Full if frame.iter().any(|s| s.abs() > 3_000) => loud += 1,
                Fill::Full => {}
                Fill::Late => sleep(Duration::from_millis(5)).await,
                Fill::End => panic!("it ended"),
            }
        }
    }

    #[tokio::test]
    async fn only_a_station_at_home_leads_home() {
        let at = serve(vec![(
            "/",
            answer("200 OK\r\ncontent-type: audio/mpeg", SONG),
        )])
        .await;
        assert!(connect(&station(at.clone(), true)).await.is_ok());
        assert!(connect(&station(at.clone(), false)).await.is_err());
        let named = at.replace("127.0.0.1", "localhost");
        assert!(connect(&station(named, false)).await.is_err());
        for home in ["http://[::1]/", "http://192.168.1.1/", "http://2130706433/"] {
            assert!(names_home(&address(home).unwrap()), "{home}");
        }
    }

    #[tokio::test]
    async fn a_station_at_home_leads_to_no_other_door_at_home() {
        let mp3 = || answer("200 OK\r\ncontent-type: audio/mpeg", SONG);
        let other = serve(vec![("/", mp3())]).await;
        let port = |at: &str| at.rsplit(':').next().unwrap().to_owned();
        let other = port(&other);
        for by_list in [false, true] {
            let to = |address: &str| match by_list {
                true => answer(
                    "200 OK\r\ncontent-type: audio/x-mpegurl",
                    address.as_bytes(),
                ),
                false => answer(&format!("302 Found\r\nlocation: {address}"), b""),
            };
            for host in ["127.0.0.1", "localhost", "[::ffff:127.0.0.1]"] {
                let at = serve(vec![("/", to(&format!("http://{host}:{other}/")))]).await;
                let led = connect(&station(at, true)).await;
                assert!(led.is_err(), "{host}, by a list: {by_list}");
            }
        }
        // By a name, it doesn't lead to 127.0.0.1 at its own port either; within itself it may.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let own = listener.local_addr().unwrap().port();
        drop(listener);
        let door = format!("http://127.0.0.1:{own}/song");
        let at = serve_at(
            own,
            vec![
                ("/", answer(&format!("302 Found\r\nlocation: {door}"), b"")),
                ("/within", answer("302 Found\r\nlocation: /song", b"")),
                ("/song", mp3()),
            ],
        )
        .await;
        let named = at.replace("127.0.0.1", "localhost");
        assert!(connect(&station(named.clone(), true)).await.is_err());
        let within = connect(&station(format!("{named}/within"), true)).await;
        assert!(within.is_ok(), "{within:?}");
    }

    /// A station that sends `piece` again and again, `pause` apart, and says when nobody takes
    /// it any more.
    async fn endless(piece: Vec<u8>, pause: Duration) -> (String, mpsc::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let (tell, hung_up) = mpsc::channel(8);
        tokio::spawn(async move {
            loop {
                let (mut tcp, _) = listener.accept().await.unwrap();
                let _ = tcp.read(&mut [0; 4_096]).await;
                let (mut from, mut to) = tcp.split();
                let sending = async {
                    let head = answer("200 OK\r\ncontent-type: audio/mpeg", b"");
                    let _ = to.write_all(&head).await;
                    while to.write_all(&piece).await.is_ok() {
                        sleep(pause).await;
                    }
                };
                // Nothing more is asked, so a read ends when the bot hangs up. Sending alone
                // wouldn't tell: the system may take megabytes that nobody reads.
                let mut more = [0];
                tokio::select! {
                    () = sending => {}
                    _ = from.read(&mut more) => {}
                }
                let _ = tell.send(()).await;
            }
        });
        (at, hung_up)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_station_without_a_sound_is_given_up_and_tried_again() {
        let fast = (vec![0; 64 * 1024], Duration::from_millis(1));
        let slow = (vec![0; 16], Duration::from_millis(20));
        // One song, and then nothing that's sound.
        let after = (
            [SONG, &vec![0; 4 * 1024 * 1024]].concat(),
            Duration::from_secs(60),
        );
        for (piece, pause) in [fast, slow, after] {
            let (at, mut hung_up) = endless(piece, pause).await;
            let (mut sound, _news) = play(Arc::new(station(at, true)));
            // Somebody hears it all the while.
            let hearing = tokio::spawn(async move {
                loop {
                    let _ = sound.fill(&mut [0; FRAME]);
                    sleep(Duration::from_millis(1)).await;
                }
            });
            let given_up = timeout(Duration::from_secs(8), hung_up.recv()).await;
            assert!(given_up.is_ok(), "it's read for ever");
            hearing.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_station_nobody_wants_is_left_whether_or_not_it_has_sound() {
        for piece in [vec![0; 16], SONG.to_vec()] {
            let (at, mut hung_up) = endless(piece, Duration::from_millis(20)).await;
            let (sound, _news) = play(Arc::new(station(at, true)));
            sleep(Duration::from_millis(200)).await;
            drop(sound);
            let left = timeout(Duration::from_millis(700), hung_up.recv()).await;
            assert!(left.is_ok(), "it's still read");
        }
    }

    #[tokio::test]
    async fn what_is_no_mp3_is_refused() {
        let at = serve(vec![(
            "/",
            answer("200 OK\r\ncontent-type: audio/aac", b"aac"),
        )])
        .await;
        let refused = connect(&station(at, true)).await.unwrap_err().to_string();
        assert!(refused.contains("only MP3"), "{refused}");
    }

    #[test]
    fn the_first_address_of_a_list_counts() {
        let m3u = "#EXTM3U\n#EXTINF:-1,A=b\nhttps://radio.example/a?b=c\nhttps://other.example";
        assert_eq!(first_of(m3u), Some("https://radio.example/a?b=c"));
        let pls = "[playlist]\nTitle1=http\nFile1=http://radio.example/a";
        assert_eq!(first_of(pls), Some("http://radio.example/a"));
        assert_eq!(first_of("a\nfile:///etc/passwd"), None);
    }
}
