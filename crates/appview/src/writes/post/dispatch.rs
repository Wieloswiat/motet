//! Each public blob and the post are separate writes. Confirm permission
//! after any grant refresh and take the World fence for each dispatch.

use axum::http::StatusCode;
use motet_xrpc::XrpcError;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::{POST, PublicSend, cancel_unsent, edits, extended, posting, published_cid, targets_available, uncertain};
use crate::auth::{
    self,
    pds::{PdsError, PreparedPublicPost},
    store::{SessionRef, StoreError},
};
use crate::outbox::{self, DispatchPermission, Job};
use crate::post_images;
use crate::writes::{
    characters,
    client::{Client, PublicPosting},
};

pub(super) struct Attempt<'a> {
    pub pool: &'a PgPool,
    pub auth: &'a auth::Server,
    pub client: &'a Client,
    pub job: &'a Job,
    pub owner: &'a str,
    pub session: &'a SessionRef,
}

impl Attempt<'_> {
    async fn pause(&self) -> sqlx::Result<()> {
        outbox::pause(self.pool, self.job, self.owner, &json!({"error":"forbidden"})).await?;
        Ok(())
    }

    async fn deny(&self, send: &PublicSend<'_>, error: &str) -> sqlx::Result<bool> {
        if send.recovering {
            // A prior attempt may still land. Do not send it again, even if
            // the cast later changes back. Let other writes proceed.
            outbox::read_back_only(self.pool, self.job, self.owner).await?;
        } else {
            outbox::finish(self.pool, self.job, self.owner, true, &json!({"error":error})).await?;
        }
        Ok(false)
    }

    async fn permission(&self, send: &PublicSend<'_>) -> Result<PublicPosting, XrpcError> {
        posting(
            self.pool,
            self.auth,
            self.client,
            self.session,
            &self.job.account,
            send.world,
            send.record,
        )
        .await
    }

    async fn confirm(&self, send: &PublicSend<'_>, prepared: &PreparedPublicPost) -> sqlx::Result<bool> {
        let author = &self.job.account;
        if extended(send.record) {
            if !prepared.permits_post(&format!("{}#motet_tenor", send.world))
                || self.auth.check_account_host(author, prepared.pds()).await.is_err()
            {
                self.pause().await?;
                return Ok(false);
            }
            if let Some(uri) = send.record.get("character").and_then(Value::as_str) {
                let Some(key) = uri
                    .rsplit('/')
                    .next()
                    .filter(|_| motet_lexicons::character_owner(uri) == Some(author.as_str()))
                else {
                    return self.deny(send, "invalid_character").await;
                };
                if characters::read(self.auth.pds(), self.session, author, key)
                    .await
                    .is_err()
                {
                    return self.deny(send, "invalid_character").await;
                }
            }
        }
        match self.permission(send).await {
            Ok(PublicPosting::Open) => {}
            Ok(PublicPosting::InvalidCharacter) => return self.deny(send, "invalid_character").await,
            Err(XrpcError::Protocol { name: "Conflict", .. }) => return self.deny(send, "choice_not_sent").await,
            Ok(PublicPosting::InvalidMention) => return self.deny(send, "reply_not_found").await,
            Ok(PublicPosting::SceneMissing)
            | Err(
                XrpcError::NotFound
                | XrpcError::Protocol {
                    name: "Forbidden" | "EditUnavailable",
                    ..
                },
            ) => {
                return self.deny(send, "scene_not_public").await;
            }
            Err(
                XrpcError::AuthRequired
                | XrpcError::Protocol {
                    name: "OAuthSessionRequired",
                    ..
                },
            ) => {
                self.pause().await?;
                return Ok(false);
            }
            _ if send.recovering => {
                uncertain(self.pool, self.job, self.owner).await?;
                return Ok(false);
            }
            Ok(PublicPosting::Archived) => return self.deny(send, "public_closed").await,
            Err(_) => {
                outbox::reschedule(self.pool, self.job, self.owner, &json!({"error":"scene_unavailable"})).await?;
                return Ok(false);
            }
        }
        self.check_targets_and_grant(send, prepared, false).await
    }

    async fn check_targets_and_grant(
        &self,
        send: &PublicSend<'_>,
        prepared: &PreparedPublicPost,
        marked: bool,
    ) -> sqlx::Result<bool> {
        let author = &self.job.account;
        if let Some(edit) = self.job.payload.get("edit") {
            // Do not require the original reply target or mention recipients
            // to be current. They are immutable, not new notifications.
            if !edits::still_visible(self.pool, author, send, edit).await? {
                return self.deny(send, "edit_unavailable").await;
            }
        } else if !targets_available(self.pool, author, send.world, send.scene, send.record).await? {
            return self.deny(send, "reply_not_found").await;
        }
        if self
            .auth
            .pds()
            .check_prepared_post(self.session, prepared)
            .await
            .is_err()
        {
            if marked {
                // No dispatch yet. Pausing a marked choice would leave a
                // read-back-only operation for a post we never sent.
                return self.deny(send, "choice_not_sent").await;
            }
            self.pause().await?;
            return Ok(false);
        }
        Ok(true)
    }

    async fn upload(&self, send: &PublicSend<'_>, prepared: &PreparedPublicPost) -> sqlx::Result<bool> {
        let Ok(images) = post_images::pending(&self.job.payload) else {
            return self.deny(send, "upstream").await;
        };
        for image in images {
            if !self.confirm(send, prepared).await? {
                return Ok(false);
            }
            let permit = match outbox::dispatch_permission(
                self.pool,
                self.job,
                self.owner,
                send.world,
                "publish",
                prepared.generation(),
            )
            .await?
            {
                DispatchPermission::Open(permit) => permit,
                DispatchPermission::Closed => return self.deny(send, "public_closed").await,
                DispatchPermission::Stale => return Ok(false),
            };
            let result = self.auth.pds().upload_post_image(prepared, image).await;
            permit.rollback().await?;
            match result {
                Ok(()) => continue,
                Err(PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)) => self.pause().await?,
                // Uploading identical bytes is safe. A substituted blob is not.
                Err(PdsError::Transport | PdsError::Status(_)) if self.job.attempts < 6 => {
                    outbox::reschedule(self.pool, self.job, self.owner, &json!({"error":"scene_unavailable"})).await?;
                }
                Err(_) => return self.deny(send, "upstream").await,
            }
            return Ok(false);
        }
        Ok(true)
    }

    async fn prepare(&self, send: &PublicSend<'_>) -> sqlx::Result<Option<PreparedPublicPost>> {
        let job = self.job;
        let swap = job.payload.pointer("/edit/replaces").and_then(Value::as_str);
        if swap.is_some() != send.record.get("previousAdmission").is_some()
            || swap.is_some() != job.payload.get("edit").is_some()
        {
            self.deny(send, "edit_unavailable").await?;
            return Ok(None);
        }
        let prepared = match self
            .auth
            .pds()
            .prepare_public_post(self.session, &job.account, send.rkey, send.record, swap)
            .await
        {
            Ok(prepared) => prepared,
            Err(PdsError::Store(StoreError::Busy)) if !send.recovering => {
                outbox::retry_publication(self.pool, job, self.owner).await?;
                return Ok(None);
            }
            Err(PdsError::Session | PdsError::Refresh) => {
                self.pause().await?;
                return Ok(None);
            }
            Err(_) => {
                uncertain(self.pool, job, self.owner).await?;
                return Ok(None);
            }
        };
        if send.pds.is_some_and(|pds| pds != prepared.pds()) {
            self.pause().await?;
            return Ok(None);
        }
        if !send.recovering && job.payload.get("uploads").is_some() && !self.upload(send, &prepared).await? {
            return Ok(None);
        }
        if !self.confirm(send, &prepared).await? {
            return Ok(None);
        }
        Ok(Some(prepared))
    }

    async fn send(&self, send: &PublicSend<'_>) -> sqlx::Result<Option<(Value, bool)>> {
        let Some(prepared) = self.prepare(send).await? else {
            return Ok(None);
        };
        let origin = prepared.pds().to_owned();
        let (pool, job, owner) = (self.pool, self.job, self.owner);
        match outbox::mark_publishing(pool, job, owner, send.world, &origin).await? {
            DispatchPermission::Open(()) => {}
            DispatchPermission::Closed => return self.closed(send).await,
            DispatchPermission::Stale => return Ok(None),
        }
        // Waiting for the journal lock can outlive a grant or an open
        // scene. Recheck before taking the dispatch fence, not under it.
        if super::choices::present(send.record) {
            if !matches!(self.permission(send).await, Ok(PublicPosting::Open)) {
                self.deny(send, "choice_not_sent").await?;
                return Ok(None);
            }
            if !self.check_targets_and_grant(send, &prepared, true).await? {
                return Ok(None);
            }
        } else if !self.confirm(send, &prepared).await? {
            return Ok(None);
        }
        let permit =
            match outbox::dispatch_permission(pool, job, owner, send.world, "publishing", prepared.generation()).await?
            {
                DispatchPermission::Open(permit) => permit,
                DispatchPermission::Closed => return self.closed(send).await,
                DispatchPermission::Stale => return Ok(None),
            };
        let written = self.auth.pds().dispatch_public_post(prepared).await;
        permit.rollback().await?;
        match written {
            Ok(Some(value)) => Ok(Some((value, false))),
            Ok(None) => {
                // A failed swap rules out this attempt, not an earlier one.
                self.deny(send, "edit_unavailable").await?;
                Ok(None)
            }
            Err(PdsError::Response) => {
                outbox::read_back_only(pool, job, owner).await?;
                Ok(None)
            }
            Err(PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)) => {
                self.pause().await?;
                Ok(None)
            }
            Err(_) => {
                if let Ok(Some(value)) = self
                    .auth
                    .pds()
                    .get_pinned_public_post(self.session, &job.account, &origin, send.rkey)
                    .await
                    && (job.payload.get("edit").is_none() || value.get("value") == Some(send.record))
                {
                    return Ok(Some((value, true)));
                }
                uncertain(pool, job, owner).await?;
                Ok(None)
            }
        }
    }

    async fn closed(&self, send: &PublicSend<'_>) -> sqlx::Result<Option<(Value, bool)>> {
        // A previous attempt can still commit, even if this one never started.
        if send.recovering {
            uncertain(self.pool, self.job, self.owner).await?;
        } else {
            cancel_unsent(self.pool, self.job, self.owner).await?;
        }
        Ok(None)
    }

    pub(super) async fn publish(&self, send: &PublicSend<'_>, read_only: bool) -> sqlx::Result<Option<(Value, bool)>> {
        let edit = self.job.payload.get("edit");
        if send.recovering || edit.is_some() {
            let current = super::read_back(self.auth, self.session, &self.job.account, send.rkey, send.pds).await;
            match current {
                Ok(Some(value)) if send.recovering && (edit.is_none() || value.get("value") == Some(send.record)) => {
                    return Ok(Some((value, true)));
                }
                Ok(_) if read_only => {
                    uncertain(self.pool, self.job, self.owner).await?;
                    return Ok(None);
                }
                Ok(_) if send.recovering && super::choices::present(send.record) => {
                    // A missed reply can outlive the choice. Keep checking
                    // the original version without holding up later posts.
                    self.deny(send, "publication_uncertain").await?;
                    return Ok(None);
                }
                Ok(Some(value)) => {
                    let uri = format!("at://{}/{POST}/{}", self.job.account, send.rkey);
                    let base = edit.and_then(|base| base.get("previousPost"));
                    let cid = base.and_then(|record| published_cid(&value, &uri, record, true).ok());
                    if cid.is_none() || cid != edit.and_then(|base| base.get("replaces")).and_then(Value::as_str) {
                        self.deny(send, "edit_unavailable").await?;
                        return Ok(None);
                    }
                }
                Ok(None) if edit.is_some() => {
                    self.deny(send, "edit_unavailable").await?;
                    return Ok(None);
                }
                Ok(None) => {}
                Err(
                    PdsError::Session
                    | PdsError::Refresh
                    | PdsError::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                ) => {
                    self.pause().await?;
                    return Ok(None);
                }
                Err(_) => {
                    uncertain(self.pool, self.job, self.owner).await?;
                    return Ok(None);
                }
            }
        }
        self.send(send).await
    }
}
