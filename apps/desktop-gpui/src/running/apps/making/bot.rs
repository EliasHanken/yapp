//! A bot that answers (#1079, docs/plans/2026-12-31-bots-that-answer.md), as "Make your own" has
//! it: what people write to it is worked out while it's named, and once it's made its page follows
//! whether its program runs and who may use it.

use std::time::{Duration, Instant};

use gpui::{Context, Focusable as _, Task, Window};
use time::OffsetDateTime;
use yapp_app_manifest::is_name;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, InstallationId, WorkspaceId};
use yapp_protocol::interactions::CommandDto;
use yapp_protocol::making::{AppLinkDto, MadeBotDto, MakeBotRequest};

use super::naming::{self, NoCommand};
use super::{Making, MakingEvent, Place, Start, Step, line, places};
use crate::confirm::{Confirmation, asks, first_prove};
use crate::password_sheet::Given;
use crate::running::apps::status::State;

/// The server notes about once a minute that a bot is there. So long after the last time it's
/// taken as gone.
const GRACE: Duration = Duration::from_secs(150);

/// What there is to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::running::apps) enum Kind {
    Panel,
    Bot,
}

impl Kind {
    /// What it is, in the middle of a sentence.
    pub(super) fn noun(self) -> &'static str {
        match self {
            Kind::Panel => "panel",
            Kind::Bot => "bot",
        }
    }
}

/// The commands others have where it's tried, to say so if it gets the same.
#[derive(Default)]
pub(super) struct Others {
    pub commands: Vec<CommandDto>,
    _coming: Option<Task<()>>,
}

/// One that was made.
pub(super) struct Bot {
    /// How the server last said it is.
    pub made: Option<MadeBotDto>,
    /// The channel it was made for, if it was just now.
    pub channel: Option<ChannelId>,
    /// Whether it may answer where it is.
    pub standing: Standing,
    /// When it was heard of anew while this page was open, by this computer's clock.
    heard_anew: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standing {
    /// Nothing is in its way, as far as is known.
    May,
    /// It's switched off, by somebody who manages apps here or whoever runs the server.
    Off(State),
    /// You no longer manage apps here, and then it answers nobody.
    NotYours,
}

/// Whether its program is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runs {
    /// The server hasn't said yet.
    Unknown,
    NotYet,
    Now,
    /// Not since then.
    Since(OffsetDateTime),
}

/// What a round of asking brought.
pub(super) struct News {
    pub link: AppLinkDto,
    pub made: Option<MadeBotDto>,
    /// If it was asked this time, and there was an answer.
    pub standing: Option<Standing>,
}

/// Ask how linking `installation` goes and, if it's a bot, how that is; with `closely` also
/// whether it may answer.
pub(super) async fn news(
    client: ClientHandle,
    (workspace, installation): (WorkspaceId, InstallationId),
    kind: Kind,
    closely: bool,
) -> Result<News, ClientError> {
    let link = client.app_link(installation).await?;
    if kind == Kind::Panel {
        return Ok(News {
            link,
            made: None,
            standing: None,
        });
    }
    let made = client.made_bot(installation).await?;
    let standing = match closely {
        true => standing(client.installations(workspace).await, installation),
        false => None,
    };
    Ok(News {
        link,
        made: Some(made),
        standing,
    })
}

fn standing(
    list: Result<Vec<yapp_protocol::apps::InstallationDto>, ClientError>,
    installation: InstallationId,
) -> Option<Standing> {
    match list {
        Ok(list) => {
            let here = list.iter().find(|i| i.id == installation)?;
            Some(match State::of(here) {
                state @ (State::Off | State::SwitchedOff) => Standing::Off(state),
                State::On | State::NeedsNewerServer => Standing::May,
            })
        }
        Err(ClientError::Forbidden | ClientError::NotFound) => Some(Standing::NotYours),
        Err(_) => None,
    }
}

impl Bot {
    /// One made before, or just now: `made` is known then.
    pub(super) fn new(made: Option<MadeBotDto>, channel: Option<ChannelId>) -> Self {
        Bot {
            made,
            channel,
            standing: Standing::May,
            heard_anew: None,
        }
    }

    pub(super) fn heard(&mut self, made: MadeBotDto, standing: Option<Standing>, now: Instant) {
        let before = self.made.as_ref().map(|made| made.heard_at);
        if before.is_some_and(|before| before != made.heard_at) {
            self.heard_anew = Some(now);
        }
        self.made = Some(made);
        self.standing = standing.unwrap_or(self.standing);
    }

    /// By the server's word on when it was there. This computer's clock may be off: a bot that's
    /// heard of anew while the page is open is there whatever the clock says.
    pub(super) fn runs(&self, now: Instant, clock: OffsetDateTime) -> Runs {
        let Some(made) = &self.made else {
            return Runs::Unknown;
        };
        let Some(heard_at) = made.heard_at else {
            return Runs::NotYet;
        };
        let anew = (self.heard_anew).is_some_and(|at| now.saturating_duration_since(at) < GRACE);
        match anew || (clock - heard_at).unsigned_abs() < GRACE {
            true => Runs::Now,
            false => Runs::Since(heard_at),
        }
    }
}

impl Start {
    pub(super) fn kind(&self) -> Kind {
        match self.bot {
            Some(_) => Kind::Bot,
            None => Kind::Panel,
        }
    }
}

impl Making {
    // ---- while it's named ----------------------------------------------------------

    pub(super) fn choose(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Step::Say(say) = &mut self.step else {
            return;
        };
        if say.kind == kind && say.game.is_none() {
            return;
        }
        if let Some(game) = say.game.take() {
            self.system = game.before;
        }
        say.kind = kind;
        self.problem = None;
        let example = say.example();
        (say.name).update(cx, |name, cx| name.set_placeholder(example, cx));
        self.learn_others(cx);
        cx.notify();
    }

    /// Ask which commands there are in the channel that's picked.
    pub(super) fn learn_others(&mut self, cx: &mut Context<Self>) {
        let Step::Say(say) = &mut self.step else {
            return;
        };
        say.others = Others::default();
        let (Kind::Bot, Some(channel)) = (say.kind, say.channel) else {
            return;
        };
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.commands(channel).await });
        say.others._coming = Some(cx.spawn(async move |this, cx| {
            // Without an answer it isn't said who has the same: the bot can be made all the same.
            let Ok(Ok(commands)) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Step::Say(say) = &mut this.step {
                    say.others.commands = commands;
                    cx.notify();
                }
            });
        }));
    }

    /// Let them say what people write, beginning with what they'd write now.
    pub(super) fn say_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Say(say) = &mut self.step else {
            return;
        };
        let now = naming::command(say.name.read(cx).text(), "").unwrap_or_default();
        say.own_command = true;
        (say.command).update(cx, |command, cx| command.set_text(now, cx));
        window.focus(&say.command.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn answers_everyone(&mut self, everyone: bool, cx: &mut Context<Self>) {
        if let Step::Say(say) = &mut self.step {
            say.writes = everyone;
        }
        cx.notify();
    }

    pub(super) fn make_bot(&mut self, cx: &mut Context<Self>) {
        let Step::Say(say) = &self.step else {
            return;
        };
        let name = say.name.read(cx).text().trim().to_owned();
        let command = match say.command_now(cx) {
            Ok(command) => command,
            Err(no) => return self.fail(no.says(), cx),
        };
        if let Some(why) = naming::refused(&name, self.any_name) {
            return self.fail(&why, cx);
        }
        let Some(channel) = say.channel else {
            return self.fail("Pick a channel for it.", cx);
        };
        if let Some(why) = line::refused(&self.client.address_for_others()) {
            return self.fail(why, cx);
        }
        let from_name = naming::command(&name, "").is_ok_and(|from_name| from_name == command);
        let req = MakeBotRequest {
            name: name.clone(),
            command: (!from_name).then_some(command),
            writes: say.writes,
            proof: None,
        };
        let ask = asks::make_your_own(&name, &self.workspace_name);
        let client = self.client.clone();
        let asks = first_prove(ask, &client, self, cx, move |this: &mut Self, given, cx| {
            this.make_the_bot(req.clone(), channel, given, cx)
        });
        self.first(asks, cx);
    }

    fn make_the_bot(
        &mut self,
        mut req: MakeBotRequest,
        channel: ChannelId,
        mut given: Given,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.step, Step::Say(_)) {
            return given.over(cx);
        }
        req.proof = given.proof();
        let name = req.name.clone();
        let client = self.client.clone();
        self.ask(
            given,
            async move { client.make_bot(channel, &req).await },
            move |this, made, cx| {
                let bot = MadeBotDto {
                    command: made.command,
                    trying: true,
                    heard_at: None,
                };
                let mut start = Start::new(made.installation_id, name);
                start.bot = Some(Bot::new(Some(bot), Some(channel)));
                start.just_made = true;
                start.waits_for(made.link);
                this.starts(start, cx);
            },
            cx,
        );
    }

    // ---- once it's made ------------------------------------------------------------

    /// Where it's tried, if there's a place for it.
    pub(super) fn tried_in(&self, bot: &Bot) -> Option<ChannelId> {
        let places = places(&self.client, self.workspace);
        where_to_try(&places, bot.channel, self.behind)
    }

    pub(super) fn try_bot(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &self.step else {
            return;
        };
        let Some((bot, made)) = start.bot.as_ref().and_then(|b| Some((b, b.made.as_ref()?))) else {
            return;
        };
        if let Some(channel) = self.tried_in(bot).filter(|_| is_name(&made.command)) {
            cx.emit(MakingEvent::Try(channel, made.command.clone()));
        }
    }

    pub(super) fn ask_to_open(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &self.step else {
            return;
        };
        let Some(made) = start.bot.as_ref().and_then(|bot| bot.made.as_ref()) else {
            return;
        };
        let ask = asks::let_everyone_use_bot(&start.name, &made.command, &self.workspace_name);
        // Not in red: nothing is lost by it.
        let confirmation =
            Confirmation::new(ask, cx, |this: &mut Self, _, cx| this.open_bot(cx)).harmless();
        cx.emit(MakingEvent::Confirm(confirmation));
    }

    pub(super) fn open_bot(&mut self, cx: &mut Context<Self>) {
        let Some(installation) = self.installation() else {
            return;
        };
        if self.is_asking() {
            // They said yes: it's done as soon as the other thing is.
            self.yes_waits = true;
            return cx.notify();
        }
        let client = self.client.clone();
        self.ask(
            Given::nothing(),
            async move { client.open_bot(installation).await },
            |this, (), cx| {
                if let Step::Start(start) = &mut this.step
                    && let Some(made) = start.bot.as_mut().and_then(|bot| bot.made.as_mut())
                {
                    made.trying = false;
                }
                // An answer on its way knows only how it was before.
                this.watch(cx);
                cx.emit(MakingEvent::Changed);
            },
            cx,
        );
    }

    pub(super) fn ask_to_remove(&mut self, cx: &mut Context<Self>) {
        if let Step::Start(start) = &self.step {
            cx.emit(MakingEvent::Remove(start.installation, start.name.clone()));
        }
    }
}

/// The channel it was `made_for`, while you see that. Else the one `behind` the page if it's an
/// open one, where every bot is, or the first that is. A private one it may not be in.
fn where_to_try(
    places: &[Place],
    made_for: Option<ChannelId>,
    behind: Option<ChannelId>,
) -> Option<ChannelId> {
    let mut there = places.iter().filter(|p| Some(p.channel) == made_for);
    let open = || places.iter().filter(|place| !place.private);
    let place = (there.next())
        .or_else(|| open().find(|place| Some(place.channel) == behind))
        .or_else(|| open().next());
    place.map(|place| place.channel)
}

impl super::Say {
    pub(super) fn command_now(&self, cx: &gpui::App) -> Result<String, NoCommand> {
        let typed = match self.shows_command(cx) {
            true => self.command.read(cx).text(),
            false => "",
        };
        naming::command(self.name.read(cx).text(), typed)
    }

    /// Whether there's a field for what people write: they asked for it, or its name has no
    /// letters for it.
    pub(super) fn shows_command(&self, cx: &gpui::App) -> bool {
        let name = self.name.read(cx).text();
        self.own_command || naming::command(name, "") == Err(NoCommand::NotFromName)
    }

    /// In the empty field for its name.
    pub(super) fn example(&self) -> &'static str {
        match self.kind {
            _ if self.game.is_some() => "Snow fight, Who said it…",
            Kind::Panel => "Thursday, Scores…",
            Kind::Bot => "Plants, Lunch…",
        }
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const HEARD: OffsetDateTime = datetime!(2026-12-31 14:05 UTC);

    fn made(heard_at: Option<OffsetDateTime>) -> MadeBotDto {
        MadeBotDto {
            command: "plants".into(),
            trying: true,
            heard_at,
        }
    }

    #[test]
    fn it_runs_while_the_server_heard_of_it_lately() {
        let now = Instant::now();
        let runs = |heard_at, minutes| {
            let bot = Bot::new(Some(made(heard_at)), None);
            bot.runs(now, HEARD + time::Duration::minutes(minutes))
        };
        assert_eq!(Bot::new(None, None).runs(now, HEARD), Runs::Unknown);
        assert_eq!(runs(None, 0), Runs::NotYet);
        // One that's there is noted once a minute.
        assert_eq!(runs(Some(HEARD), 2), Runs::Now);
        assert_eq!(runs(Some(HEARD), 3), Runs::Since(HEARD));
    }

    #[test]
    fn a_clock_thats_off_doesnt_hide_a_bot_thats_there() {
        let now = Instant::now();
        let wrong = HEARD + time::Duration::hours(1);
        let mut bot = Bot::new(None, None);
        bot.heard(made(Some(HEARD)), None, now);
        assert_eq!(bot.runs(now, wrong), Runs::Since(HEARD));
        let later = HEARD + time::Duration::minutes(1);
        bot.heard(made(Some(later)), None, now);
        assert_eq!(bot.runs(now, wrong), Runs::Now);
        assert_eq!(bot.runs(now + GRACE, wrong), Runs::Since(later));
    }

    #[test]
    fn its_tried_where_it_is() {
        let place = |name: &str, private| Place {
            channel: ChannelId::new(),
            name: name.into(),
            private,
        };
        let places = [
            place("#a", false),
            place("#b", false),
            place("secret", true),
        ];
        let [a, b, secret] = [0, 1, 2].map(|i| Some(places[i].channel));
        let gone = Some(ChannelId::new());
        assert_eq!(where_to_try(&places, secret, b), secret);
        assert_eq!(where_to_try(&places, None, b), b);
        assert_eq!(where_to_try(&places, gone, b), b);
        // It may not be in a private one that it wasn't made for just now.
        assert_eq!(where_to_try(&places, None, secret), a);
        assert_eq!(where_to_try(&places[2..], None, secret), None);
    }

    #[test]
    fn what_wasnt_asked_stays_as_it_was() {
        let mut bot = Bot::new(Some(made(None)), None);
        let off = Standing::Off(State::Off);
        bot.heard(made(None), Some(off), Instant::now());
        bot.heard(made(None), None, Instant::now());
        assert_eq!(bot.standing, off);
        assert_eq!(
            standing(Err(ClientError::Closed), InstallationId::new()),
            None
        );
        let refused = standing(Err(ClientError::Forbidden), InstallationId::new());
        assert_eq!(refused, Some(Standing::NotYours));
    }
}
