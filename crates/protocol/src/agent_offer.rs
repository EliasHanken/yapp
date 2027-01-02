//! What an agent's owner may choose with an order ([`AGENTS_WAYS`](crate::version::AGENTS_WAYS),
//! ADR-0022, 18): whether it only answers, makes a plan or builds, with which model,
//! and how hard that one thinks.
//!
//! For an agent (`messages:read`); `404` for any other bot:
//! - `PUT /v1/bot/offer` ([`SayAgentOfferRequest`]), answered with `204`: what there is to choose from,
//!   all of it each time. It goes with the agent's token, and when its program reads a channel
//!   without naming the feature in [`FEATURES_HEADER`](crate::version::FEATURES_HEADER): that
//!   one is older, and knows nothing of a choice.
//!
//! For people it's on the agent ([`AgentDto`](crate::agents::AgentDto)): all of it for its owner, and
//! for others who read that channel only which one it is.
//!
//! **A choice only ever narrows.** What an agent may do at all is decided at its computer.

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, has_hidden_characters};

/// The most models there are to choose from.
pub const MOST_MODELS: usize = 8;
/// The longest a model's name may be.
pub const MODEL_NAME_CHARS: usize = 40;
/// The longest the id of one may be.
pub const MODEL_ID_CHARS: usize = 100;
/// The most levels of effort there are to choose from with one model. Their ids and names are as long
/// as a model's at most.
pub const MOST_EFFORTS: usize = 8;

/// What an agent does with an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentWay {
    /// It looks and answers.
    Ask,
    /// It looks and says what it would do.
    Plan,
    /// It does it, as far as it may.
    Build,
    /// One that this build doesn't know. Whoever gets an order with it does no more than answer.
    #[serde(other)]
    Unknown,
}

impl AgentWay {
    /// As it's written, for one that there is.
    pub fn as_str(self) -> Option<&'static str> {
        match self {
            AgentWay::Ask => Some("ask"),
            AgentWay::Plan => Some("plan"),
            AgentWay::Build => Some("build"),
            AgentWay::Unknown => None,
        }
    }
}

/// A model that an agent's owner allows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentModelDto {
    /// As its AI tool calls it.
    pub id: String,
    /// For people.
    pub name: String,
    /// The id of how hard it thinks when nobody chose: one of `efforts`, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual_effort: Option<String>,
    /// How hard it may think, the weakest first and the most that its owner allows last: at most
    /// [`MOST_EFFORTS`]. They're the model's own, as not every model has the same. None: there's
    /// nothing to choose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<AgentEffortDto>,
}

/// How hard a model thinks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEffortDto {
    /// As the AI tool calls it.
    pub id: String,
    /// For people.
    pub name: String,
}

/// `PUT /v1/bot/offer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SayAgentOfferRequest {
    /// Where it takes orders.
    pub channel: ChannelId,
    /// Without [`AgentWay::Build`] while it can only read. One that the server doesn't know is left out.
    pub ways: Vec<AgentWay>,
    /// At most [`MOST_MODELS`]. None: its AI tool's own, and there's nothing to choose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<AgentModelDto>,
    /// The id of the one it takes when nobody chose: one of them, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual_model: Option<String>,
    /// The id of the one for what's small, and of the one for what's hard, as its owner chose: each one
    /// of the models, and not the same. With fewer than two models there's neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_model: Option<String>,
    /// What its owner calls its computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
}

/// What's wrong with these models, if something is: too many, one twice, a name or id that's too long
/// or can't be seen whole, or a usual one that's none of them. The same goes for the efforts of each.
pub fn wrong_with_models(models: &[AgentModelDto], usual: Option<&str>) -> Option<&'static str> {
    if models.len() > MOST_MODELS {
        return Some("models: 8 at most");
    }
    if !are_right(models.iter().map(|one| (&*one.id, &*one.name))) {
        return Some("models: each has an id of its own and a short name, on one line");
    }
    if !is_one_of(usual, models.iter().map(|one| &*one.id)) {
        return Some("usual_model: one of the models");
    }
    for model in models {
        let efforts = &model.efforts;
        if efforts.len() > MOST_EFFORTS {
            return Some("efforts: 8 at most");
        }
        if !are_right(efforts.iter().map(|one| (&*one.id, &*one.name))) {
            return Some("efforts: each has an id of its own and a short name, on one line");
        }
        if !is_one_of(
            model.usual_effort.as_deref(),
            efforts.iter().map(|one| &*one.id),
        ) {
            return Some("usual_effort: one of the model's efforts");
        }
    }
    None
}

/// What's wrong with the `quick` and the `deep` one of these models, if something is.
pub fn wrong_with_picks(
    models: &[AgentModelDto],
    quick: Option<&str>,
    deep: Option<&str>,
) -> Option<&'static str> {
    let there = |id: &str| models.len() > 1 && models.iter().any(|one| one.id == id);
    if quick.is_some_and(|id| !there(id)) {
        return Some("quick_model: one of the models, if there are two");
    }
    if deep.is_some_and(|id| !there(id)) {
        return Some("deep_model: one of the models, if there are two");
    }
    (quick.is_some() && quick == deep).then_some("quick_model and deep_model: not the same")
}

/// Each id and name, of those `all`, can be read whole on one line, and no id is there twice.
fn are_right<'a>(all: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let line = |text: &str, most: usize| {
        let long = text.chars().count() > most;
        !text.is_empty() && text.trim() == text && !long && !has_hidden_characters(text)
    };
    let mut ids = Vec::new();
    for (id, name) in all {
        if !line(id, MODEL_ID_CHARS) || !line(name, MODEL_NAME_CHARS) || ids.contains(&id) {
            return false;
        }
        ids.push(id);
    }
    true
}

/// `usual` is one of `ids`. None of none is right too.
fn is_one_of<'a>(usual: Option<&str>, mut ids: impl Iterator<Item = &'a str>) -> bool {
    match usual {
        Some(usual) => ids.any(|id| id == usual),
        None => ids.next().is_none(),
    }
}
