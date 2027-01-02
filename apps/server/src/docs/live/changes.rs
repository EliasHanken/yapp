//! What an agent changes in a page (`agents.write.v1`, docs/plans/2026-12-29-agents-server.md, "Changing a
//! page"). It names words, and they're looked for in the page as it is when it's this change's turn:
//!
//! - **Nobody is overwritten unseen.** What was typed since the agent read the page stays, or was in
//!   the very words it named: then they aren't there any more, and nothing is changed.
//! - **Who may** is asked in the turn, in the transaction that stores it: that its token is still the
//!   one it was asked with, that it may run at all ([`agents::ensure_may_run_on`]), that it was let
//!   in to write, and that its owner may change the page now. Taking its token, uninstalling it,
//!   taking it out of the page and letting it only read wait for a change that's under way, so
//!   nothing lands after they were answered. The others are asked and not locked: a change may land
//!   at the very moment its owner loses the right to the page or to manage apps, or AI tools go
//!   off, as with what people type themselves.
//! - **A version before.** What others typed becomes one first, and the one from before the agent's
//!   first change of a day stays for a week ([`versions::keep_before`]).

use sqlx::PgConnection;
use yapp_domain::{
    DocChangeError, DocId, InstallationId, UserId, WorkspaceId, change_doc, nearest,
};
use yapp_protocol::agents::ChangeDocRequest;
use yapp_protocol::docs_live::DocEditedDto;

use super::{Held, refused_edit, store};
use crate::app::AppState;
use crate::apps::agents::{self, stops};
use crate::apps::bot::BotTokenHash;
use crate::apps::live::installation_live;
use crate::docs::tree::View;
use crate::docs::versions;
use crate::error::AppError;

/// An agent that writes.
pub(crate) struct Writer {
    pub(crate) bot: UserId,
    /// What a task it takes is marked with.
    pub(crate) username: String,
    pub(crate) installation: InstallationId,
    pub(crate) workspace: WorkspaceId,
    pub(crate) owner: UserId,
    /// The one it asked with.
    pub(crate) token: BotTokenHash,
}

impl Writer {
    /// Hold what lets it write until `tx` ends: taking its token, uninstalling it, taking it out
    /// of a page and letting it only read wait for that.
    ///
    /// **Its owner's account comes first.** Whoever changes a password, or takes an account back, holds
    /// that account and then takes its agents' tokens. What's stored here names people, so it needs
    /// their accounts to stay: with a token held and its owner's account not, the two would wait for
    /// each other. So whoever holds an agent's token here has its owner's account too: such a change
    /// waits for the account before it holds anything, and then finds the tokens free, whichever
    /// people the changes that go on meanwhile name.
    ///
    /// Before both comes its workspace: while the agents there are stopped it writes nothing.
    pub(crate) async fn hold(
        &self,
        state: &AppState,
        tx: &mut PgConnection,
    ) -> Result<(), AppError> {
        stops::ensure_on(&mut *tx, self.workspace).await?;
        self.hold_even_stopped(state, tx).await
    }

    /// [`Self::hold`], whether they're stopped or not: for the word that a job ended.
    pub(crate) async fn hold_even_stopped(
        &self,
        state: &AppState,
        tx: &mut PgConnection,
    ) -> Result<(), AppError> {
        sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR KEY SHARE")
            .bind(self.owner.as_uuid())
            .execute(&mut *tx)
            .await?;
        let live: Option<bool> = sqlx::query_scalar(concat!(
            "SELECT ",
            installation_live!(),
            " FROM app_installations i JOIN apps a ON a.id = i.app_id \
             JOIN bot_tokens t ON t.installation_id = i.id \
             WHERE i.id = $1 AND t.token_hash = $2 FOR SHARE OF i, t"
        ))
        .bind(self.installation.as_uuid())
        .bind(self.token.as_bytes())
        .fetch_optional(&mut *tx)
        .await?;
        if !live.ok_or(AppError::Unauthorized)? {
            return Err(AppError::AppDisabled);
        }
        agents::ensure_may_run_on(state, &mut *tx, self.owner, self.workspace).await?;
        sqlx::query("SELECT 1 FROM agent_places WHERE bot_id = $1 ORDER BY doc_id FOR SHARE")
            .bind(self.bot.as_uuid())
            .execute(tx)
            .await?;
        Ok(())
    }
}

pub(super) enum Changed {
    /// The page's edit with the changes in it.
    Done(u64),
    /// Nothing was changed; and what the page says.
    Refused(DocChangeError, String),
}

/// Why nothing was changed, with what comes nearest in `text` to words that aren't there.
pub(super) fn refusal(why: DocChangeError, text: &str) -> AppError {
    let message = why.to_string();
    match why {
        DocChangeError::Words { words, .. } => AppError::WordsChanged {
            message,
            near: nearest(text, &words),
        },
        DocChangeError::Taken { .. } => AppError::TaskTaken(message),
        DocChangeError::HowMany | DocChangeError::Unclear { .. } | DocChangeError::Edit(_) => {
            AppError::InvalidRequest(message)
        }
    }
}

/// Make the changes `req` names in `doc`, when it's its turn.
pub(super) async fn change_held(
    state: &AppState,
    writer: &Writer,
    doc: DocId,
    req: &ChangeDocRequest,
    held: &mut Held,
) -> Result<Changed, AppError> {
    let mut tx = state.pool.begin().await?;
    writer.hold(state, &mut tx).await?;
    let view = View::at(&mut tx, writer.bot, doc).await?;
    view.agent_may_change(doc)?;
    let live = held.live(state, &mut tx, doc).await?;
    // Before the words are looked for: what it did itself has changed them.
    if let Some((number, by)) = store::known_edit(&mut tx, doc, req.request_id).await? {
        return match by == Some(writer.bot) {
            true => Ok(Changed::Done(number)),
            false => Err(refused_edit("another edit has this id")),
        };
    }
    let edit = match change_doc(&live.text, &req.changes, &writer.username) {
        Ok(edit) => edit,
        Err(why) => return Ok(Changed::Refused(why, live.text.clone())),
    };
    if edit.is_empty() {
        return Ok(Changed::Done(live.number));
    }
    if !edit.fits() {
        return Err(refused_edit("this changes too much at once"));
    }
    let text = edit.apply_to_doc(&live.text).map_err(refused_edit)?;
    let last = match live.edited_by {
        Some(by) => Some(by),
        None => store::last_by(&mut tx, doc).await?,
    };
    let first_today = !versions::kept_before_today(&mut tx, doc, writer.bot).await?;
    if first_today || last != Some(writer.bot) {
        live.version_of_what_was_typed(&mut tx, doc).await?;
    }
    if first_today {
        versions::keep_before(&mut tx, doc, writer.bot).await?;
    }
    let edited = DocEditedDto {
        number: live.number + 1,
        id: req.request_id,
        user_id: Some(writer.bot),
        edit,
    };
    live.add(&mut tx, doc, edited.clone(), text).await?;
    tx.commit().await?;
    let number = edited.number;
    state.hub.doc_edited(doc, edited, None);
    Ok(Changed::Done(number))
}
