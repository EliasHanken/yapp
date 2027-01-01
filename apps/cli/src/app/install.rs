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
use yapp_client_core::ClientHandle;
use yapp_domain::WorkspaceId;
use yapp_protocol::apps::{AppActionDto, AppDto, Approval};

/// The manifest's file name in a project.
pub const MANIFEST: &str = "yapp-app.toml";

/// Install the app in `project` into the workspace named `workspace`. Returns what was
/// done, a line each, to print. Never returns or prints a token or secret.
pub async fn install(c: &ClientHandle, project: &Path, workspace: &str) -> Result<Vec<String>> {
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
            let r = c.install_app(ws, app.id, approval).await?;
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
                let r = c.rotate_bot_token(i.id).await?;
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
