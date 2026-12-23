//! Try passkeys with a real browser, before the app has them (slice 0 of
//! docs/plans/2026-12-22-passkeys.md). A server on this computer with a throwaway
//! database and one made-up person, and the app's part played here: start a page, wait
//! for what it hands back on 127.0.0.1, finish it.
//!
//! ```sh
//! DATABASE_URL=postgres://… cargo run -p yapp-server --example passkey_trial
//! ```
//!
//! It opens nothing by itself: paste each address into the browser you want to try. A
//! passkey you make stays on your device after this ends, under `localhost` (or the name
//! in `--origin`) for "alice": remove it there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write as _;
use std::time::Duration;

use axum::extract::{Form, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Html;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use clap::Parser;
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use sqlx::{Connection as _, PgConnection, PgPool};
use tokio::io::{AsyncBufReadExt as _, BufReader, Lines, Stdin};
use tokio::sync::mpsc;
use yapp_protocol::http::LoginResponse;
use yapp_protocol::passkeys::{
    HAND_BACK_PATH, PAGE_SECONDS, PasskeyDto, PasskeyPageResponse, PasskeysResponse,
};
use yapp_protocol::version::{FEATURES_HEADER, PASSKEYS};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::auth::hash_password;
use yapp_server::passkeys::Site;
use yapp_server::testing::seed_basic_with_hash;

type Input = Lines<BufReader<Stdin>>;

const PASSWORD: &str = "passkey-trial";

#[derive(Parser)]
struct Args {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// The port the server listens on, on this computer only.
    #[arg(long, default_value_t = 7399)]
    port: u16,
    /// Where the browser reaches it, if not `http://localhost:<port>`: an https address
    /// something else forwards here, to see the hand-back from https too.
    #[arg(long)]
    origin: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let name = format!("yapp_passkey_trial_{}", std::process::id());
    let mut admin = PgConnection::connect(&args.database_url).await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut admin)
        .await?;
    // Stopped with Ctrl-C too, it leaves no database behind.
    let done = tokio::select! {
        done = run(&args, &name) => done,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {name} WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await?;
    done
}

async fn run(args: &Args, database: &str) -> anyhow::Result<()> {
    let mut url = reqwest::Url::parse(&args.database_url)?;
    url.set_path(database);
    let pool = PgPool::connect(url.as_str()).await?;
    yapp_server::db::MIGRATOR.run(&pool).await?;
    seed_basic_with_hash(&pool, &hash_password(PASSWORD)?).await;

    let local = format!("http://localhost:{}", args.port);
    let origin = args.origin.clone().unwrap_or(local);
    let host = reqwest::Url::parse(&origin)?;
    let domain = host.host_str().unwrap_or_default().to_owned();
    let objects = std::env::temp_dir().join(database);
    let config = Config {
        passkeys: Some(Site::new(&domain, Some(&origin))?),
        public_origin: Some(origin.clone()),
        objects_dir: objects.clone(),
        ..Config::default()
    };
    let at = format!("127.0.0.1:{}", args.port).parse()?;
    let server = spawn(AppState::with_config(pool, config), at).await?;
    let app = App {
        http: http(),
        server: format!("http://127.0.0.1:{}", args.port),
    };
    println!("Passkeys for {domain}, at {origin}. The person is \"alice\".");
    let done = app.menu().await;
    server.shutdown().await?;
    let _ = std::fs::remove_dir_all(objects);
    done
}

/// The app's part.
struct App {
    http: reqwest::Client,
    server: String,
}

impl App {
    async fn menu(&self) -> anyhow::Result<()> {
        let body = json!({ "username": "alice", "password": PASSWORD });
        let r = self.ask(Method::POST, None, "/v1/sessions", body).await?;
        let mut token = r.json::<LoginResponse>().await?.token;
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        loop {
            print!("\nadd, sign in, list, remove <number>, or quit: ");
            std::io::stdout().flush()?;
            let Some(line) = lines.next_line().await? else {
                return Ok(());
            };
            match line.trim() {
                "add" => self.add(&token, &mut lines).await?,
                "sign in" => {
                    if let Some(new) = self.sign_in(&mut lines).await? {
                        token = new;
                    }
                }
                "list" => {
                    for (n, p) in self.list(&token).await?.iter().enumerate() {
                        let used = p.last_used_at.map_or("never".into(), |t| t.to_string());
                        println!(
                            "{}  {}  added {}, last used {used}",
                            n + 1,
                            p.name,
                            p.created_at
                        );
                    }
                }
                "quit" => return Ok(()),
                other => match other.strip_prefix("remove ").and_then(|n| n.parse().ok()) {
                    Some(n) => self.remove(&token, n).await?,
                    None => println!("not one of those"),
                },
            }
        }
    }

    async fn add(&self, token: &str, input: &mut Input) -> anyhow::Result<()> {
        let (at, secret, codes) = listen().await?;
        let body = json!({ "password": PASSWORD, "hand_back": at });
        let path = "/v1/account/passkeys/pages";
        let page = self.ask(Method::POST, Some(token), path, body).await?;
        let Some(code) = hand_back(page.json().await?, codes, input).await else {
            return Ok(());
        };
        let body = json!({ "code": code, "secret": secret });
        let path = "/v1/account/passkeys/finish";
        let r = self.ask(Method::POST, Some(token), path, body).await?;
        match r.status() {
            StatusCode::CREATED => println!("ADDED: \"{}\"", r.json::<PasskeyDto>().await?.name),
            _ => println!("REFUSED: {}", r.text().await?),
        }
        Ok(())
    }

    async fn sign_in(&self, input: &mut Input) -> anyhow::Result<Option<String>> {
        let (at, secret, codes) = listen().await?;
        let page = self
            .ask(Method::POST, None, "/v1/passkeys/pages", at)
            .await?;
        let Some(code) = hand_back(page.json().await?, codes, input).await else {
            return Ok(None);
        };
        let body = json!({ "code": code, "secret": secret });
        let r = self
            .ask(Method::POST, None, "/v1/passkeys/finish", body)
            .await?;
        if r.status() != StatusCode::OK {
            println!("REFUSED: {}", r.text().await?);
            return Ok(None);
        }
        let signed_in: LoginResponse = r.json().await?;
        println!("SIGNED IN as {}", signed_in.user.username);
        Ok(Some(signed_in.token))
    }

    async fn list(&self, token: &str) -> anyhow::Result<Vec<PasskeyDto>> {
        let r = self
            .ask(
                Method::GET,
                Some(token),
                "/v1/account/passkeys",
                Value::Null,
            )
            .await?;
        Ok(r.json::<PasskeysResponse>().await?.passkeys)
    }

    async fn remove(&self, token: &str, number: usize) -> anyhow::Result<()> {
        let list = self.list(token).await?;
        let Some(passkey) = number.checked_sub(1).and_then(|i| list.get(i)) else {
            println!("no such passkey");
            return Ok(());
        };
        let path = format!("/v1/account/passkeys/{}/remove", passkey.id);
        let body = json!({ "password": PASSWORD });
        let r = self.ask(Method::POST, Some(token), &path, body).await?;
        println!(
            "REMOVED here ({}); your device still has its half",
            r.status()
        );
        Ok(())
    }

    async fn ask(
        &self,
        method: Method,
        token: Option<&str>,
        path: &str,
        body: Value,
    ) -> reqwest::Result<reqwest::Response> {
        let url = format!("{}{path}", self.server);
        let mut r = self
            .http
            .request(method, url)
            .header(FEATURES_HEADER, PASSKEYS);
        if let Some(token) = token {
            r = r.bearer_auth(token);
        }
        if !body.is_null() {
            r = r.json(&body);
        }
        r.send().await
    }
}

/// Listen for one page's hand-back: where, for the request; the secret; what comes.
async fn listen() -> anyhow::Result<(Value, String, mpsc::Receiver<String>)> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    let secret = URL_SAFE_NO_PAD.encode(secret);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (tx, rx) = mpsc::channel(1);
    let router = axum::Router::new()
        .route(HAND_BACK_PATH, axum::routing::post(handed))
        .with_state(tx);
    tokio::spawn(async move {
        let life = Duration::from_secs(PAGE_SECONDS);
        let _ = tokio::time::timeout(life, axum::serve(listener, router)).await;
    });
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&secret));
    Ok((json!({ "challenge": challenge, "port": port }), secret, rx))
}

#[derive(Deserialize)]
struct Handed {
    code: String,
    /// Whose page it is, as it says.
    server: String,
}

async fn handed(
    State(tx): State<mpsc::Sender<String>>,
    uri: Uri,
    headers: HeaderMap,
    Form(form): Form<Handed>,
) -> Html<&'static str> {
    let from = headers.get("origin").and_then(|v| v.to_str().ok());
    println!(
        "handed back to {uri}, from {}, by {}",
        from.unwrap_or("nowhere named"),
        form.server
    );
    let _ = tx.try_send(form.code);
    Html("<!DOCTYPE html><title>YAPP</title><p>Done. You can go back to YAPP.")
}

async fn hand_back(
    page: Value,
    mut codes: mpsc::Receiver<String>,
    input: &mut Input,
) -> Option<String> {
    let page: PasskeyPageResponse = match serde_json::from_value(page.clone()) {
        Ok(page) => page,
        Err(_) => {
            println!("REFUSED: {page}");
            return None;
        }
    };
    println!(
        "open in a browser (or press return here to give up): {}",
        page.url
    );
    let wait = Duration::from_secs(page.expires_in_s);
    tokio::select! {
        code = codes.recv() => code,
        _ = input.next_line() => None,
        () = tokio::time::sleep(wait) => {
            println!("nothing came back in time");
            None
        }
    }
}

/// reqwest is built with no TLS provider of its own.
fn http() -> reqwest::Client {
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        yapp_server::tls::crypto_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .build()
        .unwrap()
}
