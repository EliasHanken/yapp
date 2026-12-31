//! The link between this folder and an app: a code from the maker's page is traded for the
//! app's token, once. The token is kept in `.yapp/bot-token`, and what it belongs to in
//! `.yapp/link.toml`. The code is never kept.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;
use yapp_bot::{BotToken, Client};
use yapp_domain::{InstallationId, UserId};
use yapp_protocol::http::{ErrorBody, ErrorCode};
use yapp_protocol::making::{TradeCodeRequest, TradeCodeResponse};

use crate::computer::Computer;
use crate::{http, secrets};

const PATIENCE: Duration = Duration::from_secs(20);
/// The most the server's answer may be.
const ANSWER_BYTES: usize = 64 * 1024;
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
    /// Where the code was used, for people to read.
    pub computer: String,
    /// The same, to be sure of it. A folder that came from elsewhere may be somebody else's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_id: Option<Uuid>,
}

/// A folder with a panel's program, held by this helper alone.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    here: Computer,
    /// Let go when the helper ends, however it does.
    _held: File,
}

impl Folder {
    /// Hold `path` on the computer `here`. It has to be a place where a token can be kept.
    pub fn hold(path: &Path, here: Computer) -> Result<Folder> {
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
            here,
            _held: held,
        })
    }

    /// What it's linked to, if it is.
    pub fn link(&self) -> Result<Option<Link>> {
        of(&self.path)
    }

    /// Whether `link` was made on this computer.
    pub fn is_from_here(&self, link: &Link) -> bool {
        link.computer_id.is_some() && link.computer_id == self.here.id
    }

    /// The app of `link`, as this folder's token opens it.
    pub fn client(&self, link: &Link) -> Result<Client> {
        may_carry_a_secret(&link.server)?;
        let token = BotToken::from_file(&secrets::token_file(&self.path))?;
        Ok(Client::new(link.server.as_str(), token)?)
    }

    /// Whether its link still works, as far as can be told.
    pub async fn may_still_work(&self, link: &Link) -> bool {
        match self.client(link) {
            Ok(client) => !client.me().await.is_err_and(|e| is_unknown(&e)),
            Err(_) => false,
        }
    }

    /// Trade `code` for the token of an app on `server`, and keep it here.
    pub async fn link_to(&self, server: &Url, code: &str) -> Result<Link> {
        let code = readable(code)?;
        may_carry_a_secret(server)?;
        self.can_keep_a_token()?;
        let TradeCodeResponse {
            token,
            installation_id,
            name,
            maker,
        } = trade(server, &code, &self.here.name).await?;
        let token = BotToken::new(token).context("The server gave a token that can't be used")?;
        let link = Link {
            server: server.clone(),
            installation_id,
            name,
            maker,
            computer: self.here.name.clone(),
            computer_id: self.here.id,
        };
        secrets::write(&secrets::token_file(&self.path), token.expose())?;
        self.keep(&link)?;
        Ok(link)
    }

    fn keep(&self, link: &Link) -> Result<()> {
        secrets::write(&link_file(&self.path), &toml::to_string(link)?)
    }

    /// Go on with `link` on this computer, though it was made on another.
    pub fn bring_here(&self, link: Link) -> Result<()> {
        self.keep(&Link {
            computer: self.here.name.clone(),
            computer_id: self.here.id,
            ..link
        })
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

/// The server doesn't take this token, or not while the app is switched off.
pub fn is_refused(e: &yapp_bot::Error) -> bool {
    is_unknown(e) || is_switched_off(e) || matches!(e, yapp_bot::Error::TokenRefused(_))
}

/// The server doesn't know this token (any more).
pub fn is_unknown(e: &yapp_bot::Error) -> bool {
    matches!(e, yapp_bot::Error::Api { status: 401, .. })
}

/// The app is there but switched off, so its token may work again.
pub fn is_switched_off(e: &yapp_bot::Error) -> bool {
    e.is(ErrorCode::AppDisabled)
}

/// What to say when a token isn't taken: only what's sure.
pub fn no_longer_linked(name: &str) -> String {
    format!(
        "This computer isn't linked to {name} any more. Someone linked another one, or removed \
         the app. {NEW_CODE}"
    )
}

/// Nothing was linked here.
pub fn not_linked() -> anyhow::Error {
    anyhow!(
        "This folder isn't linked to a panel yet. Copy the line with --link from YAPP and run it \
         here."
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

/// Neither the token nor a code, which is as good for ten minutes, crosses a network in the
/// open.
pub fn may_carry_a_secret(server: &Url) -> Result<()> {
    if server.scheme() == "https" || yapp_server_address::is_this_computer(server) {
        return Ok(());
    }
    bail!("The server's address has to start with https://. Copy the line from YAPP again.")
}

/// Trade `code` for a token on `server`, one that [`may_carry_a_secret`]. The code is spent then.
pub async fn trade(server: &Url, code: &str, computer: &str) -> Result<TradeCodeResponse> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|()| anyhow!("That server address can't be used."))?
        .pop_if_empty()
        .extend(["v1", "app-links"]);
    let asked = serde_json::to_string(&TradeCodeRequest {
        code: code.to_owned(),
        computer: computer.to_owned(),
    })?;
    let request = http::client(PATIENCE)?
        .post(url)
        .header("content-type", "application/json")
        .body(asked);
    let mut answer = request.send().await.map_err(|e| {
        let sure = match e.is_connect() {
            true => "Your code is still good: try it again.",
            false => "If your code doesn't work any more, get a new one in YAPP.",
        };
        anyhow!("Can't reach {}. {sure}", crate::shown(server))
    })?;
    let status = answer.status().as_u16();
    let wait = answer.headers().get("retry-after");
    let wait = wait.and_then(|wait| wait.to_str().ok()?.parse::<u64>().ok());
    let mut body = Vec::new();
    while let Ok(Some(part)) = answer.chunk().await {
        body.extend_from_slice(&part);
        if body.len() > ANSWER_BYTES {
            // Nothing we asked for.
            body.clear();
            break;
        }
    }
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
        (404, Err(_)) => anyhow!("This server is too old for this line. It needs an update."),
        (status, Err(_)) => anyhow!("The server couldn't link this folder ({status}). {NEW_CODE}"),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use yapp_protocol::making::COMPUTER_CHARS;

    use super::*;

    const CODE: &str = "K7QM-4M2B";
    const GOOD: &str = r#"{"token": "yapp_b_fine", "installation_id":
        "0193f7a0-0000-7000-8000-000000000001", "name": "Thursday",
        "maker": "0193f7a0-0000-7000-8000-000000000002"}"#;

    fn hold(folder: &Path) -> Folder {
        Folder::hold(folder, Computer::somewhere()).unwrap()
    }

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
        let held = hold(folder.path());
        assert_eq!(held.link().unwrap(), None);
        let link = held.link_to(&server, "k7qm 4m2b").await.unwrap();
        assert_eq!((link.name.as_str(), &link.server), ("Thursday", &server));

        let asked: serde_json::Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
        assert_eq!(asked["code"], "k7qm4m2b");
        let computer = asked["computer"].as_str().unwrap().chars().count();
        assert!((1..=COMPUTER_CHARS).contains(&computer));

        assert_eq!(held.link().unwrap(), Some(link.clone()));
        held.client(&link).unwrap();
        let read = |file: &str| std::fs::read_to_string(folder.path().join(file)).unwrap();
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
    }

    /// Whatever the maker's own `.gitignore` looks like.
    #[tokio::test]
    async fn git_never_takes_the_token() {
        let (server, _) = pretend(200, GOOD).await;
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join(".gitignore"), b"caf\xe9\n").unwrap();
        std::fs::write(folder.path().join("panel.py"), "").unwrap();
        let held = hold(folder.path());
        held.link_to(&server, CODE).await.unwrap();
        let git = |args: &[&str]| {
            let mut git = std::process::Command::new("git");
            let ran = git.args(args).current_dir(folder.path()).output().unwrap();
            assert!(ran.status.success(), "{args:?}: {ran:?}");
            String::from_utf8(ran.stdout).unwrap()
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        assert_eq!(git(&["ls-files"]), ".gitignore\npanel.py\n");
    }

    /// Who can write `link.toml` doesn't get the token that way.
    #[tokio::test]
    async fn a_token_isnt_sent_where_it_can_be_read() {
        let (server, _) = pretend(200, GOOD).await;
        let folder = tempfile::tempdir().unwrap();
        let held = hold(folder.path());
        let link = held.link_to(&server, CODE).await.unwrap();
        held.client(&link).unwrap();
        let server = Url::parse("http://yapp.example").unwrap();
        let e = held.client(&Link { server, ..link }).unwrap_err();
        assert!(e.to_string().contains("https://"), "{e}");
    }

    /// A name says nothing: the network may change it, and somebody else's may be the same.
    #[test]
    fn its_the_number_that_says_whether_a_link_is_from_here() {
        let folder = tempfile::tempdir().unwrap();
        let held = hold(folder.path());
        let link = |computer: Computer| Link {
            server: Url::parse("https://yapp.example").unwrap(),
            installation_id: InstallationId::new(),
            name: "Thursday".into(),
            maker: UserId::new(),
            computer: computer.name,
            computer_id: computer.id,
        };
        let renamed = Computer {
            name: "dhcp-17".into(),
            ..held.here.clone()
        };
        assert!(held.is_from_here(&link(renamed)));
        for id in [Some(Uuid::new_v4()), None] {
            let namesake = link(Computer {
                id,
                ..held.here.clone()
            });
            assert!(!held.is_from_here(&namesake));
            held.bring_here(namesake).unwrap();
            assert!(held.is_from_here(&held.link().unwrap().unwrap()));
        }
        // Without a number of its own nothing is from here.
        let here = Computer {
            id: None,
            ..held.here.clone()
        };
        let held = Folder { here, ..held };
        assert!(!held.is_from_here(&link(held.here.clone())));
    }

    #[tokio::test]
    async fn what_the_server_says_is_said_and_nothing_is_kept() {
        const NO: &str =
            r#"{"error": {"code": "not_found", "message": "This code gives nothing."}}"#;
        let too_much = GOOD.to_owned() + &" ".repeat(ANSWER_BYTES);
        let too_much: &'static str = too_much.leak();
        let answers = [
            (404, NO, "This code gives nothing."),
            (404, "", "needs an update"),
            (429, NO, "nothing. Wait 2 min"),
            (308, "", "has moved"),
            (500, "", "(500)"),
            (200, "{}", "Can't read"),
            (200, too_much, "Can't read"),
        ];
        for (status, body, words) in answers {
            let (server, asked) = pretend(status, body).await;
            let folder = tempfile::tempdir().unwrap();
            let held = hold(folder.path());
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
        let held = hold(folder.path());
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
    fn a_synced_folder_is_noticed() {
        let shared = |path: &str| {
            let _held = tempfile::tempfile().unwrap();
            let path = PathBuf::from(path);
            let here = Computer {
                name: String::new(),
                id: None,
            };
            Folder { path, here, _held }.looks_shared()
        };
        assert!(shared(
            "/Users/ada/Library/CloudStorage/GoogleDrive-ada/panel"
        ));
        assert!(shared("/home/ada/Dropbox/panel"));
        assert!(!shared("/home/ada/panels/thursday"));
    }
}
