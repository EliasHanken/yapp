//! A stand-in for GitHub's API on 127.0.0.1: it answers what a test tells it to, in the
//! shapes the real one does (looked at on 2026-12-22), and notes what it was asked.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Response, StatusCode};
use serde_json::{Value, json};

/// One answer: its status, extra headers and body.
#[derive(Clone)]
pub struct Reply(pub StatusCode, pub Vec<(&'static str, String)>, pub Vec<u8>);

impl Reply {
    pub fn ok(body: &Value) -> Reply {
        Reply(StatusCode::OK, Vec::new(), body.to_string().into())
    }

    pub fn status(status: StatusCode) -> Reply {
        Reply(
            status,
            Vec::new(),
            json!({"message": "No"}).to_string().into(),
        )
    }

    pub fn moved(to: String) -> Reply {
        let status = StatusCode::MOVED_PERMANENTLY;
        Reply(status, vec![("location", to)], "{}".into())
    }

    pub fn with(mut self, name: &'static str, value: impl ToString) -> Reply {
        self.1.push((name, value.to_string()));
        self
    }
}

#[derive(Default)]
struct Shared {
    replies: HashMap<String, Reply>,
    asked: Vec<(String, HeaderMap)>,
}

#[derive(Clone)]
pub struct FakeGitHub {
    pub url: String,
    shared: Arc<Mutex<Shared>>,
}

impl FakeGitHub {
    pub async fn start() -> FakeGitHub {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = FakeGitHub {
            url: format!("http://{}", listener.local_addr().unwrap()),
            shared: Arc::default(),
        };
        let app = axum::Router::new()
            .fallback(answer)
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap()
    }

    /// Answer `reply` to `path` from now on; a path without one is `404`.
    pub fn reply(&self, path: &str, reply: Reply) {
        self.lock().replies.insert(path.to_owned(), reply);
    }

    /// Have the pull request `acme/app#number`, `state`, titled `title`.
    pub fn pull(&self, number: u32, title: &str, state: &str) {
        self.reply(
            &format!("/repos/acme/app/pulls/{number}"),
            Reply::ok(&pull("acme/app", number, title, state)),
        );
    }

    /// The paths asked for so far, in order.
    pub fn asked(&self) -> Vec<String> {
        self.lock().asked.iter().map(|(p, _)| p.clone()).collect()
    }

    /// Wait until it was asked `times` times in all, however slow the machine is.
    pub async fn until_asked(&self, times: usize) {
        let give_up = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while self.lock().asked.len() < times {
            assert!(
                tokio::time::Instant::now() < give_up,
                "asked {:?}, not {times} times",
                self.asked()
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    /// The headers of every request so far.
    pub fn headers(&self) -> Vec<HeaderMap> {
        self.lock().asked.iter().map(|(_, h)| h.clone()).collect()
    }
}

/// A pull request as GitHub's API has it (the fields read, and one that isn't).
pub fn pull(repo: &str, number: u32, title: &str, state: &str) -> Value {
    json!({
        "number": number, "title": title, "draft": false,
        "state": if state == "open" { "open" } else { "closed" },
        "merged_at": (state == "merged").then_some("2026-12-22T14:00:00Z"),
        "html_url": format!("https://github.com/{repo}/pull/{number}"),
        "assignees": [], "body": "never read",
        "base": {"repo": {"full_name": repo, "private": false}},
    })
}

async fn answer(State(fake): State<FakeGitHub>, req: Request) -> Response<Body> {
    let path = req.uri().to_string();
    let reply = {
        let mut shared = fake.lock();
        shared.asked.push((path.clone(), req.headers().clone()));
        shared.replies.get(&path).cloned()
    };
    let Reply(status, headers, body) = reply.unwrap_or(Reply::status(StatusCode::NOT_FOUND));
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        response = response.header(name, value);
    }
    response.body(Body::from(body)).unwrap()
}
