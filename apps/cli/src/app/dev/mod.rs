//! `yapp-cli app dev`: run the bot project in this folder against a server (the CLI's
//! `--server`), whatever its template (Connect slice 5, the plan's "Local test mode and
//! replay").
//!
//! - **Start.** The template is read from the folder ([`template`]) and its bot started
//!   with its settings in the environment, never as flags.
//! - **The bot API** goes through a pass-through on `127.0.0.1` that prints one line a
//!   request ([`passthrough`]): the bot's `YAPP_SERVER` points there.
//! - **Events.** A Rust bot opens the gateway itself (through the pass-through). For a
//!   TypeScript or Python bot, the CLI opens it and forwards each event as a signed
//!   webhook to the bot on `127.0.0.1` ([`forwarder`]), so it needs no public address.
//! - **Replay.** A prompt on stdin sends the bot commands, presses and sample events
//!   ([`replay`]); the answers to replayed interactions are caught, not sent
//!   ([`caught`]).
//!
//! The token never goes on a command line, where `ps` shows it to everyone on the
//! machine. It is in `YAPP_BOT_TOKEN` already, or in a file only you can read
//! (`YAPP_BOT_TOKEN_FILE`, else the project's `.yapp/bot-token` from `app install`);
//! the bot is handed the file's path, not its contents. The webhook secret likewise.

pub mod caught;
pub mod forwarder;
pub mod passthrough;
mod process;
mod recent;
pub mod replay;
pub mod route;
pub mod template;

#[cfg(test)]
mod e2e;

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use time::OffsetDateTime;
use tokio::io::AsyncBufReadExt as _;
use url::Url;
use yapp_bot::api::TOKEN_FILE_ENV;
use yapp_bot::secret::TOKEN_ENV;
use yapp_bot::{BotToken, WebhookSecret};
use yapp_domain::{ChannelId, MessageId, WorkspaceId};
use yapp_protocol::bot::BotMemberDto;
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_protocol::interactions::InteractionAction;

use self::caught::{Place, Replays};
use self::forwarder::{Forwarder, Listener};
use self::passthrough::{Gateway, NotConnected, PassThrough};
use self::process::{BotProcess, Interrupts};
use self::replay::Command;
use self::template::{Template, WEBHOOK_SECRET_ENV, WEBHOOK_SECRET_FILE_ENV, Webhook};
use super::{install::MANIFEST, secrets};

/// Where `app dev`'s own lines go: the terminal, or a test's list.
pub type Output = Arc<dyn Fn(String) + Send + Sync>;

/// A client for plain requests, with TLS as the SDK does it, following no redirects
/// (the pass-through passes them on as they are).
pub fn http_client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(http_builder(timeout)?.build()?)
}

/// [`http_client`] for this machine alone: never through a proxy.
pub fn local_http_client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(http_builder(timeout)?.no_proxy().build()?)
}

fn http_builder(timeout: Duration) -> Result<reqwest::ClientBuilder> {
    let tls = yapp_bot::tls::client_config()?;
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured((*tls).clone())
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none()))
}

/// Where the bot will find its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    /// `YAPP_BOT_TOKEN`, inherited as it is.
    Env,
    /// A private file; the bot gets its path.
    File(PathBuf),
}

impl TokenSource {
    /// The token itself, for the CLI's own calls (who the bot is, the gateway).
    fn read(&self) -> Result<BotToken> {
        Ok(match self {
            TokenSource::Env => BotToken::from_env()?,
            TokenSource::File(file) => BotToken::from_file(file)?,
        })
    }
}

/// Where the token is, checked: well formed, and a file readable by its owner alone.
/// `env_token` and `env_file` are `YAPP_BOT_TOKEN` and `YAPP_BOT_TOKEN_FILE`.
pub fn token_source(
    project: &Path,
    env_token: Option<&str>,
    env_file: Option<&Path>,
) -> Result<TokenSource> {
    if let Some(token) = env_token {
        BotToken::new(token).with_context(|| format!("in {TOKEN_ENV}"))?;
        return Ok(TokenSource::Env);
    }
    let file = match env_file {
        Some(file) => file.to_path_buf(),
        None => secrets::token_file(project),
    };
    if !file.exists() {
        bail!(
            "no bot token: run `yapp-cli app install \"<workspace>\"` here first, or set \
             {TOKEN_ENV} (never pass a token as a flag)"
        );
    }
    BotToken::from_file(&file)?;
    let file = file
        .canonicalize()
        .with_context(|| format!("finding {}", file.display()))?;
    Ok(TokenSource::File(file))
}

/// Where a webhook bot's secret is, checked as the token is: `YAPP_WEBHOOK_SECRET`,
/// else the file `YAPP_WEBHOOK_SECRET_FILE` names, else `.yapp/webhook-secret`. The
/// secret too, for signing what the CLI forwards.
fn webhook_secret(
    project: &Path,
    env_secret: Option<&str>,
    env_file: Option<&Path>,
) -> Result<(Option<PathBuf>, WebhookSecret)> {
    if let Some(secret) = env_secret {
        let secret =
            WebhookSecret::new(secret).with_context(|| format!("in {WEBHOOK_SECRET_ENV}"))?;
        return Ok((None, secret));
    }
    let file = match env_file {
        Some(file) => file.to_path_buf(),
        None => secrets::webhook_secret_file(project),
    };
    if !file.exists() {
        bail!(
            "no webhook secret: `yapp-cli app install` writes it to .yapp/webhook-secret \
             when it registers the app; or set {WEBHOOK_SECRET_ENV}"
        );
    }
    let secret = WebhookSecret::from_file(&file)?;
    let file = file
        .canonicalize()
        .with_context(|| format!("finding {}", file.display()))?;
    Ok((Some(file), secret))
}

/// You, and the channels of the workspaces you're in, from the CLI's logged-in session:
/// who replays come from, and where they can happen.
#[derive(Debug, Clone)]
pub struct Directory {
    pub me: BotMemberDto,
    pub channels: HashMap<WorkspaceId, Vec<(String, ChannelId)>>,
}

/// Run the bot in `project` until it stops, `quit` or Ctrl-C. `directory` is awaited
/// once the bot's token is known to work: `None` if this CLI isn't logged in on
/// `server`, and then there's no replay.
pub async fn run(
    project: &Path,
    server: &Url,
    directory: impl Future<Output = Option<Directory>>,
) -> Result<ExitCode> {
    let Some(template) = Template::detect(project) else {
        bail!(
            "{} isn't a bot project (no Cargo.toml, package.json or bot.py); make one with \
             `yapp-cli app new <name>`",
            project.display()
        );
    };
    if !project.join(MANIFEST).is_file() {
        bail!(
            "{} isn't a bot project (no {MANIFEST}); make one with `yapp-cli app new <name>`",
            project.display()
        );
    }
    let env_token = std::env::var(TOKEN_ENV).ok();
    let env_file = std::env::var_os(TOKEN_FILE_ENV).map(PathBuf::from);
    let token = token_source(project, env_token.as_deref(), env_file.as_deref())?;
    let webhook = if template.takes_webhooks() {
        let env_secret = std::env::var(WEBHOOK_SECRET_ENV).ok();
        let env_file = std::env::var_os(WEBHOOK_SECRET_FILE_ENV).map(PathBuf::from);
        let (secret_file, secret) =
            webhook_secret(project, env_secret.as_deref(), env_file.as_deref())?;
        let port = free_port().await?;
        let nonce = forwarder::nonce()?;
        Some((
            Webhook {
                secret_file,
                port,
                nonce,
            },
            secret,
        ))
    } else {
        None
    };

    let bot_token = token.read()?;
    let bot = yapp_bot::Client::new(server.as_str(), bot_token.clone())?
        .me()
        .await
        .with_context(|| format!("asking {server} who the bot is"))?;
    let out: Output = Arc::new(|line| eprintln!("{line}"));
    let replays = Replays::new(bot.user.id, Arc::clone(&out));
    let pass = PassThrough::start(server.clone(), Arc::clone(&replays), Arc::clone(&out)).await?;

    let shown = |url: &Url| url.as_str().trim_end_matches('/').to_owned();
    eprintln!(
        "running the {} bot {} against {} (Ctrl-C stops it)",
        template.name(),
        crate::terminal_safe(&bot.user.username),
        shown(server)
    );
    eprintln!(
        "[api] its calls to the bot API pass through {}, a line each",
        shown(&pass.url())
    );
    // From here on Ctrl-C stops the bot (its own process group doesn't get it).
    let mut interrupts = Interrupts::new().context("catching Ctrl-C")?;
    let mut command = template::command(
        template,
        project,
        &pass.url(),
        &token,
        webhook.as_ref().map(|(w, _)| w),
    );
    let mut child = BotProcess::spawn(&mut command)
        .with_context(|| format!("starting the bot: is {} installed?", template.runtime()))?;

    let (target, mut gateway_task) = match webhook {
        None => {
            eprintln!("[event] it gets its events on the gateway, through the pass-through");
            (Target::Gateway(pass.gateway().clone()), None)
        }
        Some((w, secret)) => {
            eprintln!(
                "[event] events come on the gateway, sent on to it as signed webhooks at \
                 127.0.0.1:{}\n        (an app with a webhook address gets none on the \
                 gateway: if you set one, clear it first, PUT /v1/apps/{{id}}/webhook \
                 {{\"url\": null}})",
                w.port
            );
            let forwarder = Arc::new(Forwarder::new(w.port, secret)?);
            tokio::select! {
                status = child.wait() => return Ok(exit_code(status?)),
                () = interrupts.next() => return Ok(exit_code(child.stop(&mut interrupts).await?)),
                ours = our_bot_listening(&forwarder, &w.nonce) => if !ours {
                    out(format!(
                        "[event] something else answers on 127.0.0.1:{}, not the bot app dev \
                         started, so it gets no events. (A project made before app dev ran \
                         it lacks the GET /yapp-dev answer: compare with a new `app new`.)",
                        w.port
                    ));
                    child.stop(&mut interrupts).await?;
                    return Ok(ExitCode::FAILURE);
                },
            }
            let task = tokio::spawn(forwarder::run(
                server.clone(),
                bot_token,
                Arc::clone(&forwarder),
                Arc::clone(&out),
            ));
            (Target::Webhook(forwarder), Some(task))
        }
    };

    let directory = tokio::select! {
        directory = directory => directory,
        () = interrupts.next() => return Ok(exit_code(child.stop(&mut interrupts).await?)),
    };
    let mut prompt = Prompt::new(directory, bot, target, replays, Arc::clone(&out));
    eprintln!("[replay] {}", prompt.greeting());
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut reading = true;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status?,
            // Stop it gently; a second Ctrl-C stops it at once.
            () = interrupts.next() => break child.stop(&mut interrupts).await?,
            end = async {
                match gateway_task.as_mut() {
                    Some(task) => task.await,
                    None => std::future::pending().await,
                }
            } => {
                match end {
                    Ok(Err(e)) => out(format!("[event] the gateway stopped: {e}")),
                    _ => out("[event] the gateway stopped".to_owned()),
                }
                child.stop(&mut interrupts).await?;
                return Ok(ExitCode::FAILURE);
            }
            line = lines.next_line(), if reading => match line {
                Ok(Some(line)) => match replay::parse(&line) {
                    Ok(Some(Command::Quit)) => break child.stop(&mut interrupts).await?,
                    Ok(Some(command)) => prompt.run(command),
                    Ok(None) => {}
                    Err(e) => out(format!("[replay] {e}")),
                },
                // No terminal (run in the background): the bot runs on, without a prompt.
                Ok(None) | Err(_) => reading = false,
            },
        }
    };
    Ok(exit_code(status))
}

fn exit_code(status: std::process::ExitStatus) -> ExitCode {
    match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    }
}

/// A port on `127.0.0.1` nothing is listening on, for the webhook bot.
async fn free_port() -> Result<u16> {
    let probe = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .context("finding a free port on 127.0.0.1")?;
    Ok(probe.local_addr()?.port())
}

/// Wait until the bot's port answers; whether it's the bot `app dev` started (it
/// answers with `nonce`). The port was free a moment before the bot was started, but
/// another process could take it first: that one gets no events.
async fn our_bot_listening(forwarder: &Forwarder, nonce: &str) -> bool {
    loop {
        match forwarder.listener(nonce).await {
            Listener::Ours => return true,
            Listener::Stranger => return false,
            Listener::Nobody => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Where replayed events go.
#[derive(Clone)]
enum Target {
    /// A webhook bot, by the forwarder.
    Webhook(Arc<Forwarder>),
    /// A gateway bot, into its connection through the pass-through.
    Gateway(Gateway),
}

impl Target {
    /// Send `event`, saying how it went.
    async fn deliver(self, event: EventEnvelope, out: Output) {
        let kind = event.event.type_name();
        match self {
            Target::Webhook(forwarder) => match forwarder.forward(&event).await {
                Ok(status) => out(format!("[replay] sent {kind}: the bot answered {status}")),
                Err(why) => out(format!("[replay] {kind} not sent: {why}")),
            },
            Target::Gateway(gateway) => match gateway.inject(event) {
                Ok(()) => out(format!("[replay] sent {kind} on the gateway")),
                Err(NotConnected) => out(format!(
                    "[replay] {kind} not sent: the bot isn't connected to the gateway (yet)"
                )),
            },
        }
    }
}

/// The replay prompt's state: who and where, and where events go.
struct Prompt {
    /// `Err`: why there's no replay.
    ctx: Result<replay::Context, String>,
    channels: Vec<(String, ChannelId)>,
    /// Where replays happen.
    current: Option<(String, ChannelId)>,
    target: Target,
    replays: Arc<Replays>,
    out: Output,
}

impl Prompt {
    fn new(
        directory: Option<Directory>,
        bot: yapp_protocol::apps::BotSelfDto,
        target: Target,
        replays: Arc<Replays>,
        out: Output,
    ) -> Prompt {
        let (ctx, channels) = match directory {
            None => (
                Err(
                    "replay needs you logged in on this server (`yapp-cli login <username>`): \
                     it sends events as you"
                        .to_owned(),
                ),
                Vec::new(),
            ),
            Some(mut d) => match d.channels.remove(&bot.workspace_id) {
                None => (
                    Err("replay needs you to be a member of the bot's workspace".to_owned()),
                    Vec::new(),
                ),
                Some(channels) => (Ok(replay::Context { bot, me: d.me }), channels),
            },
        };
        let current = channels
            .iter()
            .find(|(name, _)| name == "general")
            .or(channels.first())
            .cloned();
        Prompt {
            ctx,
            channels,
            current,
            target,
            replays,
            out,
        }
    }

    fn greeting(&self) -> String {
        match (&self.ctx, &self.current) {
            (Err(why), _) => why.clone(),
            (Ok(_), None) => "the bot's workspace has no channel to replay in".to_owned(),
            (Ok(_), Some((name, _))) => format!(
                "type /hello, press <button> or send message.created to replay in #{}; ? for help",
                crate::terminal_safe(name)
            ),
        }
    }

    fn say(&self, line: impl std::fmt::Display) {
        (self.out)(format!("[replay] {line}"));
    }

    /// Do one command.
    fn run(&mut self, command: Command) {
        if command == Command::Help {
            return eprintln!("{}", replay::HELP);
        }
        let ctx = match &self.ctx {
            Ok(ctx) => ctx.clone(),
            Err(why) => return self.say(why),
        };
        let now = OffsetDateTime::now_utc();
        let event = match command {
            Command::Channel(name) => {
                match self.channel(&name) {
                    Ok(found) => {
                        self.say(format!("replaying in #{}", crate::terminal_safe(&found.0)));
                        self.current = Some(found);
                    }
                    Err(e) => self.say(e),
                }
                return;
            }
            Command::Use { name, text } => {
                let Some(at) = self.here() else { return };
                let what = if text.is_empty() {
                    format!("/{name}")
                } else {
                    format!("/{name} {text}")
                };
                let action = InteractionAction::Command {
                    name,
                    text,
                    options: Vec::new(),
                };
                self.interaction(&ctx, at, action, &what, now)
            }
            Command::Press { custom_id } => {
                let Some(at) = self.here() else { return };
                let message_id = self.replays.message_with_button(&custom_id).unwrap_or_else(|| {
                    self.say(format!(
                        "no caught answer has a {} button: pressing it on a message the server doesn't know",
                        crate::terminal_safe(&custom_id)
                    ));
                    MessageId::new()
                });
                let what = format!("press {custom_id}");
                let action = InteractionAction::Button {
                    message_id,
                    custom_id,
                };
                self.interaction(&ctx, at, action, &what, now)
            }
            Command::Sample { kind, channel } => {
                let at = match channel {
                    Some(name) => match self.channel(&name) {
                        Ok(found) => found,
                        Err(e) => return self.say(e),
                    },
                    None => match self.here() {
                        Some(at) => at,
                        None => return,
                    },
                };
                match replay::sample(&ctx, kind, at.1, now) {
                    Ok(event) => event,
                    Err(e) => return self.say(e),
                }
            }
            Command::File(path) => {
                let read =
                    replay::read_file(&path).and_then(|json| replay::from_file(&ctx, &json, now));
                match read {
                    Ok(event) => {
                        if let Event::Interaction(d) = &event.event {
                            let name = self.name_of(d.channel_id);
                            let place = Place {
                                channel: d.channel_id,
                                name: &name,
                            };
                            self.replays.replayed(
                                d.interaction_id,
                                place,
                                &path.display().to_string(),
                                d.expires_at,
                            );
                        }
                        event
                    }
                    Err(e) => return self.say(format!("{e:#}")),
                }
            }
            Command::Help | Command::Quit => return,
        };
        tokio::spawn(self.target.clone().deliver(event, Arc::clone(&self.out)));
    }

    /// An interaction you did at `at`, remembered so its answer is caught.
    fn interaction(
        &self,
        ctx: &replay::Context,
        at: (String, ChannelId),
        action: InteractionAction,
        what: &str,
        now: OffsetDateTime,
    ) -> EventEnvelope {
        let event = replay::interaction(ctx, at.1, action, now);
        if let Event::Interaction(d) = &event.event {
            let name = format!("#{}", at.0);
            let place = Place {
                channel: at.1,
                name: &name,
            };
            self.replays
                .replayed(d.interaction_id, place, what, d.expires_at);
        }
        event
    }

    /// Where replays happen now, if anywhere.
    fn here(&self) -> Option<(String, ChannelId)> {
        if self.current.is_none() {
            self.say("the bot's workspace has no channel to replay in");
        }
        self.current.clone()
    }

    fn channel(&self, name: &str) -> Result<(String, ChannelId), String> {
        self.channels
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .cloned()
            .ok_or_else(|| {
                let known: Vec<String> = self
                    .channels
                    .iter()
                    .map(|(n, _)| format!("#{}", crate::terminal_safe(n)))
                    .collect();
                format!(
                    "no channel #{} in the bot's workspace; there's {}",
                    crate::terminal_safe(name),
                    known.join(", ")
                )
            })
    }

    fn name_of(&self, channel: ChannelId) -> String {
        self.channels
            .iter()
            .find(|(_, id)| *id == channel)
            .map_or_else(|| "a channel".to_owned(), |(n, _)| format!("#{n}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("yapp-cli-dev-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_token_in_the_environment_is_used_as_it_is() {
        let p = project("env");
        assert_eq!(
            token_source(&p, Some("yapp_b_from-env"), None).unwrap(),
            TokenSource::Env
        );
        let err = token_source(&p, Some("not-a-token"), None).unwrap_err();
        assert!(!format!("{err:#}").contains("not-a-token"), "{err:#}");
        std::fs::remove_dir_all(p).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_projects_token_file_must_exist_and_be_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let p = project("file");
        let err = token_source(&p, None, None).unwrap_err().to_string();
        assert!(err.contains("app install"), "{err}");

        secrets::write(&secrets::token_file(&p), "yapp_b_from-file").unwrap();
        let TokenSource::File(file) = token_source(&p, None, None).unwrap() else {
            panic!("a file")
        };
        assert!(file.ends_with(".yapp/bot-token"));

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let err = token_source(&p, None, None).unwrap_err().to_string();
        assert!(err.contains("chmod 600"), "{err}");
        std::fs::remove_dir_all(p).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_webhook_secret_comes_from_the_environment_or_a_private_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let p = project("secret");
        let err = webhook_secret(&p, None, None).unwrap_err().to_string();
        assert!(err.contains("app install"), "{err}");
        let err = webhook_secret(&p, Some("yapp_b_not-a-secret"), None).unwrap_err();
        assert!(!format!("{err:#}").contains("not-a-secret"), "{err:#}");
        let (file, secret) = webhook_secret(&p, Some("yapp_whsec_env"), None).unwrap();
        assert_eq!((file, secret.expose()), (None, "yapp_whsec_env"));

        let path = secrets::webhook_secret_file(&p);
        secrets::write(&path, "yapp_whsec_file").unwrap();
        let (file, secret) = webhook_secret(&p, None, None).unwrap();
        assert!(file.unwrap().ends_with(".yapp/webhook-secret"));
        assert_eq!(secret.expose(), "yapp_whsec_file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(webhook_secret(&p, None, None).is_err());
        std::fs::remove_dir_all(p).unwrap();
    }
}
