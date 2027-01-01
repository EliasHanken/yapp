//! Updates in the desktop app (beta slice 3, step 6; ADR-0018): the updater runs for the
//! whole app (not per account), Settings › About and updates shows its state with the
//! channel and "Check now", and a version that waits for you says so at the foot of the sidebar
//! (`update_notice.rs`) and as a quiet dot on the settings button.
//! "Restart to update" never interrupts a call or a share, and keeps your drafts
//! (`restarting.rs`).

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallState, ScreenShare};
use yapp_client_core::updater::swap::{
    CodeRequirement, Install, InstallKind, ManualReason, RealSystem,
};
use yapp_client_core::updater::{
    Channel, DiskTrouble, Failure, ManualWhy, Pause, Platform, TrustedKeys, UpdateCheckConfig,
    UpdateSource, UpdateStatus, Updater, UpdaterConfig, Version, this_build_source,
};

use yapp_protocol::share::ShareSlot;

use crate::theme::Theme;

/// Where a person downloads YAPP by hand (*to decide: a site of our own*).
pub(crate) const DOWNLOAD_PAGE: &str = "https://github.com/EliasHanken/yapp/releases";

/// What a button to [`DOWNLOAD_PAGE`] is called beside [`HOW_TO_GET_IT`].
pub(crate) const GO_TO_DOWNLOAD: &str = "Go to the download";

/// How to get a program that belongs beside the app and isn't there, said with a button to
/// [`DOWNLOAD_PAGE`].
pub(crate) const HOW_TO_GET_IT: &str = if cfg!(windows) {
    ON_WINDOWS
} else {
    "Download YAPP again to get it."
};

/// Names the file: the page has those for every system, and the server's. The installer puts
/// YAPP in its own folder, so whoever ran it from another finds the whole one in the Start menu.
const ON_WINDOWS: &str = "To get it, download the newest file that ends in \
                          windows-x86_64-setup.exe, quit YAPP and run the file. Then open YAPP \
                          from the Start menu.";

/// The first check, a little after start so it doesn't compete with signing in.
const FIRST_CHECK: Duration = Duration::from_secs(60);

/// How long saving your drafts may take before the restart says so, and can go without.
pub(crate) const SLOW_AFTER: Duration = Duration::from_secs(3);

/// How long a call has been over before the restart that waited for it comes.
pub(crate) const AFTER_A_CALL: Duration = Duration::from_secs(2);

/// What the page offers next to the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateAction {
    CheckNow,
    Restart,
    Download,
}

/// What the page says about updates, and the one thing it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateLine {
    pub text: String,
    pub action: Option<UpdateAction>,
}

fn line(text: impl Into<String>, action: Option<UpdateAction>) -> UpdateLine {
    UpdateLine {
        text: text.into(),
        action,
    }
}

/// The line for `status`. Only [`UpdateStatus::UpToDate`] says "up to date": a check
/// that failed or was refused says so.
pub(crate) fn update_line(status: &UpdateStatus) -> UpdateLine {
    use UpdateAction::{CheckNow, Download, Restart};
    let later = "YAPP will try again later.";
    match status {
        UpdateStatus::NotChecked => line("Not checked yet.", Some(CheckNow)),
        UpdateStatus::Checking => line("Checking for updates…", None),
        UpdateStatus::UpToDate => line("YAPP is up to date.", Some(CheckNow)),
        UpdateStatus::Downloading(v) => line(format!("Downloading version {v}…"), None),
        UpdateStatus::ReadyToRestart(v) => line(
            format!("Version {v} is ready. Restart YAPP to use it."),
            Some(Restart),
        ),
        UpdateStatus::Manual { version, why } => line(manual_text(version, why), Some(Download)),
        UpdateStatus::Paused(Pause::WrongClock) => line(
            "Updates are paused: your computer's clock looks wrong. Fix the date and time \
             to get updates.",
            Some(CheckNow),
        ),
        UpdateStatus::Paused(Pause::DamagedSerials) => line(
            "Updates are paused: YAPP's record of past updates can't be read. Download \
             YAPP again to fix it.",
            Some(Download),
        ),
        UpdateStatus::CantRun(why) => {
            line(format!("Updates can't run in this build: {why}."), None)
        }
        UpdateStatus::Failed(failure) => match failure {
            Failure::Unreachable => line(
                format!("Couldn't reach the update server. {later}"),
                Some(CheckNow),
            ),
            Failure::Changing => line(
                "A new version was being published. YAPP will check again shortly.",
                Some(CheckNow),
            ),
            Failure::Expired => line(
                format!("The update information has expired. {later}"),
                Some(CheckNow),
            ),
            Failure::Refused => line(
                format!(
                    "The update information didn't check out, so nothing was installed. {later}"
                ),
                Some(CheckNow),
            ),
            Failure::Download => line(
                format!("The download failed, so nothing was installed. {later}"),
                Some(CheckNow),
            ),
            Failure::Disk(why) => line(disk_text(*why, later), Some(CheckNow)),
            Failure::Install => line(
                format!("The update couldn't be put in place; this version still works. {later}"),
                Some(CheckNow),
            ),
            Failure::Stranded(old_app) => line(
                format!(
                    "The update failed, and the previous app is at {}. Download YAPP again \
                     to fix it.",
                    old_app.display()
                ),
                Some(Download),
            ),
        },
    }
}

/// What went wrong with this computer's disk, and what helps. Without a path: a folder's
/// name is often a person's.
fn disk_text(why: DiskTrouble, later: &str) -> String {
    match why {
        DiskTrouble::Full => "Your disk is full, so nothing was installed. Make some room, then \
                              check again."
            .into(),
        DiskTrouble::NotAllowed => format!(
            "YAPP isn't allowed to write in its own folder, so nothing was installed. {later}"
        ),
        DiskTrouble::Missing => format!(
            "The folder YAPP downloads updates to is missing, so nothing was installed. {later}"
        ),
        DiskTrouble::Other(kind) => {
            format!("YAPP couldn't write to disk ({kind}), so nothing was installed. {later}")
        }
    }
}

fn manual_text(version: &Version, why: &ManualWhy) -> String {
    let download = "Download it to update.";
    match why {
        ManualWhy::TooOld => {
            format!("Version {version} is out and needs a fresh install. {download}")
        }
        ManualWhy::Swap(ManualReason::Translocated) => format!(
            "Version {version} is out. Move YAPP to your Applications folder so it can update \
             itself, or download it."
        ),
        ManualWhy::Swap(ManualReason::ReadOnly) => format!(
            "Version {version} is out, but YAPP can't update itself in the folder it's in. \
             {download}"
        ),
        ManualWhy::Swap(ManualReason::NotInstalled) => format!(
            "Version {version} is out, but this copy of YAPP can't update itself. {download}"
        ),
        ManualWhy::Swap(ManualReason::UnsignedBuild) => format!(
            "Version {version} is out. This is an unsigned build, which doesn't update \
             itself. {download}"
        ),
        ManualWhy::Swap(ManualReason::LeftoverInTheWay) => format!(
            "Version {version} is out, but files from earlier updates are in the way. \
             {download}"
        ),
    }
}

/// The line for a build that has no update source compiled in: one somebody made from the source
/// code. The released one is a press away.
pub(crate) fn no_updates_line() -> UpdateLine {
    line(
        "This YAPP was built from the source code, so it doesn't update itself. The one you \
         download does.",
        Some(UpdateAction::Download),
    )
}

/// "Unsigned build" on macOS when this build doesn't require our team's signature of
/// its updates (and so doesn't update itself).
pub(crate) fn signing_note(
    platform: Option<Platform>,
    required: &CodeRequirement,
) -> Option<&'static str> {
    (platform == Some(Platform::MacosAarch64) && !required.is_ours()).then_some("unsigned build")
}

/// Whether "Restart to update" waits: never in the middle of a call or a share. One that's
/// being stopped may still be captured.
fn cuts_something(call: CallState, shares: &[ScreenShare]) -> bool {
    let shared = |share: &ScreenShare| share.target().is_some() || *share == ScreenShare::Stopping;
    call != CallState::Idle || shares.iter().any(shared)
}

/// Whether a restart has to wait, as things are for `client`.
pub(crate) fn restart_has_to_wait(client: &ClientHandle) -> bool {
    let shares = ShareSlot::BOTH.map(|slot| client.your_share(slot));
    client.voice_here().is_some() || cuts_something(client.call_state(), &shares)
}

/// How far the restart is that you asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Restart {
    #[default]
    NotAsked,
    /// It comes once the call is over.
    WhenCallEnds,
    /// It comes once your drafts are saved.
    Saving,
    /// That takes longer than it should.
    SavingLong,
    /// YAPP is quitting.
    Going,
}

/// What a press on the restart's button asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartPress {
    Now,
    WhenCallEnds,
    /// Without waiting for the drafts any longer.
    Anyway,
    /// It isn't to come after all.
    TakeBack,
}

/// What the notice and Settings say of the restart, and the button they have for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RestartOffer {
    /// In a few words, what's going on.
    pub says: Option<&'static str>,
    /// The same where there's room for a sentence.
    pub detail: Option<&'static str>,
    pub button: &'static str,
    /// What the button does: nothing while YAPP restarts.
    pub press: Option<RestartPress>,
    /// "Cancel" stands beside it.
    pub may_take_back: bool,
}

/// What takes a restart back.
pub(crate) const TAKE_BACK: &str = "Cancel";

impl Restart {
    fn offer(self, in_a_call: bool) -> RestartOffer {
        let offer = |button, press| RestartOffer {
            says: None,
            detail: None,
            button,
            press,
            may_take_back: false,
        };
        let planned = |says, detail| RestartOffer {
            says: Some(says),
            detail: Some(detail),
            ..offer(TAKE_BACK, Some(RestartPress::TakeBack))
        };
        match (self, in_a_call) {
            (Restart::NotAsked, false) => offer("Restart to update", Some(RestartPress::Now)),
            (Restart::NotAsked, true) => offer(
                "Restart when the call ends",
                Some(RestartPress::WhenCallEnds),
            ),
            (Restart::WhenCallEnds, true) => planned(
                "Restarts when the call ends",
                "YAPP restarts when the call ends.",
            ),
            (Restart::WhenCallEnds, false) => {
                planned("Restarts in a moment", "YAPP restarts in a moment.")
            }
            (Restart::Saving | Restart::Going, _) => offer("Restarting…", None),
            (Restart::SavingLong, _) => RestartOffer {
                says: Some("Still saving your drafts"),
                detail: Some(
                    "YAPP is still saving your drafts. If you restart now, what you wrote last \
                     may be lost.",
                ),
                may_take_back: true,
                ..offer("Restart anyway", Some(RestartPress::Anyway))
            },
        }
    }
}

/// A new version that waits for you, by what gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Waiting {
    /// It's in place: the next start runs it.
    Restart(Version),
    /// This app can't take it by itself: you download it.
    Download(Version),
}

fn waiting(status: &UpdateStatus) -> Option<Waiting> {
    match status {
        UpdateStatus::ReadyToRestart(v) => Some(Waiting::Restart(v.clone())),
        UpdateStatus::Manual { version, .. } => Some(Waiting::Download(version.clone())),
        _ => None,
    }
}

/// How to start the new app once this one (process `pid`) has quit: a shell (PowerShell
/// on Windows) waits for the old process to end, then opens the new app.
pub(crate) fn relaunch(install: &Install, pid: u32) -> Command {
    let wait_then = |open: &str| {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(format!(
                "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; exec {open} \"$1\""
            ))
            .arg(pid.to_string())
            .arg(install.app());
        cmd
    };
    match install.kind() {
        InstallKind::MacBundle => wait_then("/usr/bin/open"),
        InstallKind::LinuxAppImage => wait_then(""),
        InstallKind::WindowsExe => {
            // Windows' own PowerShell waits for this process, so two never share the
            // cache and session (*to verify on the beta's Windows versions*).
            let app = install.app().to_string_lossy().replace('\'', "''");
            let mut cmd = yapp_quiet_start::command("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(format!(
                    "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
                 Start-Process -FilePath '{app}'"
                ));
            cmd
        }
    }
}

/// The app's updater and what it last said.
pub(crate) struct Updates {
    updater: Option<Updater>,
    install: Option<Install>,
    status: UpdateStatus,
    /// The version that waits for you. A check on the way, or one that failed, doesn't take
    /// it back: what one finds does.
    waiting: Option<Waiting>,
    /// The one whose notice you put away, until YAPP starts again.
    put_away: Option<Waiting>,
    /// When the update server last answered, since YAPP started.
    checked_at: Option<OffsetDateTime>,
    /// The restart you asked for.
    restart: Restart,
    /// What brings it. Without them it doesn't come.
    on_its_way: Vec<Task<()>>,
    /// Why the last "Restart to update" didn't restart. Said until what's offered changes.
    restart_error: Option<String>,
    /// Whether a call or a share goes on, as last heard.
    in_a_call: bool,
    /// How often a test asked for a check.
    #[cfg(test)]
    pub asked: usize,
    _watch: Option<Task<()>>,
}

struct AppUpdates(Entity<Updates>);

impl Global for AppUpdates {}

impl Updates {
    #[cfg(test)]
    pub fn without_updater() -> Updates {
        Updates::idle(UpdateStatus::NotChecked)
    }

    /// No updater, because `why` (a malformed source or key compiled in).
    pub fn cant_run(why: String) -> Updates {
        Updates::idle(UpdateStatus::CantRun(why))
    }

    fn idle(status: UpdateStatus) -> Updates {
        Updates {
            updater: None,
            install: None,
            waiting: waiting(&status),
            status,
            put_away: None,
            checked_at: None,
            restart: Restart::NotAsked,
            on_its_way: Vec::new(),
            restart_error: None,
            in_a_call: false,
            #[cfg(test)]
            asked: 0,
            _watch: None,
        }
    }

    pub fn line(&self) -> UpdateLine {
        match (&self.updater, &self.status) {
            (None, UpdateStatus::NotChecked) => no_updates_line(),
            _ => update_line(&self.status),
        }
    }

    /// The updater says `status`, at `now`.
    fn became(&mut self, status: UpdateStatus, now: OffsetDateTime) {
        if self.is_an_answer(&status) {
            self.checked_at = Some(now);
        }
        // A check that failed says nothing of the version it found before.
        if !matches!(status, UpdateStatus::Checking | UpdateStatus::Failed(_)) {
            let waiting = waiting(&status);
            if waiting != self.waiting {
                self.restart_error = None;
            }
            if self.restart == Restart::WhenCallEnds
                && !matches!(waiting, Some(Waiting::Restart(_)))
            {
                self.take_back_restart();
            }
            self.waiting = waiting;
        }
        self.status = status;
    }

    /// Whether `status` means the update server just answered. A version that's in place
    /// already is said again without asking it.
    fn is_an_answer(&self, status: &UpdateStatus) -> bool {
        use UpdateStatus::{Downloading, Manual, ReadyToRestart, UpToDate};
        match status {
            UpToDate | Downloading(_) | Manual { .. } => true,
            ReadyToRestart(_) => !matches!(self.status, Downloading(_) | ReadyToRestart(_)),
            _ => false,
        }
    }

    pub fn waiting(&self) -> Option<&Waiting> {
        self.waiting.as_ref()
    }

    /// What it says while it gets a version, and once that's in place. Nothing of a version it
    /// can't take by itself, or a check that failed.
    pub fn gets_one(&self) -> Option<String> {
        use UpdateStatus::{Downloading, ReadyToRestart};
        matches!(self.status, Downloading(_) | ReadyToRestart(_)).then(|| self.line().text)
    }

    /// The version to tell of at the foot of the sidebar: the one that waits, unless you put it away.
    pub fn notice(&self) -> Option<&Waiting> {
        let put_away = self.put_away.as_ref();
        self.waiting().filter(|w| Some(*w) != put_away)
    }

    /// Say no more of the version that waits, until YAPP starts again. The dot stays.
    pub fn put_notice_away(&mut self) {
        self.put_away = self.waiting.clone();
    }

    pub fn checked_at(&self) -> Option<OffsetDateTime> {
        self.checked_at
    }

    /// The channel followed, as the updater keeps it; none when there's no updater
    /// running (a build without updates, or one that can't run).
    pub fn channel(&self) -> Option<Channel> {
        match (&self.updater, &self.status) {
            (_, UpdateStatus::CantRun(_)) | (None, _) => None,
            (Some(u), _) => Some(u.channel()),
        }
    }

    pub fn check_now(&mut self) {
        #[cfg(test)]
        {
            self.asked += 1;
        }
        if let Some(u) = &self.updater {
            u.check_now();
        }
    }

    /// Ask the updater to follow `channel`; the page shows it once the updater has it.
    pub fn set_channel(&mut self, channel: Channel) {
        if let Some(u) = &self.updater {
            u.set_channel(channel);
        }
    }

    pub fn restart_error(&self) -> Option<&str> {
        self.restart_error.as_deref()
    }

    /// What to say and offer of the restart now.
    pub fn restart_offer(&self, in_a_call: bool) -> RestartOffer {
        self.restart.offer(in_a_call)
    }

    /// Whether you asked for a restart that hasn't come yet.
    pub fn restart_asked(&self) -> bool {
        self.restart != Restart::NotAsked
    }

    /// A call or a share goes on, or none does (any more). Whether that's new. A restart that
    /// was saving the drafts waits for the call too.
    pub fn call_goes_on(&mut self, goes_on: bool) -> bool {
        let (was, before) = (self.in_a_call, self.restart);
        self.in_a_call = goes_on;
        if was != goes_on {
            self.restart_error = None;
        }
        if goes_on && self.restart_asked() {
            self.restart_when_call_ends();
        }
        (was, before) != (self.in_a_call, self.restart)
    }

    /// Whether a restart waits for a call that's over, and nothing brings it yet.
    pub fn restart_is_due(&self) -> bool {
        self.restart == Restart::WhenCallEnds && !self.in_a_call && self.on_its_way.is_empty()
    }

    /// Restart once the call is over.
    pub fn restart_when_call_ends(&mut self) {
        if self.restart != Restart::Going {
            self.asked_for(Restart::WhenCallEnds);
        }
    }

    /// No restart after all, unless YAPP is quitting already.
    pub fn take_back_restart(&mut self) {
        if self.restart != Restart::Going {
            self.restart = Restart::NotAsked;
            self.on_its_way.clear();
        }
    }

    /// Claim the restart: false if one is already under way.
    pub fn begin_restart(&mut self) -> bool {
        let first = matches!(self.restart, Restart::NotAsked | Restart::WhenCallEnds);
        if first {
            self.asked_for(Restart::Saving);
        }
        first
    }

    fn asked_for(&mut self, restart: Restart) {
        self.restart = restart;
        self.on_its_way.clear();
        self.restart_error = None;
        // How it goes is said in the notice, also if you'd put that away.
        self.put_away = None;
    }

    /// `tasks` bring the restart. Taken back, they end.
    pub fn restart_is_on_its_way(&mut self, tasks: impl IntoIterator<Item = Task<()>>) {
        self.on_its_way = tasks.into_iter().collect();
    }

    /// The drafts should have been saved by now.
    pub fn saving_takes_long(&mut self) {
        if self.restart == Restart::Saving {
            self.restart = Restart::SavingLong;
        }
    }

    /// The restart didn't happen, for `why`: say so, and let it be tried again.
    pub fn restart_failed(&mut self, why: String) {
        self.restart = Restart::NotAsked;
        self.on_its_way.clear();
        self.restart_error = Some(why);
    }

    /// Start the new app after this one quits, then quit. A failure is kept, to say. Only once
    /// it's been [begun](Self::begin_restart).
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.restart, Restart::Saving | Restart::SavingLong) {
            return;
        }
        self.restart = Restart::Going;
        cx.notify();
        let Some(install) = &self.install else {
            self.restart_failed(
                "YAPP doesn't know where it's installed. Quit and open it again.".into(),
            );
            cx.notify();
            return;
        };
        match relaunch(install, std::process::id()).spawn() {
            Ok(_) => cx.quit(),
            Err(e) => {
                log::warn!("restarting for the update: {e}");
                self.restart_failed(format!(
                    "YAPP couldn't restart itself: {e}. Quit and open it again."
                ));
                cx.notify();
            }
        }
    }
}

/// How this app asks our update host for anything.
pub(crate) fn asking(source: UpdateSource, keys: TrustedKeys) -> UpdateCheckConfig {
    UpdateCheckConfig {
        source,
        keys,
        app_version: Version::parse(env!("CARGO_PKG_VERSION"))
            .unwrap_or_else(|_| Version::new(0, 0, 0)),
        timeout: Duration::from_secs(30),
        extra_root_certs: Vec::new(),
    }
}

/// Start the updater for the whole app, on `rt`, keeping its files under `data_dir`.
/// A build without an update source gets an `Updates` that says so.
pub(crate) fn start(rt: &crate::job::Jobs, data_dir: &Path, cx: &mut App) {
    #[cfg(debug_assertions)]
    match crate::dev_update::status(std::env::var(crate::dev_update::VAR).ok().as_deref()) {
        Ok(None) => {}
        Ok(Some(made_up)) => {
            let updates = cx.new(|_| Updates::idle(made_up));
            return cx.set_global(AppUpdates(updates));
        }
        Err(e) => {
            eprintln!("yapp-gpui: {e}");
            std::process::exit(2);
        }
    }
    let install = Install::of_this_process();
    let (source, cant_run) = match this_build_source() {
        None => (None, None),
        Some(Ok(source)) => (Some(source), None),
        Some(Err(why)) => {
            log::error!("updates are off: {why}");
            (None, Some(why))
        }
    };
    if let Some(why) = cant_run {
        let entity = cx.new(|_| Updates::cant_run(why));
        cx.set_global(AppUpdates(entity));
        return;
    }
    let updater = source
        .zip(Platform::this())
        .map(|((source, keys), platform)| {
            let system = match &install {
                // Made now, before any swap, so it knows which file the running app is.
                Some(i) => RealSystem::for_this_process(i),
                None => RealSystem::default(),
            };
            Updater::start(
                rt,
                UpdaterConfig {
                    check: asking(source, keys),
                    platform,
                    install: install.clone(),
                    system: Arc::new(system),
                    state_dir: data_dir.join("updates"),
                    first_check: Some(FIRST_CHECK),
                },
            )
        });
    let entity = cx.new(|cx| {
        let watch = updater.as_ref().map(|u| {
            let mut changes = u.subscribe();
            cx.spawn(async move |this, cx| {
                while changes.changed().await.is_ok() {
                    let status = changes.borrow_and_update().clone();
                    let updated = this.update(cx, |this: &mut Updates, cx| {
                        this.became(status, OffsetDateTime::now_utc());
                        cx.notify();
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            })
        });
        let status = (updater.as_ref()).map_or(UpdateStatus::NotChecked, Updater::status);
        Updates {
            updater,
            install,
            _watch: watch,
            ..Updates::idle(status)
        }
    });
    cx.set_global(AppUpdates(entity));
}

/// The app's updates, once [`start`]ed.
pub(crate) fn updates(cx: &App) -> Option<Entity<Updates>> {
    cx.try_global::<AppUpdates>().map(|u| u.0.clone())
}

/// The quiet dot: small, in the accent colour, and named for assistive technology.
pub(crate) fn quiet_dot(t: &Theme) -> gpui::Div {
    use gpui::{Styled as _, div, px};
    div()
        .size(px(7.0))
        .flex_none()
        .rounded_full()
        .bg(t.colors.accent)
}

/// Whether the settings button wears the quiet dot now.
pub(crate) fn dot(cx: &App) -> bool {
    updates(cx).is_some_and(|u| u.read(cx).waiting().is_some())
}

/// Whether every sidebar says so too (`update_notice.rs`): you haven't put that away.
pub(crate) fn says_so(cx: &App) -> bool {
    updates(cx).is_some_and(|u| u.read(cx).notice().is_some())
}

/// Whether a version is in place and you haven't asked for the restart yet.
pub(crate) fn restart_waits(cx: &App) -> bool {
    updates(cx).is_some_and(|u| {
        let u = u.read(cx);
        matches!(u.waiting(), Some(Waiting::Restart(_))) && !u.restart_asked()
    })
}

/// An updater that says what a test has it say. It checks, downloads and restarts nothing.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub(crate) fn version(text: &str) -> Version {
        text.parse().expect("a version")
    }

    pub(crate) fn ready(text: &str) -> UpdateStatus {
        UpdateStatus::ReadyToRestart(version(text))
    }

    pub(crate) fn manual(text: &str) -> UpdateStatus {
        UpdateStatus::Manual {
            version: version(text),
            why: ManualWhy::TooOld,
        }
    }

    /// Start one, before what follows it is made.
    pub(crate) fn start(cx: &mut App) {
        let updates = cx.new(|_| Updates::without_updater());
        cx.set_global(AppUpdates(updates));
    }

    /// Have it say `status` now.
    pub(crate) fn say(status: UpdateStatus, cx: &mut App) {
        let updates = updates(cx).expect("started");
        updates.update(cx, |u, cx| {
            u.became(status, OffsetDateTime::now_utc());
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use yapp_client_core::call::{ShareStop, ShareTarget};

    use super::*;

    fn v(text: &str) -> Version {
        text.parse().unwrap()
    }

    #[test]
    fn the_installer_people_are_told_to_download_is_the_one_we_make() {
        let installer = include_str!("../../../packaging/windows/yapp.iss");
        assert!(installer.contains("OutputBaseFilename=YAPP-{#AppVersion}-windows-x86_64-setup"));
        assert!(ON_WINDOWS.contains(" windows-x86_64-setup.exe"));
    }

    #[test]
    fn a_build_of_ones_own_says_why_it_stays_as_it_is_and_offers_the_released_one() {
        let own = no_updates_line();
        assert!(own.text.contains("built from the source code"));
        assert_eq!(own.action, Some(UpdateAction::Download));
    }

    /// Every state, refusals included.
    fn every_status() -> Vec<UpdateStatus> {
        let mut all = vec![
            UpdateStatus::NotChecked,
            UpdateStatus::Checking,
            UpdateStatus::UpToDate,
            UpdateStatus::Downloading(v("1.4.0")),
            UpdateStatus::ReadyToRestart(v("1.4.0")),
            UpdateStatus::Paused(Pause::WrongClock),
            UpdateStatus::Paused(Pause::DamagedSerials),
            UpdateStatus::Manual {
                version: v("1.4.0"),
                why: ManualWhy::TooOld,
            },
        ];
        for reason in [
            ManualReason::Translocated,
            ManualReason::ReadOnly,
            ManualReason::NotInstalled,
            ManualReason::UnsignedBuild,
            ManualReason::LeftoverInTheWay,
        ] {
            all.push(UpdateStatus::Manual {
                version: v("1.4.0"),
                why: ManualWhy::Swap(reason),
            });
        }
        for failure in [
            Failure::Unreachable,
            Failure::Changing,
            Failure::Expired,
            Failure::Refused,
            Failure::Download,
            Failure::Disk(DiskTrouble::Full),
            Failure::Disk(DiskTrouble::NotAllowed),
            Failure::Disk(DiskTrouble::Missing),
            Failure::Disk(DiskTrouble::Other(std::io::ErrorKind::TimedOut)),
            Failure::Install,
            Failure::Stranded(PathBuf::from("/Applications/.YAPP.app.old")),
        ] {
            all.push(UpdateStatus::Failed(failure));
        }
        all.push(UpdateStatus::CantRun("no TLS roots".into()));
        all
    }

    #[test]
    fn a_clock_far_behind_says_updates_are_paused() {
        assert_eq!(
            update_line(&UpdateStatus::Paused(Pause::WrongClock)).text,
            "Updates are paused: your computer's clock looks wrong. Fix the date and time to \
             get updates."
        );
    }

    #[test]
    fn only_a_check_that_worked_says_up_to_date() {
        for status in every_status() {
            let text = update_line(&status).text;
            assert_eq!(
                text.contains("up to date"),
                status == UpdateStatus::UpToDate,
                "{status:?}: {text}"
            );
        }
    }

    #[test]
    fn every_state_offers_what_can_be_done() {
        for status in every_status() {
            let action = update_line(&status).action;
            let expected = match &status {
                UpdateStatus::Checking
                | UpdateStatus::Downloading(_)
                | UpdateStatus::CantRun(_) => None,
                UpdateStatus::ReadyToRestart(_) => Some(UpdateAction::Restart),
                UpdateStatus::Manual { .. }
                | UpdateStatus::Paused(Pause::DamagedSerials)
                | UpdateStatus::Failed(Failure::Stranded(_)) => Some(UpdateAction::Download),
                _ => Some(UpdateAction::CheckNow),
            };
            assert_eq!(action, expected, "{status:?}");
        }
    }

    #[test]
    fn a_disk_that_cant_be_written_says_why() {
        let says = |why| update_line(&UpdateStatus::Failed(Failure::Disk(why))).text;
        assert_eq!(
            says(DiskTrouble::Full),
            "Your disk is full, so nothing was installed. Make some room, then check again."
        );
        assert!(says(DiskTrouble::NotAllowed).contains("isn't allowed to write"));
        assert!(says(DiskTrouble::Missing).contains("is missing"));
        assert_eq!(
            says(DiskTrouble::Other(std::io::ErrorKind::TimedOut)),
            "YAPP couldn't write to disk (timed out), so nothing was installed. YAPP will try \
             again later."
        );
    }

    #[test]
    fn a_manual_install_says_why_and_offers_the_download() {
        let line = update_line(&UpdateStatus::Manual {
            version: v("1.4.0"),
            why: ManualWhy::Swap(ManualReason::Translocated),
        });
        assert_eq!(
            line.text,
            "Version 1.4.0 is out. Move YAPP to your Applications folder so it can update \
             itself, or download it."
        );
        assert_eq!(line.action, Some(UpdateAction::Download));
    }

    #[test]
    fn an_unsigned_mac_build_says_so() {
        let mac = Some(Platform::MacosAarch64);
        assert_eq!(
            signing_note(mac, &CodeRequirement::Unsigned),
            Some("unsigned build")
        );
        assert_eq!(
            signing_note(mac, &CodeRequirement::AnyValidSignature),
            Some("unsigned build")
        );
        assert_eq!(
            signing_note(mac, &CodeRequirement::team("ABCDE12345").unwrap()),
            None
        );
        assert_eq!(
            signing_note(Some(Platform::LinuxX86_64), &CodeRequirement::Unsigned),
            None
        );
    }

    #[test]
    fn no_restart_while_in_a_call() {
        let off = ScreenShare::Off;
        for call in [
            CallState::Connecting,
            CallState::Connected,
            CallState::Reconnecting,
            CallState::Unavailable,
        ] {
            assert!(cuts_something(call, std::slice::from_ref(&off)), "{call:?}");
        }
        for share in [
            ScreenShare::Starting(ShareTarget::Screen(1)),
            ScreenShare::On(ShareTarget::Screen(1)),
            ScreenShare::Stopping,
        ] {
            let second = [ScreenShare::Off, share];
            assert!(cuts_something(CallState::Idle, &second), "{second:?}");
        }
        assert!(!cuts_something(CallState::Idle, &[off]));
        assert!(
            !cuts_something(CallState::Idle, &[ScreenShare::Stopped(ShareStop::You)]),
            "a share that stopped doesn't hold the restart"
        );
    }

    #[test]
    fn the_dot_shows_only_when_an_update_waits_for_you() {
        for status in every_status() {
            assert_eq!(
                waiting(&status).is_some(),
                matches!(
                    status,
                    UpdateStatus::ReadyToRestart(_) | UpdateStatus::Manual { .. }
                ),
                "{status:?}"
            );
        }
    }

    #[test]
    fn the_restart_waits_for_this_app_to_quit_then_opens_the_new_one() {
        let mac = Install::new(
            InstallKind::MacBundle,
            PathBuf::from("/Applications/YAPP.app"),
        );
        let cmd = relaunch(&mac, 4242);
        assert_eq!(cmd.get_program(), "/bin/sh");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-c",
                "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$1\"",
                "4242",
                "/Applications/YAPP.app",
            ]
        );
    }

    #[test]
    fn on_windows_the_new_exe_starts_only_after_this_one_has_quit() {
        let windows = Install::new(
            InstallKind::WindowsExe,
            PathBuf::from("C:/Users/O'Neil/YAPP/YAPP.exe"),
        );
        let cmd = relaunch(&windows, 4242);
        assert_eq!(cmd.get_program(), "powershell.exe");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Wait-Process -Id 4242 -ErrorAction SilentlyContinue; \
                 Start-Process -FilePath 'C:/Users/O''Neil/YAPP/YAPP.exe'",
            ]
        );
    }

    #[test]
    fn a_check_on_the_way_or_failed_keeps_the_waiting_version() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut updates = Updates::without_updater();
        updates.became(testing::manual("1.4.0"), now);
        for status in [
            UpdateStatus::Checking,
            UpdateStatus::Failed(Failure::Unreachable),
        ] {
            updates.became(status, now);
            assert_eq!(updates.waiting(), Some(&Waiting::Download(v("1.4.0"))));
        }
        updates.became(UpdateStatus::UpToDate, now);
        assert_eq!(updates.waiting(), None, "what the check found does");
    }

    #[test]
    fn a_notice_put_away_stays_away_for_that_version() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let mut updates = Updates::without_updater();
        updates.became(testing::manual("1.4.0"), now);
        updates.put_notice_away();
        assert_eq!(updates.notice(), None);
        assert!(updates.waiting().is_some(), "the dot stays");
        for status in [UpdateStatus::Checking, testing::manual("1.4.0")] {
            updates.became(status, now);
            assert_eq!(updates.notice(), None);
        }
        updates.became(testing::manual("1.5.0"), now);
        assert_eq!(updates.notice(), Some(&Waiting::Download(v("1.5.0"))));
    }

    #[test]
    fn last_checked_is_when_the_server_last_answered() {
        let at = |s| OffsetDateTime::UNIX_EPOCH + Duration::from_secs(s);
        let mut updates = Updates::without_updater();
        let steps = [
            (UpdateStatus::Checking, None),
            (UpdateStatus::Failed(Failure::Unreachable), None),
            (UpdateStatus::UpToDate, Some(at(3))),
            (UpdateStatus::Failed(Failure::Unreachable), Some(at(3))),
            (UpdateStatus::Downloading(v("1.4.0")), Some(at(5))),
            (testing::ready("1.4.0"), Some(at(5))),
            // Said again when asked, without a check.
            (testing::ready("1.4.0"), Some(at(5))),
        ];
        for (second, (status, checked)) in (1..).zip(steps) {
            updates.became(status.clone(), at(second));
            assert_eq!(updates.checked_at(), checked, "{second}: {status:?}");
        }
    }

    #[test]
    fn a_second_click_on_restart_does_nothing() {
        let mut updates = Updates::without_updater();
        assert!(updates.begin_restart());
        assert!(!updates.begin_restart(), "already restarting");
        updates.restart_failed("no shell".into());
        assert!(
            updates.begin_restart(),
            "a failed restart can be tried again"
        );
    }

    #[test]
    fn why_it_didnt_restart_is_said_until_something_changes() {
        fn says(updates: &mut Updates, version: &str) {
            updates.became(testing::ready(version), OffsetDateTime::UNIX_EPOCH)
        }
        let mut updates = Updates::without_updater();
        says(&mut updates, "1.4.0");
        let mut after = |change: fn(&mut Updates)| {
            updates.begin_restart();
            updates.restart_failed("no shell".into());
            change(&mut updates);
            updates.restart_error().is_some()
        };
        let now_in_a_call = |u: &mut Updates| {
            u.call_goes_on(true);
        };
        assert!(!after(now_in_a_call));
        assert!(after(now_in_a_call), "the same call");
        assert!(!after(|u| {
            u.call_goes_on(false);
        }));
        assert!(!after(|u| {
            u.begin_restart();
        }));
        assert!(after(|u| says(u, "1.4.0")), "the same version");
        assert!(!after(|u| says(u, "1.5.0")));
    }

    #[test]
    fn a_malformed_compiled_in_source_says_updates_cant_run() {
        let updates = Updates::cant_run("the update key compiled in isn't a public key".into());
        assert_eq!(
            updates.line().text,
            "Updates can't run in this build: the update key compiled in isn't a public key."
        );
        assert_eq!(updates.channel(), None);
    }

    #[test]
    fn an_updater_that_cant_run_says_why_and_offers_nothing() {
        let line = update_line(&UpdateStatus::CantRun("no TLS roots".into()));
        assert_eq!(line.text, "Updates can't run in this build: no TLS roots.");
        assert_eq!(line.action, None);
    }
}
