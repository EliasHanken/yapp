//! What you opened from For you, once it goes: what the row says then, where the keys are, and
//! what you hadn't sent.

use yapp_client_core::cache::MessageView;
use yapp_protocol::inbox::InboxItemDto;

use super::*;
use crate::composer::ComposeTarget;

const GONE: &str = "No longer needs you";

/// For you beside your conversation with Mira, who wrote "are you there?", which you've read:
/// the row is over, with its words. Ola's is under it.
fn read_beside(cx: &mut TestAppContext) -> (Opened<'_>, Vec<ChannelId>, Vec<UserDto>) {
    let (mut o, there, people) = beside_mira(cx);
    tell(&mut o, ClientEvent::InboxChanged);
    assert_eq!(rows_saying(&mut o, "are you there?"), 2);
    assert_eq!(rows_saying(&mut o, GONE), 0);
    (o, there, people)
}

/// The same, before the list has heard that you've read it.
fn beside_mira(cx: &mut TestAppContext) -> (Opened<'_>, Vec<ChannelId>, Vec<UserDto>) {
    let people = names(["Mira", "Ola"]);
    let (mut o, there) = home(cx, &people);
    o.cx.simulate_resize(size(px(1280.0), px(900.0)));
    writes(&mut o, there[0], &people[0], Duration::minutes(1));
    writes(&mut o, there[1], &people[1], Duration::minutes(2));
    listed(&mut o, 2);
    o.shell(|s, window, cx| {
        s.window_active = true;
        s.open_activity(window, cx);
    });
    click(&mut o, "activity-row-1");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(there[0]));
    let read = |s: &mut Shell| s.client.unread(there[0]).is_ok_and(|n| n == 0);
    assert!(o.until(read), "you see it");
    counted(&mut o, 1);
    (o, there, people)
}

/// The list hears that you've read it before the conversations do: what they count is from
/// before, and says nothing of why the row went.
#[gpui::test]
fn a_row_you_read_keeps_its_words_whoever_hears_of_it_first(cx: &mut TestAppContext) {
    let (mut o, there, _) = beside_mira(cx);
    let unread = |s: &mut Shell| {
        s.directs
            .iter()
            .find(|d| d.id == there[0])
            .map(|d| d.unread)
    };
    o.shell(|s, _, cx| {
        let mut old = s.directs.iter_mut().filter(|d| d.id == there[0]);
        old.next().expect("Mira's").unread = 1;
        s.on_event(Some(ClientEvent::InboxChanged), cx);
        cx.notify();
    });
    assert_eq!(rows_saying(&mut o, "are you there?"), 2);
    let channel_id = there[0];
    tell(
        &mut o,
        ClientEvent::ReadChanged {
            channel_id,
            marked_unread: false,
        },
    );
    assert_eq!(o.shell(|s, _, _| unread(s)), Some(0));
    assert_eq!(rows_saying(&mut o, "are you there?"), 2);
}

/// Wait until client-core lists `rows` new ones, and tell the shell.
pub(super) fn listed(o: &mut Opened<'_>, rows: usize) {
    counted(o, rows);
    tell(o, ClientEvent::InboxChanged);
}

fn counted(o: &mut Opened<'_>, rows: usize) {
    let new = |s: &mut Shell| {
        s.client
            .inbox_if_ready()
            .is_some_and(|i| i.new.len() == rows)
    };
    assert!(o.until(new), "{rows} listed");
}

pub(super) fn tell(o: &mut Opened<'_>, event: ClientEvent) {
    o.shell(|s, _, cx| {
        s.on_event(Some(event), cx);
        cx.notify();
    });
}

/// How many rows of the list say `words`.
fn rows_saying(o: &mut Opened<'_>, words: &str) -> usize {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("ListItem").into_iter();
    // The messages beside have their writer first, and no "messages".
    rows.filter_map(|row| row.label.clone())
        .filter(|said| said.contains(words) && (said == GONE || said.contains("new message")))
        .count()
}

/// The keys go to the list, as with a click in it.
fn keys_on_the_list(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| assert!(s.keys_to_the_list(window, cx)));
}

fn draft(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

#[gpui::test]
fn a_row_you_read_loses_its_words_once_you_block_whoever_wrote(cx: &mut TestAppContext) {
    let (mut o, _, people) = read_beside(cx);
    o.shell(|s, _, cx| {
        s.client.pretend_blocked(people[0].id);
        cx.notify();
    });
    assert_eq!(rows_saying(&mut o, GONE), 1);
    assert_eq!(rows_saying(&mut o, "are you there?"), 1, "Ola's");
}

#[gpui::test]
fn a_row_you_read_loses_its_words_once_theyre_deleted(cx: &mut TestAppContext) {
    let (mut o, there, people) = read_beside(cx);
    let last = o.shell(|s, _, _| {
        let list = s.list.as_mut().expect("open");
        list.row(list.len() - 1).expect("the last")
    });
    let MessageView { id, .. } = &last;
    let gone = MessageDto {
        id: id.expect("sent"),
        rev: 9,
        deleted: true,
        ..message(there[0], 2, &people[0], "")
    };
    o.rt.block_on(o.cache.apply_messages(vec![gone]))
        .expect("kept");
    let channel_id = there[0];
    tell(&mut o, ClientEvent::MessagesChanged { channel_id });
    assert_eq!(rows_saying(&mut o, GONE), 1);
}

/// It says that it went where it was, the list stays with the keys, and its row opens nothing.
#[gpui::test]
fn a_conversation_that_goes_says_so_beside_the_list(cx: &mut TestAppContext) {
    let (mut o, there, _) = read_beside(cx);
    let known = o.shell(|s, _, _| s.workspaces.len());
    assert_eq!(known, 2);
    o.cx.simulate_input("not sent");
    loses(&mut o, there[0]);
    assert!(drawn(&mut o, "activity-list"), "the list stays");
    assert!(drawn(&mut o, "beside-gone"));
    assert!(in_your_place(&mut o));
    let tree = a11y_tree::tree(o.cx);
    let says = tree.with_role("Status").into_iter();
    let mut says = says.filter_map(|n| n.label.clone());
    assert!(says.any(|said| said.contains("isn't there any more")));
    assert!(tree.has("Group", "You hadn't sent this: not sent"));
    assert_eq!(rows_saying(&mut o, GONE), 1);
    // The keys are on the list: Enter on that row opens nothing.
    o.cx.simulate_keystrokes("home enter");
    o.cx.run_until_parked();
    assert_eq!(o.shell(|s, _, _| s.channel), None);
    click(&mut o, "beside-close");
    assert!(drawn(&mut o, "activity-list") && !drawn(&mut o, "beside-gone"));
}

/// You're no longer in `channel`: the server lists the others only.
fn loses(o: &mut Opened<'_>, channel: ChannelId) {
    let (me, others, both) = o.shell(|s, _, _| {
        let others = s.directs.iter().filter(|d| d.id != channel);
        let others: Vec<_> = others.map(|d| (d.id, d.others.clone())).collect();
        (s.client.user(), others, s.workspaces.clone())
    });
    let directs: Vec<DirectDto> = (others.into_iter())
        .map(|(id, mut members)| {
            members.push(me.clone());
            serde_json::from_value(serde_json::json!({
                "id": id, "members": members, "latest_seq": 2, "last_read_seq": 1,
            }))
            .expect("a conversation")
        })
        .collect();
    let kept: Vec<_> = both
        .iter()
        .map(|w| {
            let names: Vec<_> = w.channels.iter().map(|c| c.name.as_str()).collect();
            workspace(&w.name, Role::Member, &names)
        })
        .collect();
    let kept = kept.into_iter().zip(&both).map(|(mut made, was)| {
        made.id = was.id;
        for (made, was) in made.channels.iter_mut().zip(&was.channels) {
            made.id = was.id;
        }
        made
    });
    let kept = kept.collect();
    o.rt.block_on(o.cache.upsert_directory(kept, directs))
        .expect("kept");
    tell(o, ClientEvent::ChannelsChanged);
}

/// A row whose channel you're not in any more, from before the list knew.
#[gpui::test]
fn what_you_may_not_open_isnt_opened(cx: &mut TestAppContext) {
    let people = names(["Mira", "Ola"]);
    let (mut o, there) = home(cx, &people);
    o.cx.simulate_resize(size(px(1280.0), px(900.0)));
    writes(&mut o, there[0], &people[0], Duration::minutes(1));
    listed(&mut o, 1);
    o.shell(|s, window, cx| s.open_activity(window, cx));
    let was = o.shell(|s, _, _| s.channel);
    o.shell(|s, _, _| s.directs = Vec::new());
    click(&mut o, "activity-row-1");
    assert_eq!(o.shell(|s, _, _| s.channel), was);
    assert!(o.shell(|s, _, _| s.activity_open()), "the list alone");
}

#[gpui::test]
fn a_group_you_leave_beside_the_list_is_gone_there(cx: &mut TestAppContext) {
    let people = names(["Mira", "Ola"]);
    let (mut o, there) = home(cx, &people[..1]);
    o.cx.simulate_resize(size(px(1280.0), px(900.0)));
    let (me, group) = (o.shell(|s, _, _| s.client.user()), ChannelId::new());
    let direct = |id, members: Vec<&UserDto>| -> DirectDto {
        serde_json::from_value(serde_json::json!({
            "id": id, "members": members, "latest_seq": 1, "last_read_seq": 0,
        }))
        .expect("a conversation")
    };
    let groups = vec![
        direct(there[0], vec![&me, &people[0]]),
        direct(group, vec![&me, &people[0], &people[1]]),
    ];
    let named = message(group, 1, &people[1], "@offline lunch?");
    let both = vec![
        workspace("Home", Role::Owner, &["general"]),
        workspace("Work", Role::Member, &["desk"]),
    ];
    let cache = o.cache.clone();
    o.rt.block_on(async {
        cache.upsert_directory(both, groups).await?;
        cache.apply_messages(vec![named.clone()]).await
    })
    .expect("kept");
    let news: Vec<InboxItemDto> = vec![item(named, InboxKind::Mention)];
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(news)))
        .expect("kept");
    tell(&mut o, ClientEvent::ChannelsChanged);
    listed(&mut o, 1);
    o.shell(|s, window, cx| s.open_activity(window, cx));
    click(&mut o, "activity-row-1");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(group));
    loses(&mut o, group);
    assert!(drawn(&mut o, "activity-list") && drawn(&mut o, "beside-gone"));
}

/// The list had the keys, so it has them again after ⌘K: "e" is Done and not a letter in what
/// you write. What you were writing in has them if it had.
#[gpui::test]
fn after_a_dialog_the_keys_are_where_they_were(cx: &mut TestAppContext) {
    let (mut o, ..) = read_beside(cx);
    let search = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| s.toggle_search(window, cx));
        assert!(o.shell(|s, _, _| s.has_dialog()));
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| !s.has_dialog()));
    };
    keys_on_the_list(&mut o);
    o.cx.run_until_parked();
    let before = rows_saying(&mut o, "are you there?");
    search(&mut o);
    o.cx.simulate_keystrokes("e");
    o.cx.run_until_parked();
    assert_eq!(draft(&mut o), "");
    assert_eq!(rows_saying(&mut o, "are you there?"), before - 1, "done");

    o.shell(|s, window, cx| s.focus_composer(window, cx));
    search(&mut o);
    o.cx.simulate_input("e");
    assert_eq!(draft(&mut o), "e");
}

/// Files wait with what you wrote, in the conversation they're for.
#[gpui::test]
fn a_file_beside_the_list_stays_with_its_conversation(cx: &mut TestAppContext) {
    let (mut o, there, _) = read_beside(cx);
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("list.txt");
    std::fs::write(&path, "tea").expect("written");
    o.cx.simulate_input("this one");
    o.shell(|s, _, cx| s.add_files(ComposeTarget::Channel, [path], cx));
    let files = |o: &mut Opened<'_>| o.shell(|s, _, _| s.composer.model().attachments().len());
    assert!(o.until(|s| s.composer.model().attachments().len() == 1));
    click(&mut o, "activity-row-2");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(there[1]));
    assert_eq!((files(&mut o), draft(&mut o)), (0, String::new()));
    let first = there[0];
    o.shell(|s, window, cx| s.go_and_write(window, cx, move |s, cx| s.go_and_read(first, cx)));
    assert_eq!((files(&mut o), draft(&mut o)), (1, "this one".to_owned()));
}

#[gpui::test]
fn signing_out_with_something_beside_the_list(cx: &mut TestAppContext) {
    let (mut o, ..) = read_beside(cx);
    o.cx.simulate_input("not sent");
    o.shell(|s, _, cx| s.sign_out(cx));
    o.run_jobs();
    assert!(o.shell(|s, _, _| s.signing_out));
}
