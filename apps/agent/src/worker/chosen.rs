//! What the worker does with its person's choice ([`crate::ways`]): which walls an order gets, which
//! words may go into it, and what people hear where it couldn't be as they chose.

use yapp_bot::types::{AgentModelDto, AgentWay};
use yapp_domain::MessageId;

use super::{At, Begun, May, Now, Setup, Worker, own, tell};
use crate::acp::Wanted;
use crate::allows;
use crate::job::shown::{self, Instead};
use crate::level::Level;
use crate::orders::Order;
use crate::plans::Answers;
use crate::settings::{BEGIN, FINISH, NOW, READY, SHOW};
use crate::ways::Choice;

/// What the AI hears of a step that its person's choice leaves no room for.
pub(super) const ONLY_LOOKS: &str = "Your person chose that nothing is changed for this one: you can \
    only read files here, and pages. Do without it, and say so.";
/// And where it can't do more by now.
const ONLY_READS: &str = "You can only read files here for now. Do without it, and say so.";
/// And of a tool that's for a job.
const ONLY_WORDS: &str =
    "Your person chose that you only answer this one. So just answer in words.";

impl Setup {
    /// The models that an order with this `choice` may get, the one that it should have first, each with
    /// how hard it may think. None: the AI tool's own.
    pub(super) fn models(&self, choice: &Choice) -> Vec<Wanted> {
        let allowed = &self.config.models;
        let (first, rest): (Vec<_>, Vec<_>) =
            (allowed.iter()).partition(|one| choice.model.as_ref() == Some(&one.id));
        let wanted = |one: &AgentModelDto| {
            let all = one.efforts.iter().map(|effort| &effort.id);
            let is = |id: &&String| all.clone().any(|one| one == *id);
            // Only what's allowed here counts. Then the usual one, and then whatever is less or more
            // and still allowed, the weakest first.
            let chosen = choice.effort.iter().chain(&one.usual_effort).filter(is);
            let mut efforts: Vec<String> = Vec::new();
            for id in chosen.chain(all.clone()) {
                if !efforts.contains(id) {
                    efforts.push(id.clone());
                }
            }
            Wanted {
                id: one.id.clone(),
                efforts,
            }
        };
        first.into_iter().chain(rest).map(wanted).collect()
    }

    /// What people hear if the order with this `choice` isn't done quite so: it has the `model` now,
    /// which thinks as hard as `effort`.
    fn isnt_as_chosen(
        &self,
        choice: &Choice,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Option<String> {
        let builds = choice.way == Some(AgentWay::Build) && self.may == May::LookOnly;
        let other = self.another_model(choice, model).then(|| {
            let usual = self.config.models.first().map(|one| one.id.as_str());
            shown::another_model(Instead {
                was_chosen: choice.model.is_some(),
                // Where none is allowed, it's always the AI tool's own.
                is_usual: usual.is_none() || model == usual,
            })
        });
        let thinks = self.another_effort(choice, model, effort).then(|| {
            let usual = (self.allowed(model)).and_then(|one| one.usual_effort.as_deref());
            shown::another_effort(Instead {
                was_chosen: choice.effort.is_some(),
                is_usual: effort == usual,
            })
        });
        let words = [builds.then(|| shown::CANT_BUILD.to_owned()), other, thinks];
        let words: Vec<_> = words.into_iter().flatten().collect();
        (!words.is_empty()).then(|| words.join("\n"))
    }

    /// The same for whoever sits at the computer, with the names of what it has.
    fn what_it_has(&self, model: Option<&str>, effort: Option<&str>) -> String {
        let model = self.allowed(model);
        let effort = model.and_then(|one| {
            let its = one
                .efforts
                .iter()
                .find(|one| Some(one.id.as_str()) == effort);
            its.map(|its| its.name.as_str())
        });
        let model = model.map_or("your AI tool's own model", |one| &one.name);
        let thinks = effort.map_or_else(String::new, |effort| format!(", effort {effort}"));
        format!("This order isn't done as it was chosen in YAPP. It has {model}{thinks}.")
    }

    fn allowed(&self, model: Option<&str>) -> Option<&AgentModelDto> {
        let models = &self.config.models;
        models.iter().find(|one| Some(one.id.as_str()) == model)
    }

    /// Whether its `model` thinks as hard as `effort` and should think otherwise.
    fn another_effort(&self, choice: &Choice, model: Option<&str>, effort: Option<&str>) -> bool {
        let usual = self
            .allowed(model)
            .and_then(|one| one.usual_effort.as_ref());
        let wanted = choice.effort.as_ref().or(usual);
        wanted.is_some_and(|wanted| effort != Some(wanted))
    }

    /// Whether it works with another model than the one it should.
    fn another_model(&self, choice: &Choice, model: Option<&str>) -> bool {
        let usual = self.config.models.first().map(|one| &one.id);
        let wanted = choice.model.as_ref().or(usual);
        wanted.is_some_and(|wanted| model != Some(wanted))
    }
}

impl Now {
    fn choice(&self) -> &Choice {
        self.order.choice()
    }
}

impl Worker {
    /// A word without a choice is meant as the one before it was: what waits, or what it's on.
    pub(super) fn comes_behind(&self, order: &mut Order) {
        let waits = self.waiting.back().or(self.looks.as_ref());
        let before = waits.or(self.now.as_ref().map(|now| &now.order));
        if let Some(before) = before {
            order.comes_behind(before);
        }
    }

    /// Whether `order` can go into the job that runs: its person may say so to this one, and it
    /// chooses nothing else.
    pub(super) fn goes_in(&self, order: &Order) -> bool {
        // What goes into a Builder's job is an order to a Builder, so somebody else's has to wait for
        // its own, which begins as a careful one.
        let fits = self.setup.level == Level::Careful || order.by() == self.setup.owner;
        // What builds a plan begins for itself, once it's sure which one.
        let fits = fits && self.plans.answered_by(order) == Answers::Nothing;
        let now = self.now.as_ref();
        fits && now.is_some_and(|now| order.said().goes_into(now.choice()))
    }

    /// Nothing of `order` is done by more than its person chose, from now on.
    pub(super) fn narrows_for(&mut self, order: &Order) {
        self.setup.may = self.setup.today.0.narrowed(order.choice());
    }

    /// The AI of this order is there, with its walls: from now on they're ours too. What people hear of
    /// it, if it isn't as they chose.
    pub(super) fn takes_its_walls(&mut self, begun: &Begun) -> Option<(MessageId, String)> {
        let was = std::mem::replace(&mut self.setup.today, begun.today.clone());
        self.setup.may = begun.may;
        self.setup.follows = begun.follows;
        let guard = &mut self.setup.guard;
        guard.version = Some(begun.version);
        guard.builds = begun.may == May::Build;
        // One that may build and doesn't for now still has to know the notes further down.
        if guard.builds || begun.today.0 != May::Build {
            guard.apart = begun.apart.clone();
        }
        guard.secret.clone_from(&begun.secret);
        if was != self.setup.today {
            tell(&self.setup.at_the_start());
            self.offers.may(self.setup.today.0);
        }
        if let Err(why) = allows::keeps(&self.setup.own, &begun.models, &begun.efforts) {
            tell(&format!("{why:#}"));
        }
        let now = self.now.as_mut()?;
        let (choice, model) = (now.order.choice(), begun.model.as_deref());
        let effort = begun.effort.as_deref();
        now.job.way = Some(self.setup.today.0.way(choice));
        let another = self.setup.another_model(choice, model);
        now.job.model = begun.model.clone().filter(|_| another);
        let other = self.setup.another_effort(choice, model, effort);
        now.job.effort = begun.effort.clone().filter(|_| other);
        let said = self.setup.isnt_as_chosen(choice, model, effort);
        if another || other {
            tell(&self.setup.what_it_has(model, effort));
        }
        said.map(|said| (now.order.id(), said))
    }

    /// What the AI hears if it calls `tool`, where only words are to come of it.
    pub(super) fn only_words(&self, tool: &str) -> Option<String> {
        let only = self
            .now
            .as_ref()
            .is_some_and(|now| now.choice().only_looks());
        let is_for_a_job = [BEGIN, NOW, READY, SHOW, FINISH].contains(&tool);
        (only && is_for_a_job).then(|| ONLY_WORDS.to_owned())
    }

    pub(super) fn why_only_looks(&self) -> &'static str {
        let chosen = self
            .now
            .as_ref()
            .is_some_and(|now| now.choice().only_looks());
        if chosen { ONLY_LOOKS } else { ONLY_READS }
    }

    /// Where the talk of this agent is kept. It's by what its owner allows and not by this order, so a
    /// Build goes on where a plan ended.
    pub(super) fn keeps_the_talk(&self, session: &str) {
        let file = super::session_file(&self.setup.own, self.setup.today.0);
        // Without it the next order begins anew, and that's no harm.
        if let Err(why) = self.setup.own.put(&file, session, own::Kind::Kept) {
            tell(&format!("{why:#}"));
        }
    }

    /// Words can still go into what runs.
    pub(super) fn can_steer(&self) -> bool {
        let runs = self.now.as_ref().is_some_and(|now| now.stops.is_none());
        runs && matches!(&self.at, At::Works(ai) if ai.can.steer)
    }
}
