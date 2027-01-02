//! Just enough of HTTP for the maker's own browser: one request on each connection. It listens
//! on this computer alone, and every other page in that browser can send requests there too. So
//! a request that names another host than this, or comes from another page, gets nothing.

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use yapp_web_game::link::talk::LONGEST_SAID;

/// The longest head and body of a request.
const LONGEST_HEAD: usize = 16 * 1024;
const LONGEST_BODY: usize = 4 * 1024;
/// How long the rest of a request may take.
const IN_TIME: Duration = Duration::from_secs(10);
/// How long an answer may take to be read: a game has 64 MB at most.
const TO_BE_READ: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub posts: bool,
    /// Without what's after a `?`.
    pub path: String,
    headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    /// What comes on `stream`. `None`: that's no request for us.
    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Option<Request> {
        timeout(IN_TIME, Request::read_all(stream)).await.ok()?
    }

    async fn read_all(stream: &mut (impl AsyncRead + Unpin)) -> Option<Request> {
        let (mut came, mut part) = (Vec::new(), [0; 2048]);
        let head = loop {
            if let Some(at) = came.windows(4).position(|four| four == b"\r\n\r\n") {
                break at;
            }
            let read = stream.read(&mut part).await.ok().filter(|read| *read > 0)?;
            came.extend_from_slice(&part[..read]);
            if came.len() > LONGEST_HEAD {
                return None;
            }
        };
        let mut body = came.split_off(head + 4);
        let mut request = Request::parse(std::str::from_utf8(&came).ok()?)?;
        let length = request.header("content-length").unwrap_or("0");
        let length = length.parse().ok().filter(|l| *l <= LONGEST_BODY)?;
        while body.len() < length {
            let read = stream.read(&mut part).await.ok().filter(|read| *read > 0)?;
            body.extend_from_slice(&part[..read]);
        }
        body.truncate(length);
        request.body = body;
        Some(request)
    }

    fn parse(head: &str) -> Option<Request> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, asked) = (first.next()?, first.next()?);
        let posts = match method {
            "GET" => false,
            "POST" => true,
            _ => return None,
        };
        let path = asked.split(['?', '#']).next()?;
        let headers = lines.filter_map(|line| line.split_once(':'));
        let headers = headers.map(|(name, is)| (name.to_ascii_lowercase(), is.trim().to_owned()));
        Some(Request {
            posts,
            path: path.to_owned(),
            headers: headers.collect(),
            body: Vec::new(),
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// The address it names, if that's us at `port`. A name that somebody points at this
    /// computer isn't ours.
    pub fn names_us(&self, port: u16) -> Option<&str> {
        let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        self.header("host").filter(|h| hosts.iter().any(|o| o == h))
    }

    /// Whether it's for us at `port`, and from a page of ours or from no page. One from elsewhere
    /// that knows the port isn't, and neither is one at another port of this computer.
    pub fn is_ours(&self, port: u16) -> bool {
        let Some(host) = self.names_us(port) else {
            return false;
        };
        // A picture or a link from elsewhere comes without an `Origin`. Browsers say this of them.
        if let Some("cross-site" | "same-site") = self.header("sec-fetch-site") {
            return false;
        }
        let ours = format!("http://{host}");
        match self.header("origin") {
            Some(origin) => origin == ours,
            // A page has to say where it's from to change something or to open a line.
            None => !self.posts && self.key().is_none(),
        }
    }

    /// What a browser sends along to open a WebSocket.
    fn key(&self) -> Option<&str> {
        self.header("sec-websocket-key")
    }

    /// The page's line, if it's that what was asked for.
    pub async fn line(&self, mut stream: TcpStream) -> Option<WebSocketStream<TcpStream>> {
        let accept = derive_accept_key(self.key()?.as_bytes());
        let answer = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(answer.as_bytes()).await.ok()?;
        // Each letter of a word can take four bytes more than it may, and is refused later.
        let config = WebSocketConfig::default()
            .max_message_size(Some(4 * LONGEST_SAID))
            .max_frame_size(Some(4 * LONGEST_SAID));
        Some(WebSocketStream::from_raw_socket(stream, Role::Server, Some(config)).await)
    }
}

/// An answer.
#[derive(Debug)]
pub struct Answer {
    pub status: &'static str,
    pub kind: &'static str,
    pub policy: String,
    /// What the page may connect to, in the newer header that only Chromium knows.
    pub connections: Option<String>,
    pub packed: bool,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn new(status: &'static str, kind: &'static str, body: impl Into<Vec<u8>>) -> Answer {
        Answer {
            status,
            kind,
            policy: "default-src 'none'".to_owned(),
            connections: None,
            packed: false,
            body: body.into(),
        }
    }

    pub async fn write(self, stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        timeout(TO_BE_READ, self.write_all(stream)).await?
    }

    async fn write_all(self, stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        let packed = match self.packed {
            true => "Content-Encoding: gzip\r\n",
            false => "",
        };
        let connections = self.connections.iter();
        let connections = connections.map(|to| format!("Connection-Allowlist: {to}\r\n"));
        // Nothing of it is for another page, and nothing is kept: the maker changes the files.
        let head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{packed}{}\
             Content-Security-Policy: {}; frame-ancestors 'none'\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\nX-Content-Type-Options: nosniff\r\n\
             Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            self.status,
            self.kind,
            self.body.len(),
            connections.collect::<String>(),
            self.policy
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&self.body).await?;
        stream.shutdown().await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn asks(line: &str, headers: &str) -> Request {
        Request::parse(&format!("{line} HTTP/1.1\r\n{headers}")).unwrap()
    }

    #[test]
    fn only_our_own_pages_are_answered() {
        let ours = |line: &str, headers: &str| asks(line, headers).is_ours(7000);
        assert!(ours("GET /", "Host: 127.0.0.1:7000"));
        assert!(ours("GET /a.js", "host:localhost:7000"));
        let post = "Host: 127.0.0.1:7000\r\nOrigin: http://127.0.0.1:7000";
        assert!(ours("POST /", post));
        let from = |site| format!("Host: 127.0.0.1:7000\r\nSec-Fetch-Site: {site}");
        assert!(ours("GET /", &from("same-origin")) && ours("GET /", &from("none")));
        for site in ["cross-site", "same-site"] {
            assert!(
                !ours("GET /a.png", &from(site)),
                "a picture in a page that's {site}"
            );
        }
        for (line, headers) in [
            ("GET /", ""),
            // A name of somebody's that leads to this computer.
            ("GET /", "Host: games.example:7000"),
            ("GET /", "Host: 127.0.0.1:7001"),
            (
                "GET /",
                "Host: 127.0.0.1:7000\r\nOrigin: https://games.example",
            ),
            (
                "POST /",
                "Host: 127.0.0.1:7000\r\nOrigin: https://games.example",
            ),
            ("POST /", "Host: 127.0.0.1:7000\r\nOrigin: null"),
            ("POST /", "Host: 127.0.0.1:7000"),
            (
                "GET /line",
                "Host: 127.0.0.1:7000\r\nSec-WebSocket-Key: abc",
            ),
        ] {
            assert!(!ours(line, headers), "{line} {headers}");
        }
    }

    /// Both without a real connection: some systems take a whole answer at once, read or not, and
    /// a clock that runs ahead doesn't wait for one to close.
    #[tokio::test(start_paused = true)]
    async fn nobody_holds_a_connection_by_asking_slowly() {
        let (mut ours, mut theirs) = tokio::io::duplex(1024);
        theirs.write_all(b"GET /").await.unwrap();
        let an_hour = Duration::from_secs(3600);
        let asked = timeout(an_hour, Request::read(&mut ours)).await;
        assert_eq!(asked.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_holds_a_connection_by_reading_slowly() {
        let (mut ours, _theirs) = tokio::io::duplex(1024);
        let answer = Answer::new("200 OK", "text/plain", [b' '; 4096]);
        let an_hour = Duration::from_secs(3600);
        let ended = timeout(an_hour, answer.write(&mut ours)).await.unwrap();
        assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn a_path_is_read_without_what_follows_it() {
        assert_eq!(asks("GET /a/b.js?x=1#y", "").path, "/a/b.js");
        assert_eq!(Request::parse("DELETE / HTTP/1.1"), None);
        assert_eq!(Request::parse("nonsense"), None);
    }
}
