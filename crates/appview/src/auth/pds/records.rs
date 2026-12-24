//! Conditional writes to the authenticated player's public repo.

use atproto_client::client::XrpcResponse;
use atproto_dasl::Cid;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::{
    GET_RECORD, Grant, PdsClient, PdsError, SessionRef, method_url, resource_call, successful_body, xrpc_error,
};

const PUT_RECORD: &str = "com.atproto.repo.putRecord";
const DELETE_RECORD: &str = "com.atproto.repo.deleteRecord";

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
        let url = method_url(&self.fetcher, &grant.pds, DELETE_RECORD)?;
        let body = guarded_write(&grant.did, collection, rkey, swap)?;
        successful_body(resource_call(&self.fetcher, &grant, Method::POST, &url, Some(&body)).await?).map(drop)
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
