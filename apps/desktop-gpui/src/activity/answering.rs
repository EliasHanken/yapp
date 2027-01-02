//! A friend request answered on its line in For you: Accept and Decline, as on the Requests
//! page and through the same way there ([`FriendAction`]). The line says how it goes, stays
//! where it is once it's over, and says what became of the request also when that was somewhere
//! else: answered on another page or device, or taken back.
//!
//! On a server that has no friends, or before one is reached, there are no buttons, and the
//! line opens the Requests page as it always did.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div,
};
use yapp_client_core::friends::FriendState;
use yapp_client_core::{InboxAbout, InboxKey, InboxRow};
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

use super::page::{ActivityEvent, ActivityPage};
use crate::blocking::shown_name;
use crate::friends::FriendAction;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button;

/// Said of the one button while the other's answer goes out.
const ON_ITS_WAY: &str = "Your answer is on its way";

/// How it goes with an answer given on the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    OnItsWay(FriendAction),
    /// It didn't go through, and why. It can be tried again.
    Failed(SharedString),
}

/// Who asks to be your friend in `row`.
pub(super) fn asker(row: &InboxRow) -> Option<&UserDto> {
    match &row.about {
        InboxAbout::FriendRequest { from } => Some(from),
        _ => None,
    }
}

impl ActivityPage {
    /// Whether requests are answered here.
    pub(super) fn takes_answers(&self) -> bool {
        self.client.server_has_friends()
    }

    /// Where you stand with those who ask, before the list changes: whether a request that's
    /// no longer listed was accepted, or waits still.
    pub(super) fn note_friends(&mut self) {
        let asks = |id: UserId| match self.answers.get(&id) {
            // Its own answer says what became of it.
            Some(Answer::OnItsWay(_)) => FriendState::AsksYou,
            _ => self.client.friend_state(id),
        };
        let ids = self.board.listed().filter_map(|listed| asker(&listed.row));
        self.board.friends = ids.map(|from| (from.id, asks(from.id))).collect();
    }

    /// What was said of an answer goes with its line.
    pub(super) fn forget_answers(&mut self) {
        let board = &self.board;
        (self.answers).retain(|id, _| board.row(InboxKey::FriendRequest(*id)).is_some());
    }

    /// You pressed `action` on the line `key`. Another press before it's answered does nothing.
    pub(super) fn answer(&mut self, key: InboxKey, action: FriendAction, cx: &mut Context<Self>) {
        self.cursor = Some(key);
        cx.notify();
        let listed = self.board.row(key);
        let Some(from) = listed.and_then(|listed| asker(&listed.row)).cloned() else {
            return;
        };
        if matches!(self.answers.get(&from.id), Some(Answer::OnItsWay(_))) {
            return;
        }
        self.answers.insert(from.id, Answer::OnItsWay(action));
        cx.emit(ActivityEvent::Answer(from, action));
    }

    /// What came of `from`'s request, wherever it was answered: `Ok`, it's over; `Err`, it
    /// waits still, and why. Says whether the line shows it.
    pub(super) fn friend_answered(
        &mut self,
        from: UserId,
        came: Result<String, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        let key = InboxKey::FriendRequest(from);
        let pressed_here = matches!(self.answers.get(&from), Some(Answer::OnItsWay(_)));
        match came {
            Ok(said) => {
                self.answers.remove(&from);
                self.board.settle(key, said)
            }
            Err(why) if pressed_here => {
                self.answers.insert(from, Answer::Failed(why.into()));
                self.board.row(key).is_some()
            }
            Err(_) => false,
        }
    }

    /// What the line of `from`'s request says under their name: how the answer goes, or their username.
    pub(super) fn under_the_asker(&self, from: &UserDto) -> SharedString {
        match self.answers.get(&from.id) {
            Some(Answer::OnItsWay(FriendAction::Decline)) => "Declining…".into(),
            Some(Answer::OnItsWay(_)) => "Accepting…".into(),
            Some(Answer::Failed(why)) => why.clone(),
            None => format!("@{}", from.username).into(),
        }
    }

    /// Whether the answer given on `from`'s line didn't go through.
    pub(super) fn answer_failed(&self, from: &UserDto) -> bool {
        matches!(self.answers.get(&from.id), Some(Answer::Failed(_)))
    }

    /// Accept and Decline on the line `key`, which is number `ix`. Tab gets to them from the
    /// line the keys are on.
    pub(super) fn render_answers(
        &self,
        ix: usize,
        key: InboxKey,
        from: &UserDto,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let busy = matches!(self.answers.get(&from.id), Some(Answer::OnItsWay(_)));
        let here = self.cursor == Some(key);
        let name = shown_name(from);
        // Its own, so the keys never end up on another request's.
        let id = |what: &str| SharedString::from(format!("activity-{what}-{}", from.id));
        let accept = button::primary_button(id("accept"), "Accept", !busy, &t)
            .debug_selector(move || format!("activity-accept-{ix}"));
        let decline = button::secondary_button_if(!busy, id("decline"), "Decline", &t);
        let decline = match busy {
            true => button::not_yet(decline, ON_ITS_WAY),
            false => decline,
        }
        .debug_selector(move || format!("activity-decline-{ix}"));
        let answers = [
            (accept, FriendAction::Accept),
            (decline, FriendAction::Decline),
        ];
        div()
            .flex_none()
            .flex()
            .gap(Theme::space(2))
            .children(answers.map(|(button, action)| {
                button
                    .flex_none()
                    .tab_stop(here)
                    .aria_label(SharedString::from(action.spoken(name)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Not also a click on the row.
                        cx.stop_propagation();
                        // The buttons go once it's answered, the line stays.
                        window.focus(&this.rows, cx);
                        this.answer(key, action, cx)
                    }))
            }))
            .into_any_element()
    }
}

impl Shell {
    /// Tell the For you page what came of `from`'s request: `Ok`, it's over, `Err`, it waits
    /// still. Says whether you see it there.
    pub(crate) fn friend_answered(
        &mut self,
        from: UserId,
        came: Result<String, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let seen = self.in_for_you();
        let page = self.activity.open.as_ref().map(|open| open.page.clone());
        let said = page.is_some_and(|p| p.update(cx, |p, cx| p.friend_answered(from, came, cx)));
        said && seen
    }
}
