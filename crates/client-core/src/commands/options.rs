//! An app command's typed options as pills in the composer (M3 slice 11): one value
//! per option, the caret in one at a time, Tab and ⇧Tab between them. Typing the whole
//! line still works: a one-word option moves on at a space, and a time's or text's
//! extra words go on to the next options when the caret leaves. A person, channel,
//! choice or time offers a short list to pick from. The server checks every value
//! again; this only helps the person get them right.

use time::PrimitiveDateTime;
use yapp_domain::command_option::{
    EMPTY_VALUE, OptionKind, Slot, may_continue_time, split_line, time_prefix,
};
use yapp_protocol::interactions::{CommandOptionDto, OptionInputDto, OptionKindDto};

/// The most a pill's list offers.
const MAX_CANDIDATES: usize = 6;

/// The options being filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionForm {
    options: Vec<CommandOptionDto>,
    values: Vec<String>,
    focus: usize,
    /// The candidate highlighted in the focused pill's list, when one is lit (see
    /// [`OptionForm::lit`]).
    highlighted: usize,
    /// The person moved the highlight (↑ ↓): a row is lit even with nothing typed.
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

/// In a line, a pill left empty that has a filled one after it: `_ tomorrow 9:00
/// stretch` comes back with who empty, not "tomorrow" in it.
pub const EMPTY_PILL: &str = EMPTY_VALUE;

impl OptionForm {
    /// The form for `options`, filled from `line` (what followed the command's name).
    /// The caret stays in the last pill filled while its word is still being typed (no
    /// space after it yet); otherwise it's in the first empty one (or the last).
    pub fn new(options: Vec<CommandOptionDto>, line: &str, now: PrimitiveDateTime) -> OptionForm {
        let mut values = split_line(&slots(&options), line, now);
        let mut skipped = false;
        for value in &mut values {
            if value == EMPTY_PILL {
                value.clear();
                skipped = true;
            }
        }
        let first_empty = values.iter().position(String::is_empty);
        let typing = !line.is_empty() && !line.ends_with(char::is_whitespace);
        let last = values.len().saturating_sub(1);
        let focus = match first_empty {
            Some(_) if typing && !skipped => {
                (values.iter().rposition(|v| !v.is_empty())).unwrap_or_default()
            }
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
        if one_word
            && !last
            && text.trim_start().contains(char::is_whitespace)
            && self.spreads_into_empty(text, now)
        {
            self.spread(self.focus, text, now);
            return true;
        }
        if kind_of(option.kind) == OptionKind::Time && !last && self.time_ended(text, now) {
            let at = self.focus;
            self.spread(at, text, now);
            // The caret goes with the word being typed, into the pill it landed in.
            let words = text.split_whitespace().count();
            let time = time_prefix(&text.split_whitespace().collect::<Vec<_>>(), now);
            if words > time.unwrap_or(words) && !text.ends_with(char::is_whitespace) {
                self.focus = (at + 1..self.values.len())
                    .rev()
                    .find(|&i| !self.values[i].is_empty())
                    .unwrap_or(at + 1);
            }
            return true;
        }
        if let Some(value) = self.values.get_mut(self.focus) {
            text.clone_into(value);
        }
        false
    }

    /// Whether `text` in a time pill is a whole time and then a word that can't go on
    /// it ("tomorrow 9:00 wa"): that word is the next option's. The pills after must be
    /// empty, so nothing typed there is overwritten.
    fn time_ended(&self, text: &str, now: PrimitiveDateTime) -> bool {
        let words: Vec<&str> = text.split_whitespace().collect();
        let rest_empty = self.values[self.focus + 1..].iter().all(String::is_empty);
        match time_prefix(&words, now) {
            Some(n) if n < words.len() && rest_empty => !may_continue_time(words[n]),
            _ => false,
        }
    }

    /// Whether `text`, spread from the focused pill on, puts words only in pills still
    /// empty: a paste never overwrites what's there (it stays as typed instead).
    fn spreads_into_empty(&self, text: &str, now: PrimitiveDateTime) -> bool {
        let at = self.focus;
        let slots = slots(&self.options[at..]);
        let split = split_line(&slots, text, now);
        (split.iter().zip(&self.values[at..]))
            .skip(1)
            .all(|(word, there)| word.is_empty() || there.is_empty())
    }

    /// Fill the pills from `at` on with `text`, a value each; the caret goes to the
    /// first one still empty after `at` (or the last).
    fn spread(&mut self, at: usize, text: &str, now: PrimitiveDateTime) {
        let slots = slots(&self.options[at..]);
        let split = split_line(&slots, text, now);
        for (i, value) in split.into_iter().enumerate() {
            if !value.is_empty() || i == 0 {
                self.values[at + i] = value;
            }
        }
        self.focus = (at + 1..self.values.len())
            .find(|&i| self.values[i].is_empty())
            .unwrap_or(self.values.len() - 1);
    }

    /// The values as they'll be read: a time or text pill's words beyond what it takes
    /// on in the empty pills after it. Changes nothing.
    fn settled(&self, now: PrimitiveDateTime) -> Vec<String> {
        let at = self.focus;
        let mut values = self.values.clone();
        let rest_empty = values[at + 1..].iter().all(String::is_empty);
        if at + 1 < values.len() && rest_empty && values[at].contains(' ') {
            let slots = slots(&self.options[at..]);
            for (i, value) in split_line(&slots, &values[at], now).into_iter().enumerate() {
                values[at + i] = value;
            }
        }
        values
    }

    /// Tab: the next pill, round to the first.
    pub fn next(&mut self, now: PrimitiveDateTime) {
        self.values = self.settled(now);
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

    /// What to send, read as the pills will be (a time pill's extra words in the
    /// options after it): each value given, a time as `time_of` says it (an instant,
    /// when the app can read it in the person's zone). Or, `Err`, the first required
    /// option still empty, by name. Changes nothing, so a refused run leaves the pills
    /// as they're shown.
    pub fn to_send(
        &self,
        now: PrimitiveDateTime,
        time_of: impl Fn(&str) -> Option<String>,
    ) -> Result<Vec<OptionInputDto>, String> {
        let values = self.settled(now);
        if let Some((missing, _)) =
            (self.options.iter().zip(&values)).find(|(o, v)| o.required && v.trim().is_empty())
        {
            return Err(missing.name.clone());
        }
        Ok(self
            .options
            .iter()
            .zip(&values)
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(o, v)| OptionInputDto {
                name: o.name.clone(),
                value: match o.kind {
                    OptionKindDto::Time => time_of(v.trim()).unwrap_or_else(|| v.trim().to_owned()),
                    _ => v.trim().to_owned(),
                },
            })
            .collect())
    }

    /// The words the pills say, as the command's text: `@bob tomorrow 9:00 stretch`.
    pub fn line(&self) -> String {
        let given: Vec<&str> = (self.values.iter())
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .collect();
        given.join(" ")
    }

    /// The line kept as a draft: an empty pill before a filled one keeps its place as
    /// [`EMPTY_PILL`], so the draft comes back into the same pills.
    pub fn draft_line(&self) -> String {
        let filled = self.values.iter().rposition(|v| !v.trim().is_empty());
        let given: Vec<&str> = (self.values.iter())
            .take(filled.map_or(0, |last| last + 1))
            .map(|v| match v.trim() {
                "" => EMPTY_PILL,
                v => v,
            })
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
        // `@alice` and `alice` (`#dev`, `dev`) name the same.
        let bare = |v: &str| v.trim_start_matches(['@', '#']).to_lowercase();
        let is_typed = |c: &Candidate| bare(&c.value) == bare(typed);
        // Exactly what's typed already: nothing left to offer.
        if found.len() == 1 && is_typed(&found[0]) {
            return Vec::new();
        }
        // What's typed exactly comes first, so Enter never swaps @alice for @alicia.
        let mut found = found;
        if let Some(exact) = (!typed.is_empty())
            .then(|| found.iter().position(is_typed))
            .flatten()
        {
            let exact = found.remove(exact);
            found.insert(0, exact);
        }
        found.into_iter().take(MAX_CANDIDATES).collect()
    }

    /// The row lit in a list of `count` candidates: what's drawn lit and what Enter and
    /// Tab take. The best match once something is typed, the one ↑ ↓ moved to, else
    /// none (an empty pill's list only offers).
    pub fn lit(&self, count: usize) -> Option<usize> {
        let typed = !self.focused_value().trim().is_empty();
        (count > 0 && (typed || self.chose)).then(|| self.highlighted.min(count - 1))
    }

    /// What Enter or Tab takes from `candidates` (the focused pill's list).
    /// The lit row, unless it's already what the pill holds (`@bob` typed with
    /// `@bobby` offered too): then there's nothing to take, and Enter runs.
    pub fn to_take<'c>(&self, candidates: &'c [Candidate]) -> Option<&'c Candidate> {
        let there = self.focused_value().trim();
        (self.lit(candidates.len()).and_then(|at| candidates.get(at))).filter(|c| c.value != there)
    }

    /// The pointer is on row `at`: it's lit.
    pub fn point_at(&mut self, at: usize) {
        self.highlighted = at;
        self.chose = true;
    }

    /// ↑ ↓ in the list of `count` candidates. From nothing lit, ↓ lights the first and
    /// ↑ the last.
    pub fn move_highlight(&mut self, by: isize, count: usize) {
        if count == 0 {
            return;
        }
        self.highlighted = match self.lit(count) {
            Some(at) => (at as isize + by).rem_euclid(count as isize) as usize,
            None if by > 0 => 0,
            None => count - 1,
        };
        self.chose = true;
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

/// `options` as a line is split into them.
fn slots(options: &[CommandOptionDto]) -> Vec<Slot> {
    (options.iter())
        .map(|o| Slot {
            kind: kind_of(o.kind),
            required: o.required,
        })
        .collect()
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
        // A time takes spaces, and a word that can't go on a time moves on.
        assert!(form.type_text("tomorrow 9:00 water the plants", NOW));
        assert_eq!(form.values(), ["@bob", "tomorrow 9:00", "water the plants"]);
        assert_eq!(form.focus(), 2);
        assert_eq!(form.line(), "@bob tomorrow 9:00 water the plants");
    }

    /// "Valorant 5" is five people, not a game that starts at five, and the pills say so.
    #[test]
    fn a_number_after_the_name_lands_in_its_own_pill() {
        let whosin = || {
            vec![
                option("what", OptionKindDto::Text, true),
                option("when", OptionKindDto::Time, false),
                option("people", OptionKindDto::Number, false),
            ]
        };
        let form = OptionForm::new(whosin(), "Rocket League 5", NOW);
        assert_eq!(form.values(), ["Rocket League", "", "5"]);
        assert_eq!(form.focus(), 2, "where the number is being typed");
        let back = OptionForm::new(whosin(), &form.draft_line(), NOW);
        assert_eq!(back.values(), form.values());
        // Typed in the first pill, Tab sorts it out before it's sent.
        let mut form = OptionForm::new(whosin(), "", NOW);
        form.type_text("Valorant 5", NOW);
        form.next(NOW);
        assert_eq!(form.values(), ["Valorant", "", "5"]);
    }

    /// A draft keeps each pill in its place, so it comes back into the same pills.
    #[test]
    fn a_draft_line_keeps_an_empty_pills_place() {
        let mut form = OptionForm::new(remind(), "", NOW);
        form.next(NOW);
        form.type_text("tomorrow 9:00", NOW);
        form.next(NOW);
        form.type_text("stretch", NOW);
        assert_eq!(form.draft_line(), "_ tomorrow 9:00 stretch");
        assert_eq!(form.line(), "tomorrow 9:00 stretch", "what the app is sent");
        let back = OptionForm::new(remind(), &form.draft_line(), NOW);
        assert_eq!(back.values(), ["", "tomorrow 9:00", "stretch"]);
        assert_eq!(back.focus(), 0, "the empty one");
        let form = OptionForm::new(remind(), "@bob in 2 h", NOW);
        assert_eq!(
            form.draft_line(),
            "@bob in 2 h",
            "nothing after: no place to keep"
        );
    }

    /// Pasting into a one-word pill fills the pills after it only where they're empty.
    #[test]
    fn a_paste_never_overwrites_a_filled_pill() {
        let mut form = OptionForm::new(remind(), "_ tomorrow 9:00", NOW);
        assert_eq!(form.focus(), 0);
        form.type_text("@bob in 2h", NOW);
        assert_eq!(form.values()[1], "tomorrow 9:00", "kept");
        assert_eq!(
            form.focused_value(),
            "@bob in 2h",
            "what's pasted stays where it went"
        );
        // A word and a space still move on.
        form.type_text("@bob ", NOW);
        assert_eq!(form.values(), ["@bob", "tomorrow 9:00", ""]);
        assert_ne!(form.focus(), 0);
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

    fn said(inputs: &[OptionInputDto]) -> Vec<(&str, &str)> {
        inputs
            .iter()
            .map(|i| (i.name.as_str(), i.value.as_str()))
            .collect()
    }

    #[test]
    fn a_required_option_left_empty_is_named() {
        let mut form = OptionForm::new(remind(), "@bob", NOW);
        assert_eq!(form.to_send(NOW, |_| None), Err("when".to_owned()));
        form.next(NOW);
        form.type_text("in 2 h", NOW);
        assert!(form.to_send(NOW, |_| None).is_ok());
    }

    #[test]
    fn what_is_sent_is_each_value_given_a_time_as_the_app_reads_it() {
        let form = OptionForm::new(remind(), "@bob in 2 h", NOW);
        let inputs = form.to_send(NOW, |t| Some(format!("<{t}>"))).unwrap();
        assert_eq!(said(&inputs), [("who", "@bob"), ("when", "<in 2 h>")]);
    }

    /// A time pill still holding the next option's word (it might have gone on the
    /// time) sends it as that option's, so it isn't "missing", and the pills stay as
    /// they're shown: a run the server refuses leaves them as they were.
    #[test]
    fn what_is_sent_reads_words_on_without_changing_the_pills() {
        let mut form = OptionForm::new(
            vec![
                option("when", OptionKindDto::Time, true),
                option("what", OptionKindDto::Text, true),
            ],
            "",
            NOW,
        );
        assert!(!form.type_text("tomorrow 9:00 s", NOW), "s may be saturday");
        let inputs = form.to_send(NOW, |t| Some(t.to_owned())).unwrap();
        assert_eq!(said(&inputs), [("when", "tomorrow 9:00"), ("what", "s")]);
        assert_eq!(form.values(), ["tomorrow 9:00 s", ""], "unchanged");
        assert_eq!(form.focused_value(), "tomorrow 9:00 s");
    }

    #[test]
    fn typing_a_time_key_by_key_moves_on_at_a_word_it_cant_take() {
        let mut form = OptionForm::new(remind(), "@bob ", NOW);
        for typed in [
            "tomorrow",
            "tomorrow ",
            "tomorrow 9:00",
            "tomorrow 9:00 ",
            "tomorrow 9:00 w",
        ] {
            assert!(!form.type_text(typed, NOW), "{typed:?} may still be a time");
        }
        assert!(form.type_text("tomorrow 9:00 wa", NOW));
        assert_eq!(form.values(), ["@bob", "tomorrow 9:00", "wa"]);
        assert_eq!(form.focus(), 2, "the caret went with the word");
        assert_eq!(form.focused_value(), "wa");

        // Into a one-word pill: the caret stays there while it's typed.
        let mut form = OptionForm::new(
            vec![
                option("when", OptionKindDto::Time, true),
                option("who", OptionKindDto::Person, true),
                option("what", OptionKindDto::Text, false),
            ],
            "",
            NOW,
        );
        assert!(form.type_text("in 2 hours @b", NOW));
        assert_eq!(form.values(), ["in 2 hours", "@b", ""]);
        assert_eq!(form.focus(), 1);
    }

    #[test]
    fn a_space_after_a_number_moves_on() {
        let mut form = OptionForm::new(
            vec![
                option("n", OptionKindDto::Number, true),
                option("what", OptionKindDto::Text, false),
            ],
            "",
            NOW,
        );
        assert!(!form.type_text("12", NOW));
        assert!(form.type_text("12 ", NOW));
        assert_eq!(form.focus(), 1);
        assert_eq!(form.values(), ["12", ""]);
    }

    #[test]
    fn an_exact_match_is_offered_first() {
        let people = [
            ("alicebee".to_owned(), "Alice Bee".to_owned()),
            ("alice".to_owned(), "Alice".to_owned()),
        ];
        let known = Known {
            people: &people,
            channels: &[],
        };
        let mut form = OptionForm::new(remind(), "", NOW);
        form.type_text("@Alice", NOW);
        assert_eq!(form.candidates(known)[0].value, "@alice");
        form.type_text("alice", NOW);
        assert_eq!(
            form.candidates(known)[0].value,
            "@alice",
            "with or without @"
        );
        let mut form = OptionForm::new(
            vec![CommandOptionDto {
                choices: vec!["Larger".into(), "Large".into()],
                ..option("size", OptionKindDto::Choice, true)
            }],
            "",
            NOW,
        );
        form.type_text("large", NOW);
        assert_eq!(form.candidates(known)[0].value, "Large");
    }

    /// `@bob` typed with `@bobby` also offered: the lit `@bob` is already there, so
    /// there's nothing to take and Enter can run.
    #[test]
    fn a_lit_row_already_in_the_pill_is_not_taken_again() {
        let people = [
            ("bob".to_owned(), "Bob".to_owned()),
            ("bobby".to_owned(), "Bobby".to_owned()),
        ];
        let known = Known {
            people: &people,
            channels: &[],
        };
        let mut form = OptionForm::new(remind(), "", NOW);
        form.type_text("@bo", NOW);
        let offered = form.candidates(known);
        assert_eq!(
            form.to_take(&offered).map(|c| c.value.as_str()),
            Some("@bob")
        );
        form.type_text("@bob", NOW);
        let offered = form.candidates(known);
        assert_eq!(offered.len(), 2, "@bobby still offered");
        assert_eq!(form.to_take(&offered), None);
        form.move_highlight(1, offered.len());
        assert_eq!(
            form.to_take(&offered).map(|c| c.value.as_str()),
            Some("@bobby")
        );
    }

    #[test]
    fn a_list_lights_a_row_only_once_typed_in_or_arrowed_to() {
        let mut form = OptionForm::new(remind(), "", NOW);
        assert_eq!(form.lit(2), None, "people offered, nothing chosen yet");
        form.move_highlight(1, 2);
        assert_eq!(form.lit(2), Some(0), "the first Down lights the first");
        form.type_text("@a", NOW);
        assert_eq!(form.lit(1), Some(0), "typed: the best match is lit");
        assert_eq!(form.lit(0), None, "nothing to light");
        form.type_text("", NOW);
        assert_eq!(form.lit(2), None);
        form.move_highlight(-1, 2);
        assert_eq!(form.lit(2), Some(1), "Up from nothing: the last");
        form.type_text("", NOW);
        form.point_at(0);
        assert_eq!(form.lit(2), Some(0), "the pointer lights what it's on");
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
        form.move_highlight(-1, 3);
        assert_eq!(form.lit(3), Some(2));
        form.move_highlight(1, 3);
        assert_eq!(form.lit(3), Some(0));
    }
}
