use gpui::{Modifiers, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_domain::Role as Standing;
use yapp_protocol::chart::{Chart, ChartShape, Series};
use yapp_protocol::interactions::{CardDto, ComponentDto};
use yapp_protocol::panels::{PanelRow, RowTone};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const CARD: &str = "card-1";
const MORE: &str = "card-1-more";

fn rows(count: usize) -> WidgetNode {
    let row = |n: usize| PanelRow {
        title: Some(format!("Thing {n}")),
        value: Some(format!("{n} s")),
        tone: Some(RowTone::Bad),
        ..PanelRow::new(format!("r{n}"))
    };
    WidgetNode::Rows {
        rows: (1..=count).map(row).collect(),
    }
}

fn chart() -> WidgetNode {
    WidgetNode::Chart(Chart {
        label: "The checkout opens in".into(),
        unit: Some("ms".into()),
        shape: ChartShape::Bars,
        from: OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000),
        every_seconds: 86_400,
        low: None,
        high: None,
        limit: None,
        series: vec![Series {
            name: "Checkout".into(),
            values: [910, 880, 640].map(|n| Some(n.into())).to_vec(),
        }],
    })
}

fn stand_in(text: &str) -> WidgetNode {
    WidgetNode::Text {
        text: text.into(),
        small: false,
        stands_in: true,
    }
}

/// A channel with a bot's message that has a card of this.
fn shown<'a>(cx: &'a mut TestAppContext, content: Vec<WidgetNode>) -> Opened<'a> {
    shown_under(cx, 0, content)
}

/// With so many messages above it.
fn shown_under<'a>(cx: &'a mut TestAppContext, older: i64, content: Vec<WidgetNode>) -> Opened<'a> {
    let home = workspace("Shop", Standing::Member, &["builds"]);
    let (channel, builds) = (home.channels[0].id, person("Builds"));
    let said = (1..=older).map(|n| message(channel, n, &builds, "It builds."));
    let mut said: Vec<_> = said.collect();
    let mut sent = message(channel, older + 1, &builds, "The build failed.");
    sent.author.bot = true;
    sent.components = vec![ComponentDto::Card(CardDto { content })];
    said.push(sent);
    let mut o = open(cx, vec![home], said);
    settle(&mut o);
    o
}

/// What a card is as laid out comes a frame later.
fn settle(o: &mut Opened<'_>) {
    o.shell(|_, _, cx| cx.notify());
    o.cx.run_until_parked();
}

fn listed(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("ListItem");
    let rows = rows.iter().filter_map(|row| row.label.clone());
    rows.filter(|row| row.starts_with("Thing")).collect()
}

fn button(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button");
    let mut names = buttons.iter().filter_map(|button| button.label.clone());
    names.find(|name| name.starts_with("Show "))
}

fn height(o: &mut Opened<'_>) -> f32 {
    f32::from(o.cx.debug_bounds(CARD).expect("a card").size.height)
}

#[gpui::test]
fn a_long_list_folds_and_opens_in_place(cx: &mut TestAppContext) {
    let mut o = shown(cx, vec![rows(24)]);
    assert_eq!(listed(&mut o).len(), FOLDED_ROWS);
    assert_eq!(button(&mut o).as_deref(), Some("Show all 24"));
    assert!(height(&mut o) < CARD_HEIGHT + 80.0);
    let at = o.cx.debug_bounds(MORE).unwrap().center();
    o.cx.simulate_click(at, Modifiers::none());
    settle(&mut o);
    assert_eq!(listed(&mut o).len(), 24);
    assert_eq!(button(&mut o).as_deref(), Some("Show less"));
}

/// Else the newest message would show its last rows, and the reader would look for the sixth.
#[gpui::test]
fn what_was_read_stays_where_it_is(cx: &mut TestAppContext) {
    let mut o = shown_under(cx, 30, vec![rows(24)]);
    let top = |o: &mut Opened<'_>| o.cx.debug_bounds("card-31").unwrap().top();
    let was = top(&mut o);
    let more = o.cx.debug_bounds("card-31-more").unwrap().center();
    o.cx.simulate_click(more, Modifiers::none());
    settle(&mut o);
    assert_eq!(listed(&mut o).len(), 24);
    assert_eq!(top(&mut o), was);
}

/// One more row takes no more room than the button.
#[gpui::test]
fn a_short_list_has_no_button(cx: &mut TestAppContext) {
    let mut o = shown(cx, vec![rows(FOLDED_FROM)]);
    assert_eq!(listed(&mut o).len(), FOLDED_FROM);
    assert_eq!(button(&mut o), None);
}

#[gpui::test]
fn a_row_says_its_tone_in_words(cx: &mut TestAppContext) {
    let mut o = shown(cx, vec![rows(1)]);
    assert_eq!(listed(&mut o), ["Thing 1, 1 s, bad"]);
}

#[gpui::test]
fn the_words_for_an_older_app_arent_drawn_or_said(cx: &mut TestAppContext) {
    let without = height(&mut shown(cx, vec![rows(1)]));
    let mut o = shown(cx, vec![stand_in("Thing 1 · old words"), rows(1)]);
    assert_eq!(height(&mut o), without);
    assert!(a11y_tree::tree(o.cx).times_said("old words") == 0);
}

/// It's one Tab stop, and the arrows read it, as on a panel.
#[gpui::test]
fn a_chart_is_read_by_keyboard(cx: &mut TestAppContext) {
    let mut o = shown(cx, vec![chart()]);
    let heard = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        tree.with_role("Slider")[0].value.clone().unwrap()
    };
    assert!(heard(&mut o).contains("640"));
    let read = "card-1-chart-0-reads";
    for _ in 0..60 {
        if o.cx.debug_bounds(read).is_some() {
            break;
        }
        o.cx.simulate_keystrokes("tab");
        o.cx.run_until_parked();
    }
    assert!(o.cx.debug_bounds(read).is_some(), "Tab gets there");
    o.cx.simulate_keystrokes("left");
    assert!(heard(&mut o).contains("880"));
    o.cx.simulate_keystrokes("home");
    assert!(heard(&mut o).contains("910"));
}

/// The keys don't go where nobody sees them.
#[gpui::test]
fn a_chart_that_is_cut_off_takes_no_keys(cx: &mut TestAppContext) {
    let filling = WidgetNode::text(vec!["A line"; 30].join("\n"));
    let mut o = shown(cx, vec![filling, chart()]);
    assert_eq!(button(&mut o).as_deref(), Some("Show all"));
    let at = CardAt {
        pane: ComposeTarget::Channel,
        message: 1,
    };
    let reached = |o: &mut Opened<'_>| o.shell(|s, _, _| s.nodes.cards[&at].shows_chart(0));
    assert!(!reached(&mut o));
    let more = o.cx.debug_bounds(MORE).unwrap().center();
    o.cx.simulate_click(more, Modifiers::none());
    settle(&mut o);
    assert!(reached(&mut o));
}

#[gpui::test]
fn it_all_stays_in_a_narrow_card(cx: &mut TestAppContext) {
    let mut o = shown(cx, vec![chart(), rows(24)]);
    for width in [1200.0, 640.0, 420.0] {
        o.cx.simulate_resize(size(px(width), px(700.0)));
        settle(&mut o);
        let card = o.cx.debug_bounds(CARD).expect("a card");
        assert!(card.size.width <= px(CARD_WIDTH));
        for part in [
            "card-1-chart-0",
            "card-1-chart-0-plot",
            "card-1-0-row-r1-drawn",
        ] {
            let part = o.cx.debug_bounds(part).expect(part);
            assert!(part.size.width > px(60.0), "{part:?} at {width}");
            assert!(
                part.left() >= card.left() && part.right() <= card.right(),
                "{part:?} at {width}"
            );
        }
    }
}
