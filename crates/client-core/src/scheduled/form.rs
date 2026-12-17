//! Scheduling as the composer's form (#165 step c): the message and when it goes, for
//! "Pick a time…" and for changing a scheduled message. Read back with
//! [`super::when::parse_when`], so a time that won't do is said before it's sent.

use time::PrimitiveDateTime;
use yapp_domain::MessageBody;

use super::when::{parse_when, typed};
use crate::composer::{ArgForm, ArgKind, ArgSpec, Field, FormSpec};

const MESSAGE: ArgSpec = ArgSpec {
    name: "Message",
    placeholder: "Message",
    kind: ArgKind::Text,
};

const WHEN: ArgSpec = ArgSpec {
    name: "When",
    placeholder: "When: tomorrow 9:00, fri 14:30, in 2 h",
    kind: ArgKind::Text,
};

/// Sending a message later.
pub const SEND_LATER: FormSpec = FormSpec {
    title: "Send later",
    args: &[MESSAGE, WHEN],
    submit: "schedule",
};

/// Changing a scheduled message.
pub const EDIT_SCHEDULED: FormSpec = FormSpec {
    title: "Send later",
    args: &[MESSAGE, WHEN],
    submit: "save",
};

const TEXT: usize = 0;
const AT: usize = 1;

/// The text a draft sends later: as typed, `//` sending a literal slash as Enter does;
/// or why it can't go later. A command (`/poll …`) runs now, so it can't be scheduled.
pub fn later_text(draft: &str) -> Result<&str, &'static str> {
    let start = draft.trim_start();
    if let Some(literal) = start.strip_prefix("//") {
        return Ok(&start[start.len() - literal.len() - 1..]);
    }
    match start.strip_prefix('/') {
        Some(rest) if !rest.trim().is_empty() => {
            Err("Commands run when you send them: they can't be sent later")
        }
        _ => Ok(draft),
    }
}

/// The form for sending `text` later: the caret in "when" once there's text.
pub fn send_later_form(text: &str) -> ArgForm {
    let mut form = ArgForm::new(&SEND_LATER);
    form.set_text_at(Field::arg(TEXT), text.trim());
    if !text.trim().is_empty() {
        form.focus_on(Field::arg(AT));
    }
    form
}

/// The form for changing a scheduled message: its text, and its time as typed.
pub fn edit_scheduled_form(text: &str, at: PrimitiveDateTime) -> ArgForm {
    let mut form = ArgForm::new(&EDIT_SCHEDULED);
    form.set_text_at(Field::arg(TEXT), text);
    form.set_text_at(Field::arg(AT), &typed(at));
    form.focus_on(Field::arg(AT));
    form
}

/// The text and the time the form says, read at `now`; or what's wrong, for people.
pub fn read_form(
    form: &ArgForm,
    now: PrimitiveDateTime,
) -> Result<(String, PrimitiveDateTime), String> {
    let body = MessageBody::parse(form.text(TEXT)).map_err(|e| e.to_string())?;
    let at = parse_when(form.text(AT), now).map_err(|e| e.to_string())?;
    Ok((body.into_string(), at))
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-16 14:10);

    #[test]
    fn the_draft_becomes_the_message_and_the_caret_waits_for_when() {
        let mut form = send_later_form("  see you there ");
        assert_eq!(form.text(TEXT), "see you there");
        assert_eq!(form.focus(), Field::arg(AT));
        assert!(read_form(&form, NOW).is_err(), "no time yet");
        form.type_text("tomorrow 10:00");
        assert_eq!(
            read_form(&form, NOW),
            Ok(("see you there".into(), datetime!(2026-12-17 10:00)))
        );
        assert_eq!(send_later_form("").focus(), Field::arg(TEXT));
    }

    #[test]
    fn nothing_to_send_or_a_bad_time_is_said() {
        let mut form = send_later_form("");
        form.focus_on(Field::arg(AT));
        form.type_text("in 1 h");
        assert!(read_form(&form, NOW).is_err());
        let mut form = send_later_form("hi");
        form.type_text("yesterday");
        assert!(read_form(&form, NOW).unwrap_err().starts_with("Say when"));
    }

    #[test]
    fn a_command_isnt_scheduled_but_a_literal_slash_is() {
        assert!(later_text("/poll Lunch?").is_err());
        assert!(later_text("  /giphy cats").is_err());
        assert_eq!(later_text("//shrug"), Ok("/shrug"));
        assert_eq!(later_text("/"), Ok("/"));
        assert_eq!(later_text("see you"), Ok("see you"));
    }

    #[test]
    fn a_scheduled_message_opens_as_it_is() {
        let form = edit_scheduled_form("hi", datetime!(2026-12-24 10:00));
        assert_eq!(form.spec().submit, "save");
        assert_eq!(
            read_form(&form, NOW),
            Ok(("hi".into(), datetime!(2026-12-24 10:00)))
        );
    }
}
