//! What the Developer page says about an app, where it's installed, and each row of its
//! log: short, plain words from the server's fields. Never a body, a URL or a secret:
//! the server sends none, and nothing here adds one.

use yapp_app_manifest::Manifest;
use yapp_protocol::apps::{AppDto, AppLogEntryDto, AppLogOutcome, DeveloperInstallationDto};

/// Whether an app works, as its developer sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Working,
    /// Its developer paused it.
    Paused,
    /// This server's admin switched it off, which the developer can't undo.
    SwitchedOff,
}

impl AppState {
    pub fn of(app: &AppDto) -> AppState {
        if app.killed {
            AppState::SwitchedOff
        } else if app.paused {
            AppState::Paused
        } else {
            AppState::Working
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AppState::Working => "Working",
            AppState::Paused => "Paused",
            AppState::SwitchedOff => "Switched off by this server's admin",
        }
    }
}

/// An app's name, manifest id, version and description, read from the manifest the
/// server holds; what can't be read falls back to plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSummary {
    pub name: String,
    pub manifest_id: String,
    pub version: String,
    pub description: Option<String>,
    pub scopes: Vec<String>,
}

impl AppSummary {
    pub fn of(app: &AppDto) -> AppSummary {
        match Manifest::from_json(&app.manifest.to_string()) {
            Ok(m) => AppSummary {
                name: m.name().to_owned(),
                manifest_id: m.id().as_str().to_owned(),
                version: m.version().to_string(),
                description: m.description().map(str::to_owned),
                scopes: m.scopes().iter().map(|s| s.as_str().to_owned()).collect(),
            },
            // A newer server's manifest: say what its JSON says, field by field.
            Err(_) => {
                let text = |key: &str| app.manifest[key].as_str().map(str::to_owned);
                AppSummary {
                    name: text("name").unwrap_or_else(|| "An app".to_owned()),
                    manifest_id: text("id").unwrap_or_default(),
                    version: text("version").unwrap_or_default(),
                    description: text("description"),
                    scopes: app.manifest["scopes"]
                        .as_array()
                        .map(|s| {
                            s.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            }
        }
    }
}

/// The workspace a row is about, as the developer may know it.
pub fn workspace_name(name: Option<&str>) -> &str {
    name.unwrap_or("Another workspace")
}

/// How an installation is doing, in a word or two.
pub fn installation_state(i: &DeveloperInstallationDto) -> &'static str {
    if i.killed {
        "Switched off"
    } else if i.paused {
        "Paused"
    } else if !i.enabled {
        "Disabled by its admins"
    } else {
        "Working"
    }
}

/// Whether a test event can go to `i` now: the server refuses one while it's disabled,
/// paused or switched off.
pub fn takes_test_events(i: &DeveloperInstallationDto) -> bool {
    i.enabled && !i.paused && !i.killed
}

/// A log row in words, and whether it's about something that went wrong.
pub fn log_line(e: &AppLogEntryDto) -> (String, bool) {
    let what = &e.what;
    let why = || problem(e);
    let tried = e.attempt.map(|n| format!(" (try {n})")).unwrap_or_default();
    match e.outcome {
        AppLogOutcome::Delivered => match e.latency_ms {
            Some(ms) => (format!("{what} delivered in {ms} ms"), false),
            None => (format!("{what} delivered"), false),
        },
        AppLogOutcome::Failed => (format!("{what}: {}{tried}", why()), true),
        AppLogOutcome::Dropped => {
            let reason = match e.error.as_deref() {
                Some("not_allowed") | None => "the bot may no longer get it".to_owned(),
                Some(_) => why(),
            };
            (format!("{what} dropped: {reason}"), true)
        }
        AppLogOutcome::DeadLetter => {
            let reason = match e.error.as_deref() {
                Some("expired") | None => "gave up after a day of failures".to_owned(),
                Some(_) => format!("gave up: {}", why()),
            };
            (format!("{what}: {reason}"), true)
        }
        AppLogOutcome::Refused => {
            let reason = match (e.error.as_deref(), e.detail.as_deref()) {
                (Some("missing_scope"), Some(scope)) => format!("missing scope {scope}"),
                (Some("rate_limited"), Some(limit)) => format!("rate limited ({limit})"),
                (Some("rate_limited"), None) => "rate limited".to_owned(),
                _ => why(),
            };
            (format!("{what}: refused, {reason}"), true)
        }
        AppLogOutcome::Unknown => (format!("{what}: {}", why()), true),
    }
}

/// Why, from the row's coarse word and status.
fn problem(e: &AppLogEntryDto) -> String {
    let status = e.status;
    match e.error.as_deref() {
        Some("timeout") => "timed out".into(),
        Some("unreachable") => "couldn't connect".into(),
        Some("tls") => "TLS failed".into(),
        Some("blocked") => "address not allowed".into(),
        Some("not_acked") => "not acked".into(),
        Some("no_secret") => "no webhook secret this server can open".into(),
        Some("unreadable") => "the server couldn't read the event".into(),
        Some(word) if word.starts_with("http_") => match status {
            Some(s) => format!("HTTP {s}"),
            None => "an HTTP error".into(),
        },
        Some(word) => match status {
            Some(s) => format!("{} (HTTP {s})", word.replace('_', " ")),
            None => word.replace('_', " "),
        },
        None => match status {
            Some(s) => format!("HTTP {s}"),
            None => "failed".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;
    use yapp_domain::{AppId, InstallationId, WorkspaceId};
    use yapp_protocol::apps::AppLogKind;

    use super::*;

    fn app(killed: bool, paused: bool) -> AppDto {
        AppDto {
            id: AppId::new(),
            manifest: json!({"manifest": 1, "id": "alice.dice", "name": "Dice",
                "version": "1.2.0", "host_api": "^1", "description": "Rolls dice",
                "scopes": ["messages:write"]}),
            killed,
            paused,
            shared: false,
            developer: None,
        }
    }

    fn entry(kind: AppLogKind, outcome: AppLogOutcome) -> AppLogEntryDto {
        AppLogEntryDto {
            id: 1,
            at: datetime!(2026-12-21 10:00:00 UTC),
            kind,
            installation_id: InstallationId::new(),
            workspace_id: WorkspaceId::new(),
            workspace_name: None,
            what: "message.created".into(),
            outcome,
            status: None,
            error: None,
            detail: None,
            latency_ms: None,
            attempt: None,
        }
    }

    #[test]
    fn a_switched_off_app_says_so_even_when_paused() {
        assert_eq!(AppState::of(&app(false, false)), AppState::Working);
        assert_eq!(AppState::of(&app(false, true)), AppState::Paused);
        assert_eq!(AppState::of(&app(true, true)), AppState::SwitchedOff);
    }

    #[test]
    fn an_app_is_summed_up_from_its_manifest_or_its_json() {
        let s = AppSummary::of(&app(false, false));
        assert_eq!(
            (s.name.as_str(), s.manifest_id.as_str(), s.version.as_str()),
            ("Dice", "alice.dice", "1.2.0")
        );
        assert_eq!(s.description.as_deref(), Some("Rolls dice"));
        assert_eq!(s.scopes, ["messages:write"]);
        let mut newer = app(false, false);
        newer.manifest["host_api"] = json!("^9");
        newer.manifest["surprise"] = json!(true);
        assert_eq!(AppSummary::of(&newer).name, "Dice", "read field by field");
    }

    #[test]
    fn each_log_row_says_what_happened_in_plain_words() {
        use AppLogKind::{Api, Delivery};
        use AppLogOutcome::*;
        let mut ok = entry(Delivery, Delivered);
        ok.latency_ms = Some(120);
        assert_eq!(
            log_line(&ok),
            ("message.created delivered in 120 ms".into(), false)
        );

        let mut http = entry(Delivery, Failed);
        (http.error, http.status, http.attempt) = (Some("http_5xx".into()), Some(500), Some(3));
        assert_eq!(
            log_line(&http),
            ("message.created: HTTP 500 (try 3)".into(), true)
        );
        let mut slow = entry(Delivery, Failed);
        slow.error = Some("timeout".into());
        assert_eq!(log_line(&slow).0, "message.created: timed out");

        let mut dropped = entry(Delivery, Dropped);
        dropped.error = Some("not_allowed".into());
        assert_eq!(
            log_line(&dropped).0,
            "message.created dropped: the bot may no longer get it"
        );
        let mut dead = entry(Delivery, DeadLetter);
        dead.error = Some("expired".into());
        assert_eq!(
            log_line(&dead).0,
            "message.created: gave up after a day of failures"
        );

        let mut scope = entry(Api, Refused);
        scope.what = "POST /v1/bot/channels/{id}/messages".into();
        (scope.error, scope.detail, scope.status) = (
            Some("missing_scope".into()),
            Some("messages:write".into()),
            Some(403),
        );
        assert_eq!(
            log_line(&scope),
            (
                "POST /v1/bot/channels/{id}/messages: refused, missing scope messages:write".into(),
                true
            )
        );
        let mut other = entry(Api, Refused);
        (other.error, other.status) = (Some("not_found".into()), Some(404));
        assert_eq!(
            log_line(&other).0,
            "message.created: refused, not found (HTTP 404)"
        );
    }

    #[test]
    fn a_workspace_the_developer_isnt_in_stays_unnamed() {
        assert_eq!(workspace_name(Some("Friends")), "Friends");
        assert_eq!(workspace_name(None), "Another workspace");
    }
}
