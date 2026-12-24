//! Conditional writes to the authenticated player's public repo.

use atproto_client::client::XrpcResponse;
use atproto_dasl::Cid;
use axum::http::HeaderMap;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{
    GET_RECORD, Grant, PdsClient, PdsError, Session, SessionRef, method_url, resource_call, successful_body,
    validate_endpoint, xrpc_error,
};
use crate::auth::{SESSION_COOKIE, Server, accounts, login::named_pds, unique_cookie};

const PUT_RECORD: &str = "com.atproto.repo.putRecord";
const DELETE_RECORD: &str = "com.atproto.repo.deleteRecord";

// An OAuth renewal can replace a grant without changing the session ID.
// A read, conditional delete and read-back must all use the same grant.
pub(crate) struct AccountRepo<'a> {
    server: &'a Server,
    cookie: &'a str,
    current: Session<Grant>,
}

impl Server {
    async fn check_account_host(&self, author: &str, host: &str) -> Result<(), PdsError> {
        let document = self.client.document(author).await.map_err(|_| PdsError::Endpoint)?;
        let endpoint = named_pds(&document).ok_or(PdsError::Endpoint)?;
        validate_endpoint(&self.pds.fetcher, endpoint)?;
        if endpoint != host {
            return Err(PdsError::Session);
        }
        Ok(())
    }

    async fn selected_account_host(&self, cookie: &str, author: &str) -> Result<String, PdsError> {
        accounts::authenticate(&self.store, cookie, false)
            .await?
            .filter(|session| session.grant.did == author)
            .map(|session| session.grant.pds)
            .ok_or(PdsError::Session)
    }

    pub(crate) async fn account_repo<'a>(
        &'a self,
        headers: &'a HeaderMap,
        author: &str,
    ) -> Result<AccountRepo<'a>, PdsError> {
        let cookie = unique_cookie(headers, SESSION_COOKIE)
            .map_err(|()| PdsError::Session)?
            .ok_or(PdsError::Session)?;
        let session = SessionRef::from_cookie(accounts::active(cookie)).ok_or(PdsError::Session)?;
        let host = self.selected_account_host(cookie, author).await?;
        self.check_account_host(author, &host).await?;
        // A switch or renewal can keep the session ID. Check the whole cookie
        // before refreshing, then pin the generation used for all repo calls.
        if self.selected_account_host(cookie, author).await? != host {
            return Err(PdsError::Session);
        }
        let current = self.pds.fresh_session(&session).await?;
        if current.grant.did != author || current.grant.pds != host {
            return Err(PdsError::Session);
        }
        let repo = AccountRepo {
            server: self,
            cookie,
            current,
        };
        repo.check_browser().await?;
        Ok(repo)
    }
}

impl AccountRepo<'_> {
    pub(crate) async fn ensure_current(&self) -> Result<(), PdsError> {
        let grant = &self.current.grant;
        self.server.check_account_host(&grant.did, &grant.pds).await?;
        self.check_browser().await
    }

    pub(crate) async fn check_browser(&self) -> Result<(), PdsError> {
        let live = accounts::authenticate(&self.server.store, self.cookie, true).await?;
        if live.is_none_or(|session| {
            session.generation != self.current.generation || session.grant.did != self.current.grant.did
        }) {
            return Err(PdsError::Session);
        }
        Ok(())
    }

    pub(crate) async fn list(&self, collection: &str, limit: usize, cursor: Option<&str>) -> Result<Value, PdsError> {
        let grant = &self.current.grant;
        let page = self
            .server
            .pds
            .list_records_with_grant(grant, collection, limit, cursor)
            .await?;
        self.server.check_account_host(&grant.did, &grant.pds).await?;
        Ok(page)
    }

    pub(crate) async fn read(&self, collection: &str, key: &str) -> Result<Option<Value>, PdsError> {
        current_record(
            self.server
                .pds
                .record_response(&self.current.grant, collection, key)
                .await?,
        )
    }

    pub(crate) async fn delete(&self, collection: &str, key: &str, cid: &str) -> Result<Option<Value>, PdsError> {
        self.ensure_current().await?;
        // A lost response can follow either a refused or a committed swap.
        let _ = self
            .server
            .pds
            .delete_record(&self.current.grant, collection, key, cid)
            .await;
        self.ensure_current().await?;
        let remaining = self.read(collection, key).await?;
        self.ensure_current().await?;
        Ok(remaining)
    }
}

impl PdsClient {
    async fn record_grant(
        &self,
        session: &SessionRef,
        author: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<Grant, PdsError> {
        if !atproto_record::nsid::is_valid_nsid(collection) || !atproto_record::record_key::is_valid_record_key(rkey) {
            return Err(PdsError::InvalidRequest);
        }
        let grant = self.fresh_grant(session).await?;
        if grant.did != author {
            return Err(PdsError::Session);
        }
        Ok(grant)
    }

    pub(super) async fn record_response(
        &self,
        grant: &Grant,
        collection: &str,
        rkey: &str,
    ) -> Result<XrpcResponse, PdsError> {
        let mut url = method_url(&self.fetcher, &grant.pds, GET_RECORD)?;
        url.query_pairs_mut()
            .append_pair("repo", &grant.did)
            .append_pair("collection", collection)
            .append_pair("rkey", rkey);
        resource_call(&self.fetcher, grant, Method::GET, &url, None).await
    }

    /// Only an explicit `RecordNotFound` confirms absence after deletion.
    pub(crate) async fn get_current_record_by_ref(
        &self,
        session: &SessionRef,
        author: &str,
        collection: &str,
        rkey: &str,
    ) -> Result<Option<Value>, PdsError> {
        let grant = self.record_grant(session, author, collection, rkey).await?;
        current_record(self.record_response(&grant, collection, rkey).await?)
    }

    pub(crate) async fn put_record_by_ref(
        &self,
        session: &SessionRef,
        author: &str,
        collection: &str,
        rkey: &str,
        swap: &str,
        record: Value,
    ) -> Result<Value, PdsError> {
        let grant = self.record_grant(session, author, collection, rkey).await?;
        let url = method_url(&self.fetcher, &grant.pds, PUT_RECORD)?;
        let mut body = guarded_write(&grant.did, collection, rkey, swap)?;
        body.as_object_mut()
            .ok_or(PdsError::InvalidRequest)?
            .insert("record".into(), record);
        successful_body(resource_call(&self.fetcher, &grant, Method::POST, &url, Some(&body)).await?)
    }

    /// Callers must check the path again, even if the request failed.
    pub(crate) async fn delete_record_by_ref(
        &self,
        session: &SessionRef,
        author: &str,
        collection: &str,
        rkey: &str,
        swap: &str,
    ) -> Result<(), PdsError> {
        let grant = self.record_grant(session, author, collection, rkey).await?;
        self.delete_record(&grant, collection, rkey, swap).await
    }

    async fn delete_record(&self, grant: &Grant, collection: &str, rkey: &str, swap: &str) -> Result<(), PdsError> {
        let url = method_url(&self.fetcher, &grant.pds, DELETE_RECORD)?;
        let body = guarded_write(&grant.did, collection, rkey, swap)?;
        successful_body(resource_call(&self.fetcher, grant, Method::POST, &url, Some(&body)).await?).map(drop)
    }
}

fn current_record(response: XrpcResponse) -> Result<Option<Value>, PdsError> {
    if matches!(response.status, StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND)
        && xrpc_error(&response) == Some("RecordNotFound")
    {
        return Ok(None);
    }
    successful_body(response).map(Some)
}

fn guarded_write(author: &str, collection: &str, rkey: &str, swap: &str) -> Result<Value, PdsError> {
    swap.parse::<Cid>().map_err(|_| PdsError::InvalidRequest)?;
    Ok(json!({"repo": author, "collection": collection, "rkey": rkey, "swapRecord": swap}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A generic 404 from an ingress must not be reported as a successful deletion.
    #[test]
    fn only_a_missing_record_confirms_absence() {
        let response = |status, body| XrpcResponse {
            status,
            body,
            url: String::new(),
            headers: reqwest::header::HeaderMap::new(),
            bytes: bytes::Bytes::new(),
        };
        let absent = || Some(json!({"error":"RecordNotFound"}));
        for status in [StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND] {
            assert!(matches!(current_record(response(status, absent())), Ok(None)));
            assert!(current_record(response(status, None)).is_err());
            assert!(current_record(response(status, Some(json!({"error":"RepoNotFound"})))).is_err());
        }
        assert!(current_record(response(StatusCode::BAD_GATEWAY, absent())).is_err());
    }

    /// A null or misspelled guard would let a concurrent edit disappear on delete.
    #[test]
    fn a_write_requires_the_previous_record_cid_on_the_wire() {
        let cid = atproto_dasl::compute_cid_from_json(&json!({"name":"Tern"}))
            .unwrap()
            .to_string();
        let request = |swap: &str| {
            guarded_write(
                "did:plc:abcdefghijklmnopqrstuvwx",
                "at.motet.pilot.character",
                "3jzfcijpj2z2a",
                swap,
            )
        };
        assert!(request("").is_err());
        assert_eq!(request(&cid).unwrap()["swapRecord"], cid);
    }
}
