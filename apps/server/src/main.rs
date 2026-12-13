//! `yapp-server` command line.

use std::io::BufRead as _;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context as _;
use clap::{Parser, Subcommand, ValueEnum};
use yapp_domain::Username;
use yapp_server::seed::{self, SeedOutcome};
use yapp_server::{config, db};

#[derive(Parser)]
#[command(
    name = "yapp-server",
    version,
    about = "YAPP application server (M0, local development only)"
)]
struct Cli {
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", global = true, hide_env_values = true)]
    database_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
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
    },
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let cli = Cli::parse();
    let url = cli
        .database_url
        .context("DATABASE_URL is not set (see docs/running.md)")?;

    match cli.command {
        Command::Serve {
            bind,
            migrate,
            insecure_dev_allow_nonlocal,
        } => {
            config::check_bind(bind, insecure_dev_allow_nonlocal)?;
            if insecure_dev_allow_nonlocal && !bind.ip().is_loopback() {
                tracing::warn!(%bind, "SERVING PLAIN HTTP ON A NON-LOOPBACK ADDRESS. Trusted LAN testing only.");
            }
            let pool = db::connect(&url, 32).await?;
            if migrate {
                db::MIGRATOR.run(&pool).await?;
            }
            yapp_server::app::serve(pool, bind).await
        }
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
            command: AdminCommand::CreateUser { username },
        } => {
            let username = Username::parse(&username)?;
            let mut password = String::new();
            std::io::stdin().lock().read_line(&mut password)?;
            let password = password.trim_end_matches(['\r', '\n']);
            let pool = db::connect(&url, 2).await?;
            db::MIGRATOR.run(&pool).await?;
            let id = seed::create_user(&pool, &username, password).await?;
            println!("created user {} ({id})", username.as_str());
            Ok(())
        }
    }
}
