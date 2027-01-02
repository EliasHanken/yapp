//! `yapp-server` command line.

use std::io::BufRead as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Context as _;
use clap::{Parser, Subcommand, ValueEnum};
use yapp_domain::{Username, WorkspaceName};
use yapp_official_bots::OfficialBot;
use yapp_server::apps::developers::AppRegistration;
use yapp_server::apps::official::OfficialBots;
use yapp_server::client_addr::{PerAddressIpv6, TrustedProxies};
use yapp_server::seed::{self, SeedOutcome};
use yapp_server::{config, db, invites, picture_notes, recovery};

#[derive(Parser)]
#[command(name = "yapp-server", version, about = "YAPP application server")]
struct Cli {
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", global = true, hide_env_values = true)]
    database_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
// Parsed once at start, so the size of `Serve`'s options doesn't matter (clippy's
// large_enum_variant fires on Windows, where paths are bigger).
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Run the HTTP API and realtime gateway.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7171")]
        bind: SocketAddr,
        /// Apply pending database migrations before serving.
        #[arg(long)]
        migrate: bool,
        /// Allow plain HTTP on a non-loopback address (trusted LAN testing only).
        #[arg(long)]
        insecure_dev_allow_nonlocal: bool,
        /// Where the server keeps files people upload.
        #[arg(long, env = "YAPP_DATA_DIR", default_value = "yapp-data")]
        data_dir: PathBuf,
        /// The key that seals two-step sign-in secrets: 32 bytes, readable only by the
        /// server's user. Made at first start if missing. Back it up apart from the
        /// database: without it, accounts with two-step sign-in can't sign in. Defaults
        /// to `two-factor.key` in --data-dir.
        #[arg(long, env = "YAPP_TWO_FACTOR_KEY_FILE")]
        two_factor_key_file: Option<PathBuf>,
        /// Serve HTTPS with this certificate chain (PEM); needs --tls-key. Renewed files
        /// are picked up without a restart.
        #[arg(long, env = "YAPP_TLS_CERT", requires = "tls_key")]
        tls_cert: Option<PathBuf>,
        /// The certificate's private key (PEM).
        #[arg(long, env = "YAPP_TLS_KEY", requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// The media server clients connect to for voice audio, such as
        /// `wss://media.example.org`. With --media-api-url, --media-api-key and the
        /// secret in YAPP_MEDIA_API_SECRET (never a flag, so it stays out of process lists).
        #[arg(long, env = "YAPP_MEDIA_URL")]
        media_url: Option<String>,
        /// Where this server reaches the media server's API, such as `http://127.0.0.1:7880`.
        #[arg(long, env = "YAPP_MEDIA_API_URL")]
        media_api_url: Option<String>,
        #[arg(long, env = "YAPP_MEDIA_API_KEY")]
        media_api_key: Option<String>,
        /// A file holding Klipy's app key, for GIF search (or put the key in
        /// YAPP_KLIPY_API_KEY). Without either, there's no GIF search.
        #[arg(long, env = "YAPP_KLIPY_KEY_FILE")]
        klipy_key_file: Option<PathBuf>,
        /// How strictly GIF search filters content: off, low, medium or high.
        #[arg(long, env = "YAPP_GIF_CONTENT_FILTER", default_value = "medium")]
        gif_content_filter: String,
        /// A reverse proxy in front of this server, such as `127.0.0.1` or `10.0.0.0/8`:
        /// for connections from it, the client's address is read from X-Forwarded-For.
        /// Repeat for more, or list them in YAPP_TRUSTED_PROXIES separated by commas.
        /// Without it, the header is ignored.
        #[arg(
            long = "trusted-proxy",
            env = "YAPP_TRUSTED_PROXIES",
            value_delimiter = ','
        )]
        trusted_proxies: Vec<String>,
        /// An IPv6 range whose network assigns each device its address, such as a
        /// tailnet's `fd7a:115c:a1e0::/48`: there each address is one client for the
        /// per-address limits, instead of each /64. Repeat for more, or list them in
        /// YAPP_PER_ADDRESS_IPV6 separated by commas. Never a range where devices pick
        /// their own addresses.
        #[arg(
            long = "per-address-ipv6",
            env = "YAPP_PER_ADDRESS_IPV6",
            value_delimiter = ','
        )]
        per_address_ipv6: Vec<String>,
        /// The address people reach this server at, such as `https://chat.example.org`
        /// (or a tailnet's `https://<machine>.<tailnet>.ts.net`). Clients put it in the
        /// invite links they make; without it, a link names the address the inviter's
        /// app is connected to, which is `127.0.0.1` behind a proxy on the same machine.
        #[arg(long, env = "YAPP_PUBLIC_ORIGIN")]
        public_origin: Option<String>,
        /// The domain passkeys belong to, such as `example.org`: the name in
        /// --public-origin, or a parent of it. Choose it once: a passkey works only with
        /// the domain it was made for, so changing this later ends everyone's. Without
        /// it, or with one that doesn't fit (an error in the log), this server has no
        /// passkeys.
        #[arg(long, env = "YAPP_PASSKEY_DOMAIN")]
        passkey_domain: Option<String>,
        /// Where the invite page sends people to download the app, such as the releases
        /// page; the page adds `#macos`, `#windows` or `#linux`. Without it, the page has
        /// no download links.
        #[arg(long, env = "YAPP_DOWNLOADS_URL")]
        downloads_url: Option<String>,
        /// Development only: let apps' webhooks use plain `http://` and loopback or
        /// private addresses (a bot on this machine or network). Never on a server
        /// others use: a webhook could then reach anything this server can.
        #[arg(long)]
        dev_webhooks: bool,
        /// Switch incoming webhooks off: every webhook URL answers 503 until the server
        /// starts without it. Managing them still works (the kill switch).
        #[arg(long, env = "YAPP_NO_INCOMING_WEBHOOKS", value_parser = clap::builder::FalseyValueParser::new())]
        no_incoming_webhooks: bool,
        /// Never ask GitHub about anything: links to pull requests, issues and workflow
        /// runs stay links. Without this, a public one linked in a workspace's channel
        /// shows a card with its title and state, which this server asks
        /// api.github.com for (each workspace has its own switch too). In the
        /// environment, `1`, `true`, `yes` or `on`.
        #[arg(long, env = "YAPP_NO_LINK_CARDS", value_parser = clap::builder::FalseyValueParser::new())]
        no_link_cards: bool,
        /// Development only: ask a stand-in for GitHub's API on this machine
        /// (scripts/github-stand-in.py, `http://127.0.0.1:<port>`) instead of api.github.com.
        #[arg(long, env = "YAPP_DEV_GITHUB_API", conflicts_with = "no_link_cards")]
        dev_github_api: Option<String>,
        /// Switch on personal AI tokens and the read-only MCP server (ADR-0020): members
        /// of workspaces whose owner or admins turn AI tools on may let their own AI
        /// tool read what they can read there. Off by default. Off again, every token
        /// stops at once, without being revoked. In the environment, `1`, `true`, `yes`
        /// or `on`.
        #[arg(long, env = "YAPP_MCP", value_parser = clap::builder::FalseyValueParser::new())]
        mcp: bool,
        /// Switch on docs: pages the members of a workspace write together. Off by default.
        /// Off again, nobody gets at them, and they're there when it's on the next time. In
        /// the environment, `1`, `true`, `yes` or `on`.
        #[arg(long, env = "YAPP_DOCS", value_parser = clap::builder::FalseyValueParser::new())]
        docs: bool,
        /// Let workspace owners make sign-up links: links that create accounts on this
        /// server (beta slice 4), in workspaces an instance admin allowed with
        /// `admin allow-sign-up`. Off by default. Read whenever a link is used, so turning
        /// it off stops every such link at once, without revoking any.
        /// In the environment, `1`, `true`, `yes` or `on`; `0`, `false`, `no`, `off` or
        /// empty is off.
        #[arg(long, env = "YAPP_WORKSPACE_SIGN_UP", value_parser = clap::builder::FalseyValueParser::new())]
        workspace_sign_up: bool,
        /// The most accounts all workspaces' sign-up links make together in an hour: a
        /// ceiling for a raid from many addresses (each address is limited too). Invites
        /// made with `admin invite` don't count.
        #[arg(long, env = "YAPP_MAX_SIGN_UPS_PER_HOUR", default_value_t = 30)]
        max_sign_ups_per_hour: usize,
        /// The most accounts any one workspace's sign-up links make in an hour.
        #[arg(
            long,
            env = "YAPP_MAX_SIGN_UPS_PER_WORKSPACE_PER_HOUR",
            default_value_t = 10
        )]
        max_sign_ups_per_workspace_per_hour: usize,
        /// The most accounts this server takes, by any invite; 0 is no limit. Bots, agents and
        /// deleted accounts don't count. Whoever has an account keeps it if there are more
        /// already, and `admin create-user` makes one all the same.
        #[arg(long, env = "YAPP_MAX_ACCOUNTS", default_value_t = invites::MOST_ACCOUNTS)]
        max_accounts: u32,
        /// The most megabits a second each shared screen in a call may use, for each person who
        /// watches it: 10 is enough for 1080p, 12 for 1440p, 20 for 4K. With less than 10 it's
        /// 1080p, and coarser when much of it moves. For calls that begin from then on.
        #[arg(
            long,
            env = "YAPP_MAX_SHARE_MBIT",
            default_value_t = yapp_server::media::MOST_SHARE_MBIT,
            value_parser = clap::value_parser!(u32).range(1..)
        )]
        max_share_mbit: u32,
        /// The most crash reports one account sends in an hour (beta slice 8).
        #[arg(long, env = "YAPP_MAX_CRASH_REPORTS_PER_HOUR", default_value_t = 10)]
        max_crash_reports_per_hour: usize,
        /// The most crash reports the server takes in a day from everyone together: a
        /// bound on the disk they fill (each at most 32 KiB, kept 90 days).
        #[arg(long, env = "YAPP_MAX_CRASH_REPORTS_PER_DAY", default_value_t = 500)]
        max_crash_reports_per_day: usize,
        /// The most that games people play together send in a second, all of them, in KB: so
        /// that calls keep their share of the line. At least 1025, which is what the longest
        /// message to a full table takes.
        #[arg(
            long,
            env = "YAPP_MAX_GAMES_KB_PER_SECOND",
            default_value_t = 4096,
            value_parser = clap::value_parser!(u32).range(1025..=1_048_576)
        )]
        max_games_kb_per_second: u32,
        /// Who may register apps (bots): `everyone` signed in (the default), or
        /// `admins`, instance admins only. Registering grants nothing until a workspace's
        /// admins install the app; other developers' apps are private until shared.
        #[arg(
            long,
            env = "YAPP_APP_REGISTRATION",
            value_enum,
            default_value = "everyone"
        )]
        app_registration: AppRegistrationArg,
        /// Where to write the key that lets YAPP's own bots' process (`yapp-server bots`)
        /// in: made at each start, for the two processes alone. Its folder must exist,
        /// and only this server's user may write there (docs/self-hosting.md). Without
        /// it, this server has no official bots.
        #[arg(long, env = "YAPP_BOTS_KEY_FILE")]
        bots_key_file: Option<PathBuf>,
        /// Switch YAPP's own bots off: nobody can add one, and those added stop answering
        /// until the server starts without this. In the environment, `1`, `true`, `yes`
        /// or `on`.
        #[arg(long, env = "YAPP_NO_OFFICIAL_BOTS", value_parser = clap::builder::FalseyValueParser::new())]
        no_official_bots: bool,
    },
    /// Run YAPP's own bots beside the server on this machine, as a process of their own.
    /// They need no database, only the key the server writes at each start.
    Bots {
        /// The key file: the server's own --bots-key-file.
        #[arg(long, env = "YAPP_BOTS_KEY_FILE")]
        bots_key_file: PathBuf,
    },
    /// Insert development data (applies migrations first).
    Seed {
        #[arg(long, value_enum)]
        profile: Profile,
        /// Number of users for the `load` profile.
        #[arg(long, default_value_t = 1000)]
        users: usize,
        /// Where the `load` profile writes session tokens (mode 0600).
        #[arg(long)]
        emit_tokens: Option<PathBuf>,
    },
    /// Administrative tasks.
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum AppRegistrationArg {
    Everyone,
    Admins,
}

impl From<AppRegistrationArg> for AppRegistration {
    fn from(arg: AppRegistrationArg) -> Self {
        match arg {
            AppRegistrationArg::Everyone => AppRegistration::Everyone,
            AppRegistrationArg::Admins => AppRegistration::Admins,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Profile {
    Demo,
    Load,
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Create a user; the password is read from the first line of stdin.
    CreateUser {
        #[arg(long)]
        username: String,
        /// Make the user an instance admin (may create invites).
        #[arg(long)]
        admin: bool,
    },
    /// Make a user an instance admin, or with --revoke stop being one.
    SetAdmin {
        #[arg(long)]
        username: String,
        #[arg(long)]
        revoke: bool,
    },
    /// Let a workspace's owner make sign-up links (while the server allows them with
    /// --workspace-sign-up), or with --revoke stop letting them; that stops its live
    /// links at once.
    AllowSignUp {
        /// The workspace's id, or its name if no other workspace has it.
        #[arg(long)]
        workspace: String,
        #[arg(long)]
        revoke: bool,
    },
    /// List the crash reports apps sent (beta slice 8), one group per bug, most recently
    /// seen first; or show or delete one group.
    Crashes {
        /// Only reports from the last this long: `7d`, `24h`.
        #[arg(long)]
        since: Option<String>,
        /// Only reports from this app version.
        #[arg(long)]
        version: Option<String>,
        /// Only `panic` or `native` reports.
        #[arg(long)]
        kind: Option<String>,
        /// Print this group's newest report in full (JSON).
        #[arg(long, conflicts_with = "delete")]
        show: Option<String>,
        /// Delete every report in this group (a fixed bug).
        #[arg(long)]
        delete: Option<String>,
    },
    /// How people said their calls were ("How was the call?"): how many good and how many
    /// with bad sound, for each app version and system. Who said it isn't kept.
    CallAnswers {
        /// Only answers from the last this long: `7d`. By whole days.
        #[arg(long)]
        since: Option<String>,
    },
    /// Bar someone from making apps, or with --revoke lift the bar: every app of theirs
    /// is killed (switched off on every workspace, recorded in each) and they can't
    /// register more, so a kill can't be dodged by registering under a new id. Lifting
    /// the bar leaves their apps killed: lift each with the app's kill switch.
    BarDeveloper {
        #[arg(long)]
        username: String,
        #[arg(long)]
        revoke: bool,
    },
    /// Turn two-step sign-in off for someone who lost both their authenticator and
    /// their recovery codes. Check it's really them first: this is a way into the account.
    /// It signs them out everywhere, removes their passkeys, unlinks their agents, and ends the
    /// bots' tokens, webhook addresses and AI tokens they made, and every recovery code that
    /// wasn't used, also one you made for them.
    TwoFactorOff { username: String },
    /// Remove every passkey of someone who lost the device they're on. They sign in with
    /// their password. Devices already signed in stay so, with a passkey too: Settings ›
    /// Devices in the app signs them out.
    PasskeysOff { username: String },
    /// Take the hidden notes (place, time, camera) out of the profile pictures and banners
    /// stored before the server did so itself. Needed once; safe to stop and run again. A
    /// cleaned picture gets a new id, which apps hear of when they next connect: run it
    /// just before a restart, as the server's own user (docs/self-hosting.md).
    CleanPictures {
        /// The server's own --data-dir.
        #[arg(long, env = "YAPP_DATA_DIR", default_value = "yapp-data")]
        data_dir: PathBuf,
        /// Only count the pictures that have notes; change nothing.
        #[arg(long)]
        look_only: bool,
    },
    /// Make one recovery code for someone who has none left, and print it. It works once,
    /// for 24 hours, under "Forgot password?" in the app; the server needn't be restarted.
    /// Check it's really them first: this is a way into the account. They're told in the
    /// app that you made one, and an earlier one you made stops working.
    RecoveryCode { username: String },
    /// List the workspaces whose icon, banner or name people reported, with what they
    /// saw; or take one's icon and banner away, give it another name, or let it choose again.
    Looks {
        /// Take this workspace's icon and banner away, delete their pictures and keep it
        /// from choosing others: its id, or its name if no other workspace has it.
        #[arg(long, value_name = "WORKSPACE", conflicts_with = "allow")]
        take_away: Option<String>,
        /// Give this workspace the name --to and keep it from choosing another. Goes together
        /// with --take-away.
        #[arg(
            long,
            value_name = "WORKSPACE",
            conflicts_with = "allow",
            requires = "to"
        )]
        rename: Option<String>,
        /// The name for --rename.
        #[arg(long, value_name = "NAME", requires = "rename")]
        to: Option<String>,
        /// Let this workspace, whose look or name was taken away, choose both again.
        #[arg(long, value_name = "WORKSPACE")]
        allow: Option<String>,
        /// The server's own --data-dir, where the pictures are.
        #[arg(long, env = "YAPP_DATA_DIR", default_value = "yapp-data")]
        data_dir: PathBuf,
    },
    /// Approve a game for everyone on this server, list those approved, or take one away
    /// (docs/self-hosting.md). Look at its files, its licence, and where its pictures,
    /// sounds and fonts come from first.
    Games {
        #[command(subcommand)]
        what: GamesCommand,
        /// The server's own --data-dir, where the games are kept.
        #[arg(
            long,
            global = true,
            env = "YAPP_DATA_DIR",
            default_value = "yapp-data"
        )]
        data_dir: PathBuf,
    },
    /// Create an invite and print its link.
    Invite {
        /// Workspace that people who use the invite join: its id, or its name if no
        /// other workspace has it.
        #[arg(long)]
        workspace: Option<String>,
        /// How many accounts the invite may create.
        #[arg(long, default_value_t = invites::DEFAULT_MAX_USES)]
        uses: u32,
        /// Hours until it expires.
        #[arg(long, default_value_t = invites::DEFAULT_HOURS)]
        hours: u32,
        /// The server address people will use, for the link.
        #[arg(
            long,
            env = "YAPP_PUBLIC_ORIGIN",
            default_value = "http://127.0.0.1:7171"
        )]
        origin: String,
    },
}

#[derive(Subcommand)]
enum GamesCommand {
    /// Approve the web game in this folder: its files, with an index.html and a yapp-game.toml.
    /// One with the same name is replaced, and what people had saved in it stays.
    Add {
        #[arg(required_unless_present = "shipped", conflicts_with = "shipped")]
        folder: Option<PathBuf>,
        /// Instead of a folder: a game that comes with this server and was removed, as `chess`.
        /// It comes back, and with it the server's own updates of it.
        #[arg(long, value_name = "GAME")]
        shipped: Option<String>,
        /// Go on without the files that a web game can't use. Else they stop the adding, as a
        /// game often can't start without them.
        #[arg(long, conflicts_with = "shipped")]
        leave_out: bool,
    },
    /// List the approved games.
    List,
    /// Take a game away. What people had saved in it goes too. One that comes with this server
    /// stays away until `add --shipped`.
    Remove { name: String },
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // At `trace` the WebSocket library logs the bots' requests, their tokens included.
    let quiet = ["tungstenite=info", "tokio_tungstenite=info"];
    let filter = quiet
        .into_iter()
        .filter_map(|d| d.parse().ok())
        .fold(filter, EnvFilter::add_directive);
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

/// The official bots this program carries.
fn official_bots() -> &'static [OfficialBot] {
    // Only a build for tests or for measuring: a release has no such feature on.
    #[cfg(feature = "testing")]
    return &[yapp_official_bots::probe::PROBE];
    #[cfg(not(feature = "testing"))]
    yapp_official_bots::SHIPPED
}

/// What `two-factor-off` ends besides.
const RESET_ENDS: &str = "they're signed out on every device, their passkeys are removed, and the \
    bots' tokens, link codes, webhook addresses and AI tokens they made have ended. Their agents \
    need linking again. No recovery code of theirs works any more, whoever made it: have them save \
    new ones once they're in. They sign in with their password; to have them set a new one, make \
    them a recovery code";

fn main() -> anyhow::Result<()> {
    init_tracing();
    let cli = Cli::parse();
    if let Command::Bots { bots_key_file } = &cli.command {
        // One thread: a few idle connections, in as little memory as they can take.
        let options = yapp_official_bots::Options::default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(yapp_official_bots::run(
                official_bots(),
                bots_key_file,
                options,
            ));
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(cli))
}

/// Everything but the bots' process: it all needs the database.
async fn run(cli: Cli) -> anyhow::Result<()> {
    let url = cli
        .database_url
        .context("DATABASE_URL is not set (see docs/running.md)")?;

    match cli.command {
        Command::Serve {
            bind,
            migrate,
            insecure_dev_allow_nonlocal,
            data_dir,
            two_factor_key_file,
            tls_cert,
            tls_key,
            media_url,
            media_api_url,
            media_api_key,
            klipy_key_file,
            gif_content_filter,
            trusted_proxies,
            per_address_ipv6,
            public_origin,
            passkey_domain,
            downloads_url,
            dev_webhooks,
            no_incoming_webhooks,
            no_link_cards,
            dev_github_api,
            mcp,
            docs,
            workspace_sign_up,
            max_sign_ups_per_hour,
            max_sign_ups_per_workspace_per_hour,
            max_accounts,
            max_share_mbit,
            max_crash_reports_per_hour,
            max_crash_reports_per_day,
            max_games_kb_per_second,
            app_registration,
            bots_key_file,
            no_official_bots,
        } => {
            if mcp {
                tracing::info!("AI tools are on: workspaces may let members' AI tools read");
            }
            if dev_webhooks {
                tracing::warn!(
                    "development webhooks: apps may send to http:// and private addresses"
                );
            }
            let public_origin = config::public_origin(public_origin.as_deref())
                .context("--public-origin / YAPP_PUBLIC_ORIGIN")?;
            let downloads_url = config::downloads_url(downloads_url.as_deref())
                .context("--downloads-url / YAPP_DOWNLOADS_URL")?;
            match &public_origin {
                Some(origin) if yapp_protocol::invite::is_loopback(origin) => tracing::warn!(
                    %origin,
                    "the public origin is this machine: invite links will only work here"
                ),
                Some(origin) => tracing::info!(%origin, "invite links name this address"),
                None => {}
            }
            let passkeys = yapp_server::passkeys::Site::from_settings(
                passkey_domain.as_deref(),
                public_origin.as_deref(),
            );
            let trusted_proxies = TrustedProxies::parse(&trusted_proxies)
                .context("--trusted-proxy / YAPP_TRUSTED_PROXIES")?;
            let per_address_ipv6 = PerAddressIpv6::parse(&per_address_ipv6)
                .context("--per-address-ipv6 / YAPP_PER_ADDRESS_IPV6")?;
            if !trusted_proxies.is_empty() {
                tracing::info!(
                    ?trusted_proxies,
                    "reading client addresses from X-Forwarded-For"
                );
            }
            if !per_address_ipv6.is_empty() {
                tracing::info!(?per_address_ipv6, "limiting these IPv6 ranges per address");
            }
            let media = config::media_config(
                media_url,
                media_api_url,
                media_api_key,
                std::env::var("YAPP_MEDIA_API_SECRET").ok(),
            )?
            .map(yapp_server::media::livekit::LiveKit::new)
            .transpose()?;
            if let Some(livekit) = &media {
                // Fail closed: without revocation, someone taken out of a voice channel
                // could rejoin with a token they still hold.
                let revokes = livekit.revokes_tokens().await.context(
                    "asking the media server whether it revokes tokens (is it running?)",
                )?;
                anyhow::ensure!(
                    revokes,
                    "the media server doesn't revoke tokens: set `token_revocation: {{ enabled: true }}` \
                     in LiveKit's config (docs/self-hosting.md)"
                );
            }
            let media = media.map(|lk| {
                std::sync::Arc::new(lk) as std::sync::Arc<dyn yapp_server::app::MediaBackend>
            });
            let gifs = config::gif_config(
                klipy_key_file.as_deref(),
                std::env::var("YAPP_KLIPY_API_KEY").ok(),
                gif_content_filter,
            )?
            .map(yapp_server::gifs::klipy::Klipy::new)
            .transpose()?
            .map(|k| std::sync::Arc::new(k) as std::sync::Arc<dyn yapp_server::app::GifProvider>);
            let link_cards = config::link_cards_config(no_link_cards, dev_github_api.as_deref())
                .context("--dev-github-api")?
                .map(yapp_server::link_cards::LinkCards::new)
                .transpose()?
                .map(std::sync::Arc::new);
            let tls = match (tls_cert, tls_key) {
                (Some(cert), Some(key)) => Some(yapp_server::tls::ServerTls::load(&cert, &key)?),
                _ => None,
            };
            config::check_bind(bind, tls.is_some(), insecure_dev_allow_nonlocal)?;
            if tls.is_none() && !bind.ip().is_loopback() {
                tracing::warn!(%bind, "SERVING PLAIN HTTP ON A NON-LOOPBACK ADDRESS. Trusted LAN testing only.");
            }
            let key_file = two_factor_key_file
                .unwrap_or_else(|| data_dir.join(yapp_server::two_factor::sealed::KEY_FILE));
            let two_factor_key = yapp_server::two_factor::sealed::load_or_create(&key_file)
                .context("--two-factor-key-file / YAPP_TWO_FACTOR_KEY_FILE")?;
            let pool = db::connect(&url, 32).await?;
            if migrate {
                db::MIGRATOR.run(&pool).await?;
            } else {
                let pending = db::pending_migrations(&pool).await?;
                anyhow::ensure!(
                    pending.is_empty(),
                    "the database is missing migrations {pending:?}; \
                     run `serve --migrate` to apply them"
                );
            }
            let config = yapp_server::app::Config {
                objects_dir: data_dir.join("objects"),
                exports: yapp_server::account::export::ExportConfig {
                    dir: data_dir.join("exports"),
                    ..Default::default()
                },
                media,
                gifs,
                link_cards,
                trusted_proxies,
                per_address_ipv6,
                public_origin,
                passkeys,
                downloads_url,
                workspace_sign_up,
                workspace_sign_ups_per_hour: max_sign_ups_per_hour,
                game_tables_send: max_games_kb_per_second as usize * 1024,
                sign_ups_per_workspace_per_hour: max_sign_ups_per_workspace_per_hour,
                most_accounts: max_accounts,
                most_share_mbit: max_share_mbit,
                crash_reports_per_user: (
                    max_crash_reports_per_hour,
                    std::time::Duration::from_secs(60 * 60),
                ),
                crash_reports_per_day: max_crash_reports_per_day,
                delivery: yapp_server::apps::delivery::DeliveryConfig {
                    development: dev_webhooks,
                    ..Default::default()
                },
                two_factor_key,
                incoming_webhooks: !no_incoming_webhooks,
                app_registration: app_registration.into(),
                official_bots: OfficialBots {
                    on: !no_official_bots,
                    key_file: bots_key_file,
                    carried: OfficialBots::carrying(official_bots().iter().map(|b| b.manifest))?,
                    pages: official_bots().iter().filter_map(|b| b.page).collect(),
                },
                mcp,
                docs,
                ..Default::default()
            };
            yapp_server::app::serve(pool, bind, config, tls).await
        }
        Command::Bots { .. } => unreachable!("main runs it"),
        Command::Seed {
            profile,
            users,
            emit_tokens,
        } => {
            let pool = db::connect(&url, 4).await?;
            db::MIGRATOR.run(&pool).await?;
            let outcome = match profile {
                Profile::Demo => seed::seed_demo(&pool).await?,
                Profile::Load => {
                    let out =
                        emit_tokens.context("--emit-tokens is required for the load profile")?;
                    seed::seed_load(&pool, users, &out).await?
                }
            };
            match outcome {
                SeedOutcome::Seeded => println!("seeded"),
                SeedOutcome::AlreadySeeded => println!("already seeded"),
            }
            Ok(())
        }
        Command::Admin {
            command:
                AdminCommand::CleanPictures {
                    data_dir,
                    look_only,
                },
        } => {
            let objects = data_dir.join("objects");
            anyhow::ensure!(
                objects.is_dir(),
                "{} isn't there: is this the server's data folder?",
                objects.display()
            );
            anyhow::ensure!(
                look_only || picture_notes::are_ours(&objects)?,
                "run this as the user the server runs as, who owns {}",
                objects.display()
            );
            let pool = db::connect(&url, 2).await?;
            let store = yapp_server::storage::ObjectStore::local(objects);
            let stop = Arc::new(AtomicBool::new(false));
            let asked = stop.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    println!("stopping after this picture");
                    asked.store(true, Ordering::Relaxed);
                }
            });
            let stop = || stop.load(Ordering::Relaxed);
            let tally = picture_notes::clean_stored(&pool, &store, look_only, stop).await?;
            let what = if look_only { "have notes" } else { "cleaned" };
            println!("{} {what}, {} had none", tally.cleaned, tally.clean);
            if tally.gone > 0 {
                println!("{} changed by their owners meanwhile", tally.gone);
            }
            for (id, why) in &tally.left {
                println!("left as it is: {id} ({why})");
            }
            match tally.finished {
                0 => {}
                n if look_only => println!("{n} begun earlier, to be finished"),
                n => println!("{n} begun earlier, finished now"),
            }
            for (file, why) in &tally.undeleted {
                println!("couldn't delete the old file {file} ({why})");
            }
            if tally.stopped {
                println!("stopped: run it again for the rest");
            }
            anyhow::ensure!(
                tally.undeleted.is_empty(),
                "{} old files are still there: run it again to delete them",
                tally.undeleted.len()
            );
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::SetAdmin { username, revoke },
        } => {
            let username = Username::parse(&username)?;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            if !invites::set_instance_admin(&pool, &username, !revoke).await? {
                anyhow::bail!("no user {}", username.as_str());
            }
            let what = if revoke { "is no longer" } else { "is now" };
            println!("{} {what} an instance admin", username.as_str());
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::AllowSignUp { workspace, revoke },
        } => {
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let found = invites::workspace_for_operator(&pool, &workspace)
                .await
                .map_err(anyhow::Error::msg)?;
            if !invites::set_sign_up_allowed(&pool, found.id, !revoke).await? {
                anyhow::bail!("workspace {} is gone", found.id);
            }
            let what = if revoke { "may no longer" } else { "may now" };
            println!(
                "The owner of {:?} ({}), {}, {what} make sign-up links",
                found.name,
                found.id,
                found.owner.as_deref().unwrap_or("nobody")
            );
            Ok(())
        }
        Command::Admin {
            command:
                AdminCommand::Invite {
                    workspace,
                    uses,
                    hours,
                    origin,
                },
        } => {
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let workspace_id = match &workspace {
                Some(given) => Some(
                    invites::workspace_for_operator(&pool, given)
                        .await
                        .map_err(anyhow::Error::msg)?
                        .id,
                ),
                None => None,
            };
            let req = invites::NewInvite {
                workspace: workspace_id,
                creates_accounts: true,
                issued_as: invites::IssuedAs::Instance,
                landing: None,
                max_uses: Some(uses),
                expires_in_hours: Some(hours),
            };
            let (code, invite) = invites::create(&pool, None, &req).await?;
            println!("{}", yapp_protocol::invite::link(&origin, &code));
            eprintln!(
                "{} use(s), expires {}{}",
                invite.max_uses,
                invite
                    .expires_at
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default(),
                invite
                    .workspace_name
                    .map(|w| format!(", joins {w}"))
                    .unwrap_or_default()
            );
            Ok(())
        }
        Command::Admin {
            command:
                AdminCommand::Crashes {
                    since,
                    version,
                    kind,
                    show,
                    delete,
                },
        } => {
            use yapp_server::crash_reports;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            if let Some(fingerprint) = delete {
                let n = crash_reports::delete_group(&pool, &fingerprint).await?;
                println!("deleted {n} report(s) in {fingerprint}");
                return Ok(());
            }
            let filter = crash_reports::CrashFilter {
                since: since
                    .as_deref()
                    .map(crash_reports::parse_age)
                    .transpose()
                    .map_err(anyhow::Error::msg)?
                    .map(|age| time::OffsetDateTime::now_utc() - age),
                version,
                kind: kind
                    .as_deref()
                    .map(crash_reports::parse_kind)
                    .transpose()
                    .map_err(anyhow::Error::msg)?,
            };
            let groups = crash_reports::groups(&pool, &filter).await?;
            match show {
                Some(fingerprint) => {
                    let group = groups
                        .iter()
                        .find(|g| g.fingerprint == fingerprint)
                        .with_context(|| format!("no reports in {fingerprint}"))?;
                    print!("{}", crash_reports::show(&group.latest));
                }
                None => print!("{}", crash_reports::describe(&groups)),
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::CallAnswers { since },
        } => {
            use yapp_server::call_answers;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let age = since
                .as_deref()
                .map(yapp_server::crash_reports::parse_age)
                .transpose()
                .map_err(anyhow::Error::msg)?;
            let now = time::OffsetDateTime::now_utc();
            let tallies = call_answers::tallies(&pool, age, now).await?;
            print!("{}", call_answers::describe(&tallies));
            Ok(())
        }
        Command::Admin {
            command:
                AdminCommand::Looks {
                    take_away,
                    rename,
                    to,
                    allow,
                    data_dir,
                },
        } => {
            use yapp_server::looks::operator;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let named = async |given: &str| {
                let found = invites::workspace_for_operator(&pool, given).await;
                found.map_err(anyhow::Error::msg)
            };
            let objects = data_dir.join("objects");
            let store = yapp_server::storage::ObjectStore::local(&objects);
            if let Some(given) = allow {
                let found = named(&given).await?;
                let now = operator::allow(&pool, found.id).await?;
                print!("{}", operator::describe_now(found.id, &now, &store));
            } else if let Some(given) = take_away.as_ref().or(rename.as_ref()) {
                let look = take_away.is_some();
                let to = to.as_deref().map(WorkspaceName::parse).transpose()?;
                let found = named(given).await?;
                if let Some(other) = rename.as_ref().filter(|other| *other != given) {
                    anyhow::ensure!(
                        named(other).await?.id == found.id,
                        "--take-away and --rename name two workspaces: do one at a time"
                    );
                }
                if look {
                    anyhow::ensure!(
                        objects.is_dir(),
                        "{} isn't there: is this the server's data folder?",
                        objects.display()
                    );
                    anyhow::ensure!(
                        picture_notes::are_ours(&objects)?,
                        "run this as the user the server runs as, who owns {}",
                        objects.display()
                    );
                }
                let done = operator::change(&pool, &store, found.id, look, to.as_ref()).await?;
                print!("{}", operator::describe_now(found.id, &done.now, &store));
                for (files, what) in [
                    (&done.undeleted, "couldn't delete"),
                    (&done.missing, "wasn't there"),
                ] {
                    for picture in files {
                        let file = store.path(&picture.to_string());
                        println!("{what}: {}", file.display());
                    }
                }
                anyhow::ensure!(
                    done.undeleted.is_empty(),
                    "{} of its pictures are still on the disk: delete them yourself",
                    done.undeleted.len()
                );
                anyhow::ensure!(
                    done.missing.is_empty(),
                    "{} of its pictures had no file: if {} isn't the server's data folder, \
                     delete them in the right one yourself",
                    done.missing.len(),
                    data_dir.display()
                );
            } else {
                let waiting = operator::waiting(&pool).await?;
                print!("{}", operator::describe(&waiting, &store));
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::Games { what, data_dir },
        } => {
            use yapp_server::games::{self, operator, shipped};
            let pages: Vec<_> = official_bots().iter().filter_map(|b| b.page).collect();
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let objects = data_dir.join("objects");
            let store = yapp_server::storage::ObjectStore::local(&objects);
            if !matches!(what, GamesCommand::List) {
                anyhow::ensure!(
                    objects.is_dir(),
                    "{} isn't there: is this the server's data folder?",
                    objects.display()
                );
                anyhow::ensure!(
                    picture_notes::are_ours(&objects)?,
                    "run this as the user the server runs as, who owns {}",
                    objects.display()
                );
            }
            match what {
                GamesCommand::Add {
                    folder,
                    shipped,
                    leave_out,
                } => {
                    let no_use = match leave_out {
                        true => operator::NoUse::LeaveOut,
                        false => operator::NoUse::Refuse,
                    };
                    let from_folder = folder.is_some();
                    let added = match (folder, shipped) {
                        (Some(folder), _) => {
                            Some(operator::add(&pool, &store, &folder, no_use).await?)
                        }
                        (None, name) => {
                            let name = name.unwrap_or_default();
                            shipped::switch_on(&pool, &store, &pages, &name).await?
                        }
                    };
                    match added {
                        Some(added) if from_folder => {
                            print!("{}", operator::describe_added(&added));
                        }
                        Some(added) => println!("{} is back", added.name),
                        None => println!("it's there already"),
                    }
                }
                GamesCommand::List => {
                    print!("{}", operator::describe(&games::list(&pool).await?));
                    for app in shipped::switched_off(&pool).await? {
                        println!(
                            "switched off: the game of {app}, which comes with this server. \
                             `admin games add --shipped {}` brings it back",
                            shipped::short(&app)
                        );
                    }
                }
                GamesCommand::Remove { name } => {
                    let removed = operator::remove(&pool, &store, &pages, &name).await?;
                    let removed = removed.with_context(|| format!("no game {name:?}"))?;
                    print!("{}", operator::describe_removed(&name, &removed));
                }
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::BarDeveloper { username, revoke },
        } => {
            let username = Username::parse(&username)?;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            match yapp_server::apps::developers::bar(&pool, &username, !revoke).await? {
                None => anyhow::bail!("no user {}", username.as_str()),
                Some(_) if revoke => println!(
                    "{} may make apps again; their apps stay switched off until an instance \
                     admin lifts each kill",
                    username.as_str()
                ),
                Some(killed) => println!(
                    "{} can no longer make apps; {killed} of their apps switched off",
                    username.as_str()
                ),
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::TwoFactorOff { username },
        } => {
            let username = Username::parse(&username)?;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            match yapp_server::two_factor::turn_off_by_operator(&pool, &username).await? {
                None => anyhow::bail!("no user {}", username.as_str()),
                Some((id, true)) => println!(
                    "two-step sign-in is now off for {} ({id}); they sign in with their \
                     password alone\n{RESET_ENDS}",
                    username.as_str()
                ),
                Some((id, false)) => println!(
                    "two-step sign-in was already off for {} ({id})\n{RESET_ENDS}",
                    username.as_str()
                ),
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::PasskeysOff { username },
        } => {
            let username = Username::parse(&username)?;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            match yapp_server::passkeys::remove_all_by_operator(&pool, &username).await? {
                None => anyhow::bail!("no user {}", username.as_str()),
                Some((id, removed)) => {
                    println!("removed {removed} passkeys of {} ({id})", username.as_str());
                    println!(
                        "devices already signed in stay signed in: they can sign them out in \
                         Settings › Devices"
                    );
                }
            }
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::RecoveryCode { username },
        } => {
            let username = Username::parse(&username)?;
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let made = recovery::by_operator::make(&pool, &username).await?;
            println!("{}", describe_code(username.as_str(), &made));
            Ok(())
        }
        Command::Admin {
            command: AdminCommand::CreateUser { username, admin },
        } => {
            let username = Username::parse(&username)?;
            let mut password = String::new();
            std::io::stdin().lock().read_line(&mut password)?;
            let password = password.trim_end_matches(['\r', '\n']);
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let id = seed::create_user(&pool, &username, password).await?;
            if admin {
                invites::set_instance_admin(&pool, &username, true).await?;
            }
            let role = if admin { " (instance admin)" } else { "" };
            println!("created user {}{role} ({id})", username.as_str());
            Ok(())
        }
    }
}

/// A new recovery code, for whoever runs the server to pass on.
fn describe_code(username: &str, made: &recovery::by_operator::Made) -> String {
    let t = made.works_until;
    let mut said = format!(
        "recovery code for {username} ({}):\n\n  {}\n\nIt works once, until {} at {:02}:{:02} UTC, \
         and isn't shown again. They enter it in the app under \"Forgot password?\" and \
         choose a new password.",
        made.user,
        made.shown,
        t.date(),
        t.hour(),
        t.minute(),
    );
    if made.replaced {
        said += "\nThe code you made for them before no longer works.";
    }
    if made.signed_in_on > 0 {
        let s = if made.signed_in_on == 1 { "" } else { "s" };
        said += &format!(
            "\n{username} is still signed in on {} device{s}, and is told there that you made \
             this. Be sure it's really them who asked.",
            made.signed_in_on
        );
    }
    if made.deletion_asked {
        said += "\nThey asked for this account to be deleted; using the code keeps it.";
    }
    said
}

#[cfg(test)]
mod tests {
    use clap::{ArgAction, Command, CommandFactory};

    use super::Cli;

    /// A look and a name can be taken away at once; what contradicts itself is refused.
    #[test]
    fn a_look_and_a_name_go_together() {
        let takes = |rest: &str| {
            let line = format!("yapp-server admin looks {rest}");
            Cli::command().try_get_matches_from(line.split(' ')).is_ok()
        };
        assert!(takes("--take-away Owls --rename Owls --to Workspace"));
        assert!(takes("--rename Owls --to Workspace"));
        for refused in [
            "--rename Owls",
            "--to Workspace",
            "--allow Owls --take-away Owls",
        ] {
            assert!(!takes(refused), "{refused}");
        }
        assert!(!takes("--allow Owls --rename Owls --to Workspace"));
    }

    #[test]
    fn a_share_may_use_20_megabits_unless_told_otherwise_and_never_none() {
        let command = Cli::command();
        let serve = command.find_subcommand("serve").unwrap();
        let most = (serve.get_arguments()).find(|a| a.get_id() == "max_share_mbit");
        let most = most.unwrap();
        assert_eq!(most.get_default_values(), ["20"]);
        assert_eq!(most.get_env().unwrap(), "YAPP_MAX_SHARE_MBIT");
        let given = |mbit| {
            let of = ["yapp-server", "serve", "--max-share-mbit", mbit];
            Cli::command()
                .try_get_matches_from(of)
                .err()
                .map(|e| e.kind())
        };
        assert_eq!(given("0"), Some(clap::error::ErrorKind::ValueValidation));
        assert_ne!(given("6"), Some(clap::error::ErrorKind::ValueValidation));
    }

    #[test]
    fn a_server_takes_500_accounts_unless_told_otherwise() {
        let command = Cli::command();
        let serve = command.find_subcommand("serve").unwrap();
        let most = serve.get_arguments().find(|a| a.get_id() == "max_accounts");
        let most = most.unwrap();
        assert_eq!(most.get_default_values(), ["500"]);
        assert_eq!(most.get_env().unwrap(), "YAPP_MAX_ACCOUNTS");
    }

    /// Every switch that can be set in the environment takes `1`, as the documents say.
    #[test]
    fn a_switch_in_the_environment_takes_1() {
        fn check(command: &Command, seen: &mut usize) {
            for arg in command.get_arguments() {
                if arg.get_env().is_none() || !matches!(arg.get_action(), ArgAction::SetTrue) {
                    continue;
                }
                let mut values = arg.get_value_parser().possible_values().unwrap();
                assert!(values.any(|v| v.matches("1", false)), "{}", arg.get_id());
                *seen += 1;
            }
            for c in command.get_subcommands() {
                check(c, seen);
            }
        }
        let mut seen = 0;
        check(&Cli::command(), &mut seen);
        assert!(seen > 0);
    }
}
