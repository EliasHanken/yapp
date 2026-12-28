//! Comments on a page that's open, and where you were mentioned in docs (`docs.comments.v1`,
//! docs/plans/2026-12-27-docs.md, slices 15 and 16).

use std::sync::atomic::Ordering;
use std::time::Duration;

use reqwest::Method;
use tokio::sync::broadcast::error::RecvError;
use yapp_domain::{DocCommentId, DocId, DocMentionId};
use yapp_protocol::docs_comments::{
    CantSeeResponse, DocMentionDoneRequest, DocMentionDto, DocMentionsResponse,
    DocThreadDoneRequest, DocThreadDto, DocWords, NewDocCommentRequest, NewDocCommentResponse,
};
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::http::UserDto;

use super::{LiveDoc, LiveState};
use crate::api::{ApiError, transport};
use crate::client::{ClientEvent, ClientHandle};
use crate::error::{ClientError, Result};

/// How long a comment waits for what you wrote before it.
const PATIENCE: Duration = Duration::from_secs(10);

/// Lets go of the marked words when the comment is done with, or given up.
struct Marked<'a> {
    doc: &'a LiveDoc,
    mark: u64,
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        self.doc.open.lock().page.drop_mark(self.mark);
    }
}

impl LiveDoc {
    /// What's said about the page, the oldest first. Its places stand in the text as it is once
    /// you put in what [`LiveDoc::take`] gives.
    pub fn threads(&self) -> Vec<DocThreadDto> {
        self.open.lock().page.threads()
    }

    /// Whether the server said yet what's said about the page. Until then [`Self::threads`] is
    /// empty.
    pub fn knows_threads(&self) -> bool {
        self.open.lock().page.knows_threads()
    }

    /// Say `text` about the words `at` in the text you show, or about the page. It answers whom
    /// it mentions who can't see the page, and so isn't told.
    pub async fn comment(&self, at: Option<DocSelection>, text: &str) -> Result<Vec<UserDto>> {
        let about = match at {
            Some(at) => Some(self.words_at(at).await?),
            None => None,
        };
        self.say(text, None, about).await
    }

    /// Answer in `thread`.
    pub async fn answer(&self, thread: DocCommentId, text: &str) -> Result<Vec<UserDto>> {
        self.say(text, Some(thread), None).await
    }

    /// Close `thread`, or open it again.
    pub async fn set_thread_done(&self, thread: DocCommentId, done: bool) -> Result<()> {
        let path = format!("/v1/docs/{}/comments/{thread}/done", self.id());
        let request = DocThreadDoneRequest { done };
        let api = &self.shared.api;
        api.send_json(Method::PUT, &path, &request).await?;
        Ok(())
    }

    /// Delete `comment`. With the first of a thread go its answers.
    pub async fn delete_comment(&self, comment: DocCommentId) -> Result<()> {
        let path = format!("/v1/docs/{}/comments/{comment}", self.id());
        let none = serde_json::json!({});
        let api = &self.shared.api;
        api.send_json(Method::DELETE, &path, &none).await?;
        Ok(())
    }

    /// Where the words `at` are to the server, once it has everything you wrote.
    async fn words_at(&self, at: DocSelection) -> Result<DocWords> {
        let mut events = self.open.events.subscribe();
        let mark = (self.shared.live_docs.views).fetch_add(1, Ordering::Relaxed);
        self.open.lock().page.mark(mark, self.view, at);
        let marked = Marked { doc: self, mark };
        let all_sent = async {
            loop {
                {
                    let going = self.open.lock();
                    if going.now().state != LiveState::Live {
                        return Err(ClientError::Network("not connected".into()));
                    }
                    if !going.page.has_unsent() {
                        let words = going.page.marked(marked.mark);
                        return words.ok_or_else(|| {
                            ClientError::Refused("those words aren't there any more".into())
                        });
                    }
                }
                if let Err(RecvError::Closed) = events.recv().await {
                    return Err(ClientError::Closed);
                }
            }
        };
        let words = tokio::time::timeout(PATIENCE, all_sent).await;
        words.unwrap_or_else(|_| Err(ClientError::Network("the server doesn't answer".into())))
    }

    async fn say(
        &self,
        text: &str,
        thread: Option<DocCommentId>,
        about: Option<DocWords>,
    ) -> Result<Vec<UserDto>> {
        let request = NewDocCommentRequest {
            id: DocCommentId::new(),
            text: text.to_owned(),
            thread,
            about,
        };
        let path = format!("/v1/docs/{}/comments", self.id());
        let mut tries = 0;
        loop {
            let api = &self.shared.api;
            // Nor does a server that took too long say no: it may do it yet.
            let is_open =
                |e: &ApiError| !e.is_refusal() || matches!(e, ApiError::Status { status: 408, .. });
            match api.send_json(Method::POST, &path, &request).await {
                Ok(answer) => {
                    let answer: NewDocCommentResponse = answer.json().await.map_err(transport)?;
                    return Ok(answer.cant_see);
                }
                // With the same id: if it got there it's there once.
                Err(e) if is_open(&e) && tries < 2 => tries += 1,
                Err(e) if is_open(&e) => return Err(ClientError::MaybeSent),
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl ClientHandle {
    /// Whether pages can be commented on, and people mentioned in them (`docs.comments.v1`).
    pub fn server_has_doc_comments(&self) -> bool {
        self.shared.server_doc_comments.load(Ordering::Relaxed)
    }

    /// Pretend that the server has comments on docs, and answered `said` for `doc`: for an app's
    /// tests, whose offline client doesn't ask by itself.
    #[cfg(feature = "testing")]
    pub fn pretend_doc_comments(
        &self,
        doc: DocId,
        said: yapp_protocol::docs_comments::DocCommentsResponse,
    ) {
        self.shared
            .server_doc_comments
            .store(true, Ordering::Relaxed);
        super::LiveDocs::tell(&self.shared, doc, |going| {
            going.page.set_threads(said);
        });
    }

    /// Where you were mentioned in docs you see, the newest first. Ask again on
    /// [`ClientEvent::DocMentionsChanged`].
    pub async fn doc_mentions(&self) -> Result<Vec<DocMentionDto>> {
        Ok(self.shared.doc_mentions().await?)
    }

    /// You're done with `mention`, or not after all.
    pub async fn set_doc_mention_done(&self, mention: DocMentionId, done: bool) -> Result<()> {
        Ok(self.shared.set_doc_mention_done(mention, done).await?)
    }

    /// Of `usernames`, the members of its workspace who can't see `doc`: a mention there doesn't
    /// reach them. 50 at the most.
    pub async fn who_cant_see(&self, doc: DocId, usernames: &[&str]) -> Result<Vec<UserDto>> {
        let path = format!("/v1/docs/{doc}/cant-see");
        let names = [("names", usernames.join(","))];
        let answer: CantSeeResponse = self.shared.api.get_json_query(&path, &names).await?;
        Ok(answer.people)
    }
}

impl crate::engine::Shared {
    /// [`ClientHandle::doc_mentions`].
    pub(crate) async fn doc_mentions(&self) -> Result<Vec<DocMentionDto>, ApiError> {
        let path = "/v1/account/doc-mentions";
        let answer: DocMentionsResponse = self.api.get_json(path).await?;
        Ok(answer.mentions)
    }

    /// [`ClientHandle::set_doc_mention_done`].
    pub(crate) async fn set_doc_mention_done(
        &self,
        mention: DocMentionId,
        done: bool,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/account/doc-mentions/{mention}");
        let request = DocMentionDoneRequest { done };
        self.api.send_json(Method::PUT, &path, &request).await?;
        Ok(())
    }
}

pub(crate) fn mentions_changed(sh: &crate::engine::Shared) {
    let _ = sh.events.send(ClientEvent::DocMentionsChanged);
}
