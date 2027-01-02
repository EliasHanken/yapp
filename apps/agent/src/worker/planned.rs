//! A plan, and the Build that answers it ([`crate::plans`]): it's begun only with the very plan that
//! its person saw, looked at once more right before.

use yapp_bot::types::BotMessageDto;

use super::{LAST_WORDS, Worker, tell};
use crate::job::Theirs;
use crate::job::shown;
use crate::orders::Order;
use crate::plans::{Answers, Plan};
use crate::yapp::Wish;

/// A message takes 4000, and ours stands under it.
const PLAN_SHOWN: usize = 3700;

/// What's said of the AI's `last_words`, where they're to be a plan, and whether one can build from it.
pub(super) fn said(last_words: &str, secrets: &[String]) -> (String, bool) {
    let cut_at = |most| Theirs::text(last_words, most, secrets);
    // With that many, more could have been said that wasn't kept. Blank lines and hidden letters count
    // there and aren't shown, so what's shown can be short all the same, or nothing.
    let is_kept = last_words.len() < LAST_WORDS;
    let Some(shown) = cut_at(PLAN_SHOWN) else {
        let word = match is_kept {
            true => shown::no_result(None),
            false => shown::CUT.to_owned(),
        };
        return (word, false);
    };
    let is_whole = is_kept && cut_at(usize::MAX).as_ref() == Some(&shown);
    shown::plan(&shown, is_whole)
}

impl Worker {
    pub(super) fn sees_a_plan(&mut self, message: &BotMessageDto) {
        let Some(me) = &self.me else { return };
        if let Err(why) = self.plans.sees(message, me) {
            tell(&format!("{why:#}"));
        }
    }

    /// The next post is `text`, the plan for `order`.
    pub(super) fn sends_a_plan(&mut self, order: &Order, text: &str) {
        if let Some(me) = &self.me {
            let next = self.number + 1;
            self.plans.is_sent(next, order, me.channel, text);
        }
    }

    /// `order` stands there still. If it builds a plan, that one is read once more too.
    pub(super) fn begins_or_looks(&mut self, order: Order) {
        let plan = match self.plans.answered_by(&order) {
            Answers::Nothing => return self.begins(order, None),
            Answers::Plan(plan) => plan,
            Answers::Another => return self.says(order.id(), shown::ASK_ANEW.to_owned()),
        };
        let look = plan.seq().map(|seq| Wish::Look(plan.message, seq));
        if look.is_some_and(|look| self.wishes.try_send(look).is_ok()) {
            (self.looks, self.looks_at) = (Some(order), Some(plan));
        } else {
            self.says(order.id(), shown::ASK_ANEW.to_owned());
        }
    }

    pub(super) fn has_looked_at(
        &mut self,
        plan: &Plan,
        looked: &Result<Option<BotMessageDto>, String>,
    ) {
        let (Some(order), Some(me)) = (self.looks.take(), &self.me) else {
            return;
        };
        if let Err(why) = looked {
            tell(&format!("A plan couldn't be read once more: {why}"));
        }
        let now = looked.as_ref().ok().and_then(Option::as_ref);
        match plan.is_still(now, me, order.by()) {
            true => self.begins(order, Some(plan)),
            false => self.says(order.id(), shown::ASK_ANEW.to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::shown::{CUT, SHALL_I};

    #[test]
    fn a_plan_is_whole_and_ends_with_its_steps() {
        let (text, is_one) = said("I'd paint it.\n\n1. Look\n2. Paint", &[]);
        assert!(
            is_one && text.ends_with(&format!("2. Paint\n\n{SHALL_I}")),
            "{text}"
        );
        let long = format!("{}\n1. Look", "So much to say. ".repeat(300));
        // Cut in the middle of its steps it ends with one too.
        let steps = "- Paint it blue\n".repeat(300);
        for none in [
            "Which colour?",
            "1. Look\n\nThat's all of it.",
            "",
            &long,
            &steps,
        ] {
            let (text, is_one) = said(none, &[]);
            assert!(!is_one && !text.contains(SHALL_I), "{text}");
            let is_cut = [&long, &steps].iter().any(|cut| cut.as_str() == none);
            assert_eq!(text.ends_with(CUT), is_cut, "{text}");
            assert!(text.chars().count() <= 4000);
        }
        // What came after this wasn't kept, and little of it is seen.
        for unseen in ["\n", "\u{200b}"] {
            let most = unseen.repeat(LAST_WORDS / unseen.len() + 1);
            let (text, is_one) = said(&format!("I'd paint it.{most}\n1. Look"), &[]);
            assert!(!is_one && text.ends_with(CUT), "{text}");
            assert!(text.chars().count() < 200, "{text}");
            assert_eq!(said(&most, &[]), (CUT.to_owned(), false));
        }
    }
}
