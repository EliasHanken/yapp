//! `yapp-cli app dev`: run the bot project in this folder against a server (the CLI's
//! `--server`, a local one by default) with `cargo run`.
//!
//! The token never goes on a command line, where `ps` shows it to everyone on the
//! machine. It is in `YAPP_BOT_TOKEN` already, or in a file only you can read
//! (`YAPP_BOT_TOKEN_FILE`, else the project's `.yapp/bot-token` from `app install`);
//! the bot is handed the file's path, not its contents.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};
use url::Url;
use yapp_bot::BotToken;
use yapp_bot::api::{SERVER_ENV, TOKEN_FILE_ENV};
use yapp_bot::secret::TOKEN_ENV;

use super::{install::MANIFEST, secrets};

/// Where the bot will find its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    /// `YAPP_BOT_TOKEN`, inherited as it is.
    Env,
    /// A private file; the bot gets its path.
    File(PathBuf),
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

/// The `cargo run` that starts the bot in `project`, talking to `server`.
pub fn command(project: &Path, server: &Url, token: &TokenSource) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()));
    cmd.arg("run")
        .current_dir(project)
        .env(SERVER_ENV, server.as_str().trim_end_matches('/'));
    if let TokenSource::File(file) = token {
        cmd.env(TOKEN_FILE_ENV, file).env_remove(TOKEN_ENV);
    }
    if std::env::var_os("RUST_LOG").is_none() {
        cmd.env("RUST_LOG", "info");
    }
    cmd
}

/// Run the bot in `project` until it stops or Ctrl-C.
pub async fn run(project: &Path, server: &Url) -> Result<ExitCode> {
    if let Some(start) = webhook_bot_start(project) {
        bail!(
            "`app dev` runs Rust bots for now; start this one with `{start}`, with its \
             webhook pointed at it (see README.md)"
        );
    }
    if !project.join(MANIFEST).is_file() || !project.join("Cargo.toml").is_file() {
        bail!(
            "{} isn't a bot project (no {MANIFEST} and Cargo.toml); make one with \
             `yapp-cli app new <name>`",
            project.display()
        );
    }
    let env_token = std::env::var(TOKEN_ENV).ok();
    let env_file = std::env::var_os(TOKEN_FILE_ENV).map(PathBuf::from);
    let token = token_source(project, env_token.as_deref(), env_file.as_deref())?;
    eprintln!("running the bot against {server} (Ctrl-C stops it)");
    let mut child = command(project, server, &token)
        .spawn()
        .context("starting `cargo run`: is Rust installed?")?;
    let status = tokio::select! {
        status = child.wait() => status?,
        // The bot gets the Ctrl-C too; wait for it to finish.
        _ = tokio::signal::ctrl_c() => child.wait().await?,
    };
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        None => ExitCode::FAILURE,
    })
}

/// How to start the TypeScript or Python template's bot in `project`, if it's one.
fn webhook_bot_start(project: &Path) -> Option<&'static str> {
    if project.join("Cargo.toml").is_file() {
        None
    } else if project.join("bot.ts").is_file() {
        Some("node bot.ts")
    } else if project.join("bot.py").is_file() {
        Some("python3 bot.py")
    } else {
        None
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
    fn a_webhook_bot_is_told_how_to_start() {
        let p = project("start");
        assert_eq!(webhook_bot_start(&p), None);
        std::fs::write(p.join("bot.py"), "").unwrap();
        assert_eq!(webhook_bot_start(&p), Some("python3 bot.py"));
        std::fs::write(p.join("bot.ts"), "").unwrap();
        assert_eq!(webhook_bot_start(&p), Some("node bot.ts"));
        std::fs::write(p.join("Cargo.toml"), "").unwrap();
        assert_eq!(webhook_bot_start(&p), None, "a Rust project runs as before");
        std::fs::remove_dir_all(p).unwrap();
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

    #[test]
    fn the_bot_gets_the_server_and_the_token_files_path_never_the_token() {
        let p = project("cmd");
        let server = Url::parse("http://127.0.0.1:7292/").unwrap();
        let cmd = command(
            &p,
            &server,
            &TokenSource::File(PathBuf::from("/x/.yapp/bot-token")),
        );
        let cmd = cmd.as_std();
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["run"], "nothing secret in the arguments");
        let env: Vec<_> = cmd.get_envs().collect();
        assert!(env.contains(&(
            "YAPP_SERVER".as_ref(),
            Some("http://127.0.0.1:7292".as_ref())
        )));
        assert!(env.contains(&(
            "YAPP_BOT_TOKEN_FILE".as_ref(),
            Some("/x/.yapp/bot-token".as_ref())
        )));
        std::fs::remove_dir_all(p).unwrap();
    }
}
