//! From a parsed table to a [`Manifest`], checking every field and collecting every
//! problem, each with its path.

use std::collections::{BTreeSet, HashSet};

use toml::{Table, Value};

use crate::developer::skeleton;
use crate::names::{check_key, check_name, one_line};
use yapp_domain::command_option::{MAX_CHOICE_CHARS, MAX_CHOICES, MAX_HINT_CHARS, MAX_OPTIONS};
use yapp_domain::{NotAsItIs, line_as_it_is, with_plain_gaps};

use crate::{
    Action, Command, CommandOption, ConfigField, ConfigType, EventType, FORMAT, FieldError,
    HOST_API, Limits, Manifest, ManifestErrors, ManifestId, OptionKind, Problem, Scope, Version,
    VersionReq, Widget, WidgetSlot, bounds,
};

const TOP: [&str; 13] = [
    "manifest",
    "id",
    "name",
    "version",
    "description",
    "host_api",
    "scopes",
    "events",
    "commands",
    "widgets",
    "actions",
    "config",
    "limits",
];

/// The fields a manifest can't be read without, even as stored (a format or host API
/// it reads but doesn't support only makes it one for a newer server).
const IDENTITY: [&str; 5] = ["manifest", "id", "name", "version", "host_api"];

/// As stored: whether `e` makes the manifest one for a newer server altogether.
fn for_newer_server(e: &FieldError) -> bool {
    matches!(
        e.problem,
        Problem::UnsupportedFormat(_) | Problem::HostApiUnsupported { .. }
    ) || e.field == "limits"
        || e.field.starts_with("limits.")
}

/// Read a manifest as uploaded: every problem refuses it.
pub(crate) fn manifest(table: &Table) -> Result<Manifest, ManifestErrors> {
    read(table, false).map(|(m, _)| m)
}

/// Read a manifest as stored, which may be from a newer version (after a rollback): what
/// this version can't read is left out (unknown fields ignored; a command, widget or
/// config field it can't read skipped whole; unknown scopes and events grant nothing)
/// and listed. Only a manifest without its identity fails.
pub(crate) fn stored(table: &Table) -> Result<(Manifest, Vec<FieldError>), ManifestErrors> {
    read(table, true)
}

fn read(table: &Table, lenient: bool) -> Result<(Manifest, Vec<FieldError>), ManifestErrors> {
    let mut r = Reader {
        lenient,
        ..Reader::default()
    };
    r.known(table, "", &TOP);

    if let Some(format) = r.integer(table, "", "manifest", true)
        && format != FORMAT
    {
        r.fail("manifest", Problem::UnsupportedFormat(format));
    }
    let id = r.parsed(table, "", "id", bounds::ID_CHARS, ManifestId::parse);
    let name = r.text(table, "", "name", bounds::NAME_CHARS, true);
    let version = r.parsed(table, "", "version", bounds::VERSION_CHARS, parse_version);
    let description = r.text(table, "", "description", bounds::DESCRIPTION_CHARS, false);
    let host_api = r.parsed(table, "", "host_api", bounds::VERSION_CHARS, parse_host_api);
    if let Some(range) = &host_api
        && !range.matches(&HOST_API)
    {
        r.fail(
            "host_api",
            Problem::HostApiUnsupported {
                host: HOST_API.to_string(),
            },
        );
    }

    let scopes = r.names(
        table,
        "scopes",
        Scope::ALL.len(),
        Scope::parse,
        Problem::UnknownScope,
    );
    let mut granted: BTreeSet<Scope> = scopes.iter().map(|(_, s)| *s).collect();
    // Its card is a message. As stored, it's left without the right to ask.
    if let Some((path, _)) = scopes.iter().find(|(_, s)| *s == Scope::Asks)
        && !granted.contains(&Scope::MessagesWrite)
    {
        r.fail(path, Problem::NeedsScope(Scope::MessagesWrite));
        if lenient {
            granted.remove(&Scope::Asks);
        }
    }
    let events = r.names(
        table,
        "events",
        EventType::ALL.len(),
        EventType::parse,
        Problem::UnknownEvent,
    );
    for (path, event) in &events {
        if let Some(scope) = event.required_scope()
            && !granted.contains(&scope)
        {
            r.fail(path, Problem::NeedsScope(scope));
        }
    }

    let mut events: BTreeSet<EventType> = events.into_iter().map(|(_, e)| e).collect();
    let mut commands = r.commands(table);
    r.needs(&granted, "commands", !commands.is_empty(), Scope::Commands);
    let mut widgets = r.widgets(table);
    r.needs(&granted, "widgets", !widgets.is_empty(), Scope::Widgets);
    let mut actions = r.actions(table);
    r.needs(&granted, "actions", !actions.is_empty(), Scope::Asks);
    let mut config = r.config(table);
    let mut limits = r.limits(table);

    let mut needs_newer_host = false;
    if lenient {
        let (fatal, rest): (Vec<_>, Vec<_>) = (r.errors.drain(..))
            .partition(|e| IDENTITY.contains(&e.field.as_str()) && !for_newer_server(e));
        r.errors = fatal;
        needs_newer_host = rest.iter().any(for_newer_server);
        r.left_out.extend(rest);
        // What needs a scope it isn't granted is left out, never kept.
        events.retain(|e| e.required_scope().is_none_or(|s| granted.contains(&s)));
        if !granted.contains(&Scope::Commands) {
            commands.clear();
        }
        if !granted.contains(&Scope::Widgets) {
            widgets.clear();
        }
        if !granted.contains(&Scope::Asks) {
            actions.clear();
        }
        if needs_newer_host {
            granted.clear();
            events.clear();
            commands.clear();
            widgets.clear();
            actions.clear();
            config.clear();
            limits = Limits::default();
        }
    }
    if r.errors.is_empty()
        && let (Some(id), Some(name), Some(version), Some(host_api)) = (id, name, version, host_api)
    {
        let manifest = Manifest {
            id,
            name,
            version,
            description,
            host_api,
            scopes: granted,
            events,
            commands,
            widgets,
            actions,
            config,
            limits,
            needs_newer_host,
        };
        return Ok((manifest, r.left_out));
    }
    Err(ManifestErrors::new(r.errors))
}

fn parse_version(text: &str) -> Result<Version, Problem> {
    let version = Version::parse(text).map_err(|e| Problem::BadVersion(e.to_string()))?;
    if version.build.is_empty() {
        Ok(version)
    } else {
        // Build metadata doesn't count when comparing versions, so `1.0.0+a` and
        // `1.0.0+b` would be two contents for one version.
        Err(Problem::Invalid("can't carry build metadata (`+…`)"))
    }
}

fn parse_host_api(text: &str) -> Result<VersionReq, Problem> {
    let range = VersionReq::parse(text).map_err(|e| Problem::BadVersion(e.to_string()))?;
    // semver writes a range out longer than it may be written (`1,1` becomes `^1, ^1`):
    // bound the written-out form, the one canonical JSON holds, so it reads back.
    if range.to_string().chars().count() > bounds::VERSION_CHARS {
        return Err(Problem::TooLong {
            max: bounds::VERSION_CHARS,
        });
    }
    // Whether this server supports it is checked by the caller: as stored, a range it
    // doesn't support only makes the manifest one for a newer server.
    Ok(range)
}

/// `prefix.key`, or `key` at the top.
fn at(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

/// What an unknown name or key looked like, cut short so a huge one doesn't fill the
/// error, and without hidden characters.
fn shown(text: &str) -> String {
    text.chars()
        .filter(|c| !yapp_domain::has_hidden_characters(c.encode_utf8(&mut [0; 4])))
        .take(40)
        .collect()
}

/// Reads fields, collecting errors instead of stopping at the first.
#[derive(Default)]
struct Reader {
    errors: Vec<FieldError>,
    /// Reading as stored: what can't be read is left out rather than refused.
    lenient: bool,
    /// What was left out, reading as stored.
    left_out: Vec<FieldError>,
}

impl Reader {
    fn fail(&mut self, field: &str, problem: Problem) {
        self.errors.push(FieldError::new(field, problem));
    }

    /// Refuse every key `table` has beyond `keys`. As stored, an unknown key at the top
    /// is ignored (and said); inside an entry it may make the entry stricter, so it's
    /// a problem of the entry, which is then left out whole ([`Self::skip_unread`]).
    fn known(&mut self, table: &Table, prefix: &str, keys: &[&str]) {
        for key in table.keys() {
            if !keys.contains(&key.as_str()) {
                let unknown = FieldError::new(&at(prefix, &shown(key)), Problem::UnknownField);
                match self.lenient && prefix.is_empty() {
                    true => self.left_out.push(unknown),
                    false => self.errors.push(unknown),
                }
            }
        }
    }

    /// As stored, an entry of a list (a command, a widget, a config field) with problems
    /// since `mark` is left out whole: they're moved to what was left out. Returns
    /// whether to skip it.
    fn skip_unread(&mut self, mark: usize) -> bool {
        if !self.lenient || self.errors.len() == mark {
            return false;
        }
        let problems: Vec<FieldError> = self.errors.drain(mark..).collect();
        self.left_out.extend(problems);
        true
    }

    fn value<'t>(
        &mut self,
        table: &'t Table,
        prefix: &str,
        key: &str,
        required: bool,
    ) -> Option<&'t Value> {
        let value = table.get(key);
        if value.is_none() && required {
            self.fail(&at(prefix, key), Problem::Missing);
        }
        value
    }

    /// One line of text; `None` when absent, blank or wrong (and reported if it matters).
    fn text(
        &mut self,
        table: &Table,
        prefix: &str,
        key: &str,
        max: usize,
        required: bool,
    ) -> Option<String> {
        let value = self.value(table, prefix, key, required)?;
        let Some(text) = value.as_str() else {
            self.fail(
                &at(prefix, key),
                Problem::WrongType {
                    expected: "a string",
                },
            );
            return None;
        };
        match one_line(text, max) {
            Ok(Some(text)) => Some(text),
            Ok(None) => {
                if required {
                    self.fail(&at(prefix, key), Problem::Empty);
                }
                None
            }
            Err(problem) => {
                self.fail(&at(prefix, key), problem);
                None
            }
        }
    }

    /// Required text that `parse` turns into something else.
    fn parsed<T>(
        &mut self,
        table: &Table,
        prefix: &str,
        key: &str,
        max: usize,
        parse: impl FnOnce(&str) -> Result<T, Problem>,
    ) -> Option<T> {
        let text = self.text(table, prefix, key, max, true)?;
        parse(&text)
            .map_err(|problem| self.fail(&at(prefix, key), problem))
            .ok()
    }

    fn integer(&mut self, table: &Table, prefix: &str, key: &str, required: bool) -> Option<i64> {
        let value = self.value(table, prefix, key, required)?;
        let integer = value.as_integer();
        if integer.is_none() {
            self.fail(
                &at(prefix, key),
                Problem::WrongType {
                    expected: "a whole number",
                },
            );
        }
        integer
    }

    /// An optional limit, from 1 to `max`.
    fn limit(&mut self, table: &Table, key: &str, max: i64) -> Option<u32> {
        let value = self.integer(table, "limits", key, false)?;
        let fits = (1..=max)
            .contains(&value)
            .then(|| u32::try_from(value).ok())
            .flatten();
        if fits.is_none() {
            self.fail(&at("limits", key), Problem::OutOfRange { min: 1, max });
        }
        fits
    }

    fn boolean(&mut self, table: &Table, prefix: &str, key: &str) -> Option<bool> {
        let value = self.value(table, prefix, key, false)?;
        let boolean = value.as_bool();
        if boolean.is_none() {
            self.fail(
                &at(prefix, key),
                Problem::WrongType {
                    expected: "true or false",
                },
            );
        }
        boolean
    }

    /// A top-level list of at most `max` items, each with its path; empty when absent.
    fn list<'t>(&mut self, table: &'t Table, key: &str, max: usize) -> Vec<(String, &'t Value)> {
        let Some(value) = table.get(key) else {
            return Vec::new();
        };
        let Some(items) = value.as_array() else {
            self.fail(key, Problem::WrongType { expected: "a list" });
            return Vec::new();
        };
        if items.len() > max {
            self.fail(key, Problem::TooMany { max });
            return Vec::new();
        }
        items
            .iter()
            .enumerate()
            .map(|(i, item)| (format!("{key}[{i}]"), item))
            .collect()
    }

    /// A list of tables, such as `[[commands]]`.
    fn tables<'t>(&mut self, table: &'t Table, key: &str, max: usize) -> Vec<(String, &'t Table)> {
        let mut tables = Vec::new();
        for (path, item) in self.list(table, key, max) {
            match item.as_table() {
                Some(t) => tables.push((path, t)),
                None => self.fail(
                    &path,
                    Problem::WrongType {
                        expected: "a table",
                    },
                ),
            }
        }
        tables
    }

    /// A list of known names, each at most once.
    fn names<T: Copy + Ord>(
        &mut self,
        table: &Table,
        key: &str,
        max: usize,
        parse: impl Fn(&str) -> Option<T>,
        unknown: impl Fn(String) -> Problem,
    ) -> Vec<(String, T)> {
        let mut seen = BTreeSet::new();
        let mut names = Vec::new();
        for (path, item) in self.list(table, key, max) {
            let Some(text) = item.as_str() else {
                self.fail(
                    &path,
                    Problem::WrongType {
                        expected: "a string",
                    },
                );
                continue;
            };
            match parse(text) {
                None => self.fail(&path, unknown(shown(text))),
                Some(name) if !seen.insert(name) => self.fail(&path, Problem::Duplicate),
                Some(name) => names.push((path, name)),
            }
        }
        names
    }

    /// Report `field` needing `scope` when it's used without it.
    fn needs(&mut self, granted: &BTreeSet<Scope>, field: &str, used: bool, scope: Scope) {
        if used && !granted.contains(&scope) {
            self.fail(field, Problem::NeedsScope(scope));
        }
    }

    /// Report a name already used in its list.
    fn unique(&mut self, seen: &mut HashSet<String>, path: &str, key: &str, name: &Option<String>) {
        if let Some(name) = name
            && !seen.insert(name.clone())
        {
            self.fail(&at(path, key), Problem::Duplicate);
        }
    }

    fn commands(&mut self, table: &Table) -> Vec<Command> {
        let mut seen = HashSet::new();
        let mut commands = Vec::new();
        for (path, t) in self.tables(table, "commands", bounds::COMMANDS) {
            let mark = self.errors.len();
            self.known(t, &path, &["name", "description", "usage", "options"]);
            let name = self.parsed(t, &path, "name", bounds::KEY_CHARS, named(check_name));
            self.unique(&mut seen, &path, "name", &name);
            let description = self.text(
                t,
                &path,
                "description",
                bounds::COMMAND_DESCRIPTION_CHARS,
                true,
            );
            let usage = self.text(t, &path, "usage", bounds::USAGE_CHARS, false);
            let options = self.options(t, &path);
            if self.skip_unread(mark) {
                continue;
            }
            if let (Some(name), Some(description)) = (name, description) {
                commands.push(Command {
                    name,
                    description,
                    usage,
                    options,
                });
            }
        }
        commands
    }

    /// A command's `options`: each named once, the required ones first, choices only
    /// (and always) for a `choice`.
    fn options(&mut self, command: &Table, prefix: &str) -> Vec<CommandOption> {
        let key = at(prefix, "options");
        let Some(value) = command.get("options") else {
            return Vec::new();
        };
        let Some(items) = value.as_array() else {
            self.fail(&key, Problem::WrongType { expected: "a list" });
            return Vec::new();
        };
        if items.len() > MAX_OPTIONS {
            self.fail(&key, Problem::TooMany { max: MAX_OPTIONS });
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut options: Vec<CommandOption> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let path = format!("{key}[{i}]");
            let Some(t) = item.as_table() else {
                self.fail(
                    &path,
                    Problem::WrongType {
                        expected: "a table",
                    },
                );
                continue;
            };
            self.known(t, &path, &["name", "kind", "required", "hint", "choices"]);
            let name = self.parsed(t, &path, "name", bounds::KEY_CHARS, named(check_name));
            self.unique(&mut seen, &path, "name", &name);
            let kind = self.parsed(t, &path, "kind", bounds::KEY_CHARS, |s| {
                OptionKind::parse(s).ok_or(Problem::Invalid(
                    "must be `text`, `number`, `person`, `channel`, `choice` or `time`",
                ))
            });
            let required = self.boolean(t, &path, "required").unwrap_or(false);
            if required && options.iter().any(|o| !o.required) {
                self.fail(
                    &at(&path, "required"),
                    Problem::Invalid("a required option can't come after an optional one"),
                );
            }
            let hint = self.text(t, &path, "hint", MAX_HINT_CHARS, false);
            let choices = self.choices(t, &path, kind);
            if let (Some(name), Some(kind)) = (name, kind) {
                options.push(CommandOption {
                    name,
                    kind,
                    required,
                    hint,
                    choices,
                });
            }
        }
        options
    }

    /// An option's `choices`: one word each, each once (case aside), only for a choice.
    fn choices(&mut self, option: &Table, prefix: &str, kind: Option<OptionKind>) -> Vec<String> {
        let key = at(prefix, "choices");
        let Some(value) = option.get("choices") else {
            if kind == Some(OptionKind::Choice) {
                self.fail(&key, Problem::Missing);
            }
            return Vec::new();
        };
        if kind.is_some_and(|k| k != OptionKind::Choice) {
            self.fail(
                &key,
                Problem::Invalid("only a `choice` option lists choices"),
            );
            return Vec::new();
        }
        let Some(items) = value.as_array() else {
            self.fail(&key, Problem::WrongType { expected: "a list" });
            return Vec::new();
        };
        if items.is_empty() {
            self.fail(&key, Problem::Empty);
        }
        if items.len() > MAX_CHOICES {
            self.fail(&key, Problem::TooMany { max: MAX_CHOICES });
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut choices = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let path = format!("{key}[{i}]");
            let Some(text) = item.as_str() else {
                self.fail(
                    &path,
                    Problem::WrongType {
                        expected: "a string",
                    },
                );
                continue;
            };
            match one_line(text, MAX_CHOICE_CHARS) {
                Ok(Some(choice)) if choice.contains(char::is_whitespace) => {
                    self.fail(&path, Problem::Invalid("a choice is one word"));
                }
                Ok(Some(choice)) if !seen.insert(choice.to_lowercase()) => {
                    self.fail(&path, Problem::Duplicate);
                }
                Ok(Some(choice)) => choices.push(choice),
                Ok(None) => self.fail(&path, Problem::Empty),
                Err(problem) => self.fail(&path, problem),
            }
        }
        choices
    }

    fn widgets(&mut self, table: &Table) -> Vec<Widget> {
        let mut seen = HashSet::new();
        let mut widgets = Vec::new();
        for (path, t) in self.tables(table, "widgets", bounds::WIDGETS) {
            let mark = self.errors.len();
            self.known(t, &path, &["id", "slot", "title"]);
            let id = self.parsed(t, &path, "id", bounds::KEY_CHARS, named(check_name));
            self.unique(&mut seen, &path, "id", &id);
            let slot = self.parsed(t, &path, "slot", bounds::KEY_CHARS, |s| {
                WidgetSlot::parse(s).ok_or(Problem::Invalid(
                    "must be `channel.details` or `channel.panel`",
                ))
            });
            let title = self.text(t, &path, "title", bounds::TITLE_CHARS, true);
            if slot == Some(WidgetSlot::ChannelPanel) && title.as_deref().is_some_and(is_our_tab) {
                let problem = Problem::Invalid("Chat, Panels and Details are names of YAPP's own");
                self.fail(&at(&path, "title"), problem);
            }
            if self.skip_unread(mark) {
                continue;
            }
            if let (Some(id), Some(slot), Some(title)) = (id, slot, title) {
                widgets.push(Widget { id, slot, title });
            }
        }
        widgets
    }

    fn actions(&mut self, table: &Table) -> Vec<Action> {
        let mut ids = HashSet::new();
        let mut titles = HashSet::new();
        let mut actions = Vec::new();
        for (path, t) in self.tables(table, "actions", bounds::ACTIONS) {
            let mark = self.errors.len();
            self.known(t, &path, &["id", "title"]);
            let id = self.parsed(t, &path, "id", bounds::KEY_CHARS, named(check_name));
            self.unique(&mut ids, &path, "id", &id);
            let title = self.text(t, &path, "title", bounds::ACTION_TITLE_CHARS, true);
            // It goes on the card of each ask, which refuses these: no ask could ever be made.
            let max = bounds::ACTION_TITLE_CHARS;
            if let Some(Err(why)) = title.as_ref().map(|t| line_as_it_is(t, max)) {
                let problem = match why {
                    NotAsItIs::Empty => Problem::Empty,
                    NotAsItIs::TooLong => Problem::TooLong { max },
                    NotAsItIs::Hidden => Problem::ControlCharacters,
                };
                self.fail(&at(&path, "title"), problem);
            }
            // Two that read the same couldn't be told apart in the list an admin approves.
            let read_as = (title.as_ref()).map(|title| with_plain_gaps(title).to_lowercase());
            self.unique(&mut titles, &path, "title", &read_as);
            if self.skip_unread(mark) {
                continue;
            }
            if let (Some(id), Some(title)) = (id, title) {
                actions.push(Action { id, title });
            }
        }
        actions
    }

    fn config(&mut self, table: &Table) -> Vec<ConfigField> {
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        for (path, t) in self.tables(table, "config", bounds::CONFIG_FIELDS) {
            let mark = self.errors.len();
            self.known(t, &path, &["key", "label", "type", "required"]);
            let key = self.parsed(t, &path, "key", bounds::KEY_CHARS, named(check_key));
            self.unique(&mut seen, &path, "key", &key);
            let label = self.text(t, &path, "label", bounds::LABEL_CHARS, true);
            let kind = self.parsed(t, &path, "type", bounds::KEY_CHARS, |s| {
                ConfigType::parse(s)
                    .ok_or(Problem::Invalid("must be `string`, `integer` or `boolean`"))
            });
            let required = self.boolean(t, &path, "required").unwrap_or(false);
            if self.skip_unread(mark) {
                continue;
            }
            if let (Some(key), Some(label), Some(kind)) = (key, label, kind) {
                fields.push(ConfigField {
                    key,
                    label,
                    kind,
                    required,
                });
            }
        }
        fields
    }

    fn limits(&mut self, table: &Table) -> Limits {
        let Some(value) = table.get("limits") else {
            return Limits::default();
        };
        let Some(t) = value.as_table() else {
            self.fail(
                "limits",
                Problem::WrongType {
                    expected: "a table",
                },
            );
            return Limits::default();
        };
        self.known(
            t,
            "limits",
            &["writes_per_minute", "reads_per_minute", "writes_per_day"],
        );
        Limits {
            writes_per_minute: self.limit(t, "writes_per_minute", bounds::WRITES_PER_MINUTE),
            reads_per_minute: self.limit(t, "reads_per_minute", bounds::READS_PER_MINUTE),
            writes_per_day: self.limit(t, "writes_per_day", bounds::WRITES_PER_DAY),
        }
    }
}

/// Whether a panel's `title` reads like a tab that's there without it.
fn is_our_tab(title: &str) -> bool {
    let title = skeleton(title);
    ["Chat", "Panels", "Details"]
        .iter()
        .any(|ours| skeleton(ours) == title)
}

/// A name check that keeps the name.
fn named(check: fn(&str) -> Result<(), Problem>) -> impl FnOnce(&str) -> Result<String, Problem> {
    move |s| check(s).map(|()| s.to_owned())
}
