//! How loud you are right now, over the microphone's quick settings: as the ring around your
//! face says it, from what your call hears anyway. It opens no microphone.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};

use crate::shell::Shell;

/// How many marks there are, from quiet to loud.
const MARKS: usize = 22;

/// A view of its own: it changes many times a second, and the shell isn't drawn for that.
pub(super) struct Loudness {
    shell: WeakEntity<Shell>,
}

impl Loudness {
    pub(super) fn new(shell: WeakEntity<Shell>) -> Self {
        Loudness { shell }
    }
}

/// How many marks are lit at `level`, from 0 to 1. While you're heard at all, one is.
fn lit(level: Option<f32>) -> usize {
    let marks = |level: f32| (level.clamp(0.0, 1.0) * MARKS as f32).round() as usize;
    level.map_or(0, |level| marks(level).max(1))
}

impl Render for Loudness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = div()
            .debug_selector(|| "how-loud-you-are".into())
            .flex()
            .gap(px(3.0));
        let Some(shell) = self.shell.upgrade() else {
            return row;
        };
        let shell = shell.read(cx);
        let c = shell.theme.colors;
        let lit = lit(shell.speaking_level(shell.client.user_id(), cx));
        row.children((0..MARKS).map(|i| {
            div()
                .when(i < lit, |d| d.debug_selector(move || format!("loud-{i}")))
                .flex_1()
                .h(px(7.0))
                .rounded(px(2.0))
                .bg(if i < lit { c.success } else { c.line })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_louder_you_are_the_more_is_lit() {
        assert_eq!(lit(None), 0);
        assert_eq!(lit(Some(0.0)), 1, "you're heard");
        assert_eq!(lit(Some(0.5)), MARKS / 2);
        assert_eq!(lit(Some(7.0)), MARKS);
    }
}
