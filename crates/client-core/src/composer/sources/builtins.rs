//! The app's own commands, for the palette (#165): send later and send silently, from
//! the Send ▾ menu. Listed here as data with their previews; running them is step (c),
//! so no list offers them until then.

use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Effect, Hint, Preview, Query, Section, Trigger,
    Visual,
};

/// One of the app's own commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Builtin {
    /// Its stable name, in its [`ActionKey`] (`builtin:<id>`).
    pub id: &'static str,
    pub name: &'static str,
    /// What it does, for the preview pane.
    pub description: &'static str,
    /// Whether the preview may carry a hint from how the person it goes to is shown
    /// (their presence), as for sending later.
    pub hints_presence: bool,
}

pub const SEND_LATER: Builtin = Builtin {
    id: "send-later",
    name: "Send later",
    description: "Send this message at a time you pick.",
    hints_presence: true,
};

pub const SEND_SILENTLY: Builtin = Builtin {
    id: "send-silently",
    name: "Send silently",
    description: "Send this message without notifying anyone.",
    hints_presence: false,
};

const SOURCE: &str = "builtin";

/// The built-ins a list offers.
pub struct Builtins<'a> {
    pub offered: &'a [Builtin],
}

impl ActionSource for Builtins<'_> {
    fn actions(&self, query: Query<'_>, _: &ActionContext) -> Vec<Action> {
        if query.trigger != Trigger::Palette {
            return Vec::new();
        }
        self.offered.iter().map(action).collect()
    }

    fn preview(&self, action: &Action, cx: &ActionContext) -> Option<Preview> {
        let builtin = self
            .offered
            .iter()
            .find(|b| action.key == ActionKey::new(SOURCE, b.id))?;
        let hint = match (&cx.audience, builtin.hints_presence) {
            (Some(person), true) => Hint::from_presence(person),
            _ => None,
        };
        Some(Preview {
            title: builtin.name.to_owned(),
            body: builtin.description.to_owned(),
            hint,
        })
    }
}

fn action(builtin: &Builtin) -> Action {
    Action {
        key: ActionKey::new(SOURCE, builtin.id),
        section: Section::Commands,
        label: builtin.name.to_owned(),
        detail: Some(builtin.description.to_owned()),
        trailing: None,
        visual: Visual::None,
        spoken: format!("{}, {}", builtin.name, builtin.description),
        terms: vec![builtin.name.to_owned()],
        effect: Effect::Run,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::testing::{ask, in_channel, labels};
    use crate::composer::{Registry, SeenPresence};
    use yapp_domain::Status;

    const BOTH: [Builtin; 2] = [SEND_LATER, SEND_SILENTLY];

    #[test]
    fn built_ins_are_offered_in_the_palette() {
        let registry = Registry::new().with(Builtins { offered: &BOTH });
        assert_eq!(
            labels(&ask(&registry, Trigger::Palette, "send")),
            ["Send later", "Send silently"]
        );
        assert_eq!(
            labels(&ask(&registry, Trigger::Palette, "sil")),
            ["Send silently"]
        );
        assert!(ask(&registry, Trigger::Command, "send").is_empty());
    }

    #[test]
    fn send_later_hints_from_presence_you_can_already_see() {
        let registry = Registry::new().with(Builtins { offered: &BOTH });
        let later = ask(&registry, Trigger::Palette, "later")
            .get(0)
            .cloned()
            .expect("offered");
        let mut cx = in_channel();
        cx.audience = Some(SeenPresence {
            name: "Ann".into(),
            status: Status::Idle,
            back_at: Some(time::Time::from_hms(8, 30, 0).unwrap()),
        });
        let preview = registry.preview(&later, &cx).expect("a preview");
        assert_eq!(preview.title, "Send later");
        assert_eq!(preview.body, "Send this message at a time you pick.");
        assert_eq!(
            preview.hint.as_ref().map(Hint::line),
            Some("Ann is away until 08:30")
        );

        // No one in particular, or someone online: no hint, the same action.
        let plain = registry.preview(&later, &in_channel()).expect("a preview");
        assert_eq!(plain.hint, None);
        assert_eq!(
            plain.body, preview.body,
            "a hint never changes what it does"
        );
    }

    #[test]
    fn send_silently_has_no_hint() {
        let registry = Registry::new().with(Builtins { offered: &BOTH });
        let silently = ask(&registry, Trigger::Palette, "silently")
            .get(0)
            .cloned()
            .expect("offered");
        let mut cx = in_channel();
        cx.audience = Some(SeenPresence {
            name: "Ann".into(),
            status: Status::DoNotDisturb,
            back_at: None,
        });
        let preview = registry.preview(&silently, &cx).expect("a preview");
        assert_eq!(preview.hint, None);
    }
}
