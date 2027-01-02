//! The link between this folder and an app: a code from the maker's page is traded for the
//! app's token, once. What it's linked to is kept in `.yapp/link.toml`; the token outside the
//! folder ([`crate::tokens`]), or in `.yapp/bot-token` where that can't be. The code is never kept.

use std::fmt;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;
use yapp_bot::{BotToken, Client};
use yapp_domain::{InstallationId, UserId, without_hidden_characters};
use yapp_protocol::http::{ErrorBody, ErrorCode};
use yapp_protocol::making::{TradeCodeRequest, TradeCodeResponse};

use crate::computer::Computer;
use crate::tokens::Tokens;
use crate::{http, secrets};

const PATIENCE: Duration = Duration::from_secs(20);
/// The most the server's answer may be.
const ANSWER_BYTES: usize = 64 * 1024;
pub const NEW_CODE: &str = "Get a new code in YAPP.";
/// The most that's said of a name in a folder.
const NAME_CHARS: usize = 40;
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
    /// Which token outside the folder is this one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Uuid>,
}

/// Where a folder was linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Right here: the helper knows.
    Here,
    /// It says here, but its token is still in it, so somebody may have given it away and back.
    Unsure,
    Elsewhere,
}

/// Another helper holds the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("What's in this folder is running already, in another window.")
    }
}

impl std::error::Error for Busy {}

/// A folder with a panel's program, held by this helper alone.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    here: Computer,
    /// Where its token goes, if not into it.
    tokens: Option<Tokens>,
    /// Let go when the helper ends, however it does.
    _held: File,
}

impl Folder {
    /// Hold `path` on the computer `here`. It has to be a place where a token can be kept.
    pub fn hold(path: &Path, here: Computer) -> Result<Folder> {
        if secrets::leads_elsewhere(path) {
            bail!(
                "{} leads somewhere else, so this folder isn't used. If somebody gave it to you, \
                 ask them why.",
                secrets::dir(path).display()
            );
        }
        secrets::create_private_dir(&secrets::dir(path))?;
        let held = secrets::open_lock(path, "running");
        let held = held.with_context(|| format!("Can't write in {}", path.display()))?;
        match held.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Busy.into()),
            Err(TryLockError::Error(e)) => {
                return Err(e)
                    .context("Can't tell whether what's in this folder is running already");
            }
        }
        Ok(Folder {
            path: path.to_owned(),
            here,
            tokens: None,
            _held: held,
        })
    }

    /// The same, with its token in `own`, the helper's folder, if there's such a place.
    pub fn with_token_in(self, own: Option<&Path>) -> Folder {
        let tokens = own.map(Tokens::in_own);
        Folder { tokens, ..self }
    }

    /// What it's linked to, if it is.
    pub fn link(&self) -> Result<Option<Link>> {
        of(&self.path)
    }

    /// What's known of where `link` comes from. All that's in the folder may be somebody else's
    /// word, so only what the helper wrote down outside it makes it this one's.
    pub fn origin(&self, link: &Link) -> Origin {
        match self.token_outside(link) {
            _ if !is_of(&self.here, link) => Origin::Elsewhere,
            _ if is_from_here(&self.path, link, &self.here, self.tokens.as_ref()) => Origin::Here,
            Some(_) => Origin::Elsewhere,
            None => Origin::Unsure,
        }
    }

    /// The app of `link`, as this folder's token opens it.
    pub fn client(&self, link: &Link) -> Result<Client> {
        may_carry_a_secret(&link.server)?;
        let token = match self.token_outside(link) {
            Some(token) => token,
            None => secrets::token_in(&self.path)?,
        };
        Ok(Client::new(link.server.as_str(), token)?)
    }

    /// Whether there's a token for `link` on this computer.
    pub fn has_token(&self, link: &Link) -> bool {
        self.token_outside(link).is_some() || self.token_is_in_it()
    }

    fn token_outside(&self, link: &Link) -> Option<BotToken> {
        self.tokens.as_ref()?.of(link)
    }

    /// Whether whoever gets this folder gets the token too.
    pub fn token_is_in_it(&self) -> bool {
        secrets::token_file(&self.path).symlink_metadata().is_ok()
    }

    /// Why its token, which is in it, can't be kept outside, if so.
    pub fn why_it_stays(&self) -> Option<String> {
        if !self.token_is_in_it() {
            return None;
        }
        match &self.tokens {
            Some(tokens) => tokens.can_keep().err().map(|e| format!("{e:#}")),
            None => Some("this computer names no folder for app data".to_owned()),
        }
    }

    /// Move the token of `link` out of the folder, where helpers before this one kept it. The
    /// link as it is then, if there was one to move. After an error the folder works as it did.
    pub fn move_token_out(&self, link: &Link) -> Result<Option<Link>> {
        let Some(tokens) = self.tokens.as_ref() else {
            return Ok(None);
        };
        if !self.token_is_in_it() {
            // One that was never finished opens nothing here, but may be whole.
            let _ = secrets::remove_token(&self.path);
            return Ok(None);
        }
        let file = secrets::token_file(&self.path);
        let token = secrets::token_in(&self.path)?;
        let link = match tokens.of(link) {
            // The last time only the file was left.
            Some(kept) if kept == token => link.clone(),
            // Which of the two is good isn't for this to say.
            Some(_) => bail!("another one is kept outside already, and that one is used"),
            None => {
                let kept = Some(tokens.keep(link, &self.path, &token)?);
                let moved = Link {
                    kept,
                    ..link.clone()
                };
                if let Err(e) = self.keep(&moved) {
                    tokens.forget(&moved, &self.path);
                    return Err(e);
                }
                moved
            }
        };
        secrets::remove_token(&self.path).with_context(|| {
            format!(
                "it's kept outside now, but {} is still there",
                file.display()
            )
        })?;
        Ok(Some(link))
    }

    /// Whether its link still works, as far as can be told.
    pub async fn may_still_work(&self, link: &Link) -> bool {
        match self.client(link) {
            Ok(client) => !client.me().await.is_err_and(|e| is_unknown(&e)),
            Err(_) => false,
        }
    }

    /// The server doesn't know the token of `link` any more: this folder has none then, and only a
    /// new code links it.
    pub fn forget_token(&self, link: &Link) {
        if let Some(tokens) = &self.tokens {
            tokens.forget(link, &self.path);
        }
    }

    /// Trade `code` for the token of an app on `server`, and keep it here.
    pub async fn link_to(&self, server: &Url, code: &str) -> Result<Link> {
        let code = readable(code)?;
        may_carry_a_secret(server)?;
        let outside = self
            .tokens
            .as_ref()
            .filter(|tokens| tokens.can_keep().is_ok());
        if outside.is_none() {
            self.can_keep_a_token()?;
        }
        let TradeCodeResponse {
            token,
            installation_id,
            name,
            maker,
        } = trade(server, &code, &self.here.name).await?;
        let token = BotToken::new(token).context("The server gave a token that can't be used")?;
        let before = self.link().unwrap_or_default();
        let mut link = Link {
            server: server.clone(),
            installation_id,
            name,
            maker,
            computer: self.here.name.clone(),
            computer_id: self.here.id,
            kept: None,
        };
        let in_it = secrets::token_file(&self.path);
        match outside {
            Some(tokens) => {
                link.kept = Some(tokens.keep(&link, &self.path, &token)?);
                self.keep(&link)?;
                // The ones from before open something else, or nothing.
                secrets::remove_token(&self.path)?;
                if let Some(before) = before {
                    tokens.forget(&before, &self.path);
                }
            }
            None => {
                secrets::write(&in_it, token.expose())?;
                self.keep(&link)?;
            }
        }
        Ok(link)
    }

    fn keep(&self, link: &Link) -> Result<()> {
        secrets::write(&link_file(&self.path), &toml::to_string(link)?)
    }

    /// Write down that `link` belongs to this folder on this computer, though it was made
    /// elsewhere. The link as it is then. After an error the one before works as it did.
    pub fn bring_here(&self, link: &Link) -> Result<Link> {
        if let Some(tokens) = &self.tokens {
            tokens.moved(link, &self.path)?;
        }
        let link = Link {
            computer: self.here.name.clone(),
            computer_id: self.here.id,
            ..link.clone()
        };
        self.keep(&link)?;
        Ok(link)
    }

    /// Try it before the code is spent: written, and read back as the token will be.
    fn can_keep_a_token(&self) -> Result<()> {
        let trial = secrets::dir(&self.path).join("trial");
        secrets::try_out(&trial).context(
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

/// `name` on one line, no longer than a name is.
fn one_line(name: &str) -> String {
    let name = name.replace(|c: char| c.is_whitespace() || c.is_control(), " ");
    let name = without_hidden_characters(&name);
    let words: Vec<&str> = name.split(' ').filter(|word| !word.is_empty()).collect();
    words.join(" ").chars().take(NAME_CHARS).collect()
}

fn link_file(folder: &Path) -> PathBuf {
    secrets::dir(folder).join("link.toml")
}

fn is_of(here: &Computer, link: &Link) -> bool {
    link.computer_id.is_some() && link.computer_id == here.id
}

/// Whether `link` was made in `folder` on the computer `here`, and its token is in `tokens`. For
/// a folder that isn't held.
pub fn is_from_here(folder: &Path, link: &Link, here: &Computer, tokens: Option<&Tokens>) -> bool {
    is_of(here, link)
        && tokens.is_some_and(|all| all.of(link).is_some() && all.is_of_folder(link, folder))
}

/// What `folder` is linked to, if it is.
pub fn of(folder: &Path) -> Result<Option<Link>> {
    let file = link_file(folder);
    match secrets::read_own(folder, &file) {
        Ok(text) => {
            let link: Result<Link, _> = toml::from_str(&text);
            let link = link.map_err(|_| anyhow!("Can't read {}. {NEW_CODE}", file.display()))?;
            // Whoever hands somebody a folder wrote these, and the helper says them.
            Ok(Some(Link {
                name: one_line(&link.name),
                computer: one_line(&link.computer),
                ..link
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't read {}", file.display())),
    }
}

/// The server doesn't take this token, or not while the app is switched off.
pub fn is_refused(e: &yapp_bot::Error) -> bool {
    is_unknown(e) || is_switched_off(e) || matches!(e, yapp_bot::Error::TokenRefused(_))
}

/// The server doesn't know this token (any more), in its own words: a 401 alone may be from
/// something in between, such as a proxy that wants a password.
pub fn is_unknown(e: &yapp_bot::Error) -> bool {
    matches!(e, yapp_bot::Error::Api { status: 401, .. }) && e.is(ErrorCode::Unauthorized)
}

/// The app is there but switched off, so its token may work again.
pub fn is_switched_off(e: &yapp_bot::Error) -> bool {
    e.is(ErrorCode::AppDisabled)
}

/// What to say when a token isn't taken: only what's sure.
pub fn no_longer_linked(name: &str) -> String {
    format!(
        "This computer isn't linked to {name} any more. Someone linked another one, ended its \
         link, or removed the app. {NEW_CODE}"
    )
}

/// Nothing was linked here.
pub fn not_linked() -> anyhow::Error {
    anyhow!(
        "This folder isn't linked to YAPP yet. Copy the line with --link from YAPP and run it \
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

    fn mode(path: &Path) -> u32 {
        #[cfg(unix)]
        return std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(path).unwrap().permissions(),
        ) & 0o777;
        #[cfg(not(unix))]
        return if path.is_dir() { 0o700 } else { 0o600 };
    }

    /// Every file under `folder`, as text. The lock of a folder that's held can't be read on
    /// Windows: it has to be empty, so nothing hides in it.
    fn all_in(folder: &Path) -> String {
        let mut all = String::new();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with(".yapp/running") {
                assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
                continue;
            }
            all += &match path.is_dir() {
                true => all_in(&path),
                false => std::fs::read_to_string(&path).unwrap(),
            };
        }
        all
    }

    /// The one place for a token in `own`.
    fn only_place(own: &Path) -> PathBuf {
        let there = std::fs::read_dir(own.join("tokens")).unwrap();
        let there = there.map(|entry| entry.unwrap().path());
        let places: Vec<PathBuf> = there.filter(|path| path.is_dir()).collect();
        assert_eq!(places.len(), 1);
        places[0].clone()
    }

    /// Whoever gets the folder, or works in it, doesn't get the token.
    #[tokio::test]
    async fn the_token_is_kept_outside_the_folder() {
        let (server, _) = pretend(200, GOOD).await;
        let (folder, own) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let own = own.path().join("yapp-panel");
        let held = hold(folder.path()).with_token_in(Some(&own));
        // One from an app before goes.
        secrets::write(&secrets::token_file(folder.path()), "yapp_b_before").unwrap();
        let first = held.link_to(&server, CODE).await.unwrap();
        held.client(&first).unwrap();
        assert!(!all_in(folder.path()).contains("yapp_b_"));
        assert!(!held.token_is_in_it() && held.has_token(&first));
        assert_eq!(held.origin(&first), Origin::Here);
        assert_eq!(held.link().unwrap().as_ref(), Some(&first));
        let its = only_place(&own);
        assert_eq!((mode(&own.join("tokens")), mode(&its)), (0o700, 0o700));
        assert_eq!(mode(&its.join("bot-token")), 0o600);

        // Linked anew, the one before isn't left behind.
        let second = held.link_to(&server, CODE).await.unwrap();
        assert_ne!(only_place(&own), its);
        assert!(held.has_token(&second) && !held.has_token(&first));
    }

    /// Whoever hands somebody a folder can have it lead anywhere.
    #[cfg(unix)]
    #[test]
    fn a_folder_with_a_link_in_place_of_its_own_things_isnt_held() {
        use std::os::unix::fs::symlink;
        let (folder, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let hold = || Folder::hold(folder.path(), Computer::somewhere());
        symlink(other.path(), secrets::dir(folder.path())).unwrap();
        let said = hold().unwrap_err().to_string();
        assert!(said.contains("leads somewhere else"), "{said}");
        assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);

        std::fs::remove_file(secrets::dir(folder.path())).unwrap();
        secrets::create_private_dir(&secrets::dir(folder.path())).unwrap();
        let made = other.path().join("made");
        symlink(&made, secrets::dir(folder.path()).join("running")).unwrap();
        assert!(hold().is_err() && !made.exists());
    }

    /// They're said in a question, and somebody else may have written them.
    #[test]
    fn names_in_a_folder_are_one_short_line() {
        assert_eq!(one_line("Mira's  laptop"), "Mira's laptop");
        assert_eq!(one_line("a\n\r\u{1b}[2J\u{202e}b\u{200b}"), "a [2Jb");
        assert_eq!(one_line(&"é".repeat(500)).chars().count(), NAME_CHARS);
    }

    /// Two servers may call an app by the same number, one of them on purpose.
    #[tokio::test]
    async fn two_servers_with_one_number_have_a_token_each() {
        let ((one, _), (two, _)) = (pretend(200, GOOD).await, pretend(200, GOOD).await);
        let own = tempfile::tempdir().unwrap();
        let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let held = |folder: &Path| hold(folder).with_token_in(Some(own.path()));
        let (here, there) = (held(here.path()), held(there.path()));
        let mine = here.link_to(&one, CODE).await.unwrap();
        let other = there.link_to(&two, CODE).await.unwrap();
        assert_eq!(mine.installation_id, other.installation_id);
        assert_ne!(mine.kept, other.kept);
        assert!(here.has_token(&mine) && there.has_token(&other));
    }

    /// Somebody hands you a folder, and wrote in it what they like.
    #[tokio::test]
    async fn a_folder_from_somebody_gets_no_token_of_another() {
        let (server, _) = pretend(200, GOOD).await;
        let own = tempfile::tempdir().unwrap();
        let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let here = Computer::somewhere();
        let held = Folder::hold(mine.path(), here.clone()).unwrap();
        let held = held.with_token_in(Some(own.path()));
        let link = held.link_to(&server, CODE).await.unwrap();
        let its = only_place(own.path());
        let kept = all_in(&its);
        let given = Folder::hold(theirs.path(), here).unwrap();
        let given = given.with_token_in(Some(own.path()));

        // They know the server and the app, as everybody in the channel does.
        for number in [None, Some(Uuid::new_v4())] {
            let forged = Link {
                kept: number,
                ..link.clone()
            };
            assert!(!given.has_token(&forged) && given.client(&forged).is_err());
        }
        // They had a copy of your folder once, and want the token at their server.
        let elsewhere = Link {
            server: Url::parse("https://evil.example").unwrap(),
            ..link.clone()
        };
        assert!(!given.has_token(&elsewhere) && given.client(&elsewhere).is_err());
        // Or it at another app of the same server.
        let other_app = Link {
            installation_id: InstallationId::new(),
            ..link.clone()
        };
        assert!(!given.has_token(&other_app) && given.client(&other_app).is_err());
        // Or only their program run as your bot: you're asked first.
        assert!(given.has_token(&link));
        assert_eq!(given.origin(&link), Origin::Elsewhere);
        assert_eq!(held.origin(&link), Origin::Here);

        // A token of theirs in it doesn't push out yours, wherever it says it belongs.
        secrets::write(&secrets::token_file(theirs.path()), "yapp_b_theirs").unwrap();
        assert!(given.move_token_out(&link).is_err());
        assert!(given.token_is_in_it());
        let moved = given.move_token_out(&elsewhere).unwrap().unwrap();
        assert_ne!(moved.kept, link.kept);
        assert!(all_in(&its) == kept && held.has_token(&link));
        // Nor is yours thrown away when their folder is linked to something.
        given.keep(&link).unwrap();
        given.link_to(&server, CODE).await.unwrap();
        assert!(held.has_token(&link));

        // It's yours after all, in another place now.
        given.bring_here(&link).unwrap();
        assert_eq!(given.origin(&link), Origin::Here);
        assert_eq!(held.origin(&link), Origin::Elsewhere);
    }

    #[tokio::test]
    async fn a_token_from_before_moves_out_and_the_old_file_goes() {
        let (server, _) = pretend(200, GOOD).await;
        let (folder, own) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let held = hold(folder.path());
        let link = held.link_to(&server, CODE).await.unwrap();
        assert!(held.token_is_in_it() && link.kept.is_none());
        let token = std::fs::read_to_string(secrets::token_file(folder.path())).unwrap();
        // A new one that was never finished, from a computer that stopped.
        let leftover = secrets::dir(folder.path()).join("bot-token.new");
        std::fs::write(&leftover, &token).unwrap();
        let held = held.with_token_in(Some(own.path()));
        // Until then nobody knows whether it was given away and back.
        assert_eq!(held.origin(&link), Origin::Unsure);
        let moved = held.move_token_out(&link).unwrap().unwrap();
        assert_eq!(held.link().unwrap().as_ref(), Some(&moved));
        assert!(!all_in(folder.path()).contains("yapp_b_"));
        held.client(&moved).unwrap();
        assert_eq!(held.origin(&moved), Origin::Here);
        std::fs::write(&leftover, &token).unwrap();
        assert_eq!(held.move_token_out(&moved).unwrap(), None, "once");
        assert!(!all_in(folder.path()).contains("yapp_b_"));
        // The computer stopped before the old file was gone.
        secrets::write(&secrets::token_file(folder.path()), token.trim()).unwrap();
        assert_eq!(held.move_token_out(&moved).unwrap(), Some(moved));
        assert!(!held.token_is_in_it());
        only_place(own.path());
    }

    #[tokio::test]
    async fn if_it_cant_move_the_folder_works_as_before() {
        let (server, _) = pretend(200, GOOD).await;
        let (folder, own) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let held = hold(folder.path());
        let link = held.link_to(&server, CODE).await.unwrap();
        // Something is in the way.
        std::fs::write(own.path().join("tokens"), "").unwrap();
        let held = held.with_token_in(Some(own.path()));
        assert!(held.move_token_out(&link).is_err());
        assert!(held.token_is_in_it());
        held.client(&link).unwrap();
        // A new one is kept as before too.
        let link = held.link_to(&server, CODE).await.unwrap();
        assert!(held.token_is_in_it() && link.kept.is_none());
        held.client(&link).unwrap();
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
            kept: None,
        };
        let renamed = Computer {
            name: "dhcp-17".into(),
            ..held.here.clone()
        };
        assert_eq!(held.origin(&link(renamed)), Origin::Unsure);
        for id in [Some(Uuid::new_v4()), None] {
            let namesake = link(Computer {
                id,
                ..held.here.clone()
            });
            assert_eq!(held.origin(&namesake), Origin::Elsewhere);
            let brought = held.bring_here(&namesake).unwrap();
            assert_eq!(held.link().unwrap().as_ref(), Some(&brought));
            assert_eq!(held.origin(&brought), Origin::Unsure);
        }
        // Without a number of its own nothing is from here.
        let here = Computer {
            id: None,
            ..held.here.clone()
        };
        let held = Folder { here, ..held };
        assert_eq!(held.origin(&link(held.here.clone())), Origin::Elsewhere);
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
            let tokens = None;
            Folder {
                path,
                here,
                tokens,
                _held,
            }
            .looks_shared()
        };
        assert!(shared(
            "/Users/ada/Library/CloudStorage/GoogleDrive-ada/panel"
        ));
        assert!(shared("/home/ada/Dropbox/panel"));
        assert!(!shared("/home/ada/panels/thursday"));
    }
}
