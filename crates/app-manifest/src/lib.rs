//! The YAPP app manifest, `yapp-app.toml` (ADR-0016 section 2).
//!
//! [`Manifest::from_toml`] reads what a developer wrote, checks every field and reports
//! every problem at once, each with its field. A [`Manifest`] is always valid: its
//! fields are private and only the parsers make one. [`Manifest::to_canonical_json`] is
//! what the server stores and serves; [`Manifest::from_json`] reads it back through the
//! same checks.

use std::collections::BTreeSet;

pub use semver::{Version, VersionReq};
use serde::Serialize;
pub use yapp_domain::command_option::OptionKind;

mod canonical;
pub mod developer;
mod error;
mod names;
mod read;
mod scope;

pub use error::{FieldError, ManifestErrors, Problem};
pub use names::{ManifestId, is_name};
pub use scope::{EventType, Scope};

/// The manifest format this crate reads (the `manifest` field).
pub const FORMAT: i64 = 1;
/// The host API this server offers; a manifest's `host_api` range must include it.
pub const HOST_API: Version = Version::new(1, 2, 0);
/// Largest manifest file, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024;

/// Bounds on text (in characters), lists (in entries) and limits (ADR-0016 section 2).
pub mod bounds {
    /// An app's id.
    pub const ID_CHARS: usize = 64;
    /// A command name, widget id or config key.
    pub const KEY_CHARS: usize = yapp_domain::COMMAND_NAME_CHARS;
    /// The app's name.
    pub const NAME_CHARS: usize = 32;
    /// The app's description.
    pub const DESCRIPTION_CHARS: usize = 200;
    /// A command's description.
    pub const COMMAND_DESCRIPTION_CHARS: usize = 100;
    /// A command's usage hint.
    pub const USAGE_CHARS: usize = 100;
    /// A widget's title.
    pub const TITLE_CHARS: usize = 32;
    /// A config field's label.
    pub const LABEL_CHARS: usize = 32;
    /// A version or a host API range, as written.
    pub const VERSION_CHARS: usize = 64;
    /// Slash commands.
    pub const COMMANDS: usize = 25;
    /// What an app may ask a yes for.
    pub const ACTIONS: usize = 25;
    /// What an action is called.
    pub const ACTION_TITLE_CHARS: usize = yapp_domain::MAX_ACTION_TITLE_CHARS;
    /// Widgets.
    pub const WIDGETS: usize = 5;
    /// Config fields.
    pub const CONFIG_FIELDS: usize = 20;
    /// The instance's own bot API limits (ADR-0016 section 6): a manifest may ask for
    /// less, never more. Writes a minute.
    pub const WRITES_PER_MINUTE: i64 = 30;
    /// Reads a minute.
    pub const READS_PER_MINUTE: i64 = 120;
    /// Writes a day.
    pub const WRITES_PER_DAY: i64 = 5_000;
}

/// A validated app manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    id: ManifestId,
    name: String,
    version: Version,
    description: Option<String>,
    host_api: VersionReq,
    scopes: BTreeSet<Scope>,
    events: BTreeSet<EventType>,
    commands: Vec<Command>,
    widgets: Vec<Widget>,
    actions: Vec<Action>,
    config: Vec<ConfigField>,
    limits: Limits,
    /// Read as stored, it's for a newer server (format, host API or limits this one
    /// doesn't know): it offers and is granted nothing here.
    needs_newer_host: bool,
}

/// A slash command the app adds to the composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Command {
    /// What follows the `/`: 1 to 32 lowercase letters, digits, `-` and `_`.
    pub name: String,
    pub description: String,
    /// What to type after the name, such as `<question>`; when absent and the command
    /// has options, [`Command::usage_or_derived`] says it from them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
    /// What it takes, in order: the required ones first (M3 slice 11).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<CommandOption>,
}

impl Command {
    /// Its usage as written, or said from its options: `<who> <when> [what]`, an
    /// option's hint after its name (`[dice, such as 2d6]`).
    pub fn usage_or_derived(&self) -> Option<String> {
        if self.usage.is_some() || self.options.is_empty() {
            return self.usage.clone();
        }
        let parts: Vec<String> = self
            .options
            .iter()
            .map(|o| {
                let said = match &o.hint {
                    Some(hint) => format!("{}, {hint}", o.name),
                    None => o.name.clone(),
                };
                match o.required {
                    true => format!("<{said}>"),
                    false => format!("[{said}]"),
                }
            })
            .collect();
        Some(parts.join(" "))
    }
}

/// One option of a command: a typed value the server checks before the bot sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CommandOption {
    /// 1 to 32 lowercase letters, digits, `-` and `_`, unique in the command.
    pub name: String,
    pub kind: OptionKind,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// A few words shown with it ("such as 2d6").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// For a `choice`: what may be chosen, each one word, 1 to 25 of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// A widget the app can fill in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Widget {
    /// The app's own name for it, unique in the manifest.
    pub id: String,
    pub slot: WidgetSlot,
    pub title: String,
}

/// Where a widget is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum WidgetSlot {
    /// A section in a channel's Details panel.
    #[serde(rename = "channel.details")]
    ChannelDetails,
    /// A page of its own on a tab in a channel, where a person adds it (host API 1.1).
    #[serde(rename = "channel.panel")]
    ChannelPanel,
}

impl WidgetSlot {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "channel.details" => Some(Self::ChannelDetails),
            "channel.panel" => Some(Self::ChannelPanel),
            _ => None,
        }
    }
}

/// A kind of thing the app asks a yes for (host API 1.2): whoever installs it sees the list, and
/// a version with another one waits for an admin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[non_exhaustive]
pub struct Action {
    /// The app's own name for it, unique in the manifest: an ask names it.
    pub id: String,
    /// What people see it called, such as "Send an order".
    pub title: String,
}

/// A setting an admin fills in for an installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ConfigField {
    /// 1 to 32 lowercase letters, digits and `_`, unique in the manifest.
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: ConfigType,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
}

/// What kind of value a setting holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigType {
    String,
    Integer,
    Boolean,
}

impl ConfigType {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "string" => Some(Self::String),
            "integer" => Some(Self::Integer),
            "boolean" => Some(Self::Boolean),
            _ => None,
        }
    }
}

/// Lower bot API limits the app asks for; `None` means the instance's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Limits {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writes_per_minute: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reads_per_minute: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writes_per_day: Option<u32>,
}

impl Limits {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Manifest {
    /// Read and check a `yapp-app.toml`.
    pub fn from_toml(text: &str) -> Result<Self, ManifestErrors> {
        let table = parse_text(text, |t| {
            toml::from_str::<toml::Table>(t).map_err(|e| e.message().to_owned())
        })?;
        read::manifest(&table)
    }

    /// Read and check a manifest stored as JSON (as [`Self::to_canonical_json`] writes it).
    pub fn from_json(text: &str) -> Result<Self, ManifestErrors> {
        let table = parse_text(text, |t| {
            serde_json::from_str::<toml::Table>(t).map_err(|e| e.to_string())
        })?;
        read::manifest(&table)
    }

    /// Read a manifest as stored (canonical JSON), perhaps by a newer server: what this
    /// version can't read is left out rather than refused, and returned with it, so one
    /// newer field never makes an app unreadable. Leaving out only narrows: an entry
    /// with a key this version doesn't know is left out whole, and one for a newer
    /// server altogether offers nothing ([`Self::needs_newer_host`]). Uploads go through
    /// [`Self::from_toml`], which refuses all of it. The upload's size cap doesn't
    /// apply: it was checked by whichever server stored it. Fails only without an id,
    /// name, version and host API it can read.
    pub fn from_stored_json(text: &str) -> Result<(Self, Vec<FieldError>), ManifestErrors> {
        let table = serde_json::from_str::<toml::Table>(text)
            .map_err(|e| ManifestErrors::one("", Problem::Syntax(e.to_string())))?;
        read::stored(&table)
    }

    /// The manifest as canonical JSON: fields in a fixed order, scopes and events sorted,
    /// defaults and empty lists left out, no whitespace. Equal manifests give equal text.
    pub fn to_canonical_json(&self) -> String {
        canonical::to_json(self)
    }

    /// Its stable id.
    pub fn id(&self) -> &ManifestId {
        &self.id
    }
    /// What people see it called; its bots take this display name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// This version.
    pub fn version(&self) -> &Version {
        &self.version
    }
    /// One line about what it does.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
    /// The host API versions it works with; always includes [`HOST_API`].
    pub fn host_api(&self) -> &VersionReq {
        &self.host_api
    }
    /// What it asks to be allowed to do.
    pub fn scopes(&self) -> &BTreeSet<Scope> {
        &self.scopes
    }
    /// What it wants to hear about; each needs its scope.
    pub fn events(&self) -> &BTreeSet<EventType> {
        &self.events
    }
    /// Its slash commands.
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }
    /// Its widgets, in every slot.
    pub fn widgets(&self) -> &[Widget] {
        &self.widgets
    }
    /// Its widgets for `slot`. An id alone doesn't say where a widget goes.
    pub fn widgets_in(&self, slot: WidgetSlot) -> impl Iterator<Item = &Widget> {
        self.widgets.iter().filter(move |w| w.slot == slot)
    }
    /// What it may ask people a yes for.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }
    /// The settings an admin fills in.
    pub fn config(&self) -> &[ConfigField] {
        &self.config
    }
    /// Lower limits it asks for.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Read as stored ([`Self::from_stored_json`]), it's for a newer server: a format,
    /// host API or limits this one doesn't know. It's named, and offers and is granted
    /// nothing here.
    pub fn needs_newer_host(&self) -> bool {
        self.needs_newer_host
    }
}

/// The file as a table, refusing oversized files before parsing them.
fn parse_text(
    text: &str,
    parse: impl FnOnce(&str) -> Result<toml::Table, String>,
) -> Result<toml::Table, ManifestErrors> {
    if text.len() > MAX_FILE_BYTES {
        return Err(ManifestErrors::one(
            "",
            Problem::FileTooLarge {
                max: MAX_FILE_BYTES,
            },
        ));
    }
    parse(text).map_err(|e| ManifestErrors::one("", Problem::Syntax(e)))
}
