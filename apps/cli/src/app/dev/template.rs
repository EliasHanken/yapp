//! Which template a bot project is, and the command that starts its bot with its
//! settings in the environment (never as flags: `ps` shows flags to everyone on the
//! machine).

use std::path::{Path, PathBuf};

use url::Url;
use yapp_bot::api::{SERVER_ENV, TOKEN_FILE_ENV};
use yapp_bot::secret::TOKEN_ENV;

use super::TokenSource;

/// The environment variable the webhook templates read their secret from, and the one
/// naming a file that holds it.
pub const WEBHOOK_SECRET_ENV: &str = "YAPP_WEBHOOK_SECRET";
pub const WEBHOOK_SECRET_FILE_ENV: &str = "YAPP_WEBHOOK_SECRET_FILE";

/// A bot project, by the file that marks its template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    /// `Cargo.toml`: on the `yapp-bot` SDK, through the bot gateway.
    Rust,
    /// `package.json`: a webhook handler for Node.
    TypeScript,
    /// `bot.py`: a webhook handler on Python's standard library.
    Python,
}

impl Template {
    /// The template of the project in `project`, if it's one.
    pub fn detect(project: &Path) -> Option<Template> {
        if project.join("Cargo.toml").is_file() {
            Some(Template::Rust)
        } else if project.join("package.json").is_file() {
            Some(Template::TypeScript)
        } else if project.join("bot.py").is_file() {
            Some(Template::Python)
        } else {
            None
        }
    }

    /// Its name, as people say it.
    pub fn name(self) -> &'static str {
        match self {
            Template::Rust => "Rust",
            Template::TypeScript => "TypeScript",
            Template::Python => "Python",
        }
    }

    /// Whether its bot takes events as webhooks, which `app dev` forwards from the
    /// gateway.
    pub fn takes_webhooks(self) -> bool {
        self != Template::Rust
    }

    /// The program and arguments that start it, none of them secret.
    fn program(self) -> (std::ffi::OsString, &'static [&'static str]) {
        match self {
            Template::Rust => (
                std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
                &["run"],
            ),
            Template::TypeScript => ("node".into(), &["bot.ts"]),
            // Windows' installer puts `python` on the PATH, not `python3`.
            Template::Python if cfg!(windows) => ("python".into(), &["bot.py"]),
            Template::Python => ("python3".into(), &["bot.py"]),
        }
    }

    /// What it takes to install what runs it, for an error when it won't start.
    pub fn runtime(self) -> &'static str {
        match self {
            Template::Rust => "Rust (cargo)",
            Template::TypeScript => "Node 22.18 or newer",
            Template::Python => "Python 3.9 or newer",
        }
    }
}

/// Where a webhook bot finds its secret, and where it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Webhook {
    /// `None`: it's in `YAPP_WEBHOOK_SECRET` already, inherited as it is.
    pub secret_file: Option<PathBuf>,
    pub port: u16,
    /// What it answers `app dev`'s check with ([`super::forwarder::Forwarder::listener`]).
    pub nonce: String,
}

/// The command that starts `template`'s bot in `project`, talking to the bot API at
/// `api` (the pass-through), with its token from `token` and, for a webhook bot, its
/// secret and port from `webhook`.
pub fn command(
    template: Template,
    project: &Path,
    api: &Url,
    token: &TokenSource,
    webhook: Option<&Webhook>,
) -> tokio::process::Command {
    let (program, args) = template.program();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(project)
        // The prompt reads the terminal; the bot doesn't.
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .env(SERVER_ENV, api.as_str().trim_end_matches('/'));
    if let TokenSource::File(file) = token {
        cmd.env(TOKEN_FILE_ENV, file).env_remove(TOKEN_ENV);
    }
    if let Some(webhook) = webhook {
        if let Some(file) = &webhook.secret_file {
            cmd.env(WEBHOOK_SECRET_FILE_ENV, file)
                .env_remove(WEBHOOK_SECRET_ENV);
        }
        cmd.env("HOST", "127.0.0.1")
            .env("PORT", webhook.port.to_string())
            .env(super::forwarder::NONCE_ENV, &webhook.nonce);
    }
    if template == Template::Rust && std::env::var_os("RUST_LOG").is_none() {
        cmd.env("RUST_LOG", "info");
    }
    cmd
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    fn project(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("yapp-cli-tpl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn each_template_is_known_by_its_file() {
        let p = project("detect");
        assert_eq!(Template::detect(&p), None);
        std::fs::write(p.join("bot.py"), "").unwrap();
        assert_eq!(Template::detect(&p), Some(Template::Python));
        std::fs::write(p.join("package.json"), "{}").unwrap();
        assert_eq!(Template::detect(&p), Some(Template::TypeScript));
        std::fs::write(p.join("Cargo.toml"), "").unwrap();
        assert_eq!(Template::detect(&p), Some(Template::Rust));
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn the_templates_made_by_app_new_are_detected() {
        use crate::app::scaffold::{Sdk, Template as New, new_project};
        let id = yapp_app_manifest::ManifestId::parse("alice.detect").unwrap();
        for (made, want) in [
            (New::Rust(Sdk::Path(PathBuf::from("/sdk"))), Template::Rust),
            (New::TypeScript, Template::TypeScript),
            (New::Python, Template::Python),
        ] {
            let dir = project(&format!("made-{}", want.name()));
            std::fs::remove_dir_all(&dir).unwrap();
            new_project(&dir, "detect", &id, &made).unwrap();
            assert_eq!(Template::detect(&dir), Some(want));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    fn envs(cmd: &tokio::process::Command) -> Vec<(String, Option<String>)> {
        cmd.as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    #[test]
    fn a_webhook_bot_gets_its_settings_in_the_environment_never_as_flags() {
        let p = project("cmd");
        let api = Url::parse("http://127.0.0.1:50123/").unwrap();
        let webhook = Webhook {
            secret_file: Some(PathBuf::from("/p/.yapp/webhook-secret")),
            port: 50124,
            nonce: "n0nce".into(),
        };
        let token = TokenSource::File(PathBuf::from("/p/.yapp/bot-token"));
        for template in [Template::TypeScript, Template::Python] {
            let cmd = command(template, &p, &api, &token, Some(&webhook));
            let args: Vec<&OsStr> = cmd.as_std().get_args().collect();
            assert_eq!(args.len(), 1, "only the script: {args:?}");
            assert!(args[0] == "bot.ts" || args[0] == "bot.py");
            let env = envs(&cmd);
            for want in [
                ("YAPP_SERVER", "http://127.0.0.1:50123"),
                ("YAPP_BOT_TOKEN_FILE", "/p/.yapp/bot-token"),
                ("YAPP_WEBHOOK_SECRET_FILE", "/p/.yapp/webhook-secret"),
                ("HOST", "127.0.0.1"),
                ("PORT", "50124"),
                ("YAPP_DEV_NONCE", "n0nce"),
            ] {
                assert!(
                    env.contains(&(want.0.to_owned(), Some(want.1.to_owned()))),
                    "{want:?} in {env:?}"
                );
            }
            assert!(env.contains(&("YAPP_BOT_TOKEN".to_owned(), None)));
            assert!(env.contains(&("YAPP_WEBHOOK_SECRET".to_owned(), None)));
        }
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn secrets_already_in_the_environment_are_inherited_as_they_are() {
        let p = project("inherit");
        let api = Url::parse("http://127.0.0.1:50123").unwrap();
        let webhook = Webhook {
            secret_file: None,
            port: 1,
            nonce: "n".into(),
        };
        let cmd = command(
            Template::Python,
            &p,
            &api,
            &TokenSource::Env,
            Some(&webhook),
        );
        let env = envs(&cmd);
        assert!(
            !env.iter()
                .any(|(k, _)| k.starts_with("YAPP_BOT_TOKEN") || k.starts_with("YAPP_WEBHOOK")),
            "left alone: {env:?}"
        );
        std::fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn a_rust_bot_runs_with_cargo_and_the_pass_through() {
        let p = project("rust");
        let api = Url::parse("http://127.0.0.1:50123/").unwrap();
        let cmd = command(
            Template::Rust,
            &p,
            &api,
            &TokenSource::File(PathBuf::from("/x/.yapp/bot-token")),
            None,
        );
        let args: Vec<&OsStr> = cmd.as_std().get_args().collect();
        assert_eq!(args, ["run"], "nothing secret in the arguments");
        let env = envs(&cmd);
        assert!(env.contains(&(
            "YAPP_SERVER".to_owned(),
            Some("http://127.0.0.1:50123".to_owned())
        )));
        assert!(env.contains(&(
            "YAPP_BOT_TOKEN_FILE".to_owned(),
            Some("/x/.yapp/bot-token".to_owned())
        )));
        assert!(!env.iter().any(|(k, _)| k == "PORT"));
        std::fs::remove_dir_all(p).unwrap();
    }
}
