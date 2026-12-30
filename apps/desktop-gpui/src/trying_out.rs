//! "Try it out": the app as someone with only one role would have it, from the Roles page.
//! What's open is put aside meanwhile, unsaved changes and all, and a line under the header
//! says what's going on, with Stop. What's hidden and refused is client-core's to decide
//! ([`yapp_client_core::ClientHandle::try_out`]).

use gpui::{AnyElement, Context, StatefulInteractiveElement as _, Window};
use yapp_client_core::TRYING_OUT;
use yapp_domain::{ChannelId, RoleId, Standing, WorkspaceId};

use crate::composer::ComposeTarget;
use crate::peace::banner;
use crate::shell::{Modal, Shell};
use crate::ui::button;

/// A role to try out: where, and how someone with only that would stand there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Trial {
    pub workspace: WorkspaceId,
    pub standing: Standing,
    /// The roles they'd hold: it, and those that come with it.
    pub roles: Vec<RoleId>,
    /// "a Helper".
    pub who: String,
}

/// What's going on while a role is tried out, and what comes back after.
pub(crate) struct TryingOut {
    trial: Trial,
    aside: Option<Modal>,
    channel: Option<ChannelId>,
}

fn says(who: &str) -> String {
    format!(
        "You're seeing this as {who}. Nothing you press does anything, and private channels \
         are shown only if you're in them and the role opens them."
    )
}

impl Shell {
    /// From within another trial, what comes back is still what was there before the first.
    pub(crate) fn try_out(&mut self, trial: Trial, window: &mut Window, cx: &mut Context<Self>) {
        let (standing, roles) = (trial.standing, trial.roles.clone());
        self.client.try_out(trial.workspace, standing, roles);
        let (aside, here) = (self.put_modal_aside(cx), self.channel);
        let (aside, channel) = match self.trying_out.take() {
            Some(first) => (first.aside, first.channel),
            None => (aside, here),
        };
        self.trying_out = Some(TryingOut {
            aside,
            channel,
            trial,
        });
        self.reload_workspaces();
        self.leave_hidden_channel(cx);
        self.load_levels(cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Everything as it was, what was open too.
    pub(crate) fn stop_trying_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tried) = self.trying_out.take() else {
            return;
        };
        self.client.stop_trying_out();
        self.forget_refusals();
        self.reload_workspaces();
        if let Some(channel) = tried.channel
            && self.channel != Some(channel)
            && self.workspace_of(channel).is_some()
        {
            self.select_channel(channel, cx);
        }
        self.load_levels(cx);
        if let Some(aside) = tried.aside {
            self.bring_modal_back(aside, window, cx);
        }
        self.ask_about_added_passkey(window, cx);
        cx.notify();
    }

    /// The lists came again: without the workspace it's tried out in, that's over, and the
    /// page that was about it is gone.
    pub(crate) fn trying_out_ends_with_its_workspace(&mut self) {
        let gone = self.trying_out.as_ref().is_some_and(|tried| {
            let there = tried.trial.workspace;
            self.workspaces.iter().all(|w| w.id != there)
        });
        if gone {
            self.trying_out = None;
            self.client.stop_trying_out();
            self.forget_refusals();
            self.reload_workspaces();
        }
    }

    /// It's over: what was said of things refused meanwhile goes, under the message boxes
    /// and at the top. What else is said at the top stays.
    fn forget_refusals(&mut self) {
        self.drop_problem_in(ComposeTarget::Channel);
        self.drop_problem_in(ComposeTarget::Thread);
        for note in [
            &mut self.your_share.note,
            &mut self.your_second_share.note,
            &mut self.your_camera.note,
            &mut self.terminals.note,
        ] {
            note.take_if(|said| said.contains(TRYING_OUT));
        }
    }

    /// The open channel is one they wouldn't see: another in the same workspace instead.
    fn leave_hidden_channel(&mut self, cx: &mut Context<Self>) {
        let shown = |channel: ChannelId| {
            let known = self
                .workspaces
                .iter()
                .flat_map(|w| &w.channels)
                .map(|c| c.id);
            known
                .chain(self.directs.iter().map(|d| d.id))
                .any(|c| c == channel)
        };
        if self.channel.is_some_and(shown) {
            return;
        }
        let here = self.workspaces.get(self.ws_ix);
        let first = here.and_then(|w| w.channels.first()).map(|c| c.id);
        if let Some(channel) = first.or_else(|| self.initial_channel().map(|(_, c)| c)) {
            self.select_channel(channel, cx);
        }
    }

    pub(crate) fn render_trying_out(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tried = self.trying_out.as_ref()?;
        let stop = button::secondary_button("stop-trying-out", "Stop", &self.theme)
            .aria_label("Stop trying out the role")
            .on_click(cx.listener(|this, _, window, cx| {
                // What comes back has the place of a page that's open.
                this.once_nothing_is_lost(window, cx, Self::stop_trying_out)
            }));
        Some(banner(
            "trying-out",
            "Trying out a role",
            says(&tried.trial.who),
            vec![stop],
            &self.theme,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use yapp_client_core::call::{CameraError, ShareError};
    use yapp_domain::{ChannelKind, ChannelMedium, PasskeyId, Role, Seq};
    use yapp_protocol::http::{ChannelDto, ListWorkspacesResponse, WorkspaceDto};
    use yapp_protocol::passkeys::PasskeyDto;

    use super::*;
    use crate::a11y_tree;
    use crate::shell::ModalKind;

    fn channel(ws: WorkspaceId, name: &str, kind: ChannelKind) -> ChannelDto {
        ChannelDto {
            id: ChannelId::new(),
            workspace_id: ws,
            name: name.into(),
            kind,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: 0,
            room: None,
            access: Default::default(),
            repository: None,
        }
    }

    struct Opened<'a> {
        shell: Entity<Shell>,
        cx: &'a mut VisualTestContext,
        workspace: WorkspaceId,
        private: ChannelId,
        rt: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    /// The owner of a workspace in its private channel, with the page that runs it open.
    fn opened(cx: &mut TestAppContext) -> Opened<'_> {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = crate::form::testing::offline_client();
        let workspace = WorkspaceId::new();
        let staff = channel(workspace, "staff", ChannelKind::Private);
        let private = staff.id;
        let list = ListWorkspacesResponse {
            workspaces: vec![WorkspaceDto {
                sections: Vec::new(),
                id: workspace,
                name: "Gamers".into(),
                role: Role::Owner,
                sign_up_allowed: false,
                channels: vec![channel(workspace, "general", ChannelKind::Public), staff],
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                may_start_rooms: true,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                everyone_moves: false,
                link_cards_off: false,
                games_off: false,
                kept_out: Vec::new(),
                tone: Default::default(),
                soundboard: false,
                standing: None,
                look: Default::default(),
            }],
            direct: vec![],
        };
        rt.block_on(client.list_for_tests(list)).unwrap();
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.channels_changed(cx);
                s.select_channel(private, cx);
                s.open_run(0, crate::running::RunPage::Roles, window, cx);
            })
        });
        cx.run_until_parked();
        Opened {
            shell,
            cx,
            workspace,
            private,
            rt,
            _dir: dir,
        }
    }

    fn helper(workspace: WorkspaceId) -> Trial {
        Trial {
            workspace,
            standing: Standing::built_in(Role::Moderator),
            roles: Vec::new(),
            who: "a Helper".into(),
        }
    }

    impl Opened<'_> {
        fn try_a_helper(&mut self) {
            let trial = helper(self.workspace);
            let shell = self.shell.clone();
            self.cx.update(|window, cx| {
                shell.update(cx, |s, cx| s.try_out(trial, window, cx));
            });
            self.cx.run_until_parked();
        }

        fn escape(&mut self) {
            let shell = self.shell.clone();
            self.cx.update(|window, cx| {
                shell.update(cx, |s, cx| s.escape(window, cx));
            });
            self.cx.run_until_parked();
        }

        /// The open channel, whether that page is, and whether the line about it shows.
        fn shows(&mut self) -> (Option<ChannelId>, bool, bool) {
            let banner = a11y_tree::tree(self.cx).has("Region", "Trying out a role");
            let shell = self
                .shell
                .read_with(self.cx, |s, _| (s.channel, s.modal_is(ModalKind::Run)));
            (shell.0, shell.1, banner)
        }
    }

    #[gpui::test]
    fn the_open_page_steps_aside_and_comes_back_as_it_was(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        let private = opened.private;
        let page = opened.shell.read_with(opened.cx, |s, _| s.run_panel());
        opened.try_a_helper();
        let (channel, page_open, banner) = opened.shows();
        assert!(channel.is_some() && channel != Some(private));
        assert!(!page_open && banner);
        // Escape closes what's on top first, then stops it.
        opened.cx.update(|window, cx| {
            let shell = opened.shell.clone();
            shell.update(cx, |s, cx| {
                s.open_run(0, crate::running::RunPage::Roles, window, cx)
                    .is_some()
            });
        });
        opened.escape();
        assert!(opened.shows().2, "only the other page closed");
        opened.escape();
        assert_eq!(opened.shows(), (Some(private), true, false));
        let back = opened.shell.read_with(opened.cx, |s, _| s.run_panel());
        assert_eq!(back, page, "the same, with what wasn't saved");
    }

    /// Enter says why nothing was sent, and that goes when it's over.
    #[gpui::test]
    fn what_you_write_meanwhile_stays_unsent(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        opened.try_a_helper();
        opened.cx.simulate_input("half a thought");
        opened.cx.simulate_keystrokes("enter");
        opened.cx.run_until_parked();
        let now = |opened: &mut Opened<'_>| {
            opened.shell.read_with(opened.cx, |s, cx| {
                let notice = s.composer_notice.as_ref();
                let line = notice.and_then(|n| n.line(std::time::Instant::now()));
                (s.composer.draft_text(cx), line)
            })
        };
        let (draft, line) = now(&mut opened);
        assert_eq!(draft, "half a thought");
        assert!(line.is_some_and(|l| l.contains("trying out a role")));
        let shell = opened.shell.clone();
        opened.cx.update(|window, cx| {
            shell.update(cx, |s, cx| s.stop_trying_out(window, cx));
        });
        opened.cx.run_until_parked();
        assert_eq!(now(&mut opened).1, None);
    }

    /// The appearance changed while the page was aside.
    #[gpui::test]
    fn the_page_comes_back_in_the_theme_there_is_now(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        let shell = opened.shell.clone();
        for dark in [true, false] {
            opened.try_a_helper();
            let theme = crate::theme::Theme::load(dark);
            opened.cx.update(|window, cx| {
                shell.update(cx, |s, cx| {
                    s.theme = theme;
                    s.stop_trying_out(window, cx);
                })
            });
            let page = shell.read_with(opened.cx, |s, _| s.run_panel());
            let page = page.expect("back");
            let drawn = page.read_with(opened.cx, |p, _| crate::paged::Paged::theme(p).colors.bg);
            assert_eq!(drawn, theme.colors.bg);
        }
    }

    /// What was refused meanwhile is said at the top until it's over; what else is said
    /// there stays.
    #[gpui::test]
    fn what_was_refused_is_forgotten_when_its_over(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        let shell = opened.shell.clone();
        let mut notes = |refused: bool| {
            opened.try_a_helper();
            opened.cx.update(|window, cx| {
                shell.update(cx, |s, cx| {
                    let (share, camera) = match refused {
                        true => (ShareError::TryingOut, CameraError::TryingOut),
                        false => (ShareError::Busy, CameraError::Busy),
                    };
                    s.your_share.note = crate::share::start_error(&share);
                    s.your_camera.note = crate::camera::start_error(&camera);
                    match refused {
                        true => assert!(s.no_terminal_while_trying_out()),
                        false => s.terminals.note = Some("Couldn't open a terminal.".into()),
                    }
                    s.stop_trying_out(window, cx);
                    let (share, camera) = (&s.your_share.note, &s.your_camera.note);
                    [share, camera, &s.terminals.note].map(Option::is_some)
                })
            })
        };
        assert_eq!(notes(true), [false; 3]);
        assert_eq!(notes(false), [true; 3]);
    }

    /// From one opened during it, with its own unsaved changes.
    #[gpui::test]
    fn another_role_tried_out_from_within_brings_the_first_page_back(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        let private = opened.private;
        let page = opened.shell.read_with(opened.cx, |s, _| s.run_panel());
        opened.try_a_helper();
        opened.cx.update(|window, cx| {
            let shell = opened.shell.clone();
            shell.update(cx, |s, cx| {
                s.open_run(0, crate::running::RunPage::Roles, window, cx)
                    .is_some()
            });
        });
        opened.try_a_helper();
        assert!(!opened.shows().1, "this steps aside too");
        opened.escape();
        assert_eq!(opened.shows(), (Some(private), true, false));
        let back = opened.shell.read_with(opened.cx, |s, _| s.run_panel());
        assert_eq!(back, page, "the first, with what wasn't saved");
    }

    /// Delete on others' messages waits for how high their authors stand: what the role may
    /// is asked for when it starts, and what you may when it's over.
    #[gpui::test]
    fn levels_are_asked_for_again_at_both_ends(cx: &mut TestAppContext) {
        let opened = opened(cx);
        let workspace = opened.workspace;
        // A channel that stays open throughout.
        opened.shell.update(opened.cx, |s, cx| {
            let channels = s.workspaces[0].channels.iter();
            let public = channels.map(|c| c.id).find(|c| Some(*c) != s.channel);
            s.select_channel(public.unwrap(), cx);
        });
        let mut turn = |on: bool| {
            let shell = opened.shell.clone();
            opened.cx.update(|window, cx| {
                shell.update(cx, |s, cx| {
                    s.member_roles.forget();
                    match on {
                        true => s.try_out(helper(workspace), window, cx),
                        false => s.stop_trying_out(window, cx),
                    }
                    s.member_roles.has_all_for_tests(workspace)
                })
            })
        };
        assert!(turn(true), "a moderator deletes too");
        assert!(turn(false));
    }

    /// Their page would refuse to remove it meanwhile, and the question comes only once.
    #[gpui::test]
    fn an_added_passkey_is_asked_about_when_its_over(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        opened.try_a_helper();
        let shell = opened.shell.clone();
        let asked = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            shell.read_with(cx, |s, _| s.confirming.is_some())
        };
        opened.cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.window_active = true;
                let added = PasskeyDto {
                    id: PasskeyId::new(),
                    name: "Desk".into(),
                    created_at: time::OffsetDateTime::UNIX_EPOCH,
                    last_used_at: None,
                    works: true,
                };
                s.client.pretend_passkeys(true, Some(vec![added]));
                s.ask_about_added_passkey(window, cx);
            })
        });
        assert!(!asked(opened.cx), "it waits");
        opened.escape();
        assert!(asked(opened.cx));
    }

    #[gpui::test]
    fn it_ends_when_the_workspace_goes(cx: &mut TestAppContext) {
        let mut opened = opened(cx);
        opened.try_a_helper();
        let client = opened.shell.read_with(opened.cx, |s, _| s.client.clone());
        let none = ListWorkspacesResponse {
            workspaces: vec![],
            direct: vec![],
        };
        opened.rt.block_on(client.list_for_tests(none)).unwrap();
        opened
            .shell
            .update(opened.cx, |s, cx| s.channels_changed(cx));
        opened.cx.run_until_parked();
        assert!(!client.is_trying_out());
        assert!(
            opened
                .shell
                .read_with(opened.cx, |s, _| s.trying_out.is_none())
        );
    }

    /// An older server doesn't say whether everyone may make rooms and events: its list is
    /// read all the same, and a trial leaves the two out.
    #[test]
    fn what_an_older_server_doesnt_say_is_left_out() {
        let (rt, client, _dir) = crate::form::testing::offline_client();
        client.pretend_server_has_rooms();
        client.pretend_events(Some(Vec::new()), &[]);
        let mut home = crate::shell_fixture::workspace("Home", Role::Owner, &["general"]);
        let ws = home.id;
        (home.may_start_rooms, home.may_make_events) = (true, true);
        let offered_in_a_trial = |home: &WorkspaceDto, says: bool| {
            let list = ListWorkspacesResponse {
                workspaces: vec![home.clone()],
                direct: Vec::new(),
            };
            let sent = serde_json::to_string(&list).unwrap();
            assert_eq!(sent.contains("everyone_starts_rooms"), says);
            assert_eq!(sent.contains("everyone_makes_events"), says);
            let list = serde_json::from_str(&sent).expect("read");
            rt.block_on(client.list_for_tests(list)).unwrap();
            let may = || (client.may_start_rooms(ws), client.may_make_events(ws));
            client.stop_trying_out();
            assert_eq!(may(), (true, true), "yours");
            client.try_out(ws, Standing::built_in(Role::Member), Vec::new());
            may()
        };
        assert_eq!(offered_in_a_trial(&home, false), (false, false));
        (home.everyone_starts_rooms, home.everyone_makes_events) = (true, true);
        assert_eq!(offered_in_a_trial(&home, true), (true, true));
    }

    #[test]
    fn the_line_says_whom_you_are_seeing_it_as() {
        assert!(says("a Helper").starts_with("You're seeing this as a Helper."));
    }
}
