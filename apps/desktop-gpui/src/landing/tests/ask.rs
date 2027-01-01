//! What an agent is asked: whom is put before the words as they fly, and the name over them.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_domain::Role;

use super::{rests, words};
use crate::ai_field::made_up::agent;
use crate::motion::frames::frame;
use crate::shell_fixture::{Opened, message, open, person, workspace};

fn name(o: &mut Opened<'_>, row: usize) -> Option<Bounds<Pixels>> {
    let row = o.shell(|s, _, _| s.list.as_ref()?.row(row)).expect("there");
    let name: &'static str = Box::leak(format!("author-{}", row.local_id).into_boxed_str());
    o.cx.debug_bounds(name)
}

#[gpui::test]
fn the_name_keeps_clear_of_the_words(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let (channel, ann) = (home.channels[0].id, person("Ann"));
    let said = (1..=40).map(|nth| message(channel, nth, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], said.collect());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.shell(|s, window, cx| {
        s.select_channel(channel, cx);
        let me = s.client.user_id();
        s.pretend_agents(vec![agent("Atlas", me, true)], cx);
        s.focus_composer(window, cx);
    });
    o.bring_to_front();
    rests(&mut o);
    o.press("cmd-j");
    rests(&mut o);
    o.cx.simulate_input("fix the page");
    frame(o.cx);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    let mut least = px(1000.0);
    for _ in 0..80 {
        frame(o.cx);
        let (words, name) = (words(&mut o, 40), name(&mut o, 40).expect("drawn"));
        least = least.min(words.top() - name.bottom());
    }
    let (words, name) = (words(&mut o, 40), name(&mut o, 40).expect("drawn"));
    let rest = words.top() - name.bottom();
    assert!(
        least >= rest - px(5.0),
        "{least:?} between them, {rest:?} at rest"
    );
}
