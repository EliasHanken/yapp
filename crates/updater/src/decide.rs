//! From a verified manifest to what the app does (ADR-0018 decision 3): the rollback
//! and freeze rules, and where downloads may come from.

use std::collections::BTreeMap;

use semver::Version;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use url::Url;

use crate::manifest::{CLOCK_SKEW, Channel, MAX_LIFETIME, Manifest, Platform, Sha256};

/// The app that's running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: Version,
    /// The channel the person chose.
    pub channel: Channel,
    pub platform: Platform,
}

/// Where manifests and downloads come from: an HTTPS base URL, such as
/// `https://updates.example.org/desktop/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    base: Url,
}

impl UpdateSource {
    /// `base` must be HTTPS, with no user name, query or fragment.
    pub fn new(base: &str) -> Result<UpdateSource, url::ParseError> {
        let mut base = Url::parse(base)?;
        if base.scheme() != "https"
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(url::ParseError::EmptyHost);
        }
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        Ok(UpdateSource { base })
    }

    fn at(&self, file: &str) -> Url {
        // Our own fixed names joined onto a checked base: always a URL.
        self.base.join(file).unwrap_or_else(|_| self.base.clone())
    }

    /// `<base>/<channel>/<platform>.json`.
    pub fn manifest_url(&self, channel: Channel, platform: Platform) -> Url {
        self.at(&format!("{}/{}.json", channel.as_str(), platform.as_str()))
    }

    /// The manifest's detached signature, `<base>/<channel>/<platform>.json.sig`.
    pub fn signature_url(&self, channel: Channel, platform: Platform) -> Url {
        self.at(&format!(
            "{}/{}.json.sig",
            channel.as_str(),
            platform.as_str()
        ))
    }

    /// Where games may be played, `<base>/games/word.json`: not signed, as it can only take
    /// something away (ADR-0021).
    pub fn games_word_url(&self) -> Url {
        self.at("games/word.json")
    }

    /// Whether `url` is under this source: the same scheme, host and port, no user name,
    /// and a path under the base path. `url` parses paths the way browsers do, so `..`
    /// and `%2e%2e` segments are already resolved before the prefix is compared, and the
    /// base path ends in `/`, so `/desktopx/` isn't under `/desktop/`.
    pub fn contains(&self, url: &Url) -> bool {
        url.scheme() == self.base.scheme()
            && url.host_str() == self.base.host_str()
            && url.port_or_known_default() == self.base.port_or_known_default()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().starts_with(self.base.path())
    }
}

/// The highest serial seen per (channel, platform): each channel counts its own, so a
/// tester who moves from beta to stable still takes stable's updates. Stored by the
/// caller (as JSON) between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Serials(BTreeMap<String, u64>);

impl Serials {
    fn key(channel: Channel, platform: Platform) -> String {
        format!("{}/{}", channel.as_str(), platform.as_str())
    }

    /// 0 before any.
    pub fn highest(&self, channel: Channel, platform: Platform) -> u64 {
        self.0
            .get(&Self::key(channel, platform))
            .copied()
            .unwrap_or(0)
    }

    fn raise(&mut self, channel: Channel, platform: Platform, serial: u64) {
        let held = self.0.entry(Self::key(channel, platform)).or_insert(0);
        *held = (*held).max(serial);
    }
}

/// A download to fetch and check ([`crate::DownloadCheck`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: Version,
    pub url: Url,
    pub size: u64,
    pub sha256: Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing newer than what runs.
    UpToDate,
    /// A newer version to download and swap in.
    Update(Update),
    /// A newer version this app can't take in place: offer the download page.
    ManualInstall(Update),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the manifest is for another channel")]
    WrongChannel,
    #[error("the manifest is for another platform")]
    WrongPlatform,
    #[error("the manifest's serial {serial} is below {highest}, already seen: a replay")]
    Replayed { serial: u64, highest: u64 },
    #[error("the update information expired at {expires}")]
    Expired { expires: OffsetDateTime },
    #[error("the download isn't on the update host, under the update path")]
    OffHost,
    #[error("the manifest was issued, or expires, further ahead than this app's clock allows")]
    FromTheFuture,
}

/// What `manifest` (verified) means for `installed` at `now`. Only a manifest that
/// passes every rule raises the stored serial, so a refused one leaves no trace.
///
/// The clock: a manifest issued more than [`CLOCK_SKEW`] ahead of `now`, or expiring
/// more than [`MAX_LIFETIME`] plus that skew after `now`, is refused, so one signed on a
/// clock that ran ahead can't hold apps back for longer than a manifest may live. The
/// cost: an app whose clock is more than a day behind refuses fresh manifests until its
/// clock is right.
pub fn decide(
    manifest: &Manifest,
    installed: &Installed,
    serials: &mut Serials,
    source: &UpdateSource,
    now: OffsetDateTime,
) -> Result<Outcome, Refusal> {
    if manifest.channel != installed.channel {
        return Err(Refusal::WrongChannel);
    }
    if manifest.platform != installed.platform {
        return Err(Refusal::WrongPlatform);
    }
    let highest = serials.highest(manifest.channel, manifest.platform);
    if manifest.serial < highest {
        return Err(Refusal::Replayed {
            serial: manifest.serial,
            highest,
        });
    }
    if now >= manifest.expires {
        return Err(Refusal::Expired {
            expires: manifest.expires,
        });
    }
    if manifest.issued - now > CLOCK_SKEW || manifest.expires - now > MAX_LIFETIME + CLOCK_SKEW {
        return Err(Refusal::FromTheFuture);
    }
    if !source.contains(&manifest.url) {
        return Err(Refusal::OffHost);
    }
    serials.raise(manifest.channel, manifest.platform, manifest.serial);
    if manifest.version <= installed.version {
        return Ok(Outcome::UpToDate);
    }
    let update = Update {
        version: manifest.version.clone(),
        url: manifest.url.clone(),
        size: manifest.size,
        sha256: manifest.sha256,
    };
    match &manifest.min_version {
        Some(floor) if installed.version < *floor => Ok(Outcome::ManualInstall(update)),
        _ => Ok(Outcome::Update(update)),
    }
}
