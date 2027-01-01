//! Which server this start of the app goes to, and which it offers: the one `YAPP_SERVER`
//! names, else the last this computer signed in to, else none yet. And all it takes to
//! reach one, whichever it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use url::Url;
use yapp_client_core::call::{CallEngine, OneCall};
use yapp_client_core::known_servers::{KnownServer, KnownServers};
use yapp_client_core::speech::Speech;
use yapp_client_core::{
    AloneTimes, AppSettings, ClientConfig, ClientHandle, TokenStore, server_address,
};

#[derive(Clone)]
pub struct Servers {
    /// `YAPP_SERVER`: it decides where this start goes, whatever was used last.
    told: Option<Url>,
    known: KnownServers,
    data_dir: PathBuf,
    /// One for all servers.
    app_settings: AppSettings,
    token_store: TokenStore,
    call_engine: Option<Arc<dyn CallEngine>>,
    /// One for all servers too.
    one_call: OneCall,
    speech: Option<Speech>,
    alone: AloneTimes,
    /// Calls may go straight to the other, though that's switched off (`dev_direct.rs`).
    #[cfg(debug_assertions)]
    direct: bool,
}

impl Servers {
    /// Over the data folder `data_dir`; sessions in user-only files, and no calls, until
    /// told otherwise.
    pub fn new(told: Option<Url>, data_dir: PathBuf) -> Servers {
        Servers {
            told,
            known: KnownServers::in_dir(&data_dir),
            app_settings: AppSettings::in_dir(&data_dir),
            data_dir,
            token_store: TokenStore::File,
            call_engine: None,
            one_call: OneCall::default(),
            speech: None,
            alone: AloneTimes::default(),
            #[cfg(debug_assertions)]
            direct: false,
        }
    }

    pub fn keeping_sessions_in(self, token_store: TokenStore) -> Servers {
        Servers {
            token_store,
            ..self
        }
    }

    pub fn calling_with(self, engine: Arc<dyn CallEngine>) -> Servers {
        Servers {
            call_engine: Some(engine),
            ..self
        }
    }

    /// What makes text of speech here, if anything does.
    pub fn hearing_with(self, speech: Option<Speech>) -> Servers {
        Servers { speech, ..self }
    }

    /// Leave a call after `alone` in it.
    #[cfg(debug_assertions)]
    pub fn staying_alone_for(self, alone: AloneTimes) -> Servers {
        Servers { alone, ..self }
    }

    /// With `direct`, tell a server that this app speaks direct calls, to try them while
    /// they're switched off.
    #[cfg(debug_assertions)]
    pub(crate) fn trying_direct(self, direct: bool) -> Servers {
        Servers { direct, ..self }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// What to connect to `server` with.
    pub fn config(&self, server: Url) -> ClientConfig {
        ClientConfig {
            app_settings: Some(self.app_settings.clone()),
            token_store: self.token_store.clone(),
            client_name: "YAPP desktop".into(),
            call_engine: self.call_engine.clone(),
            one_call: Some(self.one_call.clone()),
            speech: self.speech.clone(),
            alone: self.alone,
            #[cfg(debug_assertions)]
            features: crate::dev_direct::features(self.direct),
            ..ClientConfig::new(server, self.data_dir.clone())
        }
    }

    /// `YAPP_SERVER`'s server.
    pub fn told(&self) -> Option<&Url> {
        self.told.as_ref()
    }

    /// The server to start with; `None` before this computer signed in to any.
    pub fn usual(&self) -> Option<Url> {
        (self.told.clone()).or_else(|| Some(self.known().into_iter().next()?.address))
    }

    /// The servers this computer has signed in to, last used first.
    pub fn known(&self) -> Vec<KnownServer> {
        self.known.list()
    }

    /// Keep where `client` signed in. A start `YAPP_SERVER` sent there leaves the last
    /// used as it is: that's where the next ordinary start goes.
    pub fn signed_in(&self, client: &ClientHandle) {
        let Ok(server) = server_address::read(&client.server_address()) else {
            return;
        };
        let kept = match self.told {
            Some(_) => self.known.add(&server),
            None => self.known.used(&server),
        };
        if let Err(e) = kept {
            log::warn!("couldn't keep the server for next time: {e}");
        }
    }

    /// Whether forgetting `server` would delete messages or files. If that can't be told,
    /// yes: asking once too often costs less.
    pub fn keeps_messages(&self, server: &Url) -> bool {
        ClientHandle::keeps_messages(&self.config(server.clone())).unwrap_or(true)
    }

    /// Offer `server` no more, and delete what it left here: a session that ran out, and
    /// the messages and files kept with it. Not while YAPP is open there.
    pub fn forget(&self, server: &Url) -> Result<(), yapp_client_core::ClientError> {
        ClientHandle::delete_kept(&self.config(server.clone()))?;
        self.known.forget(server)
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::CallQuiet;

    use super::*;
    use crate::form::testing::offline_client;

    fn url(address: &str) -> Url {
        address.parse().expect("an address")
    }

    #[test]
    fn it_starts_at_the_last_used_unless_told() {
        let dir = tempfile::tempdir().expect("a folder");
        let known = KnownServers::in_dir(dir.path());
        let at = |told: Option<&str>| Servers::new(told.map(url), dir.path().into()).usual();
        assert_eq!(at(None), None, "the very first start");
        known.used(&url("https://a.example")).expect("kept");
        known.used(&url("https://b.example")).expect("kept");
        assert_eq!(at(None), Some(url("https://b.example")));
        let told = "http://127.0.0.1:7292";
        assert_eq!(at(Some(told)), Some(url(told)));
    }

    #[test]
    fn forgetting_one_deletes_what_it_left() {
        let dir = tempfile::tempdir().expect("a folder");
        let servers = Servers::new(None, dir.path().into());
        let server = url("https://a.example");
        servers.known.used(&server).expect("kept");
        let folder = yapp_client_core::paths::instance_dir(dir.path(), &server);
        std::fs::create_dir_all(&folder).expect("its folder");
        let ida = "01890a5d-ac96-774b-bcce-b302099a8057.sqlite3";
        let left = ["session.token", ida].map(|name| folder.join(name));
        for file in &left {
            std::fs::write(file, "x").expect("written");
        }
        servers.forget(&server).expect("forgotten");
        assert_eq!(servers.known(), []);
        assert_eq!(left.map(|file| file.exists()), [false, false]);
    }

    #[test]
    fn all_servers_share_the_apps_settings_and_its_one_call() {
        let dir = tempfile::tempdir().expect("a folder");
        let servers = Servers::new(None, dir.path().into());
        let rt = tokio::runtime::Runtime::new().expect("a runtime");
        // Nobody listens there.
        let [a, b] = ["http://127.0.0.1:9", "http://127.0.0.1:19"].map(|server| {
            let folder = yapp_client_core::paths::instance_dir(dir.path(), &url(server));
            std::fs::create_dir_all(&folder).expect("its folder");
            let session = folder.join("session.token");
            std::fs::write(session, crate::shell_fixture::SIGNED_IN).expect("written");
            let client = rt.block_on(ClientHandle::restore(servers.config(url(server))));
            client.expect("opened").expect("signed in")
        });
        let set = rt.block_on(a.set_push_to_talk_key(Some("f13")));
        set.expect("kept");
        assert_eq!(b.push_to_talk_key().as_deref(), Some("f13"));
        let quiet = a.quiet_call(CallQuiet::Microphone);
        assert_eq!(b.call_quiet(), Some(CallQuiet::Microphone));
        drop(quiet);
        assert_eq!(b.call_quiet(), None);
        rt.block_on(async { tokio::join!(a.shutdown(), b.shutdown()) });
    }

    #[test]
    fn a_start_that_was_told_leaves_the_last_used() {
        let (_rt, client, _client_dir) = offline_client();
        let dir = tempfile::tempdir().expect("a folder");
        let a = url("https://a.example");
        KnownServers::in_dir(dir.path()).used(&a).expect("kept");
        let signed_in = |told: Option<&str>| {
            let servers = Servers::new(told.map(url), dir.path().into());
            servers.signed_in(&client);
            servers
                .known()
                .into_iter()
                .map(|k| k.address)
                .collect::<Vec<_>>()
        };
        let its = url(&client.server_address());
        assert_eq!(
            signed_in(Some("https://b.example")),
            [a.clone(), its.clone()]
        );
        assert_eq!(signed_in(None), [its, a]);
    }
}
