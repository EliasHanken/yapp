//! Buttons, a select and a note on a bot's message (M3 slice 5, ADR-0016 section 7), checked
//! strictly before they're stored: how many, how long, and nothing hidden, so a bot
//! can't make a button pass for something it isn't or smuggle text past people.

use std::collections::HashSet;

use yapp_domain::has_hidden_characters;
use yapp_protocol::interactions::{ButtonStyle, ComponentDto, NoteDto, SelectDto};

use crate::error::AppError;

/// Buttons on one message.
pub const MAX_BUTTONS: usize = 5;
/// Selects on one message.
pub const MAX_SELECTS: usize = 1;
/// Options in a select.
pub const MAX_OPTIONS: usize = 25;
/// Notes on one message.
pub const MAX_NOTES: usize = 1;
/// A note, in characters.
pub const NOTE_CHARS: usize = 100;
/// A label, an option's label or a placeholder, in characters.
pub const LABEL_CHARS: usize = 40;
/// A `custom_id` or an option's value, in characters.
pub const CUSTOM_ID_CHARS: usize = 100;

/// A message's components, checked: what a bot may store and people see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Components(Vec<ComponentDto>);

impl Components {
    /// Check `components` as a bot sent them.
    pub fn parse(components: Vec<ComponentDto>) -> Result<Self, AppError> {
        check(&components).map_err(AppError::InvalidRequest)?;
        Ok(Components(components))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_slice(&self) -> &[ComponentDto] {
        &self.0
    }
}

fn check(components: &[ComponentDto]) -> Result<(), String> {
    let buttons = components
        .iter()
        .filter(|c| matches!(c, ComponentDto::Button(_)))
        .count();
    let selects = components
        .iter()
        .filter(|c| matches!(c, ComponentDto::Select(_)))
        .count();
    if buttons > MAX_BUTTONS {
        return Err(format!("a message has at most {MAX_BUTTONS} buttons"));
    }
    if selects > MAX_SELECTS {
        return Err(format!("a message has at most {MAX_SELECTS} select"));
    }
    let notes = components
        .iter()
        .filter(|c| matches!(c, ComponentDto::Note(_)))
        .count();
    if notes > MAX_NOTES {
        return Err(format!("a message has at most {MAX_NOTES} note"));
    }
    let mut ids = HashSet::new();
    for (i, component) in components.iter().enumerate() {
        let at = |what: &str, why: String| format!("components[{i}].{what}: {why}");
        let custom_id = match component {
            ComponentDto::Button(b) => {
                label(&b.label).map_err(|e| at("label", e))?;
                if b.style == ButtonStyle::Unknown {
                    return Err(at("style", "primary, secondary or danger".into()));
                }
                &b.custom_id
            }
            ComponentDto::Select(s) => {
                select(s).map_err(|e| format!("components[{i}].{e}"))?;
                &s.custom_id
            }
            // Nothing to click: no custom_id.
            ComponentDto::Note(NoteDto { text }) => {
                line(text, NOTE_CHARS).map_err(|e| at("text", e))?;
                continue;
            }
            ComponentDto::Unknown => {
                return Err(format!("components[{i}]: a button, a select or a note"));
            }
        };
        custom(custom_id).map_err(|e| at("custom_id", e))?;
        if !ids.insert(custom_id.as_str()) {
            return Err(at("custom_id", "used twice on this message".into()));
        }
    }
    Ok(())
}

fn select(s: &SelectDto) -> Result<(), String> {
    if let Some(p) = &s.placeholder {
        label(p).map_err(|e| format!("placeholder: {e}"))?;
    }
    if s.options.is_empty() || s.options.len() > MAX_OPTIONS {
        return Err(format!("options: 1 to {MAX_OPTIONS}"));
    }
    let mut values = HashSet::new();
    for (j, o) in s.options.iter().enumerate() {
        label(&o.label).map_err(|e| format!("options[{j}].label: {e}"))?;
        custom(&o.value).map_err(|e| format!("options[{j}].value: {e}"))?;
        if !values.insert(o.value.as_str()) {
            return Err(format!("options[{j}].value: used twice in this select"));
        }
    }
    Ok(())
}

/// Text people read on a component: 1 to [`LABEL_CHARS`] characters, not blank, one
/// line, nothing hidden.
pub fn label(text: &str) -> Result<(), String> {
    line(text, LABEL_CHARS)
}

/// 1 to `max` characters, not blank, one line, nothing hidden.
fn line(text: &str, max: usize) -> Result<(), String> {
    let chars = text.chars().count();
    if text.trim().is_empty() || chars > max {
        return Err(format!("1 to {max} characters"));
    }
    if text.trim() != text || text.chars().any(char::is_control) {
        return Err("one line, without spaces at either end".into());
    }
    if has_hidden_characters(text) {
        return Err("nothing invisible".into());
    }
    Ok(())
}

/// A name sent back to the bot: 1 to [`CUSTOM_ID_CHARS`] visible ASCII characters (no
/// spaces), so it reads the same everywhere and hides nothing.
pub fn custom(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > CUSTOM_ID_CHARS || !id.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!(
            "1 to {CUSTOM_ID_CHARS} visible ASCII characters, no spaces"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_protocol::interactions::{ButtonDto, SelectOptionDto};

    fn button(id: &str, label: &str) -> ComponentDto {
        ComponentDto::Button(ButtonDto {
            custom_id: id.into(),
            label: label.into(),
            style: ButtonStyle::Secondary,
        })
    }

    fn select(id: &str, values: &[&str]) -> ComponentDto {
        ComponentDto::Select(SelectDto {
            custom_id: id.into(),
            placeholder: None,
            options: values
                .iter()
                .map(|v| SelectOptionDto {
                    value: (*v).into(),
                    label: v.to_uppercase(),
                })
                .collect(),
        })
    }

    fn refused(components: Vec<ComponentDto>) -> String {
        match Components::parse(components) {
            Err(AppError::InvalidRequest(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn five_buttons_and_a_select_are_fine() {
        let mut ok: Vec<ComponentDto> = (0..5).map(|i| button(&format!("b{i}"), "Go")).collect();
        ok.push(select("s", &["a", "b"]));
        assert!(Components::parse(ok).is_ok());
        assert!(Components::parse(Vec::new()).unwrap().is_empty());
    }

    #[test]
    fn counts_are_bounded() {
        let six = (0..6).map(|i| button(&format!("b{i}"), "Go")).collect();
        assert!(refused(six).contains("at most 5 buttons"));
        assert!(refused(vec![select("s", &["a"]), select("t", &["a"])]).contains("select"));
        assert!(refused(vec![select("s", &[])]).contains("options"));
        let many: Vec<String> = (0..26).map(|i| format!("v{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(refused(vec![select("s", &many)]).contains("options"));
    }

    #[test]
    fn labels_are_short_visible_single_lines() {
        assert!(label("Pizza 🍕").is_ok());
        assert!(label(&"x".repeat(40)).is_ok());
        for bad in [
            "",
            "   ",
            " padded",
            "two\nlines",
            "tab\there",
            "zero\u{200b}width",
            "rtl\u{202e}flip",
        ] {
            assert!(label(bad).is_err(), "{bad:?}");
        }
        assert!(label(&"x".repeat(41)).is_err());
        let why = refused(vec![button("a", "zero\u{200b}width")]);
        assert!(why.starts_with("components[0].label"), "{why}");
    }

    #[test]
    fn custom_ids_are_visible_ascii_and_unique() {
        assert!(custom("vote:pizza/1").is_ok());
        assert!(custom(&"x".repeat(100)).is_ok());
        for bad in ["", "has space", "é", "a\u{200b}", "tab\t"] {
            assert!(custom(bad).is_err(), "{bad:?}");
        }
        assert!(custom(&"x".repeat(101)).is_err());
        let why = refused(vec![button("same", "A"), select("same", &["a"])]);
        assert!(why.contains("used twice"), "{why}");
        let why = refused(vec![select("s", &["a", "a"])]);
        assert!(why.contains("options[1].value"), "{why}");
    }

    fn note(text: &str) -> ComponentDto {
        ComponentDto::Note(NoteDto { text: text.into() })
    }

    #[test]
    fn one_short_visible_note_rides_along() {
        let ok = vec![note("Rolled 3 times · earlier 12, 2"), button("a", "Again")];
        assert!(Components::parse(ok).is_ok());
        assert!(Components::parse(vec![note(&"x".repeat(100))]).is_ok());
        assert!(refused(vec![note("a"), note("b")]).contains("at most 1 note"));
        for bad in ["", "two\nlines", "zero\u{200b}width", &"x".repeat(101)] {
            let why = refused(vec![note(bad)]);
            assert!(why.starts_with("components[0].text"), "{bad:?}: {why}");
        }
    }

    #[test]
    fn unknown_kinds_and_styles_are_refused() {
        assert!(refused(vec![ComponentDto::Unknown]).contains("a button, a select or a note"));
        let glowing = ComponentDto::Button(ButtonDto {
            custom_id: "a".into(),
            label: "A".into(),
            style: ButtonStyle::Unknown,
        });
        assert!(refused(vec![glowing]).contains("style"));
    }
}
