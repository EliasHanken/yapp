//! A press that asks the server for something first, and joins a call with the answer: not once
//! you've gone to a call on another server meanwhile.

use gpui::TestAppContext;
use yapp_domain::{ChannelId, ChannelMedium, Role, WorkspaceId};
use yapp_protocol::http::{DirectDto, ListWorkspacesResponse, OpenDirectResponse, WorkspaceDto};
use yapp_protocol::rooms::StartRoomResponse;

use crate::form::testing::Asked;
use crate::room_row::tests::asked;
use crate::shell_fixture::{Opened, open_served, person, workspace};

/// A server with a room to give in Home, and a conversation with Mira.
fn open(cx: &mut TestAppContext) -> (Opened<'_>, WorkspaceId, ChannelId, DirectDto) {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut there: WorkspaceDto = home.clone();
    let mut room = there.channels[0].clone();
    (room.id, room.medium) = (ChannelId::new(), ChannelMedium::Voice);
    room.name = "Ida's room".parse().expect("a name");
    there.channels.push(room.clone());
    let direct: DirectDto = serde_json::from_value(serde_json::json!({
        "id": ChannelId::new(), "members": [person("Mira")], "latest_seq": 0,
    }))
    .expect("a conversation");
    let list = serde_json::to_vec(&ListWorkspacesResponse {
        workspaces: vec![there],
        direct: vec![direct.clone()],
    });
    let made = serde_json::to_vec(&StartRoomResponse {
        channel: room.clone(),
    });
    let opened = serde_json::to_vec(&OpenDirectResponse {
        direct: direct.clone(),
    });
    let [list, made, opened] = [list, made, opened].map(|json| json.expect("written"));
    let ws = home.id;
    let mut o = open_served(cx, vec![home], move |asked: Asked| {
        let answer = match &asked.path {
            path if path.ends_with("/rooms") => made.clone(),
            path if path.starts_with("/v1/dms") => opened.clone(),
            _ => list.clone(),
        };
        async move { (200, answer) }
    });
    o.shell(|s, _, _| s.client.pretend_may_start_rooms(ws));
    (o, ws, room.id, direct)
}

#[gpui::test]
fn a_room_made_once_youre_in_a_call_elsewhere_isnt_joined(cx: &mut TestAppContext) {
    let (mut o, _, room, _) = open(cx);
    o.shell(|s, window, cx| {
        s.start_room(false, window, cx);
        s.client.pretend_joining_elsewhere();
    });
    assert!(o.until(|s| s.channel == Some(room)), "it's shown");
    o.run_jobs();
    assert_eq!(asked(&mut o), []);

    o.shell(|s, window, cx| s.start_room(false, window, cx));
    o.run_jobs();
    assert_eq!(asked(&mut o), [(room, false)]);
}

#[gpui::test]
fn a_person_isnt_called_once_youre_in_a_call_elsewhere(cx: &mut TestAppContext) {
    let (mut o, _, _, direct) = open(cx);
    for (elsewhere, rings) in [(true, vec![]), (false, vec![(direct.id, false)])] {
        o.shell(|s, _, cx| {
            s.call_person(&direct.members[0], cx);
            if elsewhere {
                s.client.pretend_joining_elsewhere();
            }
        });
        o.run_jobs();
        assert_eq!(o.shell(|s, _, _| s.channel), Some(direct.id));
        assert_eq!(asked(&mut o), rings);
    }
}
