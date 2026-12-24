//! The updater as the app runs it (beta slice 3, step 6; ADR-0018): on its schedule or
//! when asked, check the chosen channel, download a newer version, swap it in and then
//! wait for a restart. What happened is an [`UpdateStatus`] for Settings › About and updates. A
//! refused manifest is never "up to date": each refusal says what it is.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use yapp_updater::{
    Channel, Installed, ManifestError, Outcome, Platform, PublicKey, Refusal, Schedule,
    TrustedKeys, Update, UpdateSource, Version, decide,
};

use super::swap::{Install, Installer, ManualReason, SwapError, System, can_swap, finish_previous};
use super::{
    CheckError, DiskTrouble, DownloadFailure, SerialStore, StoreError, UpdateCheck,
    UpdateCheckConfig, remove_left_downloads,
};
use crate::session::private_dir;

/// What the updater last did, as Settings › About and updates says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    /// No check yet since the app started.
    NotChecked,
    Checking,
    UpToDate,
    Downloading(Version),
    /// Swapped in: the next start runs it ("Restart to update").
    ReadyToRestart(Version),
    /// A newer version this app can't take in place: the download page.
    Manual {
        version: Version,
        why: ManualWhy,
    },
    /// Updates stop until something on this computer is fixed.
    Paused(Pause),
    /// This check failed; another follows on the schedule.
    Failed(Failure),
    /// The updater couldn't start (its HTTPS client couldn't be made): nothing is
    /// checked, and nothing asked of it is done.
    CantRun(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualWhy {
    /// The swap can't happen here.
    Swap(ManualReason),
    /// The new version needs a fresh install (its `min_version` is above this one).
    TooOld,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// A manifest was issued, or expires, further ahead than this computer's clock
    /// allows ([`Refusal::FromTheFuture`]): the clock looks wrong.
    WrongClock,
    /// The file of serials seen can't be read: never treated as a fresh start.
    DamagedSerials,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Offline, the host down or blocked, or not answering 200.
    Unreachable,
    /// A release was being published during the check.
    Changing,
    /// The newest update information expired (a freeze, or the host stopped being
    /// updated).
    Expired,
    /// The update information didn't check out: not our signature, replayed, for
    /// another channel or platform, or pointing off the update host.
    Refused,
    /// The download failed or didn't match; nothing of it was kept.
    Download,
    /// This computer's disk: the serials or the download couldn't be written.
    Disk(DiskTrouble),
    /// The new app couldn't be put in place; the old one is where it was.
    Install,
    /// The new app couldn't be put in place, nor the old one back: it is at this path.
    Stranded(PathBuf),
}

impl From<CheckError> for UpdateStatus {
    fn from(e: CheckError) -> UpdateStatus {
        UpdateStatus::Failed(match e {
            CheckError::Unreachable(_) | CheckError::Status(_) => Failure::Unreachable,
            CheckError::Changing => Failure::Changing,
            CheckError::TooLarge | CheckError::Manifest(_) => Failure::Refused,
        })
    }
}

impl From<Refusal> for UpdateStatus {
    fn from(r: Refusal) -> UpdateStatus {
        match r {
            Refusal::FromTheFuture => UpdateStatus::Paused(Pause::WrongClock),
            Refusal::Expired { .. } => UpdateStatus::Failed(Failure::Expired),
            Refusal::WrongChannel
            | Refusal::WrongPlatform
            | Refusal::Replayed { .. }
            | Refusal::OffHost => UpdateStatus::Failed(Failure::Refused),
        }
    }
}

impl UpdateStatus {
    /// Whether the check behind this worked (the schedule waits the full interval).
    fn worked(&self) -> bool {
        matches!(
            self,
            UpdateStatus::UpToDate | UpdateStatus::ReadyToRestart(_) | UpdateStatus::Manual { .. }
        )
    }
}

/// The channel a fresh install follows: beta for a pre-release (`0.4.0-beta.2`),
/// stable otherwise.
pub fn default_channel(running: &Version) -> Channel {
    if running.pre.is_empty() {
        Channel::Stable
    } else {
        Channel::Beta
    }
}

/// Where this build looks for updates and the keys it trusts, compiled in by the
/// release ([`build_source`] of `YAPP_UPDATE_SOURCE`, `YAPP_UPDATE_KEY` and
/// `YAPP_UPDATE_NEXT_KEY`).
pub fn this_build_source() -> Option<Result<(UpdateSource, TrustedKeys), String>> {
    build_source(
        option_env!("YAPP_UPDATE_SOURCE"),
        option_env!("YAPP_UPDATE_KEY"),
        option_env!("YAPP_UPDATE_NEXT_KEY"),
    )
}

/// `value`, unless it's empty.
fn given(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

/// The update source and keys from what a build was given (public keys in base64; an
/// empty value is none, as CI passes an unset variable). `None` when neither the source
/// nor the key is given: the build doesn't check for updates. Anything malformed, or
/// only one of the two, is an error to show, never silently no updates.
pub fn build_source(
    source: Option<&str>,
    key: Option<&str>,
    next: Option<&str>,
) -> Option<Result<(UpdateSource, TrustedKeys), String>> {
    let (source, key, next) = (given(source), given(key), given(next));
    if source.is_none() && key.is_none() {
        return None;
    }
    Some((|| {
        let source = source.ok_or("this build has an update key but no update source")?;
        let source = UpdateSource::new(source)
            .map_err(|e| format!("the update source compiled in isn't an https URL: {e}"))?;
        let key = key.ok_or("this build has an update source but no update key")?;
        let current = PublicKey::from_base64(key)
            .map_err(|_| "the update key compiled in isn't a public key".to_owned())?;
        let next = next
            .map(PublicKey::from_base64)
            .transpose()
            .map_err(|_| "the next update key compiled in isn't a public key".to_owned())?;
        Ok((source, TrustedKeys::new(current, next)))
    })())
}

/// What an [`Updater`] needs.
pub struct UpdaterConfig {
    pub check: UpdateCheckConfig,
    pub platform: Platform,
    /// The running app; `None` if it isn't an install that can update itself (run from
    /// a build folder, say): newer versions then offer the download page.
    pub install: Option<Install>,
    pub system: Arc<dyn System + Send + Sync>,
    /// This device's updater files: the serials seen, the chosen channel, and (except
    /// for an AppImage, which is downloaded beside itself) the downloads.
    pub state_dir: PathBuf,
    /// When the first check runs by itself; `None` waits for [`Updater::check_now`] or
    /// a channel switch.
    pub first_check: Option<Duration>,
}

enum Command {
    CheckNow,
    SetChannel(Channel),
}

/// The updater running on the client's runtime. Dropping it stops it (between steps:
/// a download in progress is dropped with its partial file).
pub struct Updater {
    commands: mpsc::UnboundedSender<Command>,
    status: watch::Receiver<UpdateStatus>,
    channel: watch::Receiver<Channel>,
}

impl Updater {
    pub fn start(rt: &tokio::runtime::Handle, config: UpdaterConfig) -> Updater {
        let channel = load_channel(&config.state_dir, &config.check.app_version);
        let (commands, inbox) = mpsc::unbounded_channel();
        let (status_tx, status) = watch::channel(UpdateStatus::NotChecked);
        let (channel_tx, channel_rx) = watch::channel(channel);
        let check = UpdateCheck::new(config.check.clone());
        rt.spawn(async move {
            // What the last swap set aside (the old app, ~40 MB) goes now that it isn't
            // running; never the running app.
            if let Some(install) = config.install.clone() {
                let sys = Arc::clone(&config.system);
                let _ =
                    tokio::task::spawn_blocking(move || finish_previous(sys.as_ref(), &install))
                        .await;
            }
            match check {
                Ok(check) => run(config, check, inbox, status_tx, channel_tx).await,
                Err(e) => {
                    tracing::warn!("the update check can't start: {e}");
                    // `inbox` goes with this task: commands are dropped, the channel kept.
                    status_tx.send_replace(UpdateStatus::CantRun(e.to_string()));
                }
            }
        });
        Updater {
            commands,
            status,
            channel: channel_rx,
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.borrow().clone()
    }

    /// Each change of [`Self::status`].
    pub fn subscribe(&self) -> watch::Receiver<UpdateStatus> {
        self.status.clone()
    }

    pub fn channel(&self) -> Channel {
        *self.channel.borrow()
    }

    pub fn check_now(&self) {
        let _ = self.commands.send(Command::CheckNow);
    }

    /// Follow `channel` from now on (kept on this device), and check it at once.
    pub fn set_channel(&self, channel: Channel) {
        let _ = self.commands.send(Command::SetChannel(channel));
    }
}

const CHANNEL_FILE: &str = "channel";
const SERIALS_FILE: &str = "serials.json";

fn load_channel(state_dir: &Path, running: &Version) -> Channel {
    match std::fs::read_to_string(state_dir.join(CHANNEL_FILE)).as_deref() {
        Ok("stable") => Channel::Stable,
        Ok("beta") => Channel::Beta,
        _ => default_channel(running),
    }
}

fn save_channel(state_dir: &Path, channel: Channel) -> Result<(), DiskTrouble> {
    private_dir(state_dir)?;
    let mut file = tempfile::NamedTempFile::new_in(state_dir)?;
    std::io::Write::write_all(&mut file, channel.as_str().as_bytes())?;
    file.persist(state_dir.join(CHANNEL_FILE))
        .map_err(|e| e.error)?;
    Ok(())
}

/// The updater's loop: wait for the schedule or a command, then check.
async fn run(
    config: UpdaterConfig,
    check: UpdateCheck,
    mut inbox: mpsc::UnboundedReceiver<Command>,
    status: watch::Sender<UpdateStatus>,
    channel: watch::Sender<Channel>,
) {
    let mut schedule = Schedule::default();
    let installer = config
        .install
        .clone()
        .map(|i| Arc::new(Mutex::new(Installer::new(i))));
    let serials = SerialStore::new(config.state_dir.join(SERIALS_FILE));
    let mut wait = config.first_check;
    loop {
        let timer = async {
            match wait {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = timer => {}
            command = inbox.recv() => match command {
                None => return,
                Some(Command::CheckNow) => {}
                Some(Command::SetChannel(c)) => {
                    if let Err(e) = save_channel(&config.state_dir, c) {
                        tracing::warn!("keeping the update channel: {e}");
                    }
                    channel.send_replace(c);
                }
            },
        }
        let waiting = installer
            .as_ref()
            .is_some_and(|i| lock(i).waiting_for_restart());
        if waiting {
            // The swap is done; nothing more until the restart. A check asked for still
            // answers, with what it already knows.
            wait = None;
            status.send_modify(|_| {});
            continue;
        }
        status.send_replace(UpdateStatus::Checking);
        let step = Step {
            config: &config,
            check: &check,
            serials: &serials,
            installer: installer.as_ref(),
            status: &status,
        };
        let chosen = *channel.borrow();
        let result = step.run(chosen).await;
        wait = Some(if result.worked() {
            schedule.after_success()
        } else {
            schedule.after_failure()
        });
        status.send_replace(result);
    }
}

fn lock(installer: &Mutex<Installer>) -> std::sync::MutexGuard<'_, Installer> {
    installer.lock().unwrap_or_else(|p| p.into_inner())
}

/// One check, and what follows from it.
struct Step<'a> {
    config: &'a UpdaterConfig,
    check: &'a UpdateCheck,
    serials: &'a SerialStore,
    installer: Option<&'a Arc<Mutex<Installer>>>,
    status: &'a watch::Sender<UpdateStatus>,
}

impl Step<'_> {
    async fn run(&self, channel: Channel) -> UpdateStatus {
        // Each time: it may have gone since the last check.
        if let Err(e) = private_dir(&self.config.state_dir) {
            tracing::warn!("making the updater's folder: {e}");
            return UpdateStatus::Failed(Failure::Disk(e.into()));
        }
        if let Some(install) = &self.config.install {
            remove_left_downloads(&download_dir(install, &self.config.state_dir)).await;
        }
        let mut seen = match self.serials.load() {
            Ok(s) => s,
            Err(StoreError::Damaged(e)) => {
                tracing::warn!("the update serials can't be read: {e}");
                return UpdateStatus::Paused(Pause::DamagedSerials);
            }
            Err(StoreError::Disk(e)) => {
                tracing::warn!("reading the update serials: {e}");
                return UpdateStatus::Failed(Failure::Disk(e));
            }
        };
        let manifest = match self.check.fetch(channel, self.config.platform).await {
            Ok(m) => m,
            Err(e) => {
                if matches!(e, CheckError::Manifest(ManifestError::NotOurSignature)) {
                    tracing::warn!("update information not signed by our key");
                }
                return e.into();
            }
        };
        let installed = Installed {
            version: self.config.check.app_version.clone(),
            channel,
            platform: self.config.platform,
        };
        let now = time::OffsetDateTime::now_utc();
        let outcome = match decide(
            &manifest,
            &installed,
            &mut seen,
            &self.config.check.source,
            now,
        ) {
            Ok(o) => o,
            Err(refusal) => {
                tracing::warn!("update information refused: {refusal}");
                return refusal.into();
            }
        };
        if let Err(e) = self.serials.save(&seen) {
            tracing::warn!("keeping the update serials: {e}");
            return match e {
                StoreError::Disk(e) => UpdateStatus::Failed(Failure::Disk(e)),
                StoreError::Damaged(_) => UpdateStatus::Paused(Pause::DamagedSerials),
            };
        }
        match outcome {
            Outcome::UpToDate => UpdateStatus::UpToDate,
            Outcome::ManualInstall(update) => UpdateStatus::Manual {
                version: update.version,
                why: ManualWhy::TooOld,
            },
            Outcome::Update(update) => self.install(update).await,
        }
    }

    async fn install(&self, update: Update) -> UpdateStatus {
        let version = update.version.clone();
        let manual = |reason| UpdateStatus::Manual {
            version: version.clone(),
            why: ManualWhy::Swap(reason),
        };
        let Some(installer) = self.installer else {
            return manual(ManualReason::NotInstalled);
        };
        let install = lock(installer).install().clone();
        let sys = Arc::clone(&self.config.system);
        match can_swap(sys.as_ref(), &install) {
            Ok(()) => {}
            Err(SwapError::Manual(reason)) => return manual(reason),
            Err(SwapError::RestartPending) => return UpdateStatus::ReadyToRestart(version),
            Err(e) => {
                tracing::warn!("the update can't be put in place: {e}");
                return UpdateStatus::Failed(Failure::Install);
            }
        }
        self.status
            .send_replace(UpdateStatus::Downloading(version.clone()));
        let dir = download_dir(&install, &self.config.state_dir);
        let made = private_dir(&dir).map_err(|e| DownloadFailure::Disk(e.into()));
        let downloaded = match made {
            Ok(()) => self.check.download(&update, &dir).await,
            Err(e) => Err(e),
        };
        let download = match downloaded {
            Ok(path) => path,
            Err(e) => {
                tracing::warn!("downloading the update: {e}");
                return UpdateStatus::Failed(match e {
                    DownloadFailure::Disk(why) => Failure::Disk(why),
                    _ => Failure::Download,
                });
            }
        };
        let installer = Arc::clone(installer);
        let swapped =
            tokio::task::spawn_blocking(move || lock(&installer).swap(sys.as_ref(), &download))
                .await;
        match swapped {
            Ok(Ok(())) | Ok(Err(SwapError::RestartPending)) => {
                UpdateStatus::ReadyToRestart(version)
            }
            Ok(Err(SwapError::Manual(reason))) => manual(reason),
            Ok(Err(SwapError::Stranded { old_app })) => {
                tracing::error!(
                    "the update failed and the old app is at {}",
                    old_app.display()
                );
                UpdateStatus::Failed(Failure::Stranded(old_app))
            }
            Ok(Err(e)) => {
                tracing::warn!("putting the update in place: {e}");
                UpdateStatus::Failed(Failure::Install)
            }
            Err(e) => {
                tracing::warn!("putting the update in place: {e}");
                UpdateStatus::Failed(Failure::Install)
            }
        }
    }
}

/// An AppImage is downloaded beside itself, so the swap is one rename on one disk;
/// anything else goes to the updater's own folder, which may still have to be made.
fn download_dir(install: &Install, state_dir: &Path) -> PathBuf {
    match (install.kind(), install.app().parent()) {
        (super::swap::InstallKind::LinuxAppImage, Some(dir)) => dir.to_owned(),
        _ => state_dir.join("downloads"),
    }
}
