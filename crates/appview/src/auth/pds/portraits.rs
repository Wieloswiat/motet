//! Public character portraits. Only uploads use a player grant.

use atproto_client::client::DpopBody;
use atproto_dasl::cid::{DaslCid, RAW_CODEC, compute_raw_cid};
use atproto_oauth::scopes::ScopesSet;
use motet_lexicons::{Blob, CidLink};
use motet_net::Fetcher;
use reqwest::{Method, StatusCode, header};
use serde_json::{Value, json};

use super::{PdsClient, PdsError, SessionRef, limits, method_url, resource_body, successful_body};
use crate::auth::Server;

pub(crate) const MAX_PORTRAIT_BYTES: usize = 240_000;
const MIME: &str = "image/jpeg";

pub(crate) fn supports_portrait(blob: &Blob) -> bool {
    blob.kind == "blob"
        && blob.mime_type == MIME
        && (1..=MAX_PORTRAIT_BYTES as u64).contains(&blob.size)
        && blob
            .reference
            .link
            .parse::<DaslCid>()
            .is_ok_and(|cid| cid.codec() == RAW_CODEC)
}

fn portrait(data: &[u8]) -> Blob {
    Blob {
        kind: "blob".into(),
        reference: CidLink {
            link: compute_raw_cid(data).to_string(),
        },
        mime_type: MIME.into(),
        size: data.len() as u64,
    }
}

fn confirmed(reply: &Value, expected: Blob) -> Result<Blob, PdsError> {
    // Never let the host substitute a different link or add fields to the player's record.
    if reply.get("blob") != Some(&json!(expected)) {
        return Err(PdsError::Response);
    }
    Ok(expected)
}

impl PdsClient {
    pub(crate) async fn upload_portrait(
        &self,
        session: &SessionRef,
        author: &str,
        data: Vec<u8>,
    ) -> Result<Blob, PdsError> {
        if data.is_empty() || data.len() > MAX_PORTRAIT_BYTES {
            return Err(PdsError::InvalidRequest);
        }
        let grant = self.fresh_grant(session).await?;
        if grant.did != author {
            return Err(PdsError::Session);
        }
        if !ScopesSet::from_scope_string_for(&grant.scope, author).allows_blob(MIME) {
            return Err(PdsError::Status(StatusCode::FORBIDDEN));
        }
        let url = method_url(&self.fetcher, &grant.pds, "com.atproto.repo.uploadBlob")?;
        let expected = portrait(&data);
        let body = DpopBody::Bytes {
            content_type: MIME,
            data,
        };
        let mut bounds = limits(&self.fetcher);
        bounds.max_response_bytes = Some(self.fetcher.max_response_bytes().min(4096));
        let response = resource_body(&self.fetcher, &grant, Method::POST, &url, Some(body), bounds).await?;
        confirmed(&successful_body(response)?, expected)
    }
}

impl Server {
    /// Resolve the author, not the viewer. Neither a session nor a browser header goes to the host.
    pub(crate) async fn public_portrait(&self, author: &str, blob: &Blob) -> Result<Vec<u8>, PdsError> {
        if !supports_portrait(blob) {
            return Err(PdsError::InvalidRequest);
        }
        let pds = self.client.public_pds(author).await.map_err(|_| PdsError::Endpoint)?;
        fetch_portrait(&self.pds.fetcher, &pds, author, blob).await
    }
}

async fn fetch_portrait(fetcher: &Fetcher, pds: &str, author: &str, blob: &Blob) -> Result<Vec<u8>, PdsError> {
    let mut url = method_url(fetcher, pds, "com.atproto.sync.getBlob")?;
    url.query_pairs_mut()
        .append_pair("did", author)
        .append_pair("cid", &blob.reference.link);
    fetcher.check_destination(&url).map_err(|_| PdsError::Endpoint)?;
    let mut response = fetcher
        .client()
        .get(url)
        .send()
        .await
        .map_err(|_| PdsError::Transport)?;
    let mut types = response.headers().get_all(header::CONTENT_TYPE).iter();
    if response.status() != StatusCode::OK
        || types.next().is_none_or(|value| value != MIME)
        || types.next().is_some()
        || response.content_length().is_some_and(|size| size != blob.size)
        || blob.size > fetcher.max_response_bytes()
    {
        return Err(PdsError::Response);
    }
    let expected = usize::try_from(blob.size).map_err(|_| PdsError::Response)?;
    let mut bytes = Vec::with_capacity(expected);
    while let Some(chunk) = response.chunk().await.map_err(|_| PdsError::Transport)? {
        if chunk.len() > expected - bytes.len() {
            return Err(PdsError::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != expected || compute_raw_cid(&bytes).to_string() != blob.reference.link {
        return Err(PdsError::Response);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;
    use axum::routing::get;
    use motet_net::Policy;
    use tokio::net::TcpListener;

    use super::*;

    /// Trusting `uploadBlob` without checking the reply could publish an unrelated image.
    #[test]
    fn the_host_must_confirm_the_exact_uploaded_bytes_and_metadata() {
        let expected = || portrait(b"portrait");
        let reply = json!({"blob":expected()});
        assert_eq!(confirmed(&reply, expected()).unwrap(), expected());
        for (field, value) in [
            ("size", json!(123)),
            ("mimeType", json!("text/html")),
            ("ref", json!(portrait(b"switched").reference)),
            ("url", json!("https://example.invalid/image.jpg")),
        ] {
            let mut changed = reply.clone();
            changed["blob"][field] = value;
            assert!(confirmed(&changed, expected()).is_err());
        }
    }

    /// A host can return a different image of the right size, or serve matching bytes as active content.
    #[tokio::test]
    async fn anonymous_reads_require_matching_type_size_and_digest() {
        const AUTHOR: &str = "did:plc:abcdefghijklmnopqrstuvwx";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new()
            .route(
                "/xrpc/com.atproto.sync.getBlob",
                get(|headers: HeaderMap| async move {
                    assert!(!headers.contains_key(header::AUTHORIZATION));
                    assert!(!headers.contains_key(header::COOKIE));
                    assert!(!headers.contains_key(header::REFERER));
                    ([(header::CONTENT_TYPE, "image/jpeg")], "original")
                }),
            )
            .route(
                "/html/xrpc/com.atproto.sync.getBlob",
                get(|| async { axum::response::Html("original") }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = Fetcher::new(Policy::default().allow_private()).unwrap();
        let mut blob = portrait(b"original");
        assert_eq!(
            fetch_portrait(&client, &origin, AUTHOR, &blob).await.unwrap(),
            b"original"
        );
        assert!(
            fetch_portrait(&client, &format!("{origin}/html"), AUTHOR, &blob)
                .await
                .is_err()
        );
        assert!(
            fetch_portrait(&client, &origin, AUTHOR, &portrait(b"switched"))
                .await
                .is_err()
        );
        blob.size -= 1;
        assert!(fetch_portrait(&client, &origin, AUTHOR, &blob).await.is_err());
        server.abort();
    }
}
