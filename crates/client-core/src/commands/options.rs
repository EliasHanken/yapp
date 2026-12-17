//! An app command's typed options as pills in the composer (M3 slice 11): one value
//! per option, the caret in one at a time, Tab and ⇧Tab between them. Typing the whole
//! line still works: a one-word option moves on at a space, and a time's or text's
//! extra words go on to the next options when the caret leaves. A person, channel,
//! choice or time offers a short list to pick from. The server checks every value
//! again; this only helps the person get them right.

use time::PrimitiveDateTime;
use yapp_domain::command_option::{OptionKind, split_line};
use yapp_protocol::interactions::{CommandOptionDto, OptionInputDto, OptionKindDto};

/// The most a pill's list offers.
const MAX_CANDIDATES: usize = 6;

/// The options being filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionForm {
    options: Vec<CommandOptionDto>,
    values: Vec<String>,
    focus: usize,
    /// The candidate highlighted in the focused pill's list.
    highlighted: usize,
    /// The person moved the highlight (↑ ↓): Enter and Tab take it.
    chose: bool,
    /// "Pick a time…" was taken: the focused time pill waits for one typed, its quick
    /// list closed, until the caret leaves it.
    picking: bool,
}

/// Something a pill's list offers: what it shows and what it puts in the pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub label: String,
    /// Shown beside the label, muted ("09:00").
    pub detail: Option<String>,
    pub value: String,
}

/// What the lists can offer: the workspace's people (username, display name) and the
/// channels the person can see.
#[derive(Debug, Clone, Copy, Default)]
pub struct Known<'a> {
    pub people: &'a [(String, String)],
    pub channels: &'a [String],
}

/// The quick times a time pill offers, as typed into it.
pub const QUICK_TIMES: [(&str, &str); 3] = [
    ("In 1 hour", "in 1 hour"),
    ("Tomorrow morning", "tomorrow 9:00"),
    ("Monday morning", "monday 9:00"),
];

/// The last entry of a time pill's list: clears it for a time of one's own.
pub const PICK_A_TIME: &str = "Pick a time…";

impl OptionForm {
    /// The form for `options`, filled from `line` (what followed the command's name).
    /// The caret stays in the last pill filled while its word is still being typed (no
    /// space after it yet); otherwise it's in the first empty one (or the last).
    pub fn new(options: Vec<CommandOptionDto>, line: &str, now: PrimitiveDateTime) -> OptionForm {
        let kinds: Vec<OptionKind> = options.iter().map(|o| kind_of(o.kind)).collect();
        let values = split_line(&kinds, line, now);
        let first_empty = values.iter().position(String::is_empty);
        let typing = !line.is_empty() && !line.ends_with(char::is_whitespace);
        let last = values.len().saturating_sub(1);
        let focus = match first_empty {
            Some(empty) if typing => empty.saturating_sub(1),
            Some(empty) => empty,
            None => last,
        };
        OptionForm {
            options,
            values,
            focus,
            highlighted: 0,
            chose: false,
            picking: false,
        }
    }

    pub fn options(&self) -> &[CommandOptionDto] {
        &self.options
    }

    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// The pill the caret is in.
    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn focused(&self) -> Option<&CommandOptionDto> {
        self.options.get(self.focus)
    }

    /// The text in the pill the caret is in.
    pub fn focused_value(&self) -> &str {
        self.values.get(self.focus).map_or("", String::as_str)
    }

    /// What the input now says, in the pill the caret is in. Returns whether the caret
    /// moved on (a one-word option ended with a space, or a pasted line filled several):
    /// then the input should show the new pill's value.
    pub fn type_text(&mut self, text: &str, now: PrimitiveDateTime) -> bool {
        self.highlighted = 0;
        self.chose = false;
        let Some(option) = self.options.get(self.focus) else {
            return false;
        };
        let one_word = matches!(
            kind_of(option.kind),
            OptionKind::Person | OptionKind::Channel | OptionKind::Number | OptionKind::Choice
        );
        let last = self.focus + 1 == self.options.len();
        if one_word && !last && text.trim_start().contains(char::is_whitespace) {
            self.spread(self.focus, text, now);
            return true;
        }
        if let Some(value) = self.values.get_mut(self.focus) {
            text.clone_into(value);
        }
        false
    }

    /// Fill the pills from `at` on with `text`, a value each; the caret goes to the
    /// first one still empty after `at` (or the last).
    fn spread(&mut self, at: usize, text: &str, now: PrimitiveDateTime) {
        let kinds: Vec<OptionKind> = self.options[at..].iter().map(|o| kind_of(o.kind)).collect();
        let split = split_line(&kinds, text, now);
        for (i, value) in split.into_iter().enumerate() {
            if !value.is_empty() || i == 0 {
                self.values[at + i] = value;
            }
        }
        self.focus = (at + 1..self.values.len())
            .find(|&i| self.values[i].is_empty())
            .unwrap_or(self.values.len() - 1);
    }

    /// Before the caret leaves a time or text pill: words beyond what it takes go on to
    /// the empty pills after it.
    fn settle(&mut self, now: PrimitiveDateTime) {
        let at = self.focus;
        let rest_empty = self.values[at + 1..].iter().all(String::is_empty);
        if at + 1 < self.values.len() && rest_empty && self.values[at].contains(' ') {
            let text = self.values[at].clone();
            let before = self.focus;
            self.spread(at, &text, now);
            self.focus = before;
        }
    }

    /// Tab: the next pill, round to the first.
    pub fn next(&mut self, now: PrimitiveDateTime) {
        self.settle(now);
        self.focus = (self.focus + 1) % self.values.len().max(1);
        self.moved();
    }

    /// ⇧Tab: the one before, round to the last.
    pub fn prev(&mut self) {
        let n = self.values.len().max(1);
        self.focus = (self.focus + n - 1) % n;
        self.moved();
    }

    /// Put the caret in pill `at`.
    pub fn focus_on(&mut self, at: usize) {
        if at < self.values.len() {
            self.focus = at;
            self.moved();
        }
    }

    /// The caret is in another pill: its list starts afresh.
    fn moved(&mut self) {
        self.highlighted = 0;
        self.chose = false;
        self.picking = false;
    }

    /// The first required option with nothing in it, by name.
    pub fn missing(&self) -> Option<&str> {
        self.options
            .iter()
            .zip(&self.values)
            .find(|(o, v)| o.required && v.trim().is_empty())
            .map(|(o, _)| o.name.as_str())
    }

    /// What to send: each value given, a time as `time_of` says it (an instant, when
    /// the app can read it in the person's zone).
    pub fn inputs(
        &mut self,
        now: PrimitiveDateTime,
        time_of: impl Fn(&str) -> Option<String>,
    ) -> Vec<OptionInputDto> {
        self.settle(now);
        self.options
            .iter()
            .zip(&self.values)
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(o, v)| OptionInputDto {
                name: o.name.clone(),
                value: match o.kind {
                    OptionKindDto::Time => time_of(v.trim()).unwrap_or_else(|| v.trim().to_owned()),
                    _ => v.trim().to_owned(),
                },
            })
            .collect()
    }

    /// The line the pills say, for a draft: `@bob tomorrow 9:00 stretch`.
    pub fn line(&self) -> String {
        let given: Vec<&str> = self
            .values
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .collect();
        given.join(" ")
    }

    /// What the focused pill's list offers for what's typed in it.
    pub fn candidates(&self, known: Known<'_>) -> Vec<Candidate> {
        let Some(option) = self.focused() else {
            return Vec::new();
        };
        let typed = self.focused_value().trim();
        let found: Vec<Candidate> = match option.kind {
            OptionKindDto::Person => {
                let query = typed.trim_start_matches('@').to_lowercase();
                known
                    .people
                    .iter()
                    .filter(|(user, name)| {
                        user.to_lowercase().starts_with(&query)
                            || name.to_lowercase().starts_with(&query)
                    })
                    .map(|(user, name)| Candidate {
                        label: name.clone(),
                        detail: Some(format!("@{user}")),
                        value: format!("@{user}"),
                    })
                    .collect()
            }
            OptionKindDto::Channel => {
                let query = typed.trim_start_matches('#').to_lowercase();
                known
                    .channels
                    .iter()
                    .filter(|c| c.starts_with(&query))
                    .map(|c| Candidate {
                        label: format!("#{c}"),
                        detail: None,
                        value: format!("#{c}"),
                    })
                    .collect()
            }
            OptionKindDto::Choice => {
                let query = typed.to_lowercase();
                option
                    .choices
                    .iter()
                    .filter(|c| c.to_lowercase().starts_with(&query))
                    .map(|c| Candidate {
                        label: c.clone(),
                        detail: None,
                        value: c.clone(),
                    })
                    .collect()
            }
            // Offered until something is typed (or Pick a time… was taken): then it's
            // the person's own time.
            OptionKindDto::Time if typed.is_empty() && !self.picking => QUICK_TIMES
                .iter()
                .map(|(label, value)| Candidate {
                    label: (*label).to_owned(),
                    // The hour, where the label doesn't say it.
                    detail: value
                        .split_once(' ')
                        .filter(|_| !value.starts_with("in "))
                        .map(|(_, at)| at.to_owned()),
                    value: (*value).to_owned(),
                })
                .chain(std::iter::once(Candidate {
                    label: PICK_A_TIME.to_owned(),
                    detail: None,
                    value: String::new(),
                }))
                .collect(),
            _ => Vec::new(),
        };
        // Exactly what's typed already: nothing left to offer.
        if found.len() == 1 && found[0].value.eq_ignore_ascii_case(typed) {
            return Vec::new();
        }
        found.into_iter().take(MAX_CANDIDATES).collect()
    }

    /// The candidate highlighted.
    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    /// Whether the person moved the highlight since the pill last changed.
    pub fn chose(&self) -> bool {
        self.chose
    }

    /// ↑ ↓ in the list of `count` candidates.
    pub fn move_highlight(&mut self, by: isize, count: usize) {
        if count > 0 {
            self.chose = true;
            let at = self.highlighted.min(count - 1) as isize + by;
            self.highlighted = at.rem_euclid(count as isize) as usize;
        }
    }

    /// Take `candidate` into the focused pill. A value moves the caret on; "Pick a
    /// time…" (no value) leaves it there, empty, to type one.
    pub fn take(&mut self, candidate: &Candidate) {
        if let Some(value) = self.values.get_mut(self.focus) {
            candidate.value.clone_into(value);
        }
        if !candidate.value.is_empty() && self.focus + 1 < self.values.len() {
            self.focus += 1;
            self.moved();
        } else {
            self.highlighted = 0;
            self.chose = false;
            self.picking = candidate.value.is_empty();
        }
    }
}

/// The domain's kind for a wire kind; one a newer server knows is text.
fn kind_of(kind: OptionKindDto) -> OptionKind {
    match kind {
        OptionKindDto::Text | OptionKindDto::Unknown => OptionKind::Text,
        OptionKindDto::Number => OptionKind::Number,
        OptionKindDto::Person => OptionKind::Person,
        OptionKindDto::Channel => OptionKind::Channel,
        OptionKindDto::Choice => OptionKind::Choice,
        OptionKindDto::Time => OptionKind::Time,
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-16 14:10);

    fn option(name: &str, kind: OptionKindDto, required: bool) -> CommandOptionDto {
        CommandOptionDto {
            name: name.into(),
            kind,
            required,
            hint: None,
            choices: if kind == OptionKindDto::Choice {
                vec!["Small".into(), "Large".into()]
            } else {
                vec![]
            },
        }
    }

    fn remind() -> Vec<CommandOptionDto> {
        vec![
            option("who", OptionKindDto::Person, true),
            option("when", OptionKindDto::Time, true),
            option("what", OptionKindDto::Text, false),
        ]
    }

    #[test]
    fn a_line_typed_before_the_chip_fills_the_pills() {
        let form = OptionForm::new(remind(), "@bob tomorrow 9:00 stretch", NOW);
        assert_eq!(form.values(), ["@bob", "tomorrow 9:00", "stretch"]);
        let form = OptionForm::new(remind(), "@bob ", NOW);
        assert_eq!(form.focus(), 1, "the first empty one");
        let form = OptionForm::new(remind(), "@bo", NOW);
        assert_eq!(form.focus(), 0, "still typing the name");
    }

    #[test]
    fn typing_the_whole_line_moves_through_the_pills() {
        let mut form = OptionForm::new(remind(), "", NOW);
        assert!(!form.type_text("@bo", NOW));
        assert!(form.type_text("@bob ", NOW), "a space ends a person");
        assert_eq!(form.focus(), 1);
        // A time takes spaces; its extra words go on when the caret leaves.
        assert!(!form.type_text("tomorrow 9:00 water the plants", NOW));
        form.next(NOW);
        assert_eq!(form.values(), ["@bob", "tomorrow 9:00", "water the plants"]);
        assert_eq!(form.focus(), 2);
        assert_eq!(form.line(), "@bob tomorrow 9:00 water the plants");
    }

    #[test]
    fn tab_and_shift_tab_go_round() {
        let mut form = OptionForm::new(remind(), "", NOW);
        form.next(NOW);
        form.next(NOW);
        form.next(NOW);
        assert_eq!(form.focus(), 0);
        form.prev();
        assert_eq!(form.focus(), 2);
    }

    #[test]
    fn a_required_option_left_empty_is_named() {
        let mut form = OptionForm::new(remind(), "@bob", NOW);
        assert_eq!(form.missing(), Some("when"));
        form.type_text("in 2 h", NOW);
        assert_eq!(form.missing(), None);
    }

    #[test]
    fn what_is_sent_is_each_value_given_a_time_as_the_app_reads_it() {
        let mut form = OptionForm::new(remind(), "@bob in 2 h", NOW);
        let inputs = form.inputs(NOW, |t| Some(format!("<{t}>")));
        let said: Vec<(&str, &str)> = inputs
            .iter()
            .map(|i| (i.name.as_str(), i.value.as_str()))
            .collect();
        assert_eq!(said, [("who", "@bob"), ("when", "<in 2 h>")]);
    }

    #[test]
    fn each_kind_offers_its_own_list() {
        let people = [
            ("bob".to_owned(), "Bob".to_owned()),
            ("alice".to_owned(), "Alice".to_owned()),
        ];
        let channels = ["general".to_owned(), "dev".to_owned()];
        let known = Known {
            people: &people,
            channels: &channels,
        };
        let mut form = OptionForm::new(remind(), "", NOW);
        form.type_text("@a", NOW);
        let found = form.candidates(known);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].value, "@alice");
        form.take(&found[0]);
        assert_eq!(form.focus(), 1, "taken: on to the next");

        let labels: Vec<String> = form
            .candidates(known)
            .into_iter()
            .map(|c| c.label)
            .collect();
        assert_eq!(
            labels,
            [
                "In 1 hour",
                "Tomorrow morning",
                "Monday morning",
                "Pick a time…"
            ]
        );
        let pick = form.candidates(known).pop().unwrap();
        form.take(&pick);
        assert_eq!(form.focus(), 1, "Pick a time… stays to type one");
        assert!(
            form.candidates(known).is_empty(),
            "its list closes to type a time"
        );
        form.type_text("", NOW);
        assert!(
            form.candidates(known).is_empty(),
            "even with the pill cleared"
        );
        form.prev();
        form.next(NOW);
        assert_eq!(
            form.candidates(known).len(),
            4,
            "back in the pill, offered again"
        );

        let mut form = OptionForm::new(
            vec![
                option("size", OptionKindDto::Choice, false),
                option("where", OptionKindDto::Channel, false),
            ],
            "",
            NOW,
        );
        assert_eq!(form.candidates(known).len(), 2);
        form.type_text("l", NOW);
        assert_eq!(form.candidates(known)[0].value, "Large");
        form.type_text("Large", NOW);
        assert!(form.candidates(known).is_empty(), "already there");
        form.next(NOW);
        form.type_text("#ge", NOW);
        assert_eq!(form.candidates(known)[0].value, "#general");
    }

    #[test]
    fn the_highlight_wraps_in_the_list() {
        let mut form = OptionForm::new(remind(), "", NOW);
        assert!(!form.chose());
        form.move_highlight(-1, 3);
        assert_eq!(form.highlighted(), 2);
        assert!(form.chose());
        form.move_highlight(1, 3);
        assert_eq!(form.highlighted(), 0);
    }
}
