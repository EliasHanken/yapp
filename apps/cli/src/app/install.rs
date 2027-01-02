//! `yapp-cli app install <workspace>`: from a bot project's folder, register its app (or
//! upload the manifest's new version), install it into the workspace approving exactly
//! what the manifest asks for, and keep the bot's token in `.yapp/bot-token`.
//!
//! Run again after changing the manifest: a higher version is uploaded, and an upgrade
//! asking for new scopes is approved (the scopes are listed first, so the person
//! running it sees what they approve). Anyone may register apps unless the server says
//! admins only (a developer who isn't an instance admin needs an id starting with their
//! username), and installing is for the workspace's owner and admins (ADR-0016): on a
//! local server, that's you.

use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use panel_helper::secrets;
use yapp_app_manifest::Manifest;
use yapp_client_core::keys::Proof;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::WorkspaceId;
use yapp_protocol::apps::{AppActionDto, AppDto, Approval};

/// The manifest's file name in a project.
pub const MANIFEST: &str = "yapp-app.toml";

/// Install the app in `project` into the workspace named `workspace`. Returns what was
/// done, a line each, to print. Never returns or prints a token or secret.
pub async fn install(
    c: &ClientHandle,
    project: &Path,
    workspace: &str,
    ask: &Asks,
) -> Result<Vec<String>> {
    let path = project.join(MANIFEST);
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "no {MANIFEST} in {}: is this a bot project?",
            project.display()
        )
    })?;
    let manifest =
        Manifest::from_toml(&text).map_err(|e| anyhow!("{} has problems:\n{e}", path.display()))?;
    let ws = workspace_named(c, workspace)?;
    let version = manifest.version().to_string();
    let mut scopes: Vec<String> = manifest.scopes().iter().map(|s| s.to_string()).collect();
    scopes.sort();
    let mut done = Vec::new();

    let app = registered(c, project, &manifest, &text, &mut done).await?;
    let approval = Approval {
        version: version.clone(),
        scopes,
        actions: (manifest.actions().iter())
            .map(|a| AppActionDto {
                id: a.id.clone(),
                title: a.title.clone(),
            })
            .collect(),
    };
    let token_file = secrets::token_file(project);
    let installed = c
        .installations(ws)
        .await?
        .into_iter()
        .find(|i| i.app_id == app.id);
    match installed {
        None => {
            done.push(approving(&approval));
            let r = ask
                .first(c, async |proof| {
                    c.install_app(ws, app.id, approval.clone(), proof).await
                })
                .await?;
            secrets::write(&token_file, &r.token)?;
            done.push(format!(
                "installed {} {version} in {workspace}; its token is in {} (only you can read it)",
                manifest.name(),
                shown(&token_file, project)
            ));
        }
        Some(i) => {
            if i.pending_upgrade
                .as_ref()
                .is_some_and(|p| p.version == version)
            {
                done.push(approving(&approval));
                c.approve_app_upgrade(i.id, approval).await?;
                done.push(format!("approved the upgrade to {version}"));
            } else {
                done.push(format!(
                    "{} is installed in {workspace}, running {}",
                    manifest.name(),
                    i.version
                ));
            }
            if !token_file.exists() {
                let r = ask
                    .first(c, async |proof| c.rotate_bot_token(i.id, proof).await)
                    .await?;
                secrets::write(&token_file, &r.token)?;
                done.push(format!(
                    "a new token is in {} (the old one stopped working)",
                    shown(&token_file, project)
                ));
            }
        }
    }
    Ok(done)
}

/// How somebody is asked that it's them, which a server may want before it makes a token.
pub struct Asks {
    pub password: fn() -> Result<String>,
    /// Their two-step code, asked for only if they have that on.
    pub code: fn() -> Result<String>,
}

impl Asks {
    /// `make` it, with what the server wants to see first.
    async fn first<T>(
        &self,
        c: &ClientHandle,
        make: impl AsyncFn(Option<Proof>) -> Result<T, ClientError>,
    ) -> Result<T> {
        if !c.server_has_keys() {
            return Ok(make(None).await?);
        }
        let password = (self.password)()?;
        let mut proof = Proof {
            password,
            code: None,
        };
        match make(Some(proof.clone())).await {
            Err(ClientError::TwoFactorRequired) => {
                proof.code = Some((self.code)()?);
                Ok(make(Some(proof)).await?)
            }
            other => Ok(other?),
        }
    }
}

/// The app as registered: registered now, or with the manifest's version uploaded if
/// it's new.
async fn registered(
    c: &ClientHandle,
    project: &Path,
    manifest: &Manifest,
    text: &str,
    done: &mut Vec<String>,
) -> Result<AppDto> {
    let id = manifest.id().as_str();
    let version = manifest.version().to_string();
    let mine = c.my_apps().await?;
    let existing = mine
        .into_iter()
        .find(|a| a.manifest["id"].as_str() == Some(id));
    match existing {
        None => {
            let r = c.register_app(text).await?;
            let secret_file = secrets::webhook_secret_file(project);
            secrets::write(&secret_file, &r.webhook_secret)?;
            done.push(format!(
                "registered {id} {version}; its webhook secret is in {}",
                shown(&secret_file, project)
            ));
            Ok(r.app)
        }
        Some(app) if app.manifest["version"].as_str() == Some(version.as_str()) => Ok(app),
        Some(app) => {
            let app = c.upload_app_version(app.id, text).await?;
            done.push(format!("uploaded {id} {version}"));
            Ok(app)
        }
    }
}

fn approving(approval: &Approval) -> String {
    let scopes = approval.scopes.join(", ");
    let line = format!("approving the scopes it asks for: {scopes}");
    if approval.actions.is_empty() {
        return line;
    }
    let named = (approval.actions.iter()).map(|a| format!("{} ({})", a.title, a.id));
    let named = named.collect::<Vec<_>>().join(", ");
    format!("{line}; and that it asks people for a yes to: {named}")
}

/// The workspace named `name` (any case) among yours.
fn workspace_named(c: &ClientHandle, name: &str) -> Result<WorkspaceId> {
    let all = c.workspaces()?;
    all.iter()
        .find(|w| w.name.eq_ignore_ascii_case(name))
        .map(|w| w.id)
        .ok_or_else(|| {
            let known: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
            anyhow!("no workspace {name:?}; yours: {}", known.join(", "))
        })
}

/// `path` relative to the project, as the person sees it.
fn shown(path: &Path, project: &Path) -> String {
    path.strip_prefix(project)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::{Value, json};
    use sqlx::PgPool;
    use yapp_client_core::{ClientConfig, ConnectionState, TokenStore};
    use yapp_server::app::{AppState, spawn};
    use yapp_server::auth::hash_password;
    use yapp_server::testing::{seed_basic_with_hash, server_pool};
    use yapp_server::two_factor::totp;

    use super::*;

    const PW: &str = "pw-app-install-123";
    const MANIFEST_TEXT: &str = "manifest = 1\nid = \"alice.hello\"\nname = \"Hello\"\n\
        version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"messages:write\"]\n";
    const ASK: Asks = Asks {
        password: || Ok(PW.to_owned()),
        code: || {
            let secret = SECRET.lock().unwrap().clone();
            let secret = totp::decode_secret(&secret.context("no code was to be asked for")?);
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            // The next one, as the last was used to turn it on.
            Ok(totp::code_at(&secret.unwrap(), now + totp::PERIOD))
        },
    };
    static SECRET: Mutex<Option<String>> = Mutex::new(None);

    /// It shows the password, and the two-step code once that's on, and says what's wrong.
    #[sqlx::test(migrations = "../server/migrations")]
    async fn installing_and_a_new_token_show_the_password(pool: PgPool) {
        seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
        let state = AppState::with_config(server_pool(&pool), Default::default());
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let origin = format!("http://{}", srv.addr);
        let (data, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let project = project.path();
        std::fs::write(project.join(MANIFEST), MANIFEST_TEXT).unwrap();
        let mut config = ClientConfig::new(origin.parse().unwrap(), data.path().to_owned());
        config.token_store = TokenStore::File;
        let c = ClientHandle::login(config, "alice", PW, None)
            .await
            .unwrap();
        let mut connected = false;
        for _ in 0..500 {
            connected = c.connection() == ConnectionState::Online
                && workspace_named(&c, "Workspace A").is_ok();
            if connected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(connected);

        let wrong = Asks {
            password: || Ok("not-alices-1".into()),
            ..ASK
        };
        let e = install(&c, project, "Workspace A", &wrong)
            .await
            .unwrap_err();
        assert!(e.to_string().to_lowercase().contains("password"), "{e}");
        let token = secrets::token_file(project);
        assert!(!token.exists());
        install(&c, project, "Workspace A", &ASK).await.unwrap();
        let first = std::fs::read_to_string(&token).unwrap();

        // Two-step sign-in is on, and the token's file is gone.
        let http = panel_helper::http::client(Duration::from_secs(10)).unwrap();
        let ask = async |bearer: &str, path: &str, body: Value| -> Value {
            let ask = http.post(format!("{origin}{path}")).bearer_auth(bearer);
            let ask = ask.header("yapp-features", "two_factor.v1");
            let ask = ask.header("content-type", "application/json");
            let r = ask.body(body.to_string()).send().await.unwrap();
            assert!(r.status().is_success(), "{path}");
            serde_json::from_slice(&r.bytes().await.unwrap()).unwrap()
        };
        let login = json!({ "username": "alice", "password": PW });
        let session = ask("", "/v1/sessions", login).await;
        let session = session["token"].as_str().unwrap();
        let two_factor = "/v1/account/two-factor";
        let setup = json!({ "password": PW });
        let setup = ask(session, &format!("{two_factor}/setup"), setup).await;
        let secret = setup["secret"].as_str().unwrap().to_owned();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let code = totp::code_at(&totp::decode_secret(&secret).unwrap(), now);
        ask(
            session,
            &format!("{two_factor}/enable"),
            json!({ "code": code }),
        )
        .await;
        *SECRET.lock().unwrap() = Some(secret);
        std::fs::remove_file(&token).unwrap();
        install(&c, project, "Workspace A", &ASK).await.unwrap();
        assert_ne!(std::fs::read_to_string(&token).unwrap(), first);

        c.shutdown().await;
    }
}
