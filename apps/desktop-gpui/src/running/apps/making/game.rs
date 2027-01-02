//! A web game for friends (#702), as "Make your own" has it: the text for your AI, and the line
//! that tries it on this computer. The server isn't asked for anything until whoever runs it
//! takes the game in.

use gpui::{ClipboardItem, Context};

use super::line::{self, System};
use super::{Helper, Making, Step, brief};

/// What was copied so far.
pub(super) struct Game {
    /// The computer that was chosen for a panel or a bot.
    pub before: System,
    /// What your AI needs, for a game of this name.
    pub briefed: Option<String>,
    /// The line that tries it.
    pub copied: bool,
}

impl Making {
    pub(super) fn choose_game(&mut self, cx: &mut Context<Self>) {
        let Step::Say(say) = &mut self.step else {
            return;
        };
        if say.game.is_some() {
            return;
        }
        say.game = Some(Game {
            before: self.system,
            briefed: None,
            copied: false,
        });
        self.problem = None;
        // It's tried on the computer it's made on.
        self.system = System::this_one();
        let example = say.example();
        (say.name).update(cx, |name, cx| name.set_placeholder(example, cx));
        if !matches!(self.helper, Helper::There(_)) {
            self.get_helper(cx);
        }
        cx.notify();
    }

    /// The name it has in the field now.
    pub(super) fn games_name(&self, cx: &gpui::App) -> String {
        match &self.step {
            Step::Say(say) => say.name.read(cx).text().trim().to_owned(),
            Step::Start(_) => String::new(),
        }
    }

    /// Copy what your AI needs to write it.
    pub(super) fn brief_a_game(&mut self, cx: &mut Context<Self>) {
        let name = self.games_name(cx);
        let text = brief::for_a_game(&name, (self.system, self.helper_here()));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if let Some(game) = self.game() {
            game.briefed = Some(name);
        }
        cx.notify();
    }

    pub(super) fn play_line(&self) -> Option<String> {
        self.helper_here().map(line::play)
    }

    pub(super) fn copy_play_line(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.play_line() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(line));
        if let Some(game) = self.game() {
            game.copied = true;
        }
        cx.notify();
    }

    fn game(&mut self) -> Option<&mut Game> {
        match &mut self.step {
            Step::Say(say) => say.game.as_mut(),
            Step::Start(_) => None,
        }
    }
}
