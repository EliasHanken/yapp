//! `yapp-cli`: a headless YAPP client for scripts, demos and debugging.
//!
//! Each command is one short-lived process over the same local cache that a desktop
//! client would use, so it exercises the real sync engine (ADR-0005).

mod agent;
mod app;
mod inbox;
mod mcp;
mod netsim;
mod typed;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use panel_helper::{shown, terminal_safe};
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use url::Url;
use yapp_app_manifest::ManifestId;
use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_client_core::paths::instance_dir;
use yapp_client_core::server_address::read_with_path;
use yapp_client_core::{
    ClientConfig, ClientError, ClientEvent, ClientHandle, ConnectionState, LeftHere,
};
use yapp_domain::ChannelId;

#[derive(Parser)]
#[command(name = "yapp-cli", version, about = "Headless YAPP client")]
struct Cli {
    /// The server's address, such as chat.example.org: https:// unless you say otherwise,
    /// and http:// only for a server on this computer.
    #[arg(long, env = "YAPP_SERVER", default_value = "http://127.0.0.1:7171", value_parser = read_with_path)]
    server: Url,
    /// Where accounts' caches and sessions live (default: `yapp-cli` in the platform's data
    /// directory).
    #[arg(long, env = "YAPP_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// How long to wait for the server before giving up or using cached data.
    #[arg(long, default_value_t = 10)]
    wait_s: u64,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Log in (password from YAPP_PASSWORD or an interactive prompt) and sync. An account
    /// with two-step sign-in takes its code from YAPP_CODE, or asks for it.
    Login { username: String },
    /// List visible workspaces and channels.
    Channels,
    /// Send a message to `<workspace>/<channel>`; waits for the server's ack.
    Send { channel: String, text: String },
    /// Print new messages in `<workspace>/<channel>` until interrupted.
    Tail { channel: String },
    /// Print the cached history of `<workspace>/<channel>` after syncing.
    History {
        channel: String,
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
        /// Fetch older pages until the history is complete.
        #[arg(long)]
        all: bool,
    },
    /// List everything that needs you, in every workspace (For you): mentions, replies,
    /// conversations, threads, requests, due reminders and reports. `*` marks what counts.
    Inbox {
        /// Machine-readable output.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<inbox::InboxCmd>,
    },
    /// Revoke the session and delete this account's local data.
    Logout,
    /// Deterministic benchmark fixtures.
    #[command(subcommand)]
    Fixture(FixtureCmd),
    /// Development tools.
    #[command(subcommand)]
    Dev(DevCmd),
    /// Make, install and run bots.
    #[command(subcommand)]
    App(app::AppCmd),
    /// Your agents: a bot that your AI tool speaks through, and the pages it reads.
    #[command(subcommand)]
    Agent(agent::AgentCmd),
    /// Bridge an AI tool that speaks MCP over stdio to the server's read-only MCP
    /// endpoint. The token comes from YAPP_MCP_TOKEN, or a file only you can read named
    /// in YAPP_MCP_TOKEN_FILE; never a flag. See docs/guides/ai-tools.md.
    Mcp,
}

#[derive(Subcommand)]
enum DevCmd {
    /// A proxy to `--server` that makes the network worse on purpose. Start an app with
    /// YAPP_SERVER=http://<listen>; type `?` at the prompt for the controls.
    Netsim {
        #[arg(long, default_value = "127.0.0.1:7172")]
        listen: SocketAddr,
        /// Start from a preset: fast, slow or awful.
        #[arg(long, default_value = "fast")]
        preset: String,
    },
}

#[derive(Subcommand)]
enum FixtureCmd {
    /// Generate a fixture spec into a new cache database at PATH.
    Build {
        #[arg(long)]
        out: PathBuf,
        /// The spec: v1, or v2 (v1 plus threads in `general`).
        #[arg(long, default_value = "v1")]
        spec: String,
    },
}

#[derive(Serialize)]
struct JsonMessage<'a> {
    seq: Option<i64>,
    author: &'a str,
    body: &'a str,
    state: &'static str,
    created_at_ms: i64,
}

fn state_name(s: &DeliveryState) -> &'static str {
    match s {
        DeliveryState::Pending => "pending",
        DeliveryState::Sent => "sent",
        DeliveryState::Failed { .. } => "failed",
        DeliveryState::Held => "held",
    }
}

/// Beside the app's folder and not in it: signed in apart, neither ever takes what the
/// other keeps.
const OWN_FOLDER: &str = "yapp-cli";
/// The app's, where older versions of this program kept their sign-in too.
const APPS_FOLDER: &str = "yapp";

fn config(cli: &Cli) -> Result<ClientConfig> {
    let data_dir = match &cli.data_dir {
        Some(d) => d.clone(),
        None => dirs::data_dir()
            .context("no platform data directory; pass --data-dir")?
            .join(OWN_FOLDER),
    };
    let mut c = ClientConfig::new(cli.server.clone(), data_dir);
    c.request_timeout = Duration::from_secs(cli.wait_s.clamp(1, 60));
    c.client_name = "YAPP CLI".into();
    Ok(c)
}

/// Until the first login on this server, if a sign-in is saved for it in the app's folder:
/// that may be this program's from before, or the app's own. So it's left alone.
fn say_if_moved(cli: &Cli) {
    let platform = dirs::data_dir().filter(|_| cli.data_dir.is_none());
    let Some(platform) = platform else { return };
    let at = |folder| instance_dir(&platform.join(folder), &cli.server);
    if at(OWN_FOLDER).exists() || !at(APPS_FOLDER).join("session.token").exists() {
        return;
    }
    eprintln!(
        "note: yapp-cli is signed in apart from the app now. If you were logged in, log in \
         once more, and sign the old \"YAPP CLI\" out in the app under Settings › Devices. \
         If the app isn't signed in to that account: \
         `yapp-cli --server {} --data-dir \"{}\" logout`",
        shown(&cli.server),
        platform.join(APPS_FOLDER).display()
    );
}

/// The account this CLI is logged in as, if any.
async fn logged_in(cli: &Cli) -> Result<Option<ClientHandle>> {
    let found = ClientHandle::restore(config(cli)?).await?;
    if found.is_none() {
        say_if_moved(cli);
    }
    Ok(found)
}

async fn restore(cli: &Cli) -> Result<ClientHandle> {
    logged_in(cli)
        .await?
        .ok_or_else(|| anyhow!("not logged in; run `yapp-cli login <username>`"))
}

/// The username of the account this CLI is logged in as, read from the saved session
/// (no network needed): a new bot's id starts with it.
async fn signed_in_username(cli: &Cli) -> Result<String> {
    let Some(c) = logged_in(cli).await? else {
        bail!(
            "a bot's id starts with your username: log in first (`yapp-cli login \
             <username>`), or pass --id"
        );
    };
    let username = c.user().username;
    c.shutdown().await;
    Ok(username)
}

/// Wait until connected and every channel's contiguous cursor has caught up with the
/// latest seq the server reported. Returns false on timeout (cached data may be stale).
async fn wait_synced(c: &ClientHandle, wait: Duration) -> Result<bool> {
    let deadline = Instant::now() + wait;
    loop {
        match c.connection() {
            ConnectionState::AuthExpired => {
                bail!("session expired; run `yapp-cli login <username>`")
            }
            ConnectionState::Online => {
                let ws = c.workspaces()?;
                if ws
                    .iter()
                    .flat_map(|w| &w.channels)
                    .all(|ch| ch.contiguous_seq >= ch.latest_seq)
                {
                    return Ok(true);
                }
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn resolve(c: &ClientHandle, path: &str) -> Result<ChannelId> {
    let (ws_name, ch_name) = path
        .rsplit_once('/')
        .ok_or_else(|| anyhow!("expected <workspace>/<channel>, got {path:?}"))?;
    let ws = c.workspaces()?;
    ws.iter()
        .filter(|w| w.name.eq_ignore_ascii_case(ws_name))
        .flat_map(|w| &w.channels)
        // Rooms come last in the list, so a channel wins over a room of the same name.
        .find(|ch| ch.name.eq_ignore_ascii_case(ch_name))
        .map(|ch| ch.id)
        .ok_or_else(|| {
            let known: Vec<String> = ws
                .iter()
                .flat_map(|w| {
                    w.channels
                        .iter()
                        .map(move |ch| format!("{}/{}", w.name, ch.name))
                })
                .collect();
            anyhow!("no channel {path:?}; known: {}", known.join(", "))
        })
}

fn all_rows(c: &ClientHandle, channel: ChannelId) -> Result<Vec<MessageView>> {
    let v = c.open_channel(channel)?;
    Ok(v.rows(0..v.len())?)
}

/// Rows (in seq order) whose seq has not been printed yet; marks them printed.
fn unprinted<'a>(rows: &'a [MessageView], printed: &mut HashSet<i64>) -> Vec<&'a MessageView> {
    rows.iter()
        .filter(|r| r.seq.is_some_and(|s| printed.insert(s.get())))
        .collect()
}

fn print_row(r: &MessageView) {
    let seq = r
        .seq
        .map_or_else(|| "-".to_owned(), |s| s.get().to_string());
    let mark = match &r.state {
        DeliveryState::Sent => String::new(),
        DeliveryState::Pending => " (pending)".into(),
        DeliveryState::Failed { reason } => format!(" (failed: {reason})"),
        DeliveryState::Held => " (held for review)".into(),
    };
    println!(
        "{seq} {}: {}{}",
        r.author.username,
        terminal_safe(&r.body),
        terminal_safe(&mark)
    );
}

/// Log in with `password`, and with the two-step code too when the account asks for it:
/// from `YAPP_CODE`, or asked for.
async fn login(cli: &Cli, username: &str, password: &str) -> Result<ClientHandle> {
    let code = std::env::var("YAPP_CODE").ok();
    match ClientHandle::login(config(cli)?, username, password, code.as_deref()).await {
        Err(ClientError::TwoFactorRequired) if code.is_none() => {
            let code = ask_code()?;
            Ok(ClientHandle::login(config(cli)?, username, password, Some(&code)).await?)
        }
        other => Ok(other?),
    }
}

/// Your password, from `YAPP_PASSWORD` or asked for.
fn password() -> Result<String> {
    match std::env::var("YAPP_PASSWORD") {
        Ok(p) => Ok(p),
        Err(_) => Ok(rpassword::prompt_password("password: ")?),
    }
}

/// The two-step code, asked for.
fn ask_code() -> Result<String> {
    rpassword::prompt_password("two-step code: ")
        .map_err(|e| anyhow!("this account uses two-step sign-in: set YAPP_CODE ({e})"))
}

async fn run(cli: Cli) -> Result<ExitCode> {
    let wait = Duration::from_secs(cli.wait_s);
    match &cli.cmd {
        Cmd::Login { username } => {
            let password = password()?;
            say_if_moved(&cli);
            let c = login(&cli, username, &password).await?;
            let synced = wait_synced(&c, wait).await?;
            println!("logged in as {}", c.user().username);
            if !synced {
                eprintln!(
                    "warning: initial sync did not finish within {} s",
                    cli.wait_s
                );
            }
            c.shutdown().await;
        }
        Cmd::Channels => {
            let c = restore(&cli).await?;
            if !wait_synced(&c, wait).await? {
                eprintln!("warning: offline; showing cached channels");
            }
            for w in c.workspaces()? {
                for ch in &w.channels {
                    println!(
                        "{}/{}\t{:?}\tlatest_seq={}",
                        terminal_safe(&w.name),
                        terminal_safe(&ch.name),
                        ch.kind,
                        ch.latest_seq.get()
                    );
                }
            }
            c.shutdown().await;
        }
        Cmd::Send { channel, text } => {
            let c = restore(&cli).await?;
            let id = resolve(&c, channel)?;
            let key = c.send_message(id, text).await?;
            let deadline = Instant::now() + wait;
            let code = loop {
                match c.sent_message(key)?.map(|r| (r.state, r.seq)) {
                    Some((DeliveryState::Sent, Some(seq))) => {
                        println!("sent seq {}", seq.get());
                        break ExitCode::SUCCESS;
                    }
                    Some((DeliveryState::Failed { reason }, _)) => {
                        eprintln!("rejected: {}", terminal_safe(&reason));
                        break ExitCode::FAILURE;
                    }
                    _ if Instant::now() >= deadline => {
                        eprintln!(
                            "queued: not acknowledged yet; it will be sent the next time this account runs"
                        );
                        break ExitCode::from(2);
                    }
                    _ => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            };
            c.shutdown().await;
            return Ok(code);
        }
        Cmd::Tail { channel } => {
            let c = restore(&cli).await?;
            let mut events = c.events();
            let id = resolve(&c, channel)?;
            // Seqs can arrive out of order (concurrent posters, backfill): track every seq
            // already shown rather than a high-water mark.
            let mut printed: HashSet<i64> = all_rows(&c, id)?
                .iter()
                .filter_map(|r| r.seq)
                .map(|s| s.get())
                .collect();
            eprintln!("[{:?}] tailing {channel}", c.connection());
            let stop = shutdown_signal();
            tokio::pin!(stop);
            loop {
                let ev = tokio::select! {
                    ev = events.recv() => ev,
                    () = &mut stop => break,
                };
                let rescan = match ev {
                    Ok(ClientEvent::Connection(s)) => {
                        eprintln!("[{s:?}]");
                        false
                    }
                    Ok(ClientEvent::MessagesChanged { channel_id }) => channel_id == id,
                    Ok(
                        ClientEvent::ChannelsChanged
                        | ClientEvent::Renewed
                        | ClientEvent::PeaceChanged { .. }
                        | ClientEvent::WelcomeChanged { .. }
                        | ClientEvent::LockdownSuggested { .. }
                        | ClientEvent::HeldChanged { .. }
                        | ClientEvent::ReadChanged { .. }
                        | ClientEvent::ReactionRefused { .. }
                        | ClientEvent::MutesChanged
                        | ClientEvent::UserChanged { .. }
                        | ClientEvent::PresenceChanged
                        | ClientEvent::BlocksChanged
                        | ClientEvent::ReportsChanged { .. }
                        | ClientEvent::VoiceChanged
                        | ClientEvent::VoiceDisconnected { .. }
                        | ClientEvent::CallLostToRestart { .. }
                        | ClientEvent::CallChanged
                        | ClientEvent::SpeakingChanged
                        | ClientEvent::CallStatsChanged
                        | ClientEvent::VoiceDelaysChanged
                        | ClientEvent::ReactionThrown(_)
                        | ClientEvent::AudioDevicesChanged
                        | ClientEvent::NoiseSuppressionChanged
                        | ClientEvent::SoundboardPrefsChanged
                        | ClientEvent::RoomBellsChanged
                        | ClientEvent::PlaySound(_)
                        | ClientEvent::SoundPlayed { .. }
                        | ClientEvent::CallSoundsChanged
                        | ClientEvent::SoundsChanged { .. }
                        | ClientEvent::EvenVoicesChanged
                        | ClientEvent::QuieterSharesChanged
                        | ClientEvent::PersonVolumesChanged
                        | ClientEvent::ShareChanged
                        | ClientEvent::AsideChanged
                        | ClientEvent::AskChanged
                        | ClientEvent::AskEnded(_)
                        | ClientEvent::TerminalChanged
                        | ClientEvent::TerminalScreen { .. }
                        | ClientEvent::ShareFrame { .. }
                        | ClientEvent::ShareMadeSmaller { .. }
                        | ClientEvent::CameraChanged
                        | ClientEvent::CameraEffectChanged
                        | ClientEvent::CameraSettingsChanged
                        | ClientEvent::CamerasChanged
                        | ClientEvent::CameraFrame { .. }
                        | ClientEvent::ScheduledChanged { .. }
                        | ClientEvent::RemindersChanged { .. }
                        | ClientEvent::EventsChanged { .. }
                        | ClientEvent::GamesChanged
                        | ClientEvent::GameNowChanged { .. }
                        | ClientEvent::GameSeatsChanged
                        | ClientEvent::GameNotShown { .. }
                        | ClientEvent::DmRequestsChanged
                        | ClientEvent::FriendsChanged
                        | ClientEvent::Waved { .. }
                        | ClientEvent::DoingChanged
                        | ClientEvent::AgentDoingChanged { .. }
                        | ClientEvent::PasskeysChanged
                        | ClientEvent::RecoveryCodeMade
                        | ClientEvent::InboxChanged
                        | ClientEvent::InboxChangeRefused { .. }
                        | ClientEvent::ExportChanged(_)
                        | ClientEvent::RingChanged { .. }
                        | ClientEvent::DeclinesChanged { .. }
                        | ClientEvent::CustomEmojiChanged { .. }
                        | ClientEvent::StickersChanged(_)
                        | ClientEvent::TypingChanged { .. }
                        | ClientEvent::InteractionsChanged { .. }
                        | ClientEvent::WidgetsChanged { .. }
                        | ClientEvent::PanelsChanged { .. }
                        | ClientEvent::PanelChanged { .. }
                        | ClientEvent::LiveLinesChanged(_)
                        | ClientEvent::LiveDocChanged(_)
                        | ClientEvent::DocsOpenChanged(_)
                        | ClientEvent::DocCopiesChanged(_)
                        | ClientEvent::DocsChanged(_)
                        | ClientEvent::DocMentionsChanged
                        | ClientEvent::TakeThere { .. }
                        // The channel's own messages only: replies in threads aren't tailed.
                        | ClientEvent::ThreadChanged { .. }
                        | ClientEvent::ThreadFollowsChanged,
                    ) => false,
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => break,
                };
                if rescan {
                    for r in unprinted(&all_rows(&c, id)?, &mut printed) {
                        print_row(r);
                    }
                }
            }
            c.shutdown().await;
        }
        Cmd::History { channel, json, all } => {
            let c = restore(&cli).await?;
            if !wait_synced(&c, wait).await? {
                eprintln!(
                    "warning: not synced within {} s; showing cached history",
                    cli.wait_s
                );
            }
            let id = resolve(&c, channel)?;
            if *all {
                while c.load_older(id).await? > 0 {}
            }
            let rows = all_rows(&c, id)?;
            if *json {
                let out: Vec<JsonMessage<'_>> = rows
                    .iter()
                    .map(|r| JsonMessage {
                        seq: r.seq.map(|s| s.get()),
                        author: &r.author.username,
                        body: &r.body,
                        state: state_name(&r.state),
                        created_at_ms: r.created_at_ms,
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                rows.iter().for_each(print_row);
            }
            c.shutdown().await;
        }
        Cmd::Inbox { json, cmd } => {
            let c = restore(&cli).await?;
            let code = inbox::run(&c, cmd.as_ref(), *json, wait).await;
            c.shutdown().await;
            return code;
        }
        Cmd::Fixture(FixtureCmd::Build { out, spec }) => fixture_build(out, spec).await?,
        Cmd::Dev(DevCmd::Netsim { listen, preset }) => {
            netsim_prompt(&cli.server, *listen, preset).await?
        }
        Cmd::App(cmd) => return run_app(&cli, cmd, wait).await,
        Cmd::Agent(cmd) => {
            let c = restore(&cli).await?;
            if !wait_synced(&c, wait).await? {
                bail!(
                    "couldn't reach {}; is the server running?",
                    shown(&cli.server)
                );
            }
            let done = agent::run(&c, &cli.server, cmd).await;
            c.shutdown().await;
            println!("{}", terminal_safe(&done?));
        }
        Cmd::Mcp => return mcp::run(&cli.server).await,
        Cmd::Logout => {
            let left = match logged_in(&cli).await? {
                Some(c) => c.logout().await.map(Some),
                None => ClientHandle::logout_ended(config(&cli)?).await,
            };
            let said = match left.context("logging out left something here")? {
                Some(LeftHere::Nothing) => "logged out; local data deleted",
                Some(LeftHere::SignedInSince) => {
                    "logged out; local data stays: another copy of YAPP signed in to this \
                     account since"
                }
                Some(LeftHere::ForAnotherClient) => {
                    "logged out; local data stays: this account is open in another copy of \
                     YAPP; sign out there too to delete it"
                }
                None => "not logged in",
            };
            println!("{said}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_app(cli: &Cli, cmd: &app::AppCmd, wait: Duration) -> Result<ExitCode> {
    match cmd {
        app::AppCmd::New {
            name,
            template,
            id,
            dir,
            sdk,
        } => {
            app::scaffold::check_name(name)?;
            let dir = dir.clone().unwrap_or_else(|| PathBuf::from(name));
            let template = match (template, sdk) {
                (app::Language::Rust, Some(path)) => {
                    app::scaffold::Template::Rust(app::scaffold::Sdk::Path(
                        path.canonicalize()
                            .with_context(|| format!("no SDK at {}", path.display()))?,
                    ))
                }
                (app::Language::Rust, None) => {
                    app::scaffold::Template::Rust(app::scaffold::Sdk::default_for_this_build())
                }
                (_, Some(_)) => bail!("--sdk is for the Rust template"),
                (app::Language::Typescript, None) => app::scaffold::Template::TypeScript,
                (app::Language::Python, None) => app::scaffold::Template::Python,
            };
            let id = match id {
                Some(id) => ManifestId::parse(id).map_err(|e| anyhow!("--id {id:?}: {e}"))?,
                None => app::scaffold::suggested_id(&signed_in_username(cli).await?, name)?,
            };
            app::scaffold::new_project(&dir, name, &id, &template)?;
            println!("made {id} in {}", dir.display());
            println!(
                "next: cd {} && yapp-cli app install \"<workspace>\"",
                dir.display()
            );
        }
        app::AppCmd::Install { workspace, dir } => {
            let c = restore(cli).await?;
            if !wait_synced(&c, wait).await? {
                bail!(
                    "couldn't reach {}; is the server running?",
                    shown(&cli.server)
                );
            }
            let ask = app::install::Asks {
                password,
                code: || std::env::var("YAPP_CODE").or_else(|_| ask_code()),
            };
            let done = app::install::install(&c, dir, workspace, &ask).await;
            c.shutdown().await;
            for line in done? {
                println!("{}", terminal_safe(&line));
            }
            println!("next: yapp-cli app dev");
        }
        app::AppCmd::Dev { dir } => {
            return app::dev::run(dir, &cli.server, replay_directory(cli, wait)).await;
        }
        app::AppCmd::Check { folder, json } => {
            return panel_helper::check::run(folder, &[], *json).await;
        }
        app::AppCmd::Run { folder, at, link } => {
            let server = at.as_ref().unwrap_or(&cli.server);
            let link = link.as_deref().map(|code| (server, code));
            return panel_helper::run::run(folder, link).await;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// You and your workspaces' channels, from this CLI's session on `--server`, for
/// `app dev`'s replay; `None` when not logged in there.
async fn replay_directory(cli: &Cli, wait: Duration) -> Option<app::dev::Directory> {
    let c = ClientHandle::restore(config(cli).ok()?).await.ok()??;
    let synced = wait_synced(&c, wait).await;
    let found = synced.ok().and_then(|_| {
        let user = c.user();
        let workspaces = c.workspaces().ok()?;
        let channels = workspaces
            .into_iter()
            .map(|w| {
                let names = w
                    .channels
                    .into_iter()
                    .filter(|ch| ch.kind != yapp_domain::ChannelKind::Unknown)
                    .map(|ch| (ch.name, ch.id))
                    .collect();
                (w.id, names)
            })
            .collect();
        Some(app::dev::Directory {
            me: yapp_protocol::bot::BotMemberDto {
                id: user.id,
                username: user.username,
                display_name: user.display_name,
                avatar: user.avatar,
                bot: false,
            },
            channels,
        })
    });
    c.shutdown().await;
    found
}

async fn fixture_build(out: &std::path::Path, spec: &str) -> Result<()> {
    let spec = match spec {
        "v1" => yapp_fixtures::FixtureSpec::v1(),
        "v2" => yapp_fixtures::FixtureSpec::v2(),
        other => bail!("unknown fixture spec {other:?}: v1 or v2"),
    };
    if out.exists() {
        bail!("{} already exists; remove it first", out.display());
    }
    let t = Instant::now();
    let data = yapp_fixtures::generate(&spec);
    let generated = t.elapsed();
    let digest: String = data.digest().iter().map(|b| format!("{b:02x}")).collect();
    let t = Instant::now();
    let cache = yapp_client_core::cache::Cache::open(out)?;
    cache
        .import_snapshot(
            data.workspaces.clone(),
            data.users.clone(),
            data.messages.clone(),
        )
        .await?;
    cache.close().await;
    let imported = t.elapsed();
    let size = std::fs::metadata(out)?.len();
    println!(
        "spec           v{} seed {:#x} ({})",
        spec.version, spec.seed, spec.seed
    );
    println!("digest         {digest}");
    println!("users          {}", data.users.len());
    println!("workspaces     {}", data.workspaces.len());
    println!("channels       {}", data.channels().count());
    println!("messages       {}", data.messages.len());
    let replies = data.messages.iter().filter(|m| m.seq.is_none()).count();
    if replies > 0 {
        let threads = data.messages.iter().filter(|m| m.thread.is_some()).count();
        println!("  in threads   {replies} replies in {threads} threads");
    }
    for ch in data.channels() {
        println!("  {:<14} {}", ch.name, ch.latest_seq.get());
    }
    println!("generate       {:.2} s", generated.as_secs_f64());
    println!("import (sqlite+fts) {:.2} s", imported.as_secs_f64());
    println!(
        "file size      {size} bytes ({:.1} MiB)",
        size as f64 / 1_048_576.0
    );
    println!(
        "viewer user id {}  (for ClientHandle::open_offline)",
        data.users[0].id
    );
    Ok(())
}

/// Ctrl-C, or SIGTERM on Unix (background jobs of non-interactive shells ignore SIGINT).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Run the network simulator in front of `server` until `q` or Ctrl-C.
async fn netsim_prompt(server: &Url, listen: SocketAddr, preset: &str) -> Result<()> {
    use netsim::{Command, Conditions, NetSim, parse_command};

    let upstream = server
        .socket_addrs(|| None)?
        .into_iter()
        .next()
        .context("server address does not resolve")?;
    // Tokens cross this proxy in cleartext: keep both ends on this machine.
    if !upstream.ip().is_loopback() || !listen.ip().is_loopback() {
        bail!("netsim only runs between loopback addresses (got {listen} -> {upstream})");
    }
    let Ok(Command::Set(start)) = parse_command(preset, Conditions::default()) else {
        bail!("unknown preset `{preset}` (fast, slow or awful)");
    };
    let net = NetSim::start(listen, upstream, start)
        .await
        .with_context(|| format!("listening on {listen}"))?;
    println!("netsim: {} -> {upstream}", net.addr());
    println!("start an app with YAPP_SERVER=http://{}", net.addr());
    println!("{}\n[{}]", netsim::HELP, net.conditions());
    let mut lines = typed::TypedLines::stdin();
    loop {
        let line = tokio::select! {
            line = lines.next() => line,
            _ = tokio::signal::ctrl_c() => None,
        };
        let Some(line) = line else { return Ok(()) };
        match parse_command(&line, net.conditions()) {
            Ok(Command::Set(c)) => net.set(c),
            Ok(Command::Cut) => {
                net.cut();
                println!("cut open connections");
            }
            Ok(Command::Help) => println!("{}", netsim::HELP),
            Ok(Command::Quit) => return Ok(()),
            Err(e) => println!("{e}"),
        }
        println!("[{}]", net.conditions());
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .finish()
        .with(tracing_subscriber::filter::filter_fn(
            yapp_client_core::may_log,
        ))
        .init();
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(e) => {
            // It can hold words of a server or of a file.
            eprintln!("error: {}", terminal_safe(&format!("{e:#}")));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use yapp_client_core::cache::{DeliveryState, MessageView};
    use yapp_domain::{Seq, UserId};
    use yapp_protocol::http::UserDto;

    use super::unprinted;

    fn row(seq: i64) -> MessageView {
        MessageView {
            components: Vec::new(),
            local_id: seq,
            id: None,
            seq: Some(Seq::try_from(seq).unwrap()),
            author: UserDto {
                id: UserId::new(),
                username: "a".into(),
                display_name: "A".into(),
                avatar: None,
                bot: false,
            },
            body: format!("m{seq}"),
            created_at_ms: 0,
            state: DeliveryState::Sent,
            held_until_ms: None,
            edited: false,
            attachments: Vec::new(),
            reply_to: None,
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            poll: None,
            event: None,
            play: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        }
    }

    #[test]
    fn tail_prints_out_of_order_and_backfilled_messages_exactly_once() {
        let mut printed = HashSet::new();
        let seqs =
            |v: Vec<&MessageView>| v.iter().map(|r| r.seq.unwrap().get()).collect::<Vec<_>>();
        assert_eq!(
            seqs(unprinted(&[row(6)], &mut printed)),
            vec![6],
            "6 published before 5"
        );
        assert_eq!(seqs(unprinted(&[row(5), row(6)], &mut printed)), vec![5]);
        assert_eq!(
            seqs(unprinted(&[row(2), row(5), row(6), row(7)], &mut printed)),
            vec![2, 7],
            "backfill + new"
        );
        assert!(unprinted(&[row(2), row(5), row(6), row(7)], &mut printed).is_empty());
    }
}
