//! Friendship from wherever a person shows (Friends slice 4): their menu and their
//! profile card offer what fits where you stand with them ([`FriendState`]), and the
//! shell runs it here. Remove asks first; whatever comes back is said in a toast, as
//! the Add friend dialog would say it, so a request you sent never reads as more than
//! "sent".

use yapp_client_core::friends::FriendState;
use yapp_protocol::friends::FriendRequestOutcome;
use yapp_protocol::http::UserDto;

use super::add::{NOW_FRIENDS, SENT};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::icons::Icon;
use crate::shell::Shell;

/// Something to do about a friendship with someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FriendAction {
    /// Ask them to be your friend.
    Add,
    /// Take back the request you sent them.
    Cancel,
    /// Accept the request they sent you.
    Accept,
    /// Decline it; they're never told.
    Decline,
    /// Stop being friends (asks first).
    Remove,
}

impl FriendAction {
    /// What a menu offers for `state`, in order.
    pub fn offered(state: FriendState) -> Vec<FriendAction> {
        match state {
            FriendState::None => vec![FriendAction::Add],
            FriendState::Asked(_) => vec![FriendAction::Cancel],
            FriendState::AsksYou => vec![FriendAction::Accept, FriendAction::Decline],
            FriendState::Friends => vec![FriendAction::Remove],
        }
    }

    /// The one action a profile card shows for `state`, if any: the calm step forward.
    /// Decline and Remove stay in the card's More menu.
    pub fn on_card(state: FriendState) -> Option<FriendAction> {
        match state {
            FriendState::None => Some(FriendAction::Add),
            FriendState::Asked(_) => Some(FriendAction::Cancel),
            FriendState::AsksYou => Some(FriendAction::Accept),
            FriendState::Friends => None,
        }
    }

    /// Its words in a menu.
    pub fn label(self) -> &'static str {
        match self {
            FriendAction::Add => "Add friend",
            FriendAction::Cancel => "Cancel friend request",
            FriendAction::Accept => "Accept friend request",
            FriendAction::Decline => "Decline friend request",
            FriendAction::Remove => "Remove friend",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            FriendAction::Add => Icon::AddFriend,
            FriendAction::Cancel => Icon::Pending,
            FriendAction::Accept => Icon::Check,
            FriendAction::Decline => Icon::Close,
            FriendAction::Remove => Icon::RemovePerson,
        }
    }

    /// Whether it ends something: drawn in the danger colour.
    pub fn is_danger(self) -> bool {
        self == FriendAction::Remove
    }

    /// What a screen reader says for its button, naming the person (`name`).
    pub fn spoken(self, name: &str) -> String {
        match self {
            FriendAction::Add => format!("Add {name} as a friend"),
            FriendAction::Cancel => format!("Cancel your friend request to {name}"),
            FriendAction::Accept => format!("Accept {name}'s friend request"),
            FriendAction::Decline => format!("Decline {name}'s friend request"),
            FriendAction::Remove => format!("Remove {name} as a friend"),
        }
    }

    /// What didn't happen, before the reason.
    pub fn failed(self, name: &str) -> String {
        match self {
            FriendAction::Add => format!("Couldn't send {name} a friend request"),
            FriendAction::Cancel => format!("Couldn't cancel your request to {name}"),
            FriendAction::Accept => format!("Couldn't accept {name}'s request"),
            FriendAction::Decline => format!("Couldn't decline {name}'s request"),
            FriendAction::Remove => format!("Couldn't remove {name} as a friend"),
        }
    }

    /// What's said when the server turned it down with `why`. Client-core's words for
    /// a refused request are for a typed name ("check the spelling"); from a menu or a
    /// card you picked the person, so Add says only that they aren't taking yours.
    pub fn refused(self, name: &str, why: &str) -> String {
        if self == FriendAction::Add && why == yapp_client_core::friends::REFUSED {
            format!("{name} isn't taking friend requests from you.")
        } else {
            format!("{}: {why}", self.failed(name))
        }
    }

    /// What's said once it went through. A request you sent says only that it went;
    /// if they had asked you first, you're friends.
    pub fn done(self, name: &str, outcome: Option<FriendRequestOutcome>) -> String {
        match (self, outcome) {
            (FriendAction::Add, Some(FriendRequestOutcome::Friends)) => NOW_FRIENDS.to_owned(),
            (FriendAction::Add, _) => SENT.to_owned(),
            (FriendAction::Cancel, _) => format!("Your request to {name} is cancelled."),
            (FriendAction::Accept, _) => format!("You and {name} are friends now."),
            (FriendAction::Decline, _) => format!("Declined {name}'s request."),
            (FriendAction::Remove, _) => format!("{name} is no longer your friend."),
        }
    }
}

impl Shell {
    /// Where you stand with `user`, if friends are offered for them: on a server with
    /// friends (or lists kept from one), not yourself, not an app's bot, and not someone
    /// you blocked (a block ends a friendship and takes your request back).
    pub(crate) fn friend_state_for(&self, user: &UserDto) -> Option<FriendState> {
        let offered = self.friends_shown
            && !self.fixture
            && !user.bot
            && user.id != self.client.user_id()
            && !self.client.is_blocked(user.id);
        offered.then(|| self.client.friend_state(user.id))
    }

    /// Do `action` about `user`, from their menu or card. Remove asks first.
    pub(crate) fn friend_action(
        &mut self,
        action: FriendAction,
        user: UserDto,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if action == FriendAction::Remove {
            let ask = asks::remove_friend(shown_name(&user));
            let yes = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                this.send_friend_action(FriendAction::Remove, user.clone(), cx);
            });
            self.ask(yes, window, cx);
            return;
        }
        self.send_friend_action(action, user, cx);
    }

    /// Ask client-core to do `action` about `user`, and say how it went. Each call
    /// reads the lists again before it returns, so the menu and card follow at once.
    /// The same action about the same person while one is on its way (a double click)
    /// is ignored: false then.
    pub(super) fn send_friend_action(
        &mut self,
        action: FriendAction,
        user: UserDto,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let client = self.client.clone();
        let id = user.id;
        if !self.friend_acting.insert((id, action)) {
            return false;
        }
        // Cancel goes by the request's own id, as last heard.
        let request = match client.friend_state(id) {
            FriendState::Asked(request) => Some(request),
            _ => None,
        };
        let job = self.rt.spawn(async move {
            match action {
                FriendAction::Add => client.send_friend_request_to(id).await.map(Some),
                FriendAction::Cancel => match request {
                    Some(request) => client.cancel_friend_request(request).await.map(|_| None),
                    // Gone meanwhile (accepted, or cancelled on another device).
                    None => Ok(None),
                },
                FriendAction::Accept => client.accept_friend_request(id).await.map(|_| None),
                FriendAction::Decline => client.decline_friend_request(id).await.map(|_| None),
                FriendAction::Remove => client.remove_friend(id).await.map(|_| None),
            }
        });
        cx.spawn(async move |this, cx| {
            let done = match job.await {
                Ok(done) => done,
                Err(e) => Err(yapp_client_core::ClientError::Network(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.friend_acting.remove(&(id, action));
                let name = shown_name(&user);
                let said = match done {
                    Ok(outcome) => action.done(name, outcome),
                    Err(yapp_client_core::ClientError::Refused(why)) => action.refused(name, &why),
                    Err(e) => format!("{}: {}", action.failed(name), super::why(&e, &this.client)),
                };
                this.friends_changed(cx);
                this.show_toast(said, None, cx);
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::FriendRequestId;

    use super::*;

    #[test]
    fn each_state_offers_its_own_actions() {
        use FriendAction::*;
        assert_eq!(FriendAction::offered(FriendState::None), [Add]);
        let asked = FriendState::Asked(FriendRequestId::new());
        assert_eq!(FriendAction::offered(asked), [Cancel]);
        assert_eq!(
            FriendAction::offered(FriendState::AsksYou),
            [Accept, Decline]
        );
        assert_eq!(FriendAction::offered(FriendState::Friends), [Remove]);
    }

    #[test]
    fn a_card_shows_the_step_forward_and_never_an_ending() {
        assert_eq!(
            FriendAction::on_card(FriendState::None),
            Some(FriendAction::Add)
        );
        let asked = FriendState::Asked(FriendRequestId::new());
        assert_eq!(FriendAction::on_card(asked), Some(FriendAction::Cancel));
        assert_eq!(
            FriendAction::on_card(FriendState::AsksYou),
            Some(FriendAction::Accept)
        );
        assert_eq!(FriendAction::on_card(FriendState::Friends), None);
    }

    #[test]
    fn a_sent_request_reads_as_sent_whatever_became_of_it() {
        assert_eq!(
            FriendAction::Add.done("Mira", Some(FriendRequestOutcome::Sent)),
            SENT
        );
        assert_eq!(
            FriendAction::Add.done("Mira", Some(FriendRequestOutcome::Unknown)),
            SENT
        );
        assert_eq!(
            FriendAction::Add.done("Mira", Some(FriendRequestOutcome::Friends)),
            NOW_FRIENDS
        );
        assert_eq!(
            FriendAction::Accept.done("Mira", None),
            "You and Mira are friends now."
        );
    }

    #[test]
    fn a_refused_add_from_a_card_names_them_not_the_spelling() {
        use yapp_client_core::friends::REFUSED;
        let said = FriendAction::Add.refused("Mira", REFUSED);
        assert_eq!(said, "Mira isn't taking friend requests from you.");
        assert!(!said.contains("spelling"));
        // Any other refusal keeps its own words.
        let blocked = "You've blocked them. Unblock them to send a request.";
        assert_eq!(
            FriendAction::Add.refused("Mira", blocked),
            format!("Couldn't send Mira a friend request: {blocked}")
        );
    }

    #[test]
    fn every_button_name_says_who() {
        for action in [
            FriendAction::Add,
            FriendAction::Cancel,
            FriendAction::Accept,
            FriendAction::Decline,
            FriendAction::Remove,
        ] {
            assert!(action.spoken("Mira").contains("Mira"), "{action:?}");
            assert!(action.failed("Mira").contains("Mira"), "{action:?}");
        }
        assert!(FriendAction::Remove.is_danger());
        assert!(!FriendAction::Decline.is_danger());
    }
}
