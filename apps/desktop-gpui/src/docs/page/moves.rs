//! Moving a doc, with what's in it: to a place chosen from a list, or where it's let go. Undo puts
//! it back, unless somebody did something else with it meanwhile.

use std::collections::HashSet;

use gpui::Context;
use yapp_domain::{DocId, WorkspaceId};
use yapp_protocol::docs::{DocSummaryDto, DocsResponse};

use super::super::moving::{self, Cant, Going, Target};
use super::{DocsAsk, DocsPage, Place};
use crate::remote::Remote;

/// Why nothing can be taken back in a community you've left.
pub(crate) const NOT_IN_IT: &str = "you’re not in its community any more";

/// A move that was made, for Undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Moved {
    doc: DocId,
    title: String,
    workspace: WorkspaceId,
    from: Option<DocId>,
    into: Option<DocId>,
    /// The closed places it was in: only those they're for saw it.
    closed: HashSet<DocId>,
}

impl Moved {
    fn isnt_back(&self) -> String {
        format!("{} isn’t moved back", self.title)
    }

    /// Why it can't be taken back once you've left its community, and with it its page here.
    pub(crate) fn is_out_of_reach(&self) -> String {
        format!("{}: {NOT_IN_IT}.", self.isnt_back())
    }
}

impl DocsPage {
    /// Why you may not put `doc` into `to`, of `place`, its workspace; `None` for `to` is the top.
    pub(super) fn refuses(
        &self,
        place: &Place,
        doc: &DocSummaryDto,
        to: Option<&DocSummaryDto>,
    ) -> Option<Cant> {
        let may_change = match to {
            Some(to) => self.may_change(to),
            None => place.may_write(),
        };
        // Where the server lets only those who manage the workspace open or hide anything.
        let is_free = place.manages() != Some(false);
        match may_change {
            false => Some(Cant::Change),
            true if is_free || moving::opens_and_hides_nothing(place.docs(), doc, to) => None,
            true => Some(Cant::WhoSees),
        }
    }

    pub(super) fn ask_where_to(&self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        let Some(place) = self.place(doc.workspace_id) else {
            return;
        };
        let refuses = |to: Option<&DocSummaryDto>| self.refuses(place, &doc, to);
        let targets = moving::targets(place.docs(), &doc, place.top(), refuses);
        cx.emit(DocsAsk::Move(Box::new(doc), targets));
    }

    /// `doc` was let go on `to`: it goes there, once you've said so if others see it there.
    pub(super) fn let_go_on(
        &mut self,
        doc: DocSummaryDto,
        to: Option<DocId>,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.place(doc.workspace_id) else {
            return;
        };
        let into = to.and_then(|to| self.find(to));
        let target = Target::of(place.docs(), &doc, into, place.top());
        match target.same_see_it() {
            true => self.move_to(&doc, &target, cx),
            false => cx.emit(DocsAsk::MoveSeen(Box::new(doc), target)),
        }
    }

    /// `to` as it is by now, if a move there of `doc` does something else to who sees it than was
    /// said when it was chosen.
    fn asks_anew(&self, doc: &DocSummaryDto, to: &Target) -> Option<Target> {
        let place = self.place(doc.workspace_id)?;
        // What's gone the server has a word for.
        self.find(doc.id)?;
        let into = match to.into {
            Some(into) => Some(self.find(into)?),
            None => None,
        };
        let now = Target::of(place.docs(), doc, into, place.top());
        (!now.is_seen_like(to) && !now.same_see_it()).then_some(now)
    }

    /// Put `doc` where someone chose, with what's in it. If others would see it there by now than
    /// they were told, they're asked again.
    pub(crate) fn move_to(&mut self, doc: &DocSummaryDto, to: &Target, cx: &mut Context<Self>) {
        // As the list has it now: it may have been moved since that was asked.
        let doc = self.find(doc.id).unwrap_or(doc).clone();
        if let Some(now) = self.asks_anew(&doc, to) {
            cx.emit(DocsAsk::MoveSeen(Box::new(doc), now));
            return;
        }
        let undo = self.may_put_back(&doc, to.into).then(|| Moved {
            doc: doc.id,
            title: doc.title.clone(),
            workspace: doc.workspace_id,
            from: doc.parent,
            into: to.into,
            closed: (self.place(doc.workspace_id))
                .map(|place| moving::closed_over(place.docs(), &doc))
                .unwrap_or_default(),
        });
        let words = format!("Moved to {}.", to.in_words());
        let said = match undo {
            Some(undo) => DocsAsk::Moved(words.into(), undo),
            None => DocsAsk::Say(words.into()),
        };
        let not = format!("{} isn’t moved", doc.title);
        self.put(&doc, to.into, (not, said), cx);
    }

    /// Have `doc` put into `to`, show it there and then say `said`, or else that it's `not` done.
    fn put(
        &mut self,
        doc: &DocSummaryDto,
        to: Option<DocId>,
        (not, said): (String, DocsAsk),
        cx: &mut Context<Self>,
    ) {
        if self.is_asking(&not, cx) {
            return;
        }
        let (client, id, workspace) = (self.client.clone(), doc.id, doc.workspace_id);
        let job = (self.rt).spawn(async move { client.move_doc(id, to).await });
        // Open all the way down to it, or it would seem gone.
        let over = to.and_then(|to| self.find(to));
        let over = over.map_or(Vec::new(), |to| self.way_to(to));
        let way: Vec<DocId> = over.iter().map(|d| d.id).chain(to).collect();
        self.carry_out(not, job, cx, move |this, (), cx| {
            this.opened.extend(way);
            this.go_on(id);
            this.reload(workspace, cx);
            cx.emit(said);
        });
    }

    /// Once `doc` is in `to`, you may have it back where it is now. Closed off or opened up it may
    /// be for good, for who doesn't manage the workspace.
    fn may_put_back(&self, doc: &DocSummaryDto, to: Option<DocId>) -> bool {
        let Some(place) = self.place(doc.workspace_id) else {
            return false;
        };
        let from = doc.parent.map(|from| self.find(from));
        if from == Some(None) {
            // It stood in something you don't see.
            return false;
        }
        let mut then = place.docs().to_vec();
        let Some(there) = then.iter_mut().find(|d| d.id == doc.id) else {
            return false;
        };
        there.parent = to;
        let is_free = place.manages() != Some(false);
        let moved = DocSummaryDto {
            parent: to,
            ..doc.clone()
        };
        is_free || moving::opens_and_hides_nothing(&then, &moved, from.flatten())
    }

    /// Take a move back, if that's still possible, and say why if it isn't.
    pub(crate) fn undo_move(&mut self, moved: Moved, cx: &mut Context<Self>) {
        let not = moved.isnt_back();
        if self.is_asking(&not, cx) {
            return;
        }
        // Somebody may have done something with it that isn't known here yet.
        let (client, workspace) = (self.client.clone(), moved.workspace);
        let job = (self.rt).spawn(async move { client.docs(workspace).await });
        self.carry_out(not, job, cx, move |this, now, cx| {
            match this.way_back(&moved, now) {
                // It's for others there by now than it was.
                Ok((doc, back)) if *back.closed() != moved.closed && !back.same_see_it() => {
                    cx.emit(DocsAsk::MoveSeen(Box::new(doc), back));
                }
                Ok((doc, back)) => {
                    let said = format!("Moved back to {}.", back.in_words());
                    let said = DocsAsk::Say(said.into());
                    this.put(&doc, back.into, (moved.isnt_back(), said), cx);
                }
                Err(why) => {
                    this.reload(workspace, cx);
                    let says = format!("{}: {why}.", moved.isnt_back());
                    cx.emit(DocsAsk::Say(says.into()));
                }
            };
        });
    }

    /// What was `moved` as it is `now`, and where it was; or why it can't go back there.
    fn way_back(
        &mut self,
        moved: &Moved,
        now: DocsResponse,
    ) -> Result<(DocSummaryDto, Target), &'static str> {
        let place = (self.place.as_mut()).filter(|p| p.id == moved.workspace);
        place.ok_or(NOT_IN_IT)?.docs = Remote::Loaded(now);
        let place = self.place(moved.workspace);
        let place = place.ok_or(NOT_IN_IT)?;
        let find = |id: DocId| place.docs().iter().find(|d| d.id == id);
        let doc = find(moved.doc).ok_or("it’s deleted, or you can’t see it any more")?;
        if doc.parent != moved.into {
            return Err("it was moved again");
        }
        let gone = "where it was is deleted, or you can’t see that any more";
        let from = moved.from.map(|from| find(from).ok_or(gone)).transpose()?;
        if !self.may_take_out(doc) {
            return Err("you can’t move it any more");
        }
        let refuses = |to: Option<&DocSummaryDto>| self.refuses(place, doc, to);
        match Going::new(place.docs(), doc).to(from, refuses) {
            // It's there: whoever asked gets what they want.
            Ok(()) | Err(Cant::Already) => {}
            Err(Cant::Itself) => return Err("where it was is inside it now"),
            Err(Cant::TooDeep) => return Err("it’s too deep there now"),
            Err(Cant::WhoSees) => return Err("you can’t change who sees it"),
            Err(Cant::Change) => return Err("you can’t put it there any more"),
        }
        Ok((
            doc.clone(),
            Target::of(place.docs(), doc, from, place.top()),
        ))
    }
}
