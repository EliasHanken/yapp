//! What the "Invite people" page makes: a link for someone new, which also makes accounts, or
//! one for people with an account on the server. Who may make the first kind is the server's to
//! say (`NewPeople`), and what a link may do doesn't change here. Kept apart from drawing
//! (`invite_who.rs`) so it can be tested.

use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::{ClientHandle, WorkspaceInvite};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Level, WorkspaceId};

/// How many people a workspace's link admits, and for how long.
pub(super) const LINK_USES: u32 = 25;
pub(super) const LINK_HOURS: u32 = 7 * 24;
/// And one from whoever runs the server, as in Settings, Invites.
pub(super) const SERVER_INVITE_USES: u32 = 1;

/// Who a link is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Who {
    /// Someone without an account on this server: the link makes them one.
    New,
    /// People who have one.
    HasAccount,
}

/// Whether you may make links for someone new here, and whom to ask if not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NewPeople {
    /// As the workspace's owner, where the server allows it.
    AsOwner,
    /// As someone who administers the server.
    AsServer,
    /// Not you, but the workspace's owner may.
    AskOwner,
    /// Nobody here may: only whoever runs the server.
    AskServer,
    /// The server couldn't be asked.
    NotSaid,
}

impl NewPeople {
    /// From what the server said, each `None` if it couldn't be asked: whether you may as the
    /// owner, whether you administer the server, and whether the owner may.
    fn of(as_owner: Option<bool>, administers: Option<bool>, owner_may: Option<bool>) -> Self {
        match (as_owner, administers, owner_may) {
            (Some(true), ..) => NewPeople::AsOwner,
            (_, Some(true), _) => NewPeople::AsServer,
            (Some(false), Some(false), Some(true)) => NewPeople::AskOwner,
            // Also an older server, which doesn't say what the owner may: this is true there.
            (Some(false), Some(false), Some(false)) => NewPeople::AskServer,
            _ => NewPeople::NotSaid,
        }
    }

    /// Ask the server. `owner`: you're the workspace's; `owner_may`: what the list of its
    /// links said.
    pub(super) async fn ask(
        client: &ClientHandle,
        workspace: WorkspaceId,
        owner: bool,
        owner_may: Option<bool>,
    ) -> NewPeople {
        if owner && owner_may == Some(true) {
            return NewPeople::AsOwner;
        }
        let as_owner = match owner {
            true => (client.may_make_sign_up_links(workspace).await)
                .inspect_err(|e| log::warn!("asking about sign-up links: {e}"))
                .ok(),
            false => Some(false),
        };
        // A role that's tried out has nothing to do with running the server.
        let administers = match client.is_trying_out() {
            true => Some(false),
            false => (client.account().await)
                .inspect_err(|e| log::warn!("asking who you are on the server: {e}"))
                .ok()
                .map(|account| account.instance_admin),
        };
        NewPeople::of(as_owner, administers, owner_may)
    }

    fn may(self) -> bool {
        matches!(self, NewPeople::AsOwner | NewPeople::AsServer)
    }
}

/// The link to ask the server for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Link {
    Workspace(WorkspaceInvite),
    /// An invite of whoever runs the server, into the workspace. It names no channel.
    Server,
}

impl Link {
    fn who(&self) -> Who {
        match self {
            Link::Workspace(link) if !link.creates_accounts => Who::HasAccount,
            Link::Workspace(_) | Link::Server => Who::New,
        }
    }

    fn uses(&self) -> u32 {
        match self {
            Link::Workspace(link) => link.max_uses,
            Link::Server => SERVER_INVITE_USES,
        }
    }

    /// For how many people and how long, said before you copy it. The people are the middle
    /// part, which stands out.
    pub(super) fn limits(&self) -> [String; 3] {
        let days = LINK_HOURS / 24;
        match self.uses() {
            1 => [
                "For ".to_owned(),
                "1 person".to_owned(),
                format!(", for {days} days. Make another for the next friend."),
            ],
            n => [
                "For up to ".to_owned(),
                format!("{n} people"),
                format!(", for {days} days."),
            ],
        }
    }

    /// What was copied, for the note under the button.
    pub(super) fn copied_note(&self) -> String {
        let days = LINK_HOURS / 24;
        let whose = match (self.who(), self.uses()) {
            (Who::New, 1) => "1 person can make an account with it and join".to_owned(),
            (Who::New, n) => format!("Up to {n} people can make an account with it and join"),
            (Who::HasAccount, n) => {
                format!("Up to {n} people with an account on this server can join with it")
            }
        };
        format!("Link copied. {whose}, for {days} days.")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InviteForm {
    level: Level,
    /// Whether the workspace's owner may make links for someone new, as the list of its links
    /// said; `Some(None)` if that couldn't be asked, and `None` before.
    owner_may: Option<Option<bool>>,
    /// `None` until the server is asked, which it is once the page is open.
    new_people: Option<NewPeople>,
    /// What you chose, if you did.
    picked: Option<Who>,
    landing: Option<ChannelId>,
}

impl InviteForm {
    pub(super) fn new(level: Level) -> InviteForm {
        InviteForm {
            level,
            owner_may: None,
            new_people: None,
            picked: None,
            landing: None,
        }
    }

    /// Where you stand now. What you may as someone else is asked again.
    pub(super) fn set_level(&mut self, level: Level) {
        if std::mem::replace(&mut self.level, level) != level {
            self.new_people = None;
        }
    }

    /// The list of links came, or couldn't.
    pub(super) fn listed(&mut self, owner_may: Option<bool>) {
        self.owner_may = Some(owner_may);
    }

    pub(super) fn owner_may(&self) -> Option<Option<bool>> {
        self.owner_may
    }

    /// What the server said. When it couldn't be asked, what it said before still holds: it
    /// checks each link itself.
    pub(super) fn set_new_people(&mut self, said: NewPeople) {
        if said != NewPeople::NotSaid || self.new_people.is_none() {
            self.new_people = Some(said);
        }
    }

    pub(super) fn new_people(&self) -> Option<NewPeople> {
        self.new_people
    }

    /// Who the link is for: what you chose, or from the start someone new if you may make
    /// those. `None` while neither is known.
    pub(super) fn who(&self) -> Option<Who> {
        match (self.picked, self.new_people) {
            (Some(Who::HasAccount), _) => Some(Who::HasAccount),
            (_, None) => None,
            (_, Some(new)) if new.may() => Some(Who::New),
            (_, Some(_)) => Some(Who::HasAccount),
        }
    }

    /// Whether `who` can be chosen.
    pub(super) fn offers(&self, who: Who) -> bool {
        who == Who::HasAccount || self.new_people.is_some_and(NewPeople::may)
    }

    /// Choose `who`; false if that's not offered.
    pub(super) fn pick(&mut self, who: Who) -> bool {
        let offered = self.offers(who);
        if offered {
            self.picked = Some(who);
        }
        offered
    }

    pub(super) fn landing(&self) -> Option<ChannelId> {
        self.landing
    }

    pub(super) fn set_landing(&mut self, landing: Option<ChannelId>) {
        self.landing = landing;
    }

    /// Keep the landing channel only if it's still among `choices`; false if it was
    /// dropped, so the form can say so.
    pub(super) fn keep_landing_among(&mut self, choices: &[(ChannelId, String)]) -> bool {
        match self.landing {
            Some(l) if !choices.iter().any(|(id, _)| *id == l) => {
                self.landing = None;
                false
            }
            _ => true,
        }
    }

    /// The link to ask the server for, once it's known who it's for.
    pub(super) fn link(&self) -> Option<Link> {
        let base = match self.who()? {
            Who::HasAccount => WorkspaceInvite::join_link(LINK_USES, LINK_HOURS),
            Who::New if self.new_people == Some(NewPeople::AsServer) => return Some(Link::Server),
            Who::New => WorkspaceInvite::sign_up_link(LINK_USES, LINK_HOURS),
        };
        Some(Link::Workspace(WorkspaceInvite {
            landing: self.landing,
            ..base
        }))
    }
}

/// The channels a link may open in: the workspace's public text channels, by name.
pub(super) fn landing_choices(channels: &[ChannelSummary]) -> Vec<(ChannelId, String)> {
    let mut out: Vec<_> = channels
        .iter()
        .filter(|c| c.kind == ChannelKind::Public && c.medium == ChannelMedium::Text)
        .map(|c| (c.id, c.name.clone()))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::Seq;

    fn asked(level: Level, said: NewPeople) -> InviteForm {
        let mut form = InviteForm::new(level);
        form.set_new_people(said);
        form
    }

    fn makes_accounts(form: &InviteForm) -> bool {
        form.link().expect("a link").who() == Who::New
    }

    #[test]
    fn what_the_server_said_tells_who_may_and_whom_to_ask() {
        use NewPeople::*;
        let (yes, no) = (Some(true), Some(false));
        for (as_owner, administers, owner_may, said) in [
            (yes, no, yes, AsOwner),
            // Both: the workspace's own link, for as many people as before.
            (yes, yes, yes, AsOwner),
            (no, yes, yes, AsServer),
            (no, yes, no, AsServer),
            (no, no, yes, AskOwner),
            (no, no, no, AskServer),
            // Any answer that lets you is enough; none that sends you to someone is guessed.
            (yes, None, None, AsOwner),
            (None, yes, None, AsServer),
            (no, None, yes, NotSaid),
            (no, no, None, NotSaid),
            (None, no, no, NotSaid),
        ] {
            let got = NewPeople::of(as_owner, administers, owner_may);
            assert_eq!(got, said, "{as_owner:?} {administers:?} {owner_may:?}");
        }
    }

    #[test]
    fn someone_new_is_chosen_from_the_start_for_who_may_make_those_links() {
        use NewPeople::*;
        for (said, may) in [
            (AsOwner, true),
            (AsServer, true),
            (AskOwner, false),
            (AskServer, false),
            (NotSaid, false),
        ] {
            let mut form = asked(Level::Admin, said);
            assert_eq!(makes_accounts(&form), may, "{said:?}");
            assert!(form.pick(Who::HasAccount) && !makes_accounts(&form));
            assert_eq!(form.pick(Who::New), may, "{said:?}");
            assert_eq!(makes_accounts(&form), may, "{said:?}");
        }
    }

    #[test]
    fn nothing_is_chosen_for_you_before_the_server_said_what_you_may() {
        let mut form = InviteForm::new(Level::Owner);
        assert_eq!((form.who(), form.link()), (None, None));
        assert!(!form.pick(Who::New), "not known yet");
        // The other kind is anyone's who invites, and stays what you chose.
        assert!(form.pick(Who::HasAccount));
        assert!(form.link().is_some());
        form.set_new_people(NewPeople::AsOwner);
        assert_eq!(form.who(), Some(Who::HasAccount));
    }

    #[test]
    fn a_link_from_whoever_runs_the_server_is_for_one_person() {
        let form = asked(Level::Admin, NewPeople::AsServer);
        let link = form.link().unwrap();
        assert_eq!(link, Link::Server);
        assert_eq!(
            link.limits().concat(),
            "For 1 person, for 7 days. Make another for the next friend."
        );
        assert!(link.copied_note().contains("1 person can make an account"));

        let link = asked(Level::Owner, NewPeople::AsOwner).link().unwrap();
        let sign_up = WorkspaceInvite::sign_up_link(LINK_USES, LINK_HOURS);
        assert_eq!(link, Link::Workspace(sign_up));
        assert_eq!(link.limits().concat(), "For up to 25 people, for 7 days.");
    }

    #[test]
    fn a_link_for_someone_new_is_no_longer_made_once_you_may_not() {
        let mut form = asked(Level::Owner, NewPeople::AsOwner);
        form.pick(Who::New);
        form.set_new_people(NewPeople::AskServer);
        assert!(!makes_accounts(&form));

        let mut form = asked(Level::Owner, NewPeople::AsOwner);
        form.pick(Who::New);
        form.set_level(Level::Admin);
        assert_eq!(form.link(), None, "asked again first");
        form.set_new_people(NewPeople::AskOwner);
        assert!(!makes_accounts(&form));
    }

    #[test]
    fn what_was_said_holds_while_the_server_cant_be_asked() {
        let mut form = asked(Level::Owner, NewPeople::AsOwner);
        form.set_new_people(NewPeople::NotSaid);
        assert!(makes_accounts(&form));
    }

    #[test]
    fn the_link_names_its_landing_channel() {
        let mut form = asked(Level::Admin, NewPeople::AskOwner);
        let join = WorkspaceInvite::join_link(LINK_USES, LINK_HOURS);
        assert_eq!(form.link(), Some(Link::Workspace(join.clone())));
        let landing = Some(ChannelId::new());
        form.set_landing(landing);
        let there = WorkspaceInvite { landing, ..join };
        assert_eq!(form.link(), Some(Link::Workspace(there)));
    }

    #[test]
    fn a_landing_channel_that_went_away_is_dropped_and_said() {
        let (general, gone) = (ChannelId::new(), ChannelId::new());
        let choices = [(general, "general".to_owned())];
        let mut form = InviteForm::new(Level::Admin);
        form.set_landing(Some(general));
        assert!(form.keep_landing_among(&choices), "still there");
        assert_eq!(form.landing(), Some(general));
        form.set_landing(Some(gone));
        assert!(!form.keep_landing_among(&choices), "said");
        assert_eq!(form.landing(), None);
        assert!(
            form.keep_landing_among(&choices),
            "the default is always there"
        );
    }

    #[test]
    fn the_note_says_who_the_link_lets_in() {
        let note = |said| asked(Level::Owner, said).link().unwrap().copied_note();
        assert_eq!(
            note(NewPeople::AskServer),
            "Link copied. Up to 25 people with an account on this server can join with it, \
             for 7 days."
        );
        assert_eq!(
            note(NewPeople::AsOwner),
            "Link copied. Up to 25 people can make an account with it and join, for 7 days."
        );
    }

    fn channel(name: &str, kind: ChannelKind, medium: ChannelMedium) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            name: name.into(),
            kind,
            medium,
            latest_seq: Seq::try_from(0).unwrap(),
            contiguous_seq: Seq::try_from(0).unwrap(),
            unread: 0,
            mentions: 0,
            topic: String::new(),
            muted: false,
            muted_until: None,
        }
    }

    #[test]
    fn a_link_opens_only_in_a_public_text_channel() {
        let channels = [
            channel("welcome", ChannelKind::Public, ChannelMedium::Text),
            channel("staff", ChannelKind::Private, ChannelMedium::Text),
            channel("lounge", ChannelKind::Public, ChannelMedium::Voice),
            channel("general", ChannelKind::Public, ChannelMedium::Text),
        ];
        let names: Vec<String> = landing_choices(&channels)
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        assert_eq!(names, ["general", "welcome"]);
    }
}
