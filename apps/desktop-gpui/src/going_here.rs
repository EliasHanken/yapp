//! The bots and panels that this computer keeps going while YAPP is open, for whoever is signed
//! in. YAPP starts its helper for each (`yapp_helper_program::going`); this knows what they said
//! yes to ([`kept`]), how each one goes and what it says. That's kept here alone: it's sent
//! nowhere.

use std::collections::{HashMap, VecDeque};

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use url::Url;
use yapp_client_core::ClientHandle;
use yapp_domain::{InstallationId, with_hidden_characters_written_out};
use yapp_helper_program::going::{End, Going, News, Start, look};
use yapp_helper_program::talk::{Go, Looked};

use self::kept::{Kept, Yeses};
use crate::job::Jobs;
use crate::panel_helper::PanelHelper;

pub(crate) mod kept;

/// How much of what one says is kept.
const LINES: usize = 200;
const CHARS: usize = 500;

/// Those of whoever is signed in.
struct TheirOwn(Option<Entity<GoingHere>>);

impl Global for TheirOwn {}

pub(crate) struct GoingHere {
    rt: Jobs,
    helper: PanelHelper,
    account: String,
    file: Yeses,
    yeses: Vec<Kept>,
    ones: HashMap<InstallationId, One>,
}

/// One that was started since YAPP was.
pub(crate) struct One {
    pub state: State,
    /// The last lines it said.
    lines: VecDeque<String>,
    /// When it was over last.
    pub over_at: Option<OffsetDateTime>,
    /// It stops once this is gone.
    going: Option<Going>,
    _hears: Task<()>,
}

impl One {
    pub(crate) fn said(&self) -> String {
        Vec::from_iter(self.lines.iter().map(String::as_str)).join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    Running,
    /// It broke, and is started again in so many seconds.
    Again(u64),
    Stopping,
    Over(End),
}

impl State {
    pub(crate) fn is_over(&self) -> bool {
        matches!(self, State::Over(_))
    }
}

/// `client` is signed in: start what they want started with YAPP.
pub(crate) fn signed_in(client: &ClientHandle, rt: &Jobs, cx: &mut App) {
    let Some(helper) = cx.try_global::<PanelHelper>().cloned() else {
        return;
    };
    let account = account_of(client);
    // Codes to save may come between two looks at the same chat.
    if of_theirs(cx).is_some_and(|here| here.read(cx).account == account) {
        return;
    }
    let server = client.server_address();
    if let Err(e) = Yeses::in_dir(&helper.data_dir).forget_at(Some(&server), Some(&account)) {
        log::warn!("couldn't forget what others may start here: {e}");
    }
    let here = cx.new(|cx| {
        let mut here = GoingHere::new(rt.clone(), helper, account);
        here.start_with_yapp(cx);
        here
    });
    cx.set_global(TheirOwn(Some(here)));
}

/// Nobody is any more: all of it stops, and nothing of it is kept.
pub(crate) fn signed_out(cx: &mut App) {
    if let Some(here) = of_theirs(cx) {
        cx.set_global(TheirOwn(None));
        here.update(cx, |here, cx| here.forget_all(cx));
    }
}

/// There's no session at `server`, or anywhere if there's none: it ended while YAPP was closed, or
/// is forgotten. What was said yes to in it is over too.
pub(crate) fn no_session_at(server: Option<&Url>, cx: &App) {
    let Some(helper) = cx.try_global::<PanelHelper>() else {
        return;
    };
    let server = server.map(|server| server.origin().ascii_serialization());
    let forgotten = Yeses::in_dir(&helper.data_dir).forget_at(server.as_deref(), None);
    if let Err(e) = forgotten {
        log::warn!("couldn't forget what may be started here: {e}");
    }
}

/// Those of whoever is signed in, if this YAPP can start any.
pub(crate) fn of_theirs(cx: &App) -> Option<Entity<GoingHere>> {
    cx.try_global::<TheirOwn>()?.0.clone()
}

fn account_of(client: &ClientHandle) -> String {
    kept::account(&client.server_address(), client.user().id)
}

impl GoingHere {
    fn new(rt: Jobs, helper: PanelHelper, account: String) -> GoingHere {
        let file = Yeses::in_dir(&helper.data_dir);
        GoingHere {
            rt,
            yeses: file.of(&account),
            helper,
            account,
            file,
            ones: HashMap::new(),
        }
    }

    pub(crate) fn account(&self) -> &str {
        &self.account
    }

    pub(crate) fn one(&self, installation: InstallationId) -> Option<&One> {
        self.ones.get(&installation)
    }

    /// What they said yes to for `installation`.
    pub(crate) fn yes_to(&self, installation: InstallationId) -> Option<&Kept> {
        self.yeses.iter().find(|k| k.installation == installation)
    }

    /// What's in `folder`, without starting any of it.
    pub(crate) fn look(
        &self,
        folder: std::path::PathBuf,
    ) -> impl Future<Output = Looked> + Send + 'static {
        let helper = self.helper.clone();
        async move {
            let helper = ready(helper).await?;
            look(&helper, &folder).await
        }
    }

    /// Start `what`, which they said yes to just now or before. With a `code` its folder is
    /// linked first.
    pub(crate) fn start(&mut self, what: Kept, code: Option<String>, cx: &mut Context<Self>) {
        let installation = what.installation;
        if self.one(installation).is_some_and(|o| !o.state.is_over()) {
            return;
        }
        let go = Go {
            is_bot: what.is_bot,
            run: what.run.clone(),
            game: what.game.clone(),
            server: what.server.clone(),
            installation: installation.to_string(),
            code,
        };
        let folder = what.folder.clone();
        self.yeses.retain(|kept| kept.installation != installation);
        self.yeses.push(what);
        self.write();
        let (says, mut news) = mpsc::unbounded_channel();
        let (helper, rt) = (self.helper.clone(), self.rt.clone());
        let hears = cx.spawn(async move |this, cx| {
            let ready = rt.spawn(ready(helper)).await;
            let started = this.update(cx, |this: &mut Self, cx| {
                let end = match ready {
                    // They pressed Stop meanwhile.
                    _ if this.is_stopping(installation) => End::Stopped,
                    Ok(Ok(helper)) => {
                        let start = Start { helper, folder, go };
                        let going = Going::start(&this.rt, start, move |news| {
                            // Nobody hears it once they're signed out.
                            let _ = says.send(news);
                        });
                        if let Some(one) = this.ones.get_mut(&installation) {
                            one.going = Some(going);
                        }
                        return true;
                    }
                    Ok(Err(why)) => End::DidntStart(why),
                    Err(e) => End::DidntStart(e.to_string()),
                };
                this.heard(installation, News::Over(end), cx);
                false
            });
            if !started.unwrap_or(false) {
                return;
            }
            while let Some(news) = news.recv().await {
                if this
                    .update(cx, |this, cx| this.heard(installation, news, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let one = One {
            state: State::Starting,
            lines: VecDeque::new(),
            over_at: None,
            going: None,
            _hears: hears,
        };
        self.ones.insert(installation, one);
        cx.notify();
    }

    fn start_with_yapp(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<_> = self.yeses.iter().filter(|k| k.with_yapp).cloned().collect();
        for what in wanted {
            self.start(what, None, cx);
        }
    }

    pub(crate) fn stop(&mut self, installation: InstallationId, cx: &mut Context<Self>) {
        let one = self.ones.get_mut(&installation);
        if let Some(one) = one.filter(|one| !one.state.is_over()) {
            one.going = None;
            one.state = State::Stopping;
            cx.notify();
        }
    }

    fn is_stopping(&self, installation: InstallationId) -> bool {
        self.one(installation)
            .is_none_or(|one| one.state == State::Stopping)
    }

    fn heard(&mut self, installation: InstallationId, news: News, cx: &mut Context<Self>) {
        let Some(one) = self.ones.get_mut(&installation) else {
            return;
        };
        let state = match news {
            News::Says(line) => {
                one.lines.push_back(plain(&line));
                let over = one.lines.len().saturating_sub(LINES);
                one.lines.drain(..over);
                return cx.notify();
            }
            News::Starting => State::Starting,
            News::Running => State::Running,
            News::Again(pause) => State::Again(pause.as_secs()),
            News::Over(end) => {
                one.over_at = Some(OffsetDateTime::now_utc());
                State::Over(end)
            }
        };
        // It's told to stop, and hasn't yet.
        if one.state != State::Stopping || state.is_over() {
            one.state = state;
        }
        cx.notify();
    }

    pub(crate) fn starts_with_yapp(
        &mut self,
        installation: InstallationId,
        with_yapp: bool,
        cx: &mut Context<Self>,
    ) {
        let kept = self
            .yeses
            .iter_mut()
            .find(|k| k.installation == installation);
        if let Some(kept) = kept {
            kept.with_yapp = with_yapp;
            self.write();
        }
        cx.notify();
    }

    /// It's gone from YAPP.
    pub(crate) fn forget(&mut self, installation: InstallationId, cx: &mut Context<Self>) {
        self.stop(installation, cx);
        if self.yes_to(installation).is_some() {
            self.yeses.retain(|kept| kept.installation != installation);
            self.write();
        }
    }

    fn forget_all(&mut self, cx: &mut Context<Self>) {
        self.ones.clear();
        self.yeses.clear();
        self.write();
        cx.notify();
    }

    fn write(&self) {
        if let Err(e) = self.file.keep(&self.account, &self.yeses) {
            // It asks again next time, and starts nothing by itself.
            log::warn!("couldn't keep what may be started here: {e}");
        }
    }
}

/// The helper's copy. It reads and may write some megabytes.
async fn ready(helper: PanelHelper) -> Result<std::path::PathBuf, String> {
    let ready = tokio::task::spawn_blocking(move || helper.ready()).await;
    let ready = ready.map_err(|e| e.to_string())?;
    ready.map_err(|e| format!("YAPP's helper can't be used: {e}."))
}

/// `line` with nothing hidden in it, and no longer than is read.
fn plain(line: &str) -> String {
    let start: String = line.chars().take(CHARS).collect();
    let more = if start.len() < line.len() { "…" } else { "" };
    with_hidden_characters_written_out(&start) + more
}
