//! What the "Invite people" form makes (beta slice 4): a join link, or for the owner of a
//! workspace the server allows it in, a sign-up link that also makes accounts; either
//! may name the channel people open first. Kept apart from drawing so it can be tested.

use yapp_client_core::WorkspaceInvite;
use yapp_client_core::cache::ChannelSummary;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Level};

/// How many people one link admits, and for how long.
pub(super) const LINK_USES: u32 = 25;
pub(super) const LINK_HOURS: u32 = 7 * 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InviteForm {
    owner: bool,
    /// The server says you may make sign-up links here; asked when the panel opens.
    allowed: bool,
    sign_up: bool,
    landing: Option<ChannelId>,
}

impl InviteForm {
    pub(super) fn new(level: Level) -> InviteForm {
        InviteForm {
            owner: level == Level::Owner,
            allowed: false,
            sign_up: false,
            landing: None,
        }
    }

    /// Where you stand now.
    pub(super) fn set_level(&mut self, level: Level) {
        self.owner = level == Level::Owner;
        self.sign_up &= self.offers_sign_up();
    }

    /// What the server said; a sign-up switch left on goes off once it's no longer offered.
    pub(super) fn set_allowed(&mut self, allowed: bool) {
        self.allowed = allowed;
        self.sign_up &= self.offers_sign_up();
    }

    /// Whether the form shows "Let people without an account sign up".
    pub(super) fn offers_sign_up(&self) -> bool {
        self.owner && self.allowed
    }

    pub(super) fn sign_up(&self) -> bool {
        self.sign_up
    }

    pub(super) fn toggle_sign_up(&mut self) {
        self.sign_up = !self.sign_up && self.offers_sign_up();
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

    /// The link to ask the server for.
    pub(super) fn request(&self) -> WorkspaceInvite {
        let base = if self.sign_up {
            WorkspaceInvite::sign_up_link(LINK_USES, LINK_HOURS)
        } else {
            WorkspaceInvite::join_link(LINK_USES, LINK_HOURS)
        };
        WorkspaceInvite {
            landing: self.landing,
            ..base
        }
    }
}

/// What a copied link does, for the note under the button.
pub(super) fn copied_note(invite: &WorkspaceInvite) -> String {
    let who = if invite.creates_accounts {
        "Anyone with it can make an account on this server and join"
    } else {
        "People with an account on this server can join with it"
    };
    format!(
        "Link copied. {who}: up to {} people, for {} days.",
        invite.max_uses,
        invite.expires_in_hours / 24
    )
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
    use yapp_domain::{Seq, WorkspaceId};

    #[test]
    fn the_invite_form_offers_sign_up_only_to_the_owner_when_allowed() {
        for (level, allowed, offered) in [
            (Level::Owner, true, true),
            (Level::Owner, false, false),
            (Level::Admin, true, false),
            (Level::Member, true, false),
        ] {
            let mut form = InviteForm::new(level);
            form.set_allowed(allowed);
            assert_eq!(
                form.offers_sign_up(),
                offered,
                "{level:?}, allowed {allowed}"
            );
            form.toggle_sign_up();
            assert_eq!(form.sign_up(), offered);
            assert_eq!(form.request().creates_accounts, offered);
        }
    }

    #[test]
    fn a_sign_up_switch_left_on_goes_off_when_no_longer_allowed() {
        let mut form = InviteForm::new(Level::Owner);
        form.set_allowed(true);
        form.toggle_sign_up();
        assert!(form.request().creates_accounts);
        form.set_allowed(false);
        assert!(!form.request().creates_accounts);
    }

    #[test]
    fn a_sign_up_switch_left_on_goes_off_when_you_no_longer_own_the_place() {
        let mut form = InviteForm::new(Level::Owner);
        form.set_allowed(true);
        form.toggle_sign_up();
        form.set_level(Level::Admin);
        assert!(!form.offers_sign_up() && !form.request().creates_accounts);
    }

    #[test]
    fn the_link_names_its_landing_channel() {
        let mut form = InviteForm::new(Level::Admin);
        assert_eq!(
            form.request(),
            WorkspaceInvite::join_link(LINK_USES, LINK_HOURS)
        );
        let welcome = ChannelId::new();
        form.set_landing(Some(welcome));
        assert_eq!(form.request().landing, Some(welcome));
    }

    #[test]
    fn a_landing_channel_that_went_away_is_dropped_and_said() {
        let (general, gone) = (ChannelId::new(), ChannelId::new());
        let choices = [(general, "general".to_owned())];
        let mut form = InviteForm::new(Level::Admin);
        form.set_landing(Some(general));
        assert!(form.keep_landing_among(&choices), "still there");
        assert_eq!(form.request().landing, Some(general));
        form.set_landing(Some(gone));
        assert!(!form.keep_landing_among(&choices), "said");
        assert_eq!(form.request().landing, None);
        assert!(
            form.keep_landing_among(&choices),
            "the default is always there"
        );
    }

    #[test]
    fn the_note_says_who_the_link_lets_in() {
        let join = copied_note(&WorkspaceInvite::join_link(25, 168));
        assert!(join.contains("with an account"), "{join}");
        assert!(join.contains("25 people, for 7 days"), "{join}");
        let sign_up = copied_note(&WorkspaceInvite::sign_up_link(25, 168));
        assert!(sign_up.contains("make an account"), "{sign_up}");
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
