//! The one line from YAPP that joins a computer: `HOST/CODE-FINGERPRINT`. The code is good once and
//! for ten minutes. The fingerprint is that of the owner's own key, so that whose orders count
//! needn't be the server's word alone. An app that has no such key yet leaves it out.

use anyhow::{Context as _, Result, bail};
use url::Url;

use crate::key::Fingerprint;

const CODE: usize = 8;

/// What the line says. The code isn't shown by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub server: Url,
    pub code: String,
    pub owner_key: Option<Fingerprint>,
}

impl Line {
    pub fn read(said: &str) -> Result<Line> {
        let not_whole = "That isn't a whole line from YAPP. It looks like yapp.example/K7QM-4M2B";
        let (server, rest) = said.trim().rsplit_once('/').context(not_whole)?;
        let server = yapp_server_address::read_with_path(server)?;
        let plain: String = rest.chars().filter(|c| *c != '-').collect();
        if plain.len() < CODE || !plain.chars().all(|c| c.is_ascii_alphanumeric()) {
            bail!(not_whole);
        }
        let (code, key) = plain.split_at(CODE);
        let owner_key = match key {
            "" => None,
            key => Some(key.parse().map_err(|_| anyhow::anyhow!(not_whole))?),
        };
        Ok(Line {
            server,
            code: code.to_ascii_uppercase(),
            owner_key,
        })
    }
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("server", &self.server.as_str())
            .field("owner_key", &self.owner_key)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_a_server_a_code_and_a_key() {
        let key = Fingerprint::of("test", b"a key");
        let line = Line::read(&format!(" yapp.example/k7qm-4m2b-{key}\n")).unwrap();
        assert_eq!(line.server.as_str(), "https://yapp.example/");
        assert_eq!((&*line.code, line.owner_key), ("K7QM4M2B", Some(key)));
        let short = Line::read("http://127.0.0.1:7000/K7QM4M2B").unwrap();
        assert_eq!(short.server.as_str(), "http://127.0.0.1:7000/");
        assert_eq!(short.owner_key, None);
        let below = Line::read("https://example.org/yapp/K7QM-4M2B").unwrap();
        assert!(below.server.path().starts_with("/yapp"), "{below:?}");
        assert!(!format!("{line:?}").contains("K7QM"), "{line:?}");
    }

    /// Half a fingerprint would be one that's easier to hit.
    #[test]
    fn a_line_that_was_cut_is_refused() {
        let key = Fingerprint::of("test", b"a key").to_string();
        for said in [
            String::new(),
            "yapp.example".into(),
            "K7QM-4M2B".into(),
            "yapp.example/K7QM-4M2".into(),
            "yapp.example/K7QM-4M2B-ABCD".into(),
            format!("yapp.example/K7QM-4M2B-{}", &key[..key.len() - 1]),
            format!("yapp.example/K7QM-4M2B-{key}A"),
            "yapp.example/K7QM 4M2B".into(),
        ] {
            assert!(Line::read(&said).is_err(), "{said}");
        }
    }
}
