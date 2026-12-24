//! A channel's access in words: on Edit channel's card, on the Roles page, and in place of
//! the composer where only others post.

use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelKind, ChannelUse};
use yapp_protocol::channel_access::{ChannelAccessDto, LimitDto, NamedRoleDto};

use crate::role_look::listed;

fn names(roles: &[NamedRoleDto]) -> String {
    let names: Vec<&str> = roles.iter().map(|r| r.name.as_str()).collect();
    listed(&names)
}

/// Who has one of `roles`, or else those no limit holds: "Announcers and Raid team",
/// "Admins".
fn who(roles: &[NamedRoleDto]) -> String {
    match roles.is_empty() {
        true => "admins and the owner".to_owned(),
        false => names(roles),
    }
}

/// Under "Who can see and use it": "Everyone in the workspace. Only some can post".
pub(crate) fn summary(kind: ChannelKind, access: &ChannelAccessDto) -> String {
    let seen = match (kind, access.opened_by.is_empty()) {
        (ChannelKind::Private, true) => "Only the people added to it".to_owned(),
        (ChannelKind::Private, false) => {
            let roles = access.opened_by.iter().map(|r| r.name.as_str());
            let who: Vec<&str> = roles.chain(["the people added to it"]).collect();
            listed(&who)
        }
        _ => "Everyone in the workspace".to_owned(),
    };
    let limited: Vec<&str> = (access.limits.iter())
        .filter(|l| l.what != ChannelUse::Unknown)
        .map(|l| l.what.words())
        .collect();
    match limited.is_empty() {
        true => seen,
        false => format!("{seen}. Only some can {}", listed(&limited)),
    }
}

/// [`summary`] of a channel in your list, as it is by now.
pub(crate) fn summary_now(client: &ClientHandle, channel: ChannelId) -> String {
    let listed = client.workspaces().unwrap_or_default();
    let mut channels = listed.iter().flat_map(|w| &w.channels);
    let kind = channels.find(|c| c.id == channel).map(|c| c.kind);
    summary(
        kind.unwrap_or(ChannelKind::Private),
        &client.access_in(channel),
    )
}

/// In place of the composer where you can't post, though others can: who does.
pub(crate) fn only_others_post(access: &ChannelAccessDto) -> Option<String> {
    let held = |l: &&LimitDto| l.what == ChannelUse::Post && !l.you_may;
    let post = access.limits.iter().find(held)?;
    Some(format!(
        "Only {} post here. You can read and react.",
        who(&post.roles)
    ))
}

/// What a role gets someone in a channel, for the Roles page: "Sees it", "Can post and
/// join", or nothing.
pub(crate) fn opens(access: &ChannelAccessDto, role: yapp_domain::RoleId) -> Option<String> {
    let lists = |roles: &[NamedRoleDto]| roles.iter().any(|r| r.id == role);
    let uses: Vec<&str> = (access.limits.iter())
        .filter(|l| l.what != ChannelUse::Unknown && lists(&l.roles))
        .map(|l| l.what.words())
        .collect();
    match (lists(&access.opened_by), uses.is_empty()) {
        (false, true) => None,
        (true, true) => Some("Sees it".to_owned()),
        (false, false) => Some(format!("Can {}", listed(&uses))),
        (true, false) => Some(format!("Sees it, and can {}", listed(&uses))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::RoleId;

    fn role(name: &str) -> NamedRoleDto {
        NamedRoleDto {
            id: RoleId::new(),
            name: name.into(),
        }
    }

    fn limit(what: ChannelUse, roles: &[NamedRoleDto], you_may: bool) -> LimitDto {
        LimitDto {
            what,
            roles: roles.to_vec(),
            you_may,
        }
    }

    #[test]
    fn a_channel_says_who_sees_it_and_whats_limited() {
        let open = ChannelAccessDto::default();
        let public = summary(ChannelKind::Public, &open);
        assert_eq!(public, "Everyone in the workspace");
        let private = summary(ChannelKind::Private, &open);
        assert_eq!(private, "Only the people added to it");
        let access = ChannelAccessDto {
            opened_by: vec![role("Raid team"), role("Moderator")],
            limits: vec![limit(ChannelUse::Post, &[], true)],
        };
        assert_eq!(
            summary(ChannelKind::Private, &access),
            "Raid team, Moderator and the people added to it. Only some can post"
        );
    }

    #[test]
    fn only_someone_who_cant_post_is_told_who_does() {
        let of = |roles: &[NamedRoleDto], you_may| ChannelAccessDto {
            opened_by: Vec::new(),
            limits: vec![limit(ChannelUse::Post, roles, you_may)],
        };
        let announcers = [role("Announcers")];
        assert_eq!(only_others_post(&of(&announcers, true)), None);
        assert_eq!(only_others_post(&ChannelAccessDto::default()), None);
        assert_eq!(
            only_others_post(&of(&announcers, false)).as_deref(),
            Some("Only Announcers post here. You can read and react.")
        );
        assert_eq!(
            only_others_post(&of(&[], false)).as_deref(),
            Some("Only admins and the owner post here. You can read and react.")
        );
    }

    #[test]
    fn a_role_says_what_it_gets_someone_there() {
        let (raid, host) = (role("Raid team"), role("Host"));
        let access = ChannelAccessDto {
            opened_by: vec![raid.clone()],
            limits: vec![
                limit(ChannelUse::Join, &[raid.clone(), host.clone()], false),
                limit(ChannelUse::Speak, std::slice::from_ref(&host), false),
            ],
        };
        let says = |r: &NamedRoleDto| opens(&access, r.id);
        assert_eq!(says(&raid).as_deref(), Some("Sees it, and can join"));
        assert_eq!(says(&host).as_deref(), Some("Can join and speak"));
        assert_eq!(says(&role("Other")), None);
    }
}
