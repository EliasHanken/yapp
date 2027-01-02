//! Whose something is that the whole app keeps: the server *and* the account there.
//!
//! Ids can't be trusted across servers: one server can hand out the same channel, picture or
//! person as another. So whatever is kept outside a single client, for several of them, has an
//! [`AccountKey`] in its key. What's kept on disk is apart already, by folder and file name
//! ([`crate::paths`]).

use std::fmt;

use url::Url;
use yapp_domain::UserId;

use crate::paths::origin_digest;

/// One account on one server. Two of them are equal only if both are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AccountKey {
    /// The SHA-256 of the server's origin, whole: no server can pass for another.
    server: [u8; 32],
    user: UserId,
}

impl AccountKey {
    pub fn new(origin: &Url, user: UserId) -> AccountKey {
        AccountKey {
            server: origin_digest(origin),
            user,
        }
    }

    /// Who it is there. Alone it's no key for anything the whole app keeps.
    pub fn user(&self) -> UserId {
        self.user
    }
}

/// For what leaves the app, such as a notification's tag. It doesn't name the server.
impl fmt::Display for AccountKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.server {
            write!(f, "{byte:02x}")?;
        }
        write!(f, "-{}", self.user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(origin: &str, user: UserId) -> AccountKey {
        AccountKey::new(&origin.parse().expect("an address"), user)
    }

    #[test]
    fn only_the_same_account_on_the_same_server_has_the_same_key() {
        let (ida, bob) = (UserId::new(), UserId::new());
        let here = key("https://a.example", ida);
        assert_eq!(here, key("https://A.example:443/some/path", ida));
        for other in [
            key("https://b.example", ida),
            key("https://a.example:8443", ida),
            key("http://a.example", ida),
            key("https://a.example", bob),
        ] {
            assert_ne!(here, other);
            assert_ne!(here.to_string(), other.to_string());
        }
        assert!(!here.to_string().contains("example"));
    }
}
