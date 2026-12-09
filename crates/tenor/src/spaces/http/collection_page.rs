//! A seek page from one repo collection, released only in its current view.

use std::io::{self, Write as _};

use atproto_space::SpaceUri;
use atproto_space::storage::{RepoState, SpaceRepoStorage as _};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use motet_rules::Did;
use motet_xrpc::XrpcError;
use serde::Serialize;
use serde_json::Value;

use super::{decode_record, internal, protocol, protocol_error};
use crate::spaces::storage::TxnStorage;
use crate::store::{ReadError, Reader, keys};

// Stored rows encode DRISL as JSON bytes, at most four bytes per byte of a
// 1 MiB record. Leave room for one full row, lookahead and their metadata.
const MAX_STORED_PAGE_BYTES: usize = 9 * 1024 * 1024;
const MAX_JSON_PAGE_BYTES: usize = 4 * 1024 * 1024;

pub(super) struct CollectionPage(Vec<u8>);

impl CollectionPage {
    pub(super) async fn prepare(
        reader: &Reader,
        repo: &Did,
        space: &SpaceUri,
        collection: &str,
        cursor: Option<&str>,
        limit: usize,
        exclude_values: bool,
    ) -> Result<Self, XrpcError> {
        let prefix = keys::space_records(repo, space, Some(collection));
        let after = cursor.map(|rkey| keys::space_record(repo, space, collection, rkey));
        let rows = reader
            .scan_window(&prefix, after.as_deref(), limit + 1, Some(MAX_STORED_PAGE_BYTES))
            .await
            .map_err(|error| match error {
                ReadError::ScanLimit => page_budget(),
                other => internal(other),
            })?;
        let more = rows.len() > limit;
        let mut response = BoundedJson(Vec::new());
        response.write_all(b"{\"records\":[").map_err(|_| page_budget())?;
        let mut last = None;
        for (index, (_, value)) in rows.into_iter().take(limit).enumerate() {
            let row: StoredEntry<'_> = serde_json::from_slice(&value).map_err(internal)?;
            if index != 0 {
                response.write_all(b",").map_err(|_| page_budget())?;
            }
            let record = Entry {
                collection: row.collection,
                rkey: row.rkey,
                cid: row.cid,
                value: if exclude_values {
                    None
                } else {
                    Some(decode_record(
                        &serde_json::from_str::<Vec<u8>>(row.value.get()).map_err(internal)?,
                    )?)
                },
            };
            response.write_json(&record)?;
            if more && index + 1 == limit {
                last = Some(row.rkey.to_owned());
            }
        }
        response.write_all(b"]").map_err(|_| page_budget())?;
        if let Some(last) = last {
            response.write_all(b",\"cursor\":").map_err(|_| page_budget())?;
            response.write_json(&last)?;
        }
        response.write_all(b"}").map_err(|_| page_budget())?;
        Ok(Self(response.0))
    }

    /// Both the captured head and these final checks run in the writer, with
    /// the materialized scan outside it. Reject even budget errors from a
    /// different repo head.
    pub(super) async fn release(
        page: Result<Self, XrpcError>,
        storage: &TxnStorage<'_, '_>,
        space: &SpaceUri,
        before: RepoState,
    ) -> Result<Response, XrpcError> {
        if storage.current_state(space).await.map_err(protocol_error)? != before {
            return Err(protocol(
                StatusCode::CONFLICT,
                "Conflict",
                "the repo changed; request the page again",
            ));
        }
        Ok(([(header::CONTENT_TYPE, "application/json")], page?.0).into_response())
    }
}

// Skip decoding the stored byte array entirely for metadata-only pages.
#[derive(serde::Deserialize)]
struct StoredEntry<'a> {
    collection: &'a str,
    rkey: &'a str,
    cid: &'a str,
    #[serde(borrow)]
    value: &'a serde_json::value::RawValue,
}

#[derive(Serialize)]
struct Entry<'a> {
    collection: &'a str,
    rkey: &'a str,
    cid: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
}

fn page_budget() -> XrpcError {
    protocol(
        StatusCode::SERVICE_UNAVAILABLE,
        "Unavailable",
        "the record page exceeds its read budget; request fewer records",
    )
}

struct BoundedJson(Vec<u8>);

impl BoundedJson {
    fn write_json(&mut self, value: &impl Serialize) -> Result<(), XrpcError> {
        serde_json::to_writer(self, value).map_err(|_| page_budget())
    }
}

impl io::Write for BoundedJson {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_JSON_PAGE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("record page exceeded its byte limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
