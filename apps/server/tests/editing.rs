//! Editing and deleting messages over HTTP (M1 slice 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::http::{HistoryResponse, MessageDto};

impl Ctx {
    async fn say(&self, token: &str, ch: ChannelId, text: &str) -> MessageDto {
        let body = json!({"client_message_id": ClientMessageId::new(), "body": text});
        let r = self
            .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn edit(
        &self,
        token: &str,
        ch: ChannelId,
        m: MessageId,
        text: &str,
    ) -> reqwest::Response {
        self.http
            .patch(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .json(&json!({ "body": text }))
            .send()
            .await
            .unwrap()
    }

    async fn delete_message(&self, token: &str, ch: ChannelId, m: MessageId) -> StatusCode {
        self.http
            .delete(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn history_of(&self, token: &str, ch: ChannelId) -> Vec<MessageDto> {
        let h: HistoryResponse = self
            .get(token, &format!("/v1/channels/{ch}/messages"))
            .await
            .json()
            .await
            .unwrap();
        h.messages
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_author_edits_and_everyone_sees_the_new_text(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ch = c.s.a_general;
    let m = c.say(&bob, ch, "helo").await;
    assert_eq!(m.rev, 0);
    assert!(m.edited_at.is_none());

    let r = c.edit(&bob, ch, m.id, "hello").await;
    assert_eq!(r.status(), StatusCode::OK);
    let edited: MessageDto = r.json().await.unwrap();
    assert_eq!(
        (edited.body.as_str(), edited.seq, edited.rev),
        ("hello", m.seq, 1)
    );
    assert!(edited.edited_at.is_some());
    assert_eq!(c.history_of(&alice, ch).await[0].body, "hello");

    assert_eq!(
        c.edit(&alice, ch, m.id, "mine now").await.status(),
        StatusCode::FORBIDDEN,
        "even the owner"
    );
    assert_eq!(
        c.edit(&carol, ch, m.id, "x").await.status(),
        StatusCode::NOT_FOUND,
        "outsider"
    );
    assert_eq!(
        c.edit(&bob, ch, m.id, "   ").await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.edit(&bob, c.s.b_general, m.id, "x").await.status(),
        StatusCode::NOT_FOUND,
        "wrong channel"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authors_delete_their_own_and_owners_and_admins_delete_any(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ch = c.s.a_general;
    let mine = c.say(&bob, ch, "oops").await;
    let hers = c.say(&alice, ch, "hi").await;
    let spam = c.say(&bob, ch, "spam").await;

    assert_eq!(
        c.delete_message(&bob, ch, hers.id).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(c.delete_message(&bob, ch, mine.id).await, StatusCode::OK);
    assert_eq!(
        c.delete_message(&bob, ch, mine.id).await,
        StatusCode::OK,
        "idempotent"
    );
    assert_eq!(
        c.delete_message(&alice, ch, spam.id).await,
        StatusCode::OK,
        "the owner moderates"
    );

    let history = c.history_of(&alice, ch).await;
    let gone: Vec<_> = history
        .iter()
        .filter(|m| m.deleted)
        .map(|m| m.seq)
        .collect();
    assert_eq!(gone, vec![mine.seq, spam.seq]);
    assert!(
        history
            .iter()
            .filter(|m| m.deleted)
            .all(|m| m.body.is_empty()),
        "the text is gone"
    );
    assert_eq!(
        c.edit(&bob, ch, mine.id, "back").await.status(),
        StatusCode::NOT_FOUND
    );

    let gone_hers = c.say(&alice, ch, "gone").await;
    assert_eq!(
        c.delete_message(&alice, ch, gone_hers.id).await,
        StatusCode::OK
    );
    assert_eq!(
        c.delete_message(&bob, ch, gone_hers.id).await,
        StatusCode::FORBIDDEN,
        "already deleted or not, it isn't his to delete"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn in_a_conversation_people_delete_only_their_own(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let dm: yapp_protocol::http::OpenDirectResponse = r.json().await.unwrap();
    let m = c.say(&bob, dm.direct.id, "secret").await;
    assert_eq!(
        c.delete_message(&alice, dm.direct.id, m.id).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.delete_message(&bob, dm.direct.id, m.id).await,
        StatusCode::OK
    );
}

mod with_files {
    use super::*;
    use yapp_domain::AttachmentId;
    use yapp_protocol::http::AttachmentDto;

    impl Ctx {
        async fn uploaded(&self, token: &str, ch: ChannelId, name: &str) -> AttachmentDto {
            let r = self
                .http
                .post(self.url(&format!("/v1/channels/{ch}/attachments")))
                .query(&[("name", name)])
                .bearer_auth(token)
                .body(format!("contents of {name}"))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::CREATED);
            r.json().await.unwrap()
        }

        /// Send `text` with freshly uploaded files named `names`.
        async fn say_with(
            &self,
            token: &str,
            ch: ChannelId,
            text: &str,
            names: &[&str],
        ) -> MessageDto {
            let mut ids = Vec::new();
            for name in names {
                ids.push(self.uploaded(token, ch, name).await.id);
            }
            let body = json!({
                "client_message_id": ClientMessageId::new(),
                "body": text,
                "attachment_ids": ids,
            });
            let r = self
                .post_json(token, &format!("/v1/channels/{ch}/messages"), &body)
                .await;
            assert_eq!(r.status(), StatusCode::CREATED);
            r.json().await.unwrap()
        }

        async fn edit_files(
            &self,
            token: &str,
            ch: ChannelId,
            m: MessageId,
            text: &str,
            remove: &[AttachmentId],
        ) -> reqwest::Response {
            self.http
                .patch(self.url(&format!("/v1/channels/{ch}/messages/{m}")))
                .bearer_auth(token)
                .json(&json!({ "body": text, "remove_attachments": remove }))
                .send()
                .await
                .unwrap()
        }

        async fn download_status(&self, token: &str, id: AttachmentId) -> StatusCode {
            self.get(token, &format!("/v1/attachments/{id}"))
                .await
                .status()
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_message_of_only_files_can_be_given_text_and_back(pool: PgPool) {
        let c = Ctx::new(pool).await;
        let (alice, ch) = (c.login("alice").await, c.s.a_general);
        let gif = c.say_with(&alice, ch, "", &["dance.gif"]).await;
        let r = c.edit(&alice, ch, gif.id, "look at this").await;
        assert_eq!(r.status(), StatusCode::OK);
        let edited: MessageDto = r.json().await.unwrap();
        assert_eq!(edited.body, "look at this");
        assert_eq!(edited.attachments.len(), 1, "the file stays");
        let r = c.edit(&alice, ch, gif.id, "  ").await;
        assert_eq!(
            r.status(),
            StatusCode::OK,
            "blank again: the file carries it"
        );
        assert_eq!(r.json::<MessageDto>().await.unwrap().body, "");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn files_can_be_removed_while_editing_and_are_gone(pool: PgPool) {
        let c = Ctx::new(pool).await;
        let (alice, ch) = (c.login("alice").await, c.s.a_general);
        let m = c
            .say_with(&alice, ch, "two files", &["a.txt", "b.txt"])
            .await;
        let (a, b) = (m.attachments[0].id, m.attachments[1].id);
        let r = c.edit_files(&alice, ch, m.id, "one file", &[a]).await;
        assert_eq!(r.status(), StatusCode::OK);
        let edited: MessageDto = r.json().await.unwrap();
        assert_eq!(edited.body, "one file");
        assert_eq!(
            edited.attachments.iter().map(|f| f.id).collect::<Vec<_>>(),
            vec![b]
        );
        assert_eq!(c.download_status(&alice, a).await, StatusCode::NOT_FOUND);
        assert_eq!(c.download_status(&alice, b).await, StatusCode::OK);
        assert_eq!(c.history_of(&alice, ch).await[0].attachments.len(), 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_edit_cannot_leave_a_message_empty(pool: PgPool) {
        let c = Ctx::new(pool).await;
        let (alice, ch) = (c.login("alice").await, c.s.a_general);
        let m = c.say_with(&alice, ch, "", &["only.txt"]).await;
        let only = m.attachments[0].id;
        let r = c.edit_files(&alice, ch, m.id, "", &[only]).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "delete it instead");
        assert_eq!(
            c.download_status(&alice, only).await,
            StatusCode::OK,
            "unchanged"
        );
        let text = c.say(&alice, ch, "words").await;
        let r = c.edit(&alice, ch, text.id, " ").await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn only_this_messages_files_can_be_removed(pool: PgPool) {
        let c = Ctx::new(pool).await;
        let (alice, ch) = (c.login("alice").await, c.s.a_general);
        let mine = c.say_with(&alice, ch, "mine", &["keep.txt"]).await;
        let other = c.say_with(&alice, ch, "other", &["other.txt"]).await;
        let theirs = other.attachments[0].id;
        let r = c.edit_files(&alice, ch, mine.id, "mine", &[theirs]).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(c.download_status(&alice, theirs).await, StatusCode::OK);
    }
}
