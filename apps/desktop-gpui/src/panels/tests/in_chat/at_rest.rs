//! An agent's work in its message moves while it works, and only then: one that waits for a yes, and
//! one that's done, are at rest.

use super::*;
use crate::at_rest::{May, is_still, watch};
use crate::panels::ASK_EVERY;

const LOOKS: May = May {
    who: "src/panels/in_chat.rs",
    a_second: 1.0 / 60.0,
    why: "once a minute it's asked how the job stands, as nobody tells that an agent is gone",
};

/// A message that `agent` has taken up, and its first answer to that.
fn taken_up(o: &mut Opened<'_>, channel: ChannelId, agent: &UserDto) -> MessageDto {
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    arrives(o, order.clone());
    arrives(o, answer(&order, 2, agent, PROMISE));
    order
}

#[gpui::test]
fn one_at_work_moves_and_one_that_waits_for_a_yes_rests(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    o.shell(|s, _, _| {
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_online();
    });
    watch(&o.shell, o.cx);
    let agent = forge();
    let order = taken_up(&mut o, channel, &agent);
    does(&mut o, &order, &agent, Some(AgentDoingKind::Running));
    let tab = tab_of(&agent, order.id, false);
    has_page(&mut o, &tab, held(WORKING, plan()));
    assert!(says(&mut o, "Write it, going on"), "{:?}", said(&mut o));
    let moves = |who, why| May {
        who,
        a_second: 30.0,
        why,
    };
    let at_work = [
        moves("src/ball.rs", "the ball of an agent at work turns"),
        moves(
            "src/at_work.rs",
            "the ring of the step under way goes round",
        ),
        LOOKS,
    ];
    is_still(o.cx, "an agent at work in a message", &at_work);

    does(&mut o, &order, &agent, Some(AgentDoingKind::WaitingForYes));
    assert!(says(&mut o, "Waits for its owner"), "{:?}", said(&mut o));
    is_still(o.cx, "an agent in a message that waits for a yes", &[LOOKS]);
}

#[gpui::test]
fn one_that_is_done_rests(cx: &mut TestAppContext) {
    let done = held(
        ("Done", RowTone::Good),
        vec![one("Read it", StepStands::Past)],
    );
    let (mut o, channel, _serves) = served(cx, done);
    watch(&o.shell, o.cx);
    let agent = forge();
    let order = taken_up(&mut o, channel, &agent);
    lists(&mut o, channel, &tab_of(&agent, order.id, true));
    assert!(
        says(&mut o, "Done in 12 minutes, 1 step"),
        "{:?}",
        said(&mut o)
    );
    // The clock that asked how the job stands rings once more before it stops.
    for _ in 0..2 {
        o.cx.executor().advance_clock(ASK_EVERY);
        o.run_jobs();
    }
    is_still(o.cx, "an agent in a message that's done", &[]);
}
