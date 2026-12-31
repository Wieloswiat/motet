//! Delete an admitted public post at its author's PDS. Tap withdraws it from public reads.

use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use axum::response::Response;
use motet_lexicons::at_motet_pilot_deletepost::{self, DeletePostInput, DeletePostOutput};
use motet_lexicons::{Record as _, at_motet_pilot_post::Post};
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use crate::api::{State, database_error, invalid, scene_response};

const POST: &str = Post::NSID;
const DELETE: Method = Method {
    nsid: at_motet_pilot_deletepost::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(DELETE, delete)
}

fn uncertain() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::BAD_GATEWAY,
        name: "UpstreamFailure",
        message: "Could not confirm deletion with your account host.".into(),
    }
}

fn author_key<'a>(post: &'a DeletePostInput, author: &str) -> Result<&'a str, XrpcError> {
    let (repo, path) = post
        .uri
        .strip_prefix("at://")
        .and_then(|uri| uri.split_once('/'))
        .ok_or_else(|| invalid("post URI"))?;
    if repo != author {
        return Err(XrpcError::AuthRequired);
    }
    let (collection, key) = path.split_once('/').ok_or_else(|| invalid("post URI"))?;
    if !post.extra.is_empty() || collection != POST || Tid::decode(key).is_err() || post.cid.parse::<Cid>().is_err() {
        return Err(invalid("post reference"));
    }
    Ok(key)
}

// A substituted record or an unverified CID must never authorize the delete.
fn check_current(post: &DeletePostInput, current: &Value) -> Result<(), XrpcError> {
    let value = current.get("value").ok_or_else(uncertain)?;
    let cid = compute_cid_from_json(value).map_err(|_| uncertain())?.to_string();
    if current.get("uri").and_then(Value::as_str) != Some(&post.uri)
        || current.get("cid").and_then(Value::as_str) != Some(&cid)
    {
        return Err(uncertain());
    }
    if cid != post.cid {
        return Err(XrpcError::Protocol {
            status: StatusCode::CONFLICT,
            name: "PostConflict",
            message: "Your account host has a different version of this post.".into(),
        });
    }
    Ok(())
}

async fn delete(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let (author, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    if !input.params.is_empty() {
        return Err(invalid("delete parameters"));
    }
    let post: DeletePostInput = serde_json::from_slice(&input.body).map_err(|_| invalid("post reference"))?;
    let key = author_key(&post, &author)?;
    let visible: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projection.admitted_posts p \
         JOIN projection.world_dids w ON w.did = p.world_did \
         WHERE p.post_uri = $1 AND p.post_cid = $2 AND p.author = $3 \
           AND NOT EXISTS (SELECT 1 FROM service.public_post_cutoff WHERE world = p.world_did AND reads_restricted))",
    )
    .bind(&post.uri)
    .bind(&post.cid)
    .bind(&author)
    .fetch_one(&state.pool)
    .await
    .map_err(|error| database_error(&error))?;
    if !visible {
        return Err(XrpcError::NotFound);
    }

    super::records::check_publication(&state, &author, key).await?;
    let pds = state.auth.pds();
    let read = || pds.get_current_record_by_ref(&session, &author, POST, key);
    if let Some(current) = read().await.map_err(|_| uncertain())? {
        check_current(&post, &current)?;
        // An edit can race the read. The PDS must compare the original CID atomically.
        // Neither the delete reply nor a transport error establishes what is now current.
        let _ = pds.delete_record_by_ref(&session, &author, POST, key, &post.cid).await;
        if let Some(remaining) = read().await.map_err(|_| uncertain())? {
            check_current(&post, &remaining)?;
            return Err(uncertain());
        }
    }
    Ok(scene_response(DeletePostOutput {
        uri: post.uri,
        cid: post.cid,
        extra: post.extra,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Trusting only the host's CID would let a different record stand in for the admitted post.
    #[test]
    fn current_record_must_match_the_author_address_content_and_version() {
        let author = "did:plc:abcdefghijklmnopqrstuvwx";
        let uri = format!("at://{author}/{POST}/3jzfcijpj2z2a");
        let value = json!({"$type": POST, "body": "Original"});
        let cid = compute_cid_from_json(&value).expect("valid record").to_string();
        let mut current = json!({"uri": uri, "cid": cid, "value": value});
        let post = DeletePostInput {
            uri,
            cid,
            extra: serde_json::Map::new(),
        };
        assert_eq!(author_key(&post, author), Ok("3jzfcijpj2z2a"));
        assert_eq!(
            author_key(&post, "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"),
            Err(XrpcError::AuthRequired)
        );
        assert_eq!(check_current(&post, &current), Ok(()));
        current["uri"] = json!(format!("at://{author}/{POST}/3jzfcijpj2z2b"));
        assert_eq!(check_current(&post, &current), Err(uncertain()));
        current["uri"] = json!(post.uri);
        current["value"]["body"] = json!("Edited elsewhere");
        assert_eq!(check_current(&post, &current), Err(uncertain()));
        current["cid"] = json!(
            compute_cid_from_json(&current["value"])
                .expect("edited record")
                .to_string()
        );
        assert!(matches!(
            check_current(&post, &current),
            Err(XrpcError::Protocol {
                name: "PostConflict",
                ..
            })
        ));
    }
}
