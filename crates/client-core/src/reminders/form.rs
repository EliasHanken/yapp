//! "Pick a time…" for Remind me, as the composer's form: when to be reminded, read back
//! with [`parse_when`], so a time that won't do is said before it's set.

use time::PrimitiveDateTime;

use crate::composer::{ArgForm, ArgKind, ArgSpec, Field, FormSpec};
use crate::scheduled::when::parse_when;

const WHEN: ArgSpec = ArgSpec {
    name: "When",
    placeholder: "When: tomorrow 9:00, fri 14:30, in 2 h",
    kind: ArgKind::Text,
};

/// Being reminded of a message.
pub const REMIND_ME: FormSpec = FormSpec {
    title: "Remind me",
    args: &[WHEN],
    submit: "remind me",
};

const AT: usize = 0;

/// The form, the caret in "when".
pub fn remind_form() -> ArgForm {
    let mut form = ArgForm::new(&REMIND_ME);
    form.focus_on(Field::arg(AT));
    form
}

/// The time the form says, read at `now`; or what's wrong, for people.
pub fn read_remind_form(
    form: &ArgForm,
    now: PrimitiveDateTime,
) -> Result<PrimitiveDateTime, String> {
    parse_when(form.text(AT), now).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: PrimitiveDateTime = datetime!(2026-12-18 14:10);

    #[test]
    fn the_form_reads_a_time_ahead_and_says_what_wont_do() {
        let mut form = remind_form();
        assert_eq!(form.focus(), Field::arg(AT));
        assert!(
            read_remind_form(&form, NOW)
                .unwrap_err()
                .starts_with("Say when")
        );
        form.type_text("tomorrow 10:00");
        assert_eq!(
            read_remind_form(&form, NOW),
            Ok(datetime!(2026-12-19 10:00))
        );
        let mut past = remind_form();
        past.type_text("today 9:00");
        assert_eq!(
            read_remind_form(&past, NOW),
            Err("That time has passed".into())
        );
    }
}
