//! Try it, on the page of a bot you made: the channel opens with its command begun, for you to go
//! on. What's in the message box already is never touched; then you're told what to write.

use gpui::{Context, Window};
use yapp_client_core::cache::Timeline;
use yapp_domain::ChannelId;

use crate::composer::ComposeTarget;
use crate::shell::Shell;

impl Shell {
    /// Go to `channel`, with `/command` begun in its empty message box.
    pub(crate) fn try_bot_in(
        &mut self,
        channel: ChannelId,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        while self.has_modal() {
            self.close_modal(window, cx);
        }
        // Also when it's open: a panel may be over its chat.
        self.select_channel(channel, cx);
        let begun = format!("/{command} ");
        let there = self.composer.draft_text(cx).trim_end() == begun.trim_end();
        let went_in = self.put_in_empty_box(Timeline::Channel(channel), &begun, cx);
        if self.may_write_here() {
            self.focus_composer_of(ComposeTarget::Channel, window, cx);
        }
        if !there && went_in.is_none() {
            let says = match self.may_write_here() {
                true => {
                    format!("What you were writing is still here. To try it, write /{command}.")
                }
                false => format!("You can't write here now. Write /{command} in another channel."),
            };
            self.show_toast(says, None, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_domain::{ChannelId, Role};

    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{Opened, message, open, person, workspace};

    fn home(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 2]) {
        let dto = workspace("Home", Role::Owner, &["general", "plants"]);
        let channels = [dto.channels[0].id, dto.channels[1].id];
        let hello = channels.map(|channel| message(channel, 1, &person("Mira"), "hello"));
        (open(cx, vec![dto], hello.to_vec()), channels)
    }

    fn draft(o: &mut Opened<'_>) -> String {
        o.shell(|s, _, cx| s.composer.draft_text(cx))
    }

    fn toast(o: &mut Opened<'_>) -> Option<String> {
        o.shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()))
    }

    #[gpui::test]
    fn the_channel_opens_with_the_command_begun_and_the_keys_after_it(cx: &mut TestAppContext) {
        let (mut o, [general, plants]) = home(cx);
        o.shell(|s, window, cx| {
            s.select_channel(general, cx);
            s.try_bot_in(plants, "plants", window, cx);
            assert_eq!(s.channel, Some(plants));
        });
        assert_eq!(draft(&mut o), "/plants ");
        assert_eq!(toast(&mut o), None);
        o.cx.simulate_input("help");
        assert_eq!(draft(&mut o), "/plants help");
        // Again, with only its command there.
        o.shell(|s, window, cx| {
            let input = s.composer.input.clone();
            input.update(cx, |input, cx| input.set_text("/plants", cx));
            s.try_bot_in(plants, "plants", window, cx);
        });
        assert_eq!(toast(&mut o), None);
    }

    #[gpui::test]
    fn what_you_were_writing_stays_and_youre_told_what_to_write(cx: &mut TestAppContext) {
        let (mut o, [_, plants]) = home(cx);
        o.shell(|s, window, cx| {
            s.select_channel(plants, cx);
            let composer = s.composer_mut(ComposeTarget::Channel).expect("the box");
            let input = composer.input.clone();
            input.update(cx, |input, cx| input.set_text("half a thought", cx));
            s.try_bot_in(plants, "plants", window, cx);
        });
        assert_eq!(draft(&mut o), "half a thought");
        let said = toast(&mut o).expect("a few words");
        assert!(
            said.contains("is still here") && said.contains("/plants"),
            "{said}"
        );
    }
}
