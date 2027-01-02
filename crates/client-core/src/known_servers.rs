//! The servers this computer has signed in to, so signing in again starts at one of them.
//! Only their addresses and whether a passkey was made or used here for it: never a
//! username, and nothing about the account (threat model T9). One small file in the data
//! folder, for this user only.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{ClientError, Result};
use crate::server_address;

const FILE: &str = "servers.json";

/// The most that are kept: the ones not used for longest go.
const MOST: usize = 10;

/// One change at a time: each reads the list and writes it back.
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownServer {
    pub address: Url,
    /// A passkey for it was added or used on this computer.
    pub passkey: bool,
}

/// As it's written.
#[derive(Serialize, Deserialize)]
struct Written {
    address: String,
    #[serde(default)]
    passkey: bool,
    /// What a newer YAPP wrote of it besides: kept for that one.
    #[serde(flatten)]
    more: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct KnownServers {
    file: PathBuf,
}

impl KnownServers {
    pub fn in_dir(data_dir: &Path) -> KnownServers {
        KnownServers {
            file: data_dir.join(FILE),
        }
    }

    /// All of them, last used first. A list that can't be read counts as none: the
    /// address is typed again.
    pub fn list(&self) -> Vec<KnownServer> {
        let written = self.read().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "the list of servers can't be read");
            Vec::new()
        });
        known(&written)
    }

    /// Whether `server` is the last used, as far as that's known.
    pub(crate) fn is_last_used(&self, server: &Url) -> bool {
        self.list().first().is_none_or(|last| is(last, server))
    }

    /// The list as it is on disk: empty before there's a file, and when the file is damaged.
    /// One that's kept another way, by a newer YAPP, is an error.
    fn read(&self) -> Result<Vec<Written>> {
        let json = match std::fs::read(&self.file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            json => json?,
        };
        serde_json::from_slice(&json).or_else(|e| {
            if serde_json::from_slice::<serde::de::IgnoredAny>(&json).is_ok() {
                return Err(ClientError::Corrupt(format!("the file of servers: {e}")));
            }
            tracing::warn!(error = %e, "the file of servers is damaged");
            Ok(Vec::new())
        })
    }

    /// Signed in to `server`: it's the last used.
    pub fn used(&self, server: &Url) -> Result<()> {
        self.change(|list| {
            let known = take(list, server);
            list.insert(0, known.unwrap_or_else(|| new(server)));
        })
    }

    /// Keep `server` without making it the last used.
    pub fn add(&self, server: &Url) -> Result<()> {
        self.change(|list| {
            entry(list, server);
        })
    }

    /// Whether a passkey for `server` was added or used here. That it wasn't, or no
    /// longer works, adds no server to the list.
    pub fn set_passkey(&self, server: &Url, passkey: bool) -> Result<()> {
        self.change(|list| {
            if passkey || list.iter().any(|k| is(k, server)) {
                entry(list, server).passkey = passkey;
            }
        })
    }

    /// Nothing about `server` is kept.
    pub fn forget(&self, server: &Url) -> Result<()> {
        self.change(|list| {
            take(list, server);
        })
    }

    fn change(&self, change: impl FnOnce(&mut Vec<KnownServer>)) -> Result<()> {
        let _turn = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        // One that can't be read now isn't written over: it may be fine the next time.
        let mut before = self.read()?;
        let mut list = known(&before);
        change(&mut list);
        list.truncate(MOST);
        if list == known(&before) {
            return Ok(());
        }
        let written: Vec<_> = (list.iter())
            .map(|k| {
                let address = k.address.origin().ascii_serialization();
                let was = before.iter_mut().find(|w| w.address == address);
                Written {
                    more: was.map(|w| std::mem::take(&mut w.more)).unwrap_or_default(),
                    passkey: k.passkey,
                    address,
                }
            })
            .collect();
        let json = serde_json::to_vec(&written).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        // A name of its own: another copy of the app may be saving too.
        let tmp = format!("servers-{:016x}.tmp", fastrand::u64(..));
        crate::session::save_file_by_way_of(&self.file.with_file_name(tmp), &self.file, &json)
    }
}

/// The servers in what's `written`, but for those whose address can't be read.
fn known(written: &[Written]) -> Vec<KnownServer> {
    let server = |w: &Written| {
        Some(KnownServer {
            address: server_address::read(&w.address).ok()?,
            passkey: w.passkey,
        })
    };
    written.iter().filter_map(server).collect()
}

fn new(server: &Url) -> KnownServer {
    KnownServer {
        address: server.clone(),
        passkey: false,
    }
}

fn is(known: &KnownServer, server: &Url) -> bool {
    known.address.origin() == server.origin()
}

fn take(list: &mut Vec<KnownServer>, server: &Url) -> Option<KnownServer> {
    let at = list.iter().position(|k| is(k, server))?;
    Some(list.remove(at))
}

/// `server`'s entry, a new one last. In a full list it takes the last one's place.
fn entry<'a>(list: &'a mut Vec<KnownServer>, server: &Url) -> &'a mut KnownServer {
    let at = list.iter().position(|k| is(k, server)).unwrap_or_else(|| {
        list.truncate(MOST - 1);
        list.push(new(server));
        list.len() - 1
    });
    &mut list[at]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(address: &str) -> Url {
        address.parse().unwrap()
    }

    fn servers() -> (KnownServers, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        // The first sign-in makes the folder.
        (KnownServers::in_dir(&dir.path().join("yapp")), dir)
    }

    fn hosts(servers: &KnownServers) -> Vec<String> {
        let list = servers.list();
        (list.iter())
            .map(|k| k.address.host_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_last_used_comes_first_and_stays_after_a_restart() {
        let (servers, _dir) = servers();
        assert_eq!(servers.list(), []);
        for used in [
            "https://a.example",
            "https://b.example",
            "https://a.example/",
        ] {
            servers.used(&url(used)).unwrap();
        }
        assert_eq!(hosts(&servers), ["a.example", "b.example"]);
        servers.add(&url("https://c.example")).unwrap();
        servers.add(&url("https://b.example")).unwrap();
        assert_eq!(hosts(&servers), ["a.example", "b.example", "c.example"]);
        servers.forget(&url("https://a.example")).unwrap();
        assert_eq!(hosts(&servers), ["b.example", "c.example"]);
    }

    #[test]
    fn a_passkey_is_the_servers_until_its_gone_or_the_server_is_forgotten() {
        let (servers, _dir) = servers();
        let (a, b) = (url("https://a.example"), url("https://b.example"));
        let passkeys = || servers.list().iter().map(|k| k.passkey).collect::<Vec<_>>();
        servers.set_passkey(&a, false).unwrap();
        assert_eq!(servers.list(), [], "nothing to say of a server never used");
        servers.set_passkey(&a, true).unwrap();
        servers.used(&b).unwrap();
        servers.used(&a).unwrap();
        assert_eq!(passkeys(), [true, false], "signing in keeps it");
        servers.set_passkey(&a, false).unwrap();
        assert_eq!(passkeys(), [false, false]);
        servers.set_passkey(&a, true).unwrap();
        servers.forget(&a).unwrap();
        servers.used(&a).unwrap();
        assert_eq!(passkeys(), [false, false], "forgotten with it");
    }

    /// Something else has the plain temporary name; and nothing is left lying about.
    #[test]
    fn each_save_goes_by_way_of_a_file_of_its_own() {
        let (servers, _dir) = servers();
        let folder = servers.file.parent().unwrap();
        std::fs::create_dir_all(folder.join("servers.json.tmp")).unwrap();
        servers.used(&url("https://a.example")).unwrap();
        assert_eq!(hosts(&servers), ["a.example"]);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 2);
    }

    #[test]
    fn what_a_newer_yapp_wrote_isnt_written_over() {
        let (servers, _dir) = servers();
        std::fs::create_dir_all(servers.file.parent().unwrap()).unwrap();
        let written = || std::fs::read_to_string(&servers.file).unwrap();
        // It says more of a server than this one knows: that stays with the server.
        let more = r#"[{"address":"https://a.example","passkey":true,"called":"Home"}]"#;
        std::fs::write(&servers.file, more).unwrap();
        servers.used(&url("https://b.example")).unwrap();
        assert_eq!(hosts(&servers), ["b.example", "a.example"]);
        assert!(written().contains(r#""called":"Home""#), "{}", written());
        servers.forget(&url("https://a.example")).unwrap();
        assert!(!written().contains("Home"), "{}", written());
        // Or it's kept another way altogether.
        let another_way = r#"{"version":2,"servers":[{"address":"https://a.example"}]}"#;
        std::fs::write(&servers.file, another_way).unwrap();
        assert_eq!(servers.list(), []);
        assert!(servers.used(&url("https://b.example")).is_err());
        assert_eq!(written(), another_way);
    }

    #[cfg(unix)]
    #[test]
    fn a_list_that_cant_be_read_isnt_written_over() {
        use std::os::unix::fs::PermissionsExt as _;
        let (servers, _dir) = servers();
        servers.used(&url("https://a.example")).unwrap();
        let may = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&servers.file, mode).unwrap()
        };
        may(0o000);
        // The system's administrator may read it all the same.
        if std::fs::read(&servers.file).is_ok() {
            return;
        }
        assert_eq!(servers.list(), []);
        assert!(servers.used(&url("https://b.example")).is_err());
        may(0o600);
        assert_eq!(hosts(&servers), ["a.example"]);
    }

    #[test]
    fn only_so_many_are_kept() {
        let (servers, _dir) = servers();
        for n in 0..MOST + 2 {
            servers
                .used(&url(&format!("https://s{n}.example")))
                .unwrap();
        }
        let kept = hosts(&servers);
        assert_eq!((kept.len(), kept[0].as_str()), (MOST, "s11.example"));
        servers
            .set_passkey(&url("https://new.example"), true)
            .unwrap();
        let kept = hosts(&servers);
        assert_eq!((kept.len(), kept[MOST - 1].as_str()), (MOST, "new.example"));
    }

    /// Only the address and the one fact, for this user only; and a broken file is a
    /// start from nothing, not an app that won't open.
    #[test]
    fn what_is_written_is_only_that() {
        let (servers, _dir) = servers();
        servers
            .used(&url("https://ida:secret@a.example/x"))
            .unwrap();
        let written = std::fs::read_to_string(&servers.file).unwrap();
        assert_eq!(
            written,
            r#"[{"address":"https://a.example","passkey":false}]"#
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&servers.file), 0o600);
            assert_eq!(mode(servers.file.parent().unwrap()), 0o700);
        }
        std::fs::write(&servers.file, "{").unwrap();
        assert_eq!(servers.list(), []);
        servers.used(&url("https://b.example")).unwrap();
        assert_eq!(hosts(&servers), ["b.example"]);
    }
}
