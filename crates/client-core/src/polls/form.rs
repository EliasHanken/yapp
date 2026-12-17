//! `/poll`'s arguments as the composer's form (#161, #165 step c): the question, the
//! options (2 to 10, "+ option"), one or many choices, and when it ends. Read back as a
//! new poll, or as an edit of one nobody has voted in yet (question and options only).
//! Checked here with the server's own rules, so a bad poll is said before it's sent.

use yapp_domain::{MAX_POLL_OPTIONS, MIN_POLL_OPTIONS, PollChoice, PollOptions, PollQuestion};
use yapp_protocol::polls::NewPoll;

use crate::composer::{ArgForm, ArgKind, ArgSpec, Field, FormSpec};

const QUESTION: ArgSpec = ArgSpec {
    name: "Question",
    placeholder: "Ask a question",
    kind: ArgKind::Text,
};

const OPTIONS: ArgSpec = ArgSpec {
    name: "Option",
    placeholder: "Option",
    kind: ArgKind::List {
        min: MIN_POLL_OPTIONS,
        max: MAX_POLL_OPTIONS,
    },
};

/// The choices, in [`PollChoice`] order.
const CHOICES: &[&str] = &["One choice", "Many choices"];

/// When a poll ends, and how many seconds from now that is.
const ENDS: &[(&str, Option<u64>)] = &[
    ("No end", None),
    ("Ends in 1 h", Some(60 * 60)),
    ("Ends in 1 day", Some(24 * 60 * 60)),
    ("Ends in 1 week", Some(7 * 24 * 60 * 60)),
];

const END_LABELS: &[&str] = &["No end", "Ends in 1 h", "Ends in 1 day", "Ends in 1 week"];

/// A new poll's form.
pub const NEW_POLL: FormSpec = FormSpec {
    command: "poll",
    args: &[
        QUESTION,
        OPTIONS,
        ArgSpec {
            name: "Choices",
            placeholder: "",
            kind: ArgKind::Pick { values: CHOICES },
        },
        ArgSpec {
            name: "Ends",
            placeholder: "",
            kind: ArgKind::Pick { values: END_LABELS },
        },
    ],
    submit: "post poll",
};

/// The form for editing a poll nobody has voted in yet: its choices and end stay.
pub const EDIT_POLL: FormSpec = FormSpec {
    command: "poll",
    args: &[QUESTION, OPTIONS],
    submit: "save",
};

const Q: usize = 0;
const OPTS: usize = 1;
const CHOICE: usize = 2;
const END: usize = 3;

/// A new poll's form, its question `question` (what followed `/poll`, if anything): the
/// caret starts in the first empty field.
pub fn new_poll_form(question: &str) -> ArgForm {
    let mut form = ArgForm::new(&NEW_POLL);
    form.set_text_at(Field::arg(Q), question.trim());
    if !question.trim().is_empty() {
        form.focus_on(Field::arg(OPTS));
    }
    form
}

/// The form for editing a poll asking `question` with `options`.
pub fn edit_poll_form(question: &str, options: &[String]) -> ArgForm {
    let mut form = ArgForm::new(&EDIT_POLL);
    form.set_text_at(Field::arg(Q), question);
    form.set_items(OPTS, options);
    form
}

/// The poll the form describes, or what's wrong with it, said for people. Options left
/// blank are left out.
pub fn new_poll(form: &ArgForm) -> Result<NewPoll, String> {
    let (question, options) = question_and_options(form)?;
    let choice = match form.picked(CHOICE) {
        0 => PollChoice::One,
        _ => PollChoice::Many,
    };
    let ends_in_secs = ENDS.get(form.picked(END)).and_then(|(_, secs)| *secs);
    Ok(NewPoll {
        question,
        options,
        choice,
        ends_in_secs,
    })
}

/// The question and options an edit form holds, or what's wrong with them.
pub fn poll_edit(form: &ArgForm) -> Result<(String, Vec<String>), String> {
    question_and_options(form)
}

fn question_and_options(form: &ArgForm) -> Result<(String, Vec<String>), String> {
    let question = PollQuestion::parse(form.text(Q)).map_err(sentence)?;
    let filled: Vec<&str> = (form.items(OPTS).iter())
        .map(|o| o.trim())
        .filter(|o| !o.is_empty())
        .collect();
    let options = PollOptions::parse(&filled).map_err(sentence)?;
    Ok((question.into_string(), options.into_vec()))
}

/// "a poll needs a question" → "A poll needs a question."
fn sentence(e: impl std::fmt::Display) -> String {
    let text = e.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(question: &str, options: &[&str]) -> ArgForm {
        let mut form = new_poll_form(question);
        let options: Vec<String> = options.iter().map(|o| (*o).to_owned()).collect();
        form.set_items(OPTS, &options);
        form
    }

    #[test]
    fn the_question_typed_after_poll_fills_the_form_and_the_caret_moves_on() {
        let form = new_poll_form(" Lunch? ");
        assert_eq!(form.text(Q), "Lunch?");
        assert_eq!(form.focus(), Field::arg(OPTS));
        assert_eq!(form.items(OPTS), ["", ""]);
        assert_eq!(form.picked_label(CHOICE), "One choice");
        assert_eq!(form.picked_label(END), "No end");
        assert_eq!(new_poll_form("").focus(), Field::arg(Q));
    }

    #[test]
    fn a_filled_form_is_a_poll() {
        let mut form = filled("Lunch?", &["Pizza", " ", "Sushi"]);
        form.cycle(CHOICE, 1);
        form.cycle(END, 2);
        let poll = new_poll(&form).expect("a poll");
        assert_eq!(poll.question, "Lunch?");
        assert_eq!(poll.options, ["Pizza", "Sushi"], "blank ones left out");
        assert_eq!(poll.choice, PollChoice::Many);
        assert_eq!(poll.ends_in_secs, Some(86_400));
        let plain = new_poll(&filled("Lunch?", &["a", "b"])).expect("a poll");
        assert_eq!((plain.choice, plain.ends_in_secs), (PollChoice::One, None));
    }

    #[test]
    fn what_the_server_would_refuse_is_said_first() {
        assert_eq!(
            new_poll(&filled("", &["a", "b"])),
            Err("A poll needs a question.".into())
        );
        assert_eq!(
            new_poll(&filled("Lunch?", &["Pizza", ""])),
            Err("A poll needs at least 2 options.".into())
        );
        assert_eq!(
            new_poll(&filled("Lunch?", &["Pizza", "pizza"])),
            Err("Option 2 is the same as another.".into())
        );
    }

    #[test]
    fn an_edit_has_only_the_question_and_options() {
        let form = edit_poll_form("Lunch?", &["Pizza".into(), "Sushi".into()]);
        assert_eq!(form.fields().len(), 3);
        assert_eq!(
            poll_edit(&form),
            Ok(("Lunch?".into(), vec!["Pizza".into(), "Sushi".into()]))
        );
    }
}
