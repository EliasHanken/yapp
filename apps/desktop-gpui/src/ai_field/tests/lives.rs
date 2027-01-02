//! What the light and the line under the field say of the agent, in the whole app; and that the app
//! is drawn for it at rest only as often as it may be.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AnyView, Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use time::OffsetDateTime;
use yapp_domain::{InstallationId, MessageId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind as Kind};
use yapp_protocol::agent_tabs::PanelJobDto;
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::panels::{PanelDto, PanelRow, PanelState, RowTone};
use yapp_protocol::widgets::WidgetNode;

use super::*;

/// The tab of `agent`'s job for `order`.
pub(super) fn job_tab(agent: &UserDto, order: MessageId, over: bool) -> PanelDto {
    PanelDto {
        installation_id: InstallationId::new(),
        panel_id: "job".into(),
        title: "Start page".into(),
        bot: agent.clone(),
        state: PanelState::Shown,
        why: None,
        rev: 1,
        added_by: None,
        quiet_since: None,
        open_sheets: Vec::new(),
        job: Some(PanelJobDto {
            order,
            owner: UserId::new(),
            over,
            kept: false,
            goes_at: None,
        }),
    }
}

/// Atlas is asked in #general, and at work.
struct AtWork<'a> {
    o: Opened<'a>,
    general: ChannelId,
    atlas: UserDto,
    order: MessageId,
}

impl AtWork<'_> {
    fn new(cx: &mut TestAppContext) -> AtWork<'_> {
        let (mut o, [general, _]) = with_agents(cx, &["Atlas"]);
        o.press(AI);
        let atlas = o.shell(|s, _, _| s.asks_agent().expect("asked").clone());
        let order = MessageId::new();
        let mut at_work = AtWork {
            o,
            general,
            atlas,
            order,
        };
        at_work.does(Some(Kind::Editing));
        at_work
    }

    fn does(&mut self, kind: Option<Kind>) {
        let now = AgentDoing {
            channel_id: self.general,
            agent_id: self.atlas.id,
            order: self.order,
            doing: kind.map(|kind| AgentDoingDto {
                kind,
                helpers: None,
                since: OffsetDateTime::UNIX_EPOCH,
            }),
        };
        self.o.shell(|s, _, cx| {
            s.client.pretend_online();
            s.client.pretend_agent_doing(now);
            cx.notify();
        });
        frame(self.o.cx);
    }

    /// Atlas writes its `n`th message.
    fn answers(&mut self, n: i64) {
        let said: MessageDto = message(self.general, n, &self.atlas, "It's on the page now.");
        let kept = self.o.cache.apply_messages(vec![said]);
        self.o.rt.block_on(kept).expect("kept");
        self.o.shell(|s, _, cx| {
            s.refresh_list();
            cx.notify();
        });
        self.o.run_jobs();
        frame(self.o.cx);
    }

    fn page_says(&mut self, says: &str, tone: RowTone) {
        let top = PanelRow {
            value: Some(says.into()),
            tone: Some(tone),
            ..PanelRow::new("job")
        };
        let tab = job_tab(&self.atlas, self.order, true);
        let general = self.general;
        self.o.shell(|s, _, cx| {
            let content = vec![WidgetNode::Rows { rows: vec![top] }];
            s.pretend_tabs(general, vec![tab], Some(content), cx);
        });
        frame(self.o.cx);
    }

    fn mood(&mut self) -> Mood {
        self.o.shell(|s, _, _| s.asked_mood())
    }

    fn line(&mut self) -> Option<String> {
        self.o
            .shell(|s, _, cx| s.how_it_goes(cx).map(|(says, _)| says.to_string()))
    }
}

#[gpui::test]
fn the_light_does_what_the_agent_does(cx: &mut TestAppContext) {
    let mut at = AtWork::new(cx);
    for (kind, mood) in [
        (Kind::Editing, Mood::Builds { helpers: 0 }),
        (Kind::Running, Mood::Builds { helpers: 0 }),
        (Kind::Working, Mood::Builds { helpers: 0 }),
        (Kind::Thinking, Mood::Thinks),
        (Kind::Reading, Mood::Thinks),
        (Kind::Searching, Mood::Thinks),
        (Kind::WaitingForYes, Mood::Needs),
    ] {
        at.does(Some(kind));
        assert_eq!(at.mood(), mood, "{kind:?}");
    }
    // Never by the colour alone.
    assert!(at.o.cx.debug_bounds("needs-you").is_some());
    at.o.press(AI);
    assert_eq!(at.mood(), Mood::Rest, "in the chat there's no light");
}

/// It answered and then stopped working: that's done, until you write again.
#[gpui::test]
fn it_is_done_when_it_answered(cx: &mut TestAppContext) {
    let mut at = AtWork::new(cx);
    at.answers(2);
    at.does(None);
    assert_eq!(at.mood(), Mood::Done);
    assert_eq!(at.line().as_deref(), Some("Atlas answered in the chat"));
    assert!(at.o.cx.debug_bounds("is-done").is_some());
    at.o.cx.simulate_input("thanks");
    frame(at.o.cx);
    assert_eq!(at.mood(), Mood::Rest);
    assert_eq!(at.line(), None);
}

/// The word that it's over may come before the answer.
#[gpui::test]
fn the_answer_may_come_a_moment_later(cx: &mut TestAppContext) {
    let mut at = AtWork::new(cx);
    at.does(None);
    assert_eq!(at.mood(), Mood::Rest);
    at.answers(2);
    assert_eq!(at.mood(), Mood::Done);
}

/// Its program ended: after a while the server says that nothing goes on. That isn't done.
#[gpui::test]
fn an_agent_that_went_silent_isnt_done(cx: &mut TestAppContext) {
    let mut at = AtWork::new(cx);
    at.answers(2);
    at.o.cx.executor().advance_clock(Duration::from_secs(60));
    at.does(None);
    assert_eq!(at.mood(), Mood::Rest);
    at.o.cx.executor().advance_clock(Duration::from_secs(60));
    at.answers(3);
    assert_eq!(
        at.mood(),
        Mood::Rest,
        "what it says later is something else"
    );
}

#[gpui::test]
fn what_you_stopped_isnt_done(cx: &mut TestAppContext) {
    let mut at = AtWork::new(cx);
    settles(&mut at.o);
    click(&mut at.o, "send");
    at.answers(3);
    at.does(None);
    assert_eq!(at.mood(), Mood::Rest);
}

/// A job with a page is done if that says so, whatever the agent wrote.
#[gpui::test]
fn a_page_says_how_it_ended(cx: &mut TestAppContext) {
    for (says, tone, mood) in [
        ("Done", RowTone::Good, Mood::Done),
        ("Something went wrong", RowTone::Bad, Mood::Rest),
        ("Stopped", RowTone::Off, Mood::Rest),
    ] {
        let mut at = AtWork::new(cx);
        let tab = job_tab(&at.atlas, at.order, true);
        let general = at.general;
        at.o.shell(|s, _, cx| s.pretend_tabs(general, vec![tab], None, cx));
        at.answers(2);
        at.does(None);
        assert_eq!(at.mood(), Mood::Rest, "{says}: not known yet");
        at.page_says(says, tone);
        assert_eq!(at.mood(), mood, "{says}");
    }
}

/// How often the whole window is drawn.
struct Counts {
    shows: AnyView,
    drawn: Rc<Cell<usize>>,
}

impl Render for Counts {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        div().size_full().child(self.shows.clone())
    }
}

fn counted(o: &mut Opened<'_>) -> Rc<Cell<usize>> {
    let (shows, drawn) = (AnyView::from(o.shell.clone()), Rc::new(Cell::new(0)));
    let counts = drawn.clone();
    o.cx.update(|window, cx| {
        window.replace_root(cx, |_, _| Counts {
            shows,
            drawn: counts,
        });
        window.activate_window();
    });
    o.cx.run_until_parked();
    drawn
}

/// How often it was drawn in a second in which nobody did anything.
fn in_a_second(o: &mut Opened<'_>, drawn: &Cell<usize>) -> usize {
    let before = drawn.get();
    for _ in 0..125 {
        o.cx.executor().advance_clock(Duration::from_millis(8));
        o.cx.run_until_parked();
        o.cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    drawn.get() - before
}

/// The one thing that may move at rest, and its limit (`docs/design/motion.md`): 15 pictures a second
/// of the whole window, and none once you've done nothing for 30 seconds.
#[gpui::test]
fn at_rest_it_is_drawn_seldom_and_then_not_at_all(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let drawn = counted(&mut o);
    // It opens.
    for _ in 0..3 {
        in_a_second(&mut o, &drawn);
    }
    let breathes = in_a_second(&mut o, &drawn);
    assert!((8..=15).contains(&breathes), "{breathes}");
    for _ in 0..27 {
        let often = in_a_second(&mut o, &drawn);
        assert!(often <= 15, "{often}");
    }
    for _ in 0..30 {
        assert_eq!(in_a_second(&mut o, &drawn), 0);
    }
    // Any key wakes it, and so does the pointer wherever it is in the window.
    o.press("shift-tab");
    in_a_second(&mut o, &drawn);
    assert!(in_a_second(&mut o, &drawn) > 5, "by a key");
    for _ in 0..32 {
        in_a_second(&mut o, &drawn);
    }
    assert_eq!(in_a_second(&mut o, &drawn), 0);
    o.cx.simulate_mouse_move(gpui::point(px(700.0), px(90.0)), None, Modifiers::default());
    in_a_second(&mut o, &drawn);
    assert!(in_a_second(&mut o, &drawn) > 5, "by the pointer");
}

/// The window isn't in front, something lies over the field, or less motion is asked for.
#[gpui::test]
fn nobody_sees_it_and_nothing_is_drawn(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let drawn = counted(&mut o);
    for _ in 0..3 {
        in_a_second(&mut o, &drawn);
    }
    o.cx.deactivate_window();
    in_a_second(&mut o, &drawn);
    assert_eq!(in_a_second(&mut o, &drawn), 0, "behind another app");
    o.cx.update(|window, _| window.activate_window());
    in_a_second(&mut o, &drawn);
    assert!(in_a_second(&mut o, &drawn) > 5, "in front again");
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    for _ in 0..2 {
        in_a_second(&mut o, &drawn);
    }
    assert_eq!(in_a_second(&mut o, &drawn), 0, "under the settings");
}

#[gpui::test]
fn in_the_chat_nothing_is_drawn_at_rest(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    let drawn = counted(&mut o);
    for _ in 0..3 {
        in_a_second(&mut o, &drawn);
    }
    assert_eq!(in_a_second(&mut o, &drawn), 0);
}
