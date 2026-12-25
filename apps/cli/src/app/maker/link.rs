//! The link between this folder and an app: a code from the maker's page is traded for the
//! app's token, once. The token is kept in `.yapp/bot-token`, and what it belongs to in
//! `.yapp/link.toml`. The code is never kept.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use url::Url;
use yapp_bot::{BotToken, Client};
use yapp_domain::{InstallationId, UserId, without_hidden_characters};
use yapp_protocol::http::ErrorBody;

use crate::app::{dev, secrets};

const PATIENCE: Duration = Duration::from_secs(20);
/// The most the server takes for this computer's name.
const NAME_CHARS: usize = 40;
const NEW_CODE: &str = "Get a new code in YAPP.";
/// What's in the names of folders that go to other computers too.
const SYNCED: [&str; 9] = [
    "dropbox",
    "onedrive",
    "google drive",
    "googledrive",
    "cloudstorage",
    "mobile documents",
    "icloud",
    "nextcloud",
    "syncthing",
];

/// What a folder is linked to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub server: Url,
    pub installation_id: InstallationId,
    /// The app's name.
    pub name: String,
    /// Who made it, and the code.
    pub maker: UserId,
}

/// `POST /v1/app-links`.
#[derive(Serialize)]
struct Trade<'a> {
    code: &'a str,
    computer: &'a str,
}

/// What a code is good for. No `Debug`: it holds the token.
#[derive(Deserialize)]
struct Traded {
    token: String,
    installation_id: InstallationId,
    name: String,
    maker: UserId,
}

/// A folder with a panel's program, held by this helper alone.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    /// Let go when the helper ends, however it does.
    _held: File,
}

impl Folder {
    /// Hold `path`. It has to be a place where a token can be kept.
    pub fn hold(path: &Path) -> Result<Folder> {
        secrets::create_private_dir(&secrets::dir(path))?;
        let held = secrets::dir(path).join("running");
        let mut how = File::options();
        let held = how.create(true).truncate(false).write(true).open(&held);
        let held = held.with_context(|| format!("Can't write in {}", path.display()))?;
        match held.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                bail!("The panel in this folder is running already, in another window.")
            }
            Err(TryLockError::Error(e)) => {
                return Err(e).context("Can't tell whether this folder's panel is running already");
            }
        }
        Ok(Folder {
            path: path.to_owned(),
            _held: held,
        })
    }

    /// What it's linked to, if it is.
    pub fn link(&self) -> Result<Option<Link>> {
        of(&self.path)
    }

    /// The app of `link`, as this folder's token opens it.
    pub fn client(&self, link: &Link) -> Result<Client> {
        let token = BotToken::from_file(&secrets::token_file(&self.path))?;
        Ok(Client::new(link.server.as_str(), token)?)
    }

    /// Whether its link still works, as far as can be told.
    pub async fn may_still_work(&self, link: &Link) -> bool {
        match self.client(link) {
            Ok(client) => !is_refused(client.me().await.err().as_ref()),
            Err(_) => false,
        }
    }

    /// Trade `code` for the token of an app on `server`, and keep it here.
    pub async fn link_to(&self, server: &Url, code: &str) -> Result<Link> {
        let code = readable(code)?;
        may_carry_a_code(server)?;
        self.can_keep_a_token()?;
        let Traded {
            token,
            installation_id,
            name,
            maker,
        } = trade(server, &code).await?;
        let token = BotToken::new(token).context("The server gave a token that can't be used")?;
        let link = Link {
            server: server.clone(),
            installation_id,
            name,
            maker,
        };
        secrets::write(&secrets::token_file(&self.path), token.expose())?;
        secrets::write(&link_file(&self.path), &toml::to_string(&link)?)?;
        // The link is made: this is no reason to stop.
        let _ = self.keep_out_of_git();
        Ok(link)
    }

    /// Try it before the code is spent: written, and read back as the token will be.
    fn can_keep_a_token(&self) -> Result<()> {
        let trial = secrets::dir(&self.path).join("trial");
        let kept = secrets::write(&trial, "yapp_b_only-a-trial")
            .and_then(|()| Ok(BotToken::from_file(&trial)?));
        let _ = std::fs::remove_file(&trial);
        kept.map(drop).context(
            "This folder can't keep the panel's secret. Move it to another place, such as your \
             home folder",
        )
    }

    fn keep_out_of_git(&self) -> std::io::Result<()> {
        let file = self.path.join(".gitignore");
        let mut text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        if (text.lines()).any(|line| line.trim().trim_matches('/') == ".yapp") {
            return Ok(());
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("/.yapp/\n");
        std::fs::write(file, text)
    }

    /// It looks as if others or other computers get this folder's files too.
    pub fn looks_shared(&self) -> bool {
        let path = std::path::absolute(&self.path).unwrap_or_else(|_| self.path.clone());
        let path = path.to_string_lossy().to_lowercase();
        path.starts_with(r"\\") || SYNCED.iter().any(|name| path.contains(name))
    }
}

fn link_file(folder: &Path) -> PathBuf {
    secrets::dir(folder).join("link.toml")
}

/// What `folder` is linked to, if it is.
pub fn of(folder: &Path) -> Result<Option<Link>> {
    let file = link_file(folder);
    match std::fs::read_to_string(&file) {
        Ok(text) => {
            let link = toml::from_str(&text);
            link.map(Some)
                .map_err(|_| anyhow!("Can't read {}. {NEW_CODE}", file.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't read {}", file.display())),
    }
}

/// The server doesn't take this token.
pub fn is_refused(e: Option<&yapp_bot::Error>) -> bool {
    match e {
        Some(yapp_bot::Error::TokenRefused(_)) => true,
        Some(yapp_bot::Error::Api { status, .. }) => *status == 401,
        _ => false,
    }
}

/// What to say when a token isn't taken: only what's sure.
pub fn no_longer_linked(name: &str) -> String {
    format!(
        "This computer isn't linked to {name} any more. Someone linked another one, or removed \
         the app. {NEW_CODE}"
    )
}

/// `code` without what people put between its letters. A slip is told before it costs one of
/// the few tries.
fn readable(code: &str) -> Result<String> {
    let code: String = (code.chars())
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if code.len() != 8 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("That isn't a whole code. It has 8 letters and digits, like K7QM-4M2B.");
    }
    Ok(code)
}

/// A code is as good as the token for ten minutes, so it doesn't cross a network in the open.
fn may_carry_a_code(server: &Url) -> Result<()> {
    if server.scheme() == "https" || yapp_client_core::server_address::is_this_computer(server) {
        return Ok(());
    }
    bail!("The server's address has to start with https://. Copy the line from YAPP again.")
}

async fn trade(server: &Url, code: &str) -> Result<Traded> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|()| anyhow!("That server address can't be used."))?
        .pop_if_empty()
        .extend(["v1", "app-links"]);
    let computer = this_computer();
    let asked = serde_json::to_string(&Trade {
        code,
        computer: &computer,
    })?;
    let request = dev::http_client(PATIENCE)?
        .post(url)
        .header("content-type", "application/json")
        .body(asked);
    let answer = request.send().await.map_err(|e| {
        let sure = match e.is_connect() {
            true => "Your code is still good: try it again.",
            false => "If your code doesn't work any more, get a new one in YAPP.",
        };
        anyhow!("Can't reach {}. {sure}", crate::shown(server))
    })?;
    let status = answer.status().as_u16();
    let wait = answer.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.parse::<u64>().ok());
    let body = answer.bytes().await.unwrap_or_default();
    if status == 200 || status == 201 {
        return serde_json::from_slice(&body)
            .map_err(|_| anyhow!("Can't read the server's answer. {NEW_CODE}"));
    }
    let said = serde_json::from_slice::<ErrorBody>(&body).map(|body| body.error.message);
    Err(match (status, said) {
        (300..400, _) => {
            anyhow!("This server has moved. Copy the line from YAPP again.")
        }
        (429, said) => {
            let said = said.unwrap_or_else(|_| "Too many tries".to_owned());
            let minutes = wait.unwrap_or(60).div_ceil(60);
            let said = said.trim_end_matches('.');
            anyhow!("{said}. Wait {minutes} min and try again.")
        }
        (_, Ok(said)) => anyhow!("{said}"),
        (404, Err(_)) => anyhow!("This server can't link panels yet. It needs an update."),
        (status, Err(_)) => anyhow!("The server couldn't link this folder ({status}). {NEW_CODE}"),
    })
}

/// This computer's name, for whoever made the panel: which one keeps it going.
fn this_computer() -> String {
    let name = whoami::hostname().unwrap_or_default();
    fitting_name(name.strip_suffix(".local").unwrap_or(&name))
}

fn fitting_name(name: &str) -> String {
    let name = without_hidden_characters(name).replace(char::is_control, "");
    let name: String = name.trim().chars().take(NAME_CHARS).collect();
    match name.trim_end() {
        "" => "A computer".to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;

    use super::*;

    const CODE: &str = "K7QM-4M2B";
    const GOOD: &str = r#"{"token": "yapp_b_fine", "installation_id":
        "0193f7a0-0000-7000-8000-000000000001", "name": "Thursday",
        "maker": "0193f7a0-0000-7000-8000-000000000002"}"#;

    /// A server that answers the trade with this, and what it was asked.
    async fn pretend(status: u16, body: &'static str) -> (Url, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&asked);
        let answer = move |body_in: String| {
            told.lock().unwrap().push(body_in);
            let mut headers = HeaderMap::new();
            headers.insert("retry-after", "90".parse().unwrap());
            headers.insert("location", "/v1/app-links".parse().unwrap());
            async move { (StatusCode::from_u16(status).unwrap(), headers, body) }
        };
        let app = Router::new().route("/yapp/v1/app-links", post(answer));
        let at = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}/yapp/", at.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(at, app).await });
        (Url::parse(&server).unwrap(), asked)
    }

    #[tokio::test]
    async fn a_code_is_traded_once_and_the_token_kept_for_its_owner() {
        let (server, asked) = pretend(200, GOOD).await;
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(".gitignore"), "*.pyc").unwrap();
        let held = Folder::hold(folder.path()).unwrap();
        assert_eq!(held.link().unwrap(), None);
        let link = held.link_to(&server, "k7qm 4m2b").await.unwrap();
        assert_eq!((link.name.as_str(), &link.server), ("Thursday", &server));

        let asked: serde_json::Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked["code"], "k7qm4m2b");
        let computer = asked["computer"].as_str().unwrap().chars().count();
        assert!((1..=NAME_CHARS).contains(&computer));

        assert_eq!(held.link().unwrap(), Some(link.clone()));
        held.client(&link).unwrap();
        let read = |file: &str| std::fs::read_to_string(folder.path().join(file)).unwrap();
        assert_eq!(read(".gitignore"), "*.pyc\n/.yapp/\n");
        let kept = read(".yapp/link.toml").to_lowercase();
        assert!(
            !kept.contains("yapp_b_") && !kept.contains("k7qm"),
            "{kept}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let token = std::fs::metadata(folder.path().join(".yapp/bot-token")).unwrap();
            assert_eq!(token.permissions().mode() & 0o777, 0o600);
        }
        // Once is enough.
        held.link_to(&server, CODE).await.unwrap();
        assert_eq!(read(".gitignore"), "*.pyc\n/.yapp/\n");
    }

    #[tokio::test]
    async fn what_the_server_says_is_said_and_nothing_is_kept() {
        const NO: &str =
            r#"{"error": {"code": "not_found", "message": "This code gives nothing."}}"#;
        let answers = [
            (404, NO, "This code gives nothing."),
            (404, "", "needs an update"),
            (429, NO, "nothing. Wait 2 min"),
            (308, "", "has moved"),
            (500, "", "(500)"),
            (200, "{}", "Can't read"),
        ];
        for (status, body, words) in answers {
            let (server, asked) = pretend(status, body).await;
            let folder = tempfile::tempdir().unwrap();
            let held = Folder::hold(folder.path()).unwrap();
            let e = held.link_to(&server, CODE).await.unwrap_err().to_string();
            assert!(e.contains(words), "{status}: {e}");
            assert!(!e.to_lowercase().contains("k7qm"), "{e}");
            assert_eq!(
                asked.lock().unwrap().len(),
                1,
                "{status}: asked once, no redirect"
            );
            assert!(!folder.path().join(".yapp/bot-token").exists());
            assert_eq!(held.link().unwrap(), None);
        }
    }

    /// Each of these is told before anything is sent.
    #[tokio::test]
    async fn a_mistake_here_doesnt_cost_the_code() {
        let (server, asked) = pretend(200, GOOD).await;
        let folder = tempfile::tempdir().unwrap();
        let held = Folder::hold(folder.path()).unwrap();
        for code in ["", "K7QM", "K7QM-4M2B-", "K7QM-4M2BB", "K7QM/4M2B"] {
            let whole = code.len() == 10 && code.ends_with('-');
            assert_eq!(held.link_to(&server, code).await.is_ok(), whole, "{code}");
        }
        assert_eq!(asked.lock().unwrap().len(), 1);
        let open = Url::parse("http://yapp.example").unwrap();
        let e = held.link_to(&open, CODE).await.unwrap_err().to_string();
        assert!(e.contains("https://"), "{e}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let dir = folder.path().join(".yapp");
            std::fs::create_dir(dir.join("trial")).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            let e = held.link_to(&server, CODE).await.unwrap_err().to_string();
            assert!(e.contains("can't keep the panel's secret"), "{e}");
            assert_eq!(asked.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn a_computers_name_fits_and_is_never_empty() {
        assert_eq!(fitting_name("ADA-LAPTOP"), "ADA-LAPTOP");
        assert_eq!(fitting_name(&"é".repeat(60)).chars().count(), NAME_CHARS);
        assert_eq!(fitting_name(" a\u{7}\u{200b}b "), "ab");
        assert_eq!(fitting_name("\n"), "A computer");
    }

    #[test]
    fn a_synced_folder_is_noticed() {
        let shared = |path: &str| {
            let _held = tempfile::tempfile().unwrap();
            let path = PathBuf::from(path);
            Folder { path, _held }.looks_shared()
        };
        assert!(shared(
            "/Users/ada/Library/CloudStorage/GoogleDrive-ada/panel"
        ));
        assert!(shared("/home/ada/Dropbox/panel"));
        assert!(!shared("/home/ada/panels/thursday"));
    }
}
