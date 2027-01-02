//! What an admin approves on the Apps page: an app's name, version, scopes and what it asks
//! people a yes for, read from the manifest they picked or pasted, from the server's copy, or
//! from an installation's waiting upgrade. The approval sent is exactly what was shown, so the
//! server refuses it if the app changed in between (ADR-0016 section 3).

use yapp_app_manifest::{Manifest, WidgetSlot};
use yapp_domain::{AppId, InstallationId};
use yapp_protocol::apps::{AppActionDto, AppDto, Approval, InstallationDto};

/// An app that asks for something from after this YAPP.
const CANT_SHOW: &str = "This YAPP can't show you all that this app asks for, so you can't approve \
                         it here. Update YAPP, then try again.";

/// What approving does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Install the registered app.
    Install(AppId),
    /// Register this manifest, then install it (an instance admin, for an app the
    /// server doesn't have yet).
    Register { manifest: String },
    /// Move the installation to the version it's waiting on.
    Upgrade(InstallationId),
}

/// Something an app asks people a yes for, as the admin is shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub action: AppActionDto,
    pub change: Change,
}

/// How that differs from what was approved before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Not at all, or the app is only being installed.
    Nothing,
    New,
    /// It was called this.
    Changed(String),
}

impl Asked {
    /// The whole line for a screen reader, its mark included.
    pub fn said(&self) -> String {
        let AppActionDto { id, title } = &self.action;
        match &self.change {
            Change::Nothing => format!("{title}, {id}"),
            Change::New => format!("{title}, {id}, new"),
            Change::Changed(before) => format!("{title}, {id}, changed, before: {before}"),
        }
    }
}

/// An app as the admin is asked to approve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub name: String,
    /// The manifest's id (`com.example.poll`).
    pub manifest_id: String,
    pub description: Option<String>,
    pub version: String,
    /// Every scope it would have, by name.
    pub scopes: Vec<String>,
    /// For an upgrade: the scopes it didn't have before.
    pub new_scopes: Vec<String>,
    /// All that it would ask people a yes for.
    pub asks: Vec<Asked>,
    /// For an upgrade: what it asked a yes for and wouldn't any more.
    pub no_longer: Vec<String>,
    /// The server can't read all of it, so what's here isn't all and it can't be approved.
    pub needs_newer_server: bool,
    /// What its panels are called, as far as it's known: a waiting upgrade doesn't say.
    pub panels: Vec<String>,
    /// Something to know before saying yes.
    pub note: Option<String>,
    pub target: Target,
}

impl Review {
    /// Install the registered `app`. `held` is the manifest the admin brought, when they
    /// did: the server's latest version is what gets installed, and the note says so if
    /// it differs.
    pub fn install(app: &AppDto, held: Option<&Manifest>) -> Result<Review, String> {
        if app.killed {
            return Err(
                "An instance admin switched this app off, so it can't be installed.".into(),
            );
        }
        let latest =
            Manifest::from_json(&app.manifest.to_string()).map_err(|_| CANT_SHOW.to_owned())?;
        let note = held.filter(|h| h.version() != latest.version()).map(|h| {
            format!(
                "You brought version {}; the server has {}, and that's what installs.",
                h.version(),
                latest.version()
            )
        });
        Ok(Review {
            note,
            target: Target::Install(app.id),
            ..Review::of(&latest)
        })
    }

    /// Register `manifest` (its text, `text`) and install it.
    pub fn register(manifest: &Manifest, text: String) -> Review {
        Review {
            note: Some(
                "It isn't on this server yet. As an instance admin, approving registers it \
                 for every workspace here, then installs it in this one."
                    .into(),
            ),
            target: Target::Register { manifest: text },
            ..Review::of(manifest)
        }
    }

    /// The version `installation` is waiting on, if any.
    pub fn upgrade(installation: &InstallationDto) -> Option<Review> {
        let pending = installation.pending_upgrade.as_ref()?;
        let current = Manifest::from_json(&installation.manifest.to_string()).ok();
        // As the server sent them, also from a manifest this YAPP can't read in full. What can't
        // be read at all was never shown, so all of it is new then.
        let before: Vec<AppActionDto> =
            serde_json::from_value(installation.manifest["actions"].clone()).unwrap_or_default();
        Some(Review {
            name: installation.bot.display_name.clone(),
            manifest_id: current
                .as_ref()
                .map(|m| m.id().as_str().to_owned())
                .unwrap_or_default(),
            description: current
                .as_ref()
                .and_then(|m| m.description().map(str::to_owned)),
            version: pending.version.clone(),
            scopes: pending.scopes.clone(),
            new_scopes: pending
                .scopes
                .iter()
                .filter(|s| !installation.scopes.contains(s))
                .cloned()
                .collect(),
            asks: (pending.actions.iter())
                .map(|action| Asked {
                    change: match before.iter().find(|b| b.id == action.id) {
                        None => Change::New,
                        Some(b) if b.title == action.title => Change::Nothing,
                        Some(b) => Change::Changed(b.title.clone()),
                    },
                    action: action.clone(),
                })
                .collect(),
            no_longer: (before.iter())
                .filter(|b| pending.actions.iter().all(|a| a.id != b.id))
                .map(|b| b.title.clone())
                .collect(),
            needs_newer_server: pending.needs_newer_server,
            panels: Vec::new(),
            note: Some(format!(
                "It keeps running on {} until you approve.",
                installation.version
            )),
            target: Target::Upgrade(installation.id),
        })
    }

    fn of(manifest: &Manifest) -> Review {
        Review {
            name: manifest.name().to_owned(),
            manifest_id: manifest.id().as_str().to_owned(),
            description: manifest.description().map(str::to_owned),
            version: manifest.version().to_string(),
            scopes: manifest
                .scopes()
                .iter()
                .map(|s| s.as_str().to_owned())
                .collect(),
            new_scopes: Vec::new(),
            asks: (manifest.actions().iter())
                .map(|action| Asked {
                    action: AppActionDto {
                        id: action.id.clone(),
                        title: action.title.clone(),
                    },
                    change: Change::Nothing,
                })
                .collect(),
            no_longer: Vec::new(),
            needs_newer_server: false,
            panels: (manifest.widgets_in(WidgetSlot::ChannelPanel))
                .map(|panel| panel.title.clone())
                .collect(),
            note: None,
            // Every caller sets its own.
            target: Target::Register {
                manifest: String::new(),
            },
        }
    }

    /// What the server is told the admin approved.
    pub fn approval(&self) -> Approval {
        Approval {
            version: self.version.clone(),
            scopes: self.scopes.clone(),
            actions: self.asks.iter().map(|a| a.action.clone()).collect(),
        }
    }

    /// The approve button's words.
    pub fn action(&self) -> &'static str {
        match self.target {
            Target::Install(_) | Target::Register { .. } => "Approve and install",
            Target::Upgrade(_) => "Approve upgrade",
        }
    }
}

/// Where an app's `panels` show up: nowhere, until someone who manages channels adds them.
/// `you`: that's you.
pub fn where_panels_go(panels: &[String], you: bool) -> Option<String> {
    let (which, it) = match panels {
        [] => return None,
        [one] => (format!("Its panel, {one}, isn't"), "it"),
        [most @ .., last] => {
            let most = most.join(", ");
            (format!("Its panels, {most} and {last}, aren't"), "them")
        }
    };
    let adds = match you {
        true => format!("Add {it} from the Details of the channel you choose."),
        false => format!("Someone who manages channels can add {it}, from a channel's Details."),
    };
    Some(format!("{which} in any channel yet. {adds}"))
}

/// `text` as a manifest, or what's wrong with it, one problem a line.
pub fn read_manifest(text: &str) -> Result<Manifest, String> {
    Manifest::from_toml(text).map_err(|errors| {
        let lines: Vec<String> = errors.errors().iter().map(|e| e.to_string()).collect();
        format!("That manifest can't be used: {}", lines.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;
    use yapp_domain::{UserId, WorkspaceId};
    use yapp_protocol::apps::PendingUpgradeDto;
    use yapp_protocol::http::UserDto;

    use super::*;

    const POLL: &str = "manifest = 1\nid = \"com.example.poll\"\nname = \"Poll\"\n\
                        version = \"1.1.0\"\nhost_api = \"^1\"\n\
                        description = \"Quick polls\"\n\
                        scopes = [\"messages:write\", \"commands\"]\n";

    #[test]
    fn it_says_where_an_apps_panels_go() {
        let panels = |titles: &[&str]| {
            let titles: Vec<String> = titles.iter().map(|t| t.to_string()).collect();
            where_panels_go(&titles, true).unwrap_or_default()
        };
        let not_yours = where_panels_go(&["Plan".to_owned()], false).unwrap();
        assert!(
            not_yours
                .ends_with("Someone who manages channels can add it, from a channel's Details.")
        );
        assert_eq!(panels(&[]), "");
        assert_eq!(
            panels(&["Plan"]),
            "Its panel, Plan, isn't in any channel yet. Add it from the Details of the channel \
             you choose."
        );
        assert!(
            panels(&["Plan", "Scores", "Days"])
                .starts_with("Its panels, Plan, Scores and Days, aren't")
        );
        let text = format!(
            "{POLL}[[widgets]]\nid = \"plan\"\nslot = \"channel.panel\"\ntitle = \"Plan\"\n"
        );
        let text = text.replace("\"commands\"", "\"widgets\"");
        let manifest = Manifest::from_toml(&text).expect("a manifest");
        assert_eq!(Review::of(&manifest).panels, ["Plan"]);
    }

    fn registered(version: &str, killed: bool) -> AppDto {
        AppDto {
            id: AppId::new(),
            manifest: json!({"manifest": 1, "id": "com.example.poll", "name": "Poll",
                "version": version, "host_api": "^1", "scopes": ["commands", "messages:write"]}),
            killed,
            paused: false,
            shared: false,
            developer: None,
        }
    }

    #[test]
    fn a_manifest_reads_or_says_every_problem() {
        let m = read_manifest(POLL).unwrap();
        assert_eq!(m.id().as_str(), "com.example.poll");
        let bad = read_manifest("manifest = 1\nid = \"No Caps\"\n").unwrap_err();
        assert!(bad.starts_with("That manifest can't be used: "), "{bad}");
        assert!(bad.contains("id"), "names the field: {bad}");
        assert!(read_manifest("not toml at all [").is_err());
    }

    #[test]
    fn installing_approves_the_servers_latest_version() {
        let app = registered("1.1.0", false);
        let review = Review::install(&app, Some(&read_manifest(POLL).unwrap())).unwrap();
        assert_eq!(review.name, "Poll");
        assert_eq!(review.version, "1.1.0");
        assert_eq!(review.scopes, ["commands", "messages:write"]);
        assert_eq!(review.note, None, "same version as brought");
        assert_eq!(review.target, Target::Install(app.id));
        assert_eq!(
            review.approval(),
            Approval {
                version: "1.1.0".into(),
                scopes: vec!["commands".into(), "messages:write".into()],
                actions: Vec::new(),
            }
        );

        let newer = registered("2.0.0", false);
        let review = Review::install(&newer, Some(&read_manifest(POLL).unwrap())).unwrap();
        assert_eq!(review.version, "2.0.0");
        let note = review.note.unwrap();
        assert!(note.contains("1.1.0") && note.contains("2.0.0"), "{note}");
    }

    #[test]
    fn a_switched_off_app_cant_be_reviewed_for_install() {
        let err = Review::install(&registered("1.0.0", true), None).unwrap_err();
        assert!(err.contains("switched this app off"), "{err}");
    }

    #[test]
    fn registering_shows_the_manifest_brought() {
        let m = read_manifest(POLL).unwrap();
        let review = Review::register(&m, POLL.into());
        assert_eq!(review.description.as_deref(), Some("Quick polls"));
        assert_eq!(
            review.scopes,
            ["commands", "messages:write"],
            "canonical order"
        );
        assert_eq!(
            review.target,
            Target::Register {
                manifest: POLL.into()
            }
        );
        assert_eq!(review.action(), "Approve and install");
    }

    fn installation(pending: Option<PendingUpgradeDto>) -> InstallationDto {
        InstallationDto {
            id: InstallationId::new(),
            app_id: AppId::new(),
            workspace_id: WorkspaceId::new(),
            bot: UserDto {
                id: UserId::new(),
                username: "poll-bot".into(),
                display_name: "Poll".into(),
                avatar: None,
                bot: true,
            },
            manifest: registered("1.0.0", false).manifest,
            version: "1.0.0".into(),
            scopes: vec!["commands".into(), "messages:write".into()],
            enabled: true,
            killed: false,
            paused: false,
            pending_upgrade: pending,
            installed_at: datetime!(2026-12-16 10:00:00 UTC),
            last_delivery: None,
            needs_newer_server: false,
            official: false,
            made_by: None,
            needs_token: false,
            sends_to: None,
            games: Vec::new(),
        }
    }

    #[test]
    fn an_upgrade_marks_the_scopes_it_adds() {
        assert_eq!(Review::upgrade(&installation(None)), None);
        let i = installation(Some(PendingUpgradeDto {
            version: "1.2.0".into(),
            scopes: vec![
                "commands".into(),
                "members:read".into(),
                "messages:write".into(),
            ],
            actions: Vec::new(),
            needs_newer_server: false,
        }));
        let review = Review::upgrade(&i).unwrap();
        assert_eq!(review.version, "1.2.0");
        assert_eq!(review.new_scopes, ["members:read"]);
        assert_eq!(review.manifest_id, "com.example.poll");
        assert_eq!(review.target, Target::Upgrade(i.id));
        assert_eq!(review.action(), "Approve upgrade");
        assert!(review.note.unwrap().contains("1.0.0"));
    }

    fn action(id: &str, title: &str) -> AppActionDto {
        AppActionDto {
            id: id.into(),
            title: title.into(),
        }
    }

    #[test]
    fn installing_names_what_the_app_asks_a_yes_for() {
        let text = POLL.replace("\"commands\"", "\"asks\"")
            + "[[actions]]\nid = \"order\"\ntitle = \"Send an order\"\n";
        let brought = Review::register(&read_manifest(&text).unwrap(), text);
        let mut app = registered("1.1.0", false);
        app.manifest["scopes"] = json!(["asks", "messages:write"]);
        app.manifest["actions"] = json!([{"id": "order", "title": "Send an order"}]);
        let found = Review::install(&app, None).unwrap();
        for review in [brought, found] {
            assert_eq!(review.asks[0].said(), "Send an order, order");
            assert_eq!(
                review.approval().actions,
                [action("order", "Send an order")]
            );
        }
        // From after this YAPP: nobody approves here what they can't be shown.
        app.manifest["actions"][0]["later"] = json!(true);
        let why = Review::install(&app, None).unwrap_err();
        assert!(why.contains("Update YAPP"), "{why}");
    }

    #[test]
    fn an_upgrade_marks_what_it_asks_a_yes_for_and_didnt() {
        let mut i = installation(Some(PendingUpgradeDto {
            version: "1.2.0".into(),
            scopes: vec!["asks".into(), "messages:write".into()],
            actions: vec![
                action("order", "Send an order"),
                action("greet", "Delete it all"),
                action("restart", "Restart it"),
            ],
            needs_newer_server: false,
        }));
        i.manifest["actions"] = json!([{"id": "order", "title": "Send an order"},
            {"id": "greet", "title": "Say hello"}, {"id": "stop", "title": "Stop it"}]);
        let review = Review::upgrade(&i).unwrap();
        let said: Vec<String> = review.asks.iter().map(Asked::said).collect();
        assert_eq!(
            said,
            [
                "Send an order, order",
                "Delete it all, greet, changed, before: Say hello",
                "Restart it, restart, new",
            ]
        );
        assert_eq!(review.no_longer, ["Stop it"]);
        assert_eq!(
            review.approval().actions,
            i.pending_upgrade.as_ref().unwrap().actions
        );
        // Two that changed places are both marked.
        i.manifest["actions"] = json!([{"id": "order", "title": "Delete it all"},
            {"id": "greet", "title": "Send an order"}]);
        let swapped = Review::upgrade(&i).unwrap();
        let changed = |a: &&Asked| matches!(a.change, Change::Changed(_));
        assert_eq!(swapped.asks.iter().filter(changed).count(), 2);
    }
}
