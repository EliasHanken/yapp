//! A command's arguments as a small form in the composer (#165 step c): a chip per
//! argument (a line of text, a list of lines, or one of a few values), Tab to the next,
//! the caret in one field at a time. General: a command describes its arguments with a
//! [`FormSpec`] and reads the values back; nothing here knows any one command (`/poll`
//! is `crate::polls::form`).

/// What one argument takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// One line of text.
    Text,
    /// Several lines, a chip each: at least `min`, at most `max`.
    List { min: usize, max: usize },
    /// One of a few values, named as the chip shows them; the first is the default.
    Pick { values: &'static [&'static str] },
}

/// One argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    /// What it is, for assistive technology ("Question").
    pub name: &'static str,
    /// What an empty field shows.
    pub placeholder: &'static str,
    pub kind: ArgKind,
}

/// A command whose arguments are a form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormSpec {
    /// What the pill in front says: the command (`/poll`), or what the form does
    /// (`Send later`).
    pub title: &'static str,
    pub args: &'static [ArgSpec],
    /// What Enter does, in a few words ("post poll").
    pub submit: &'static str,
}

/// An argument's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgValue {
    Text(String),
    List(Vec<String>),
    /// The index of the value picked.
    Pick(usize),
}

/// One field of the form: an argument, and for a list, which item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub arg: usize,
    pub item: usize,
}

impl Field {
    pub fn arg(arg: usize) -> Field {
        Field { arg, item: 0 }
    }
}

/// The form being filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgForm {
    spec: &'static FormSpec,
    values: Vec<ArgValue>,
    focus: Field,
}

impl ArgForm {
    /// An empty form: lists with their fewest items, picks on their first value, the
    /// caret in the first field.
    pub fn new(spec: &'static FormSpec) -> ArgForm {
        let values = spec
            .args
            .iter()
            .map(|a| match a.kind {
                ArgKind::Text => ArgValue::Text(String::new()),
                ArgKind::List { min, .. } => ArgValue::List(vec![String::new(); min]),
                ArgKind::Pick { .. } => ArgValue::Pick(0),
            })
            .collect();
        ArgForm {
            spec,
            values,
            focus: Field::arg(0),
        }
    }

    pub fn spec(&self) -> &'static FormSpec {
        self.spec
    }

    pub fn values(&self) -> &[ArgValue] {
        &self.values
    }

    /// The field the caret is in.
    pub fn focus(&self) -> Field {
        self.focus
    }

    /// The text in `field`, if it takes text.
    pub fn text_at(&self, field: Field) -> Option<&str> {
        match self.values.get(field.arg)? {
            ArgValue::Text(text) if field.item == 0 => Some(text),
            ArgValue::List(items) => items.get(field.item).map(String::as_str),
            _ => None,
        }
    }

    /// The text in the field the caret is in, if it takes text.
    pub fn focused_text(&self) -> Option<&str> {
        self.text_at(self.focus)
    }

    /// `field` now holds `text`. Returns whether it takes text.
    pub fn set_text_at(&mut self, field: Field, text: &str) -> bool {
        let slot = match self.values.get_mut(field.arg) {
            Some(ArgValue::Text(slot)) if field.item == 0 => slot,
            Some(ArgValue::List(items)) => match items.get_mut(field.item) {
                Some(slot) => slot,
                None => return false,
            },
            _ => return false,
        };
        text.clone_into(slot);
        true
    }

    /// What's typed in the field the caret is in.
    pub fn type_text(&mut self, text: &str) -> bool {
        self.set_text_at(self.focus, text)
    }

    /// The list `arg` now holds `items` (at least its fewest, at most its most).
    pub fn set_items(&mut self, arg: usize, items: &[String]) {
        let Some(ArgKind::List { min, max }) = self.kind(arg) else {
            return;
        };
        let mut items: Vec<String> = items.iter().take(max).cloned().collect();
        items.resize(items.len().max(min), String::new());
        self.values[arg] = ArgValue::List(items);
    }

    /// The text argument `arg`, or "" if it isn't one.
    pub fn text(&self, arg: usize) -> &str {
        match self.values.get(arg) {
            Some(ArgValue::Text(text)) => text,
            _ => "",
        }
    }

    /// The list argument `arg`'s items.
    pub fn items(&self, arg: usize) -> &[String] {
        match self.values.get(arg) {
            Some(ArgValue::List(items)) => items,
            _ => &[],
        }
    }

    /// The index of the value picked for `arg`.
    pub fn picked(&self, arg: usize) -> usize {
        match self.values.get(arg) {
            Some(ArgValue::Pick(at)) => *at,
            _ => 0,
        }
    }

    /// The name of the value picked for `arg`, as its chip shows it.
    pub fn picked_label(&self, arg: usize) -> &'static str {
        match self.kind(arg) {
            Some(ArgKind::Pick { values }) => values.get(self.picked(arg)).copied().unwrap_or(""),
            _ => "",
        }
    }

    /// Step `arg`'s value by `by` (wrapping round).
    pub fn cycle(&mut self, arg: usize, by: isize) {
        let Some(ArgKind::Pick { values }) = self.kind(arg) else {
            return;
        };
        let n = values.len() as isize;
        if n == 0 {
            return;
        }
        let next = (self.picked(arg) as isize + by).rem_euclid(n) as usize;
        self.values[arg] = ArgValue::Pick(next);
    }

    /// Whether list `arg` has room for another item.
    pub fn can_add(&self, arg: usize) -> bool {
        matches!(self.kind(arg), Some(ArgKind::List { max, .. }) if self.items(arg).len() < max)
    }

    /// "+ option": a new empty item at the end of list `arg`, with the caret in it.
    /// Returns whether there was room.
    pub fn add_item(&mut self, arg: usize) -> bool {
        if !self.can_add(arg) {
            return false;
        }
        if let Some(ArgValue::List(items)) = self.values.get_mut(arg) {
            items.push(String::new());
            let item = items.len() - 1;
            self.leave_for(Field { arg, item });
        }
        true
    }

    /// The fields in Tab order.
    pub fn fields(&self) -> Vec<Field> {
        let mut fields = Vec::new();
        for (arg, value) in self.values.iter().enumerate() {
            match value {
                ArgValue::List(items) => {
                    fields.extend((0..items.len()).map(|item| Field { arg, item }))
                }
                _ => fields.push(Field::arg(arg)),
            }
        }
        fields
    }

    /// Put the caret in `field`. Returns whether it's one of the form's.
    pub fn focus_on(&mut self, field: Field) -> bool {
        if !self.fields().contains(&field) {
            return false;
        }
        self.leave_for(field);
        true
    }

    /// Tab: the next field, round to the first after the last. From a list's last item,
    /// once it has text and the list has room, a new item instead.
    pub fn next(&mut self) {
        let at = self.focus;
        let last_item = self.items(at.arg).len().checked_sub(1) == Some(at.item);
        let filled = self.focused_text().is_some_and(|t| !t.trim().is_empty());
        if last_item && filled && self.add_item(at.arg) {
            return;
        }
        let fields = self.fields();
        let i = fields.iter().position(|f| *f == at).unwrap_or(0);
        if let Some(next) = fields.get((i + 1) % fields.len()).copied() {
            self.leave_for(next);
        }
    }

    /// Move the caret to `to`, dropping the item it leaves if that's an empty one the
    /// list can do without (an extra "+ option" left blank).
    fn leave_for(&mut self, mut to: Field) {
        let from = self.focus;
        self.focus = to;
        let Some(ArgKind::List { min, .. }) = self.kind(from.arg) else {
            return;
        };
        let Some(ArgValue::List(items)) = self.values.get_mut(from.arg) else {
            return;
        };
        let blank = items.get(from.item).is_some_and(|t| t.trim().is_empty());
        if from != to && blank && items.len() > min {
            items.remove(from.item);
            if to.arg == from.arg && to.item > from.item {
                to.item -= 1;
            }
            self.focus = to;
        }
    }

    fn kind(&self, arg: usize) -> Option<ArgKind> {
        self.spec.args.get(arg).map(|a| a.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASK: FormSpec = FormSpec {
        title: "/ask",
        args: &[
            ArgSpec {
                name: "Question",
                placeholder: "Ask",
                kind: ArgKind::Text,
            },
            ArgSpec {
                name: "Answers",
                placeholder: "Answer",
                kind: ArgKind::List { min: 2, max: 3 },
            },
            ArgSpec {
                name: "How long",
                placeholder: "",
                kind: ArgKind::Pick {
                    values: &["Forever", "An hour"],
                },
            },
        ],
        submit: "ask",
    };

    fn at(arg: usize, item: usize) -> Field {
        Field { arg, item }
    }

    #[test]
    fn a_new_form_starts_empty_in_its_first_field() {
        let form = ArgForm::new(&ASK);
        assert_eq!(form.focus(), at(0, 0));
        assert_eq!(form.focused_text(), Some(""));
        assert_eq!(form.items(1), ["", ""], "a list's fewest items");
        assert_eq!(form.picked_label(2), "Forever");
        assert_eq!(form.fields(), [at(0, 0), at(1, 0), at(1, 1), at(2, 0)]);
    }

    #[test]
    fn typing_fills_the_field_the_caret_is_in() {
        let mut form = ArgForm::new(&ASK);
        assert!(form.type_text("Lunch?"));
        form.next();
        assert!(form.type_text("Pizza"));
        assert_eq!(form.text(0), "Lunch?");
        assert_eq!(form.items(1), ["Pizza", ""]);
        assert!(form.focus_on(at(2, 0)));
        assert!(!form.type_text("x"), "a pick takes no text");
        assert!(!form.focus_on(at(1, 5)));
    }

    #[test]
    fn tab_goes_round_the_fields_and_grows_a_list_until_it_is_full() {
        let mut form = ArgForm::new(&ASK);
        form.next();
        assert_eq!(form.focus(), at(1, 0));
        form.type_text("Pizza");
        form.next();
        assert_eq!(form.focus(), at(1, 1));
        form.next();
        assert_eq!(
            form.focus(),
            at(2, 0),
            "an empty last item doesn't grow the list"
        );
        form.focus_on(at(1, 1));
        form.type_text("Sushi");
        form.next();
        assert_eq!(form.focus(), at(1, 2), "a filled last item does");
        assert_eq!(form.items(1).len(), 3);
        form.type_text("Ramen");
        form.next();
        assert_eq!(form.focus(), at(2, 0), "full: on to the next argument");
        form.next();
        assert_eq!(form.focus(), at(0, 0), "round to the first");
    }

    #[test]
    fn an_extra_item_left_blank_goes_away() {
        let mut form = ArgForm::new(&ASK);
        form.set_items(1, &["Pizza".into(), "Sushi".into()]);
        assert!(form.add_item(1));
        assert_eq!(form.focus(), at(1, 2));
        form.next();
        assert_eq!(form.items(1), ["Pizza", "Sushi"], "left blank: gone");
        assert_eq!(form.focus(), at(2, 0));
        // The fewest stay, even blank.
        let mut form = ArgForm::new(&ASK);
        form.focus_on(at(1, 0));
        form.next();
        form.next();
        assert_eq!(form.items(1), ["", ""]);
        assert!(form.add_item(1) && !form.add_item(1), "at most three");
        assert!(!form.can_add(1));
    }

    #[test]
    fn a_pick_steps_through_its_values() {
        let mut form = ArgForm::new(&ASK);
        form.cycle(2, 1);
        assert_eq!(form.picked_label(2), "An hour");
        form.cycle(2, 1);
        assert_eq!(form.picked(2), 0, "round again");
        form.cycle(2, -1);
        assert_eq!(form.picked(2), 1);
        form.cycle(0, 1);
        assert_eq!(form.text(0), "", "not a pick: nothing");
    }

    #[test]
    fn a_list_set_from_outside_keeps_its_bounds() {
        let mut form = ArgForm::new(&ASK);
        form.set_items(1, &["one".into()]);
        assert_eq!(form.items(1), ["one", ""]);
        let many: Vec<String> = (0..5).map(|i| i.to_string()).collect();
        form.set_items(1, &many);
        assert_eq!(form.items(1).len(), 3);
    }
}
