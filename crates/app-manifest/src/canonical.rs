//! The canonical JSON form of a manifest (ADR-0016 section 2).

use std::collections::BTreeSet;

use serde::Serialize;

use crate::{
    Action, Command, ConfigField, EventType, FORMAT, Limits, Manifest, ManifestId, Scope, Widget,
};

/// The manifest's fields in their canonical order. Sets serialize sorted.
#[derive(Serialize)]
struct Canonical<'a> {
    manifest: i64,
    id: &'a ManifestId,
    name: &'a str,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    host_api: String,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    scopes: BTreeSet<Scope>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    events: BTreeSet<EventType>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    commands: &'a [Command],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    widgets: &'a [Widget],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    actions: &'a [Action],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    config: &'a [ConfigField],
    #[serde(skip_serializing_if = "Limits::is_empty")]
    limits: Limits,
}

pub(crate) fn to_json(m: &Manifest) -> String {
    let canonical = Canonical {
        manifest: FORMAT,
        id: &m.id,
        name: &m.name,
        version: m.version.to_string(),
        description: m.description.as_deref(),
        host_api: m.host_api.to_string(),
        scopes: m.scopes.clone(),
        events: m.events.clone(),
        commands: &m.commands,
        widgets: &m.widgets,
        actions: &m.actions,
        config: &m.config,
        limits: m.limits,
    };
    #[allow(clippy::expect_used)] // plain strings, numbers and lists: nothing that can fail
    serde_json::to_string(&canonical).expect("a manifest always serializes")
}
