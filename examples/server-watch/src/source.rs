//! Where the news comes from. A source is asked how its thing is and gives an [`Answer`],
//! or nothing at all. There are two, a program and an address; a third (a sensor, a
//! message queue) is another variant of [`Source`] with its own `ask`.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use time::OffsetDateTime;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use yapp_bot::api::TOKEN_FILE_ENV;
use yapp_bot::secret::TOKEN_ENV;

use crate::config::Thing;

/// A source that takes longer hasn't answered.
const PATIENCE: Duration = Duration::from_secs(10);
/// An answer is a few lines. More is cut off.
const MAX_ANSWER: usize = 64 * 1024;

/// How something is, in its own words.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Answer {
    pub state: State,
    /// What's wrong, in a sentence.
    #[serde(default)]
    pub why: Option<String>,
    /// Since when it has been like this, if it knows.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
    /// Numbers worth showing, such as how many people are playing.
    #[serde(default)]
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Up,
    /// It runs, but something's wrong.
    Trouble,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Row {
    pub title: String,
    pub value: String,
}

impl Answer {
    /// Nothing more to say than how it is.
    pub fn plain(state: State) -> Answer {
        Answer {
            state,
            why: None,
            since: None,
            rows: Vec::new(),
        }
    }

    /// What was printed or served by something that did well: our JSON if it is that, else
    /// it's simply up.
    fn read(text: &[u8]) -> Result<Answer> {
        match serde_json::from_slice::<serde_json::Value>(text) {
            // Meant for us, so a mistake in it must not pass for "up".
            Ok(json) if json.get("state").is_some() => {
                serde_json::from_value(json).context("an answer that isn't right")
            }
            _ => Ok(Answer::plain(State::Up)),
        }
    }
}

/// One way to find out.
pub enum Source {
    /// Runs a program beside this bot.
    Program(Vec<String>),
    /// Fetches an address.
    Address(reqwest::Client, reqwest::Url),
}

impl Source {
    pub fn new(thing: &Thing) -> Result<Source> {
        match (&thing.command, &thing.url) {
            (Some(command), None) => {
                ensure!(!command.is_empty(), "{}: an empty command", thing.id);
                Ok(Source::Program(command.clone()))
            }
            (None, Some(url)) => {
                let url = reqwest::Url::parse(url);
                let url = url.with_context(|| format!("{}: a bad url", thing.id))?;
                Ok(Source::Address(http()?, url))
            }
            _ => bail!("{}: either a command or a url", thing.id),
        }
    }

    /// How it is now. An error means there was no answer: that says nothing about the
    /// thing itself, only that it can't be seen from here.
    pub async fn ask(&self) -> Result<Answer> {
        self.ask_within(PATIENCE).await
    }

    async fn ask_within(&self, patience: Duration) -> Result<Answer> {
        let answer = tokio::time::timeout(patience, async {
            match self {
                Source::Program(command) => run(command).await,
                Source::Address(http, url) => fetch(http, url.clone()).await,
            }
        });
        answer.await.context("it took too long")?
    }
}

async fn run(command: &[String]) -> Result<Answer> {
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        // The program has no business with the bot's token.
        .env_remove(TOKEN_ENV)
        .env_remove(TOKEN_FILE_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("can't run {}", command[0]))?;
    let mut said = Vec::new();
    let out = child.stdout.take().context("no output to read")?;
    out.take(MAX_ANSWER as u64).read_to_end(&mut said).await?;
    let end = child.wait().await?;
    ensure!(end.success(), "{} ended with {end}", command[0]);
    Answer::read(&said)
}

async fn fetch(http: &reqwest::Client, url: reqwest::Url) -> Result<Answer> {
    let mut page = http.get(url).send().await?;
    let status = page.status();
    if !status.is_success() {
        return Ok(Answer {
            why: Some(format!(
                "It answers with an error (HTTP {}).",
                status.as_u16()
            )),
            ..Answer::plain(State::Down)
        });
    }
    let mut said = Vec::new();
    while let Some(chunk) = page.chunk().await? {
        said.extend_from_slice(&chunk);
        if said.len() > MAX_ANSWER {
            break;
        }
    }
    Answer::read(&said)
}

/// Checks certificates as the SDK does.
fn http() -> Result<reqwest::Client> {
    let tls = yapp_bot::tls::client_config()?;
    let http = reqwest::Client::builder()
        .tls_backend_preconfigured(rustls::ClientConfig::clone(&tls))
        .user_agent(concat!("yapp-server-watch/", env!("CARGO_PKG_VERSION")));
    Ok(http.build()?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn an_answer_is_our_json_or_simply_up() {
        let full = Answer::read(
            br#"{"state":"trouble","why":"Full.","since":"2026-12-24T14:02:00Z",
                 "rows":[{"title":"Disk","value":"32 of 32 MB"}]}"#,
        )
        .unwrap();
        assert_eq!(full.state, State::Trouble);
        assert_eq!(full.rows[0].value, "32 of 32 MB");
        assert!(full.since.is_some());

        for simply in ["", "active", "<html>hello</html>", r#"{"ok":true}"#] {
            let up = Answer::read(simply.as_bytes()).unwrap();
            assert_eq!(up, Answer::plain(State::Up), "{simply}");
        }
    }

    #[test]
    fn a_mistake_in_our_json_does_not_pass_for_up() {
        assert!(Answer::read(br#"{"state":"dwon"}"#).is_err());
        assert!(Answer::read(br#"{"state":"up","since":"yesterday"}"#).is_err());
    }

    #[cfg(unix)]
    mod programs {
        use super::*;

        async fn ask(script: &str) -> Result<Answer> {
            let command = ["/bin/sh", "-c", script].map(str::to_owned);
            Source::Program(command.to_vec()).ask().await
        }

        #[tokio::test]
        async fn a_program_answers_by_what_it_prints_and_how_it_ends() {
            let down = ask(r#"echo '{"state":"down"}'"#).await.unwrap();
            assert_eq!(down, Answer::plain(State::Down));
            let up = ask("echo active").await.unwrap();
            assert_eq!(up, Answer::plain(State::Up));
            // `docker exec` and `ssh` fail like this too: no news, not bad news.
            assert!(ask("exit 1").await.is_err());
        }

        #[tokio::test]
        async fn a_program_that_hangs_has_not_answered() {
            let hangs = Source::Program(vec!["/bin/sleep".to_owned(), "60".to_owned()]);
            let answer = hangs.ask_within(Duration::from_millis(100)).await;
            assert!(answer.unwrap_err().to_string().contains("too long"));
        }
    }
}
