//! Correct public prose at its original key. A request pins both the author's
//! record and the World decision. Neither can be inferred from the other.

use std::sync::Arc;

use atproto_dasl::{Cid, compute_cid_from_json};
use atproto_record::tid::Tid;
use axum::http::StatusCode;
use axum::response::Response;
use motet_lexicons::com_atproto_repo_strongref::StrongRef;
use motet_xrpc::server::Input;
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;

use super::{POST, decode_input, internal};
use crate::api::{State, invalid};
use crate::auth::store::SessionRef;
use crate::post_history;
use crate::writes::{client::PublicPosting, records};

pub const EDIT_POST: Method = Method {
    nsid: "at.motet.pilot.editPost",
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 512 * 1024,
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditPost {
    actor: String,
    op: String,
    world: String,
    scene: String,
    post: StrongRef,
    previous_admission: StrongRef,
    body: String,
}

pub(super) fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::CONFLICT,
        name: "EditUnavailable",
        message: "This version is no longer available to edit.".into(),
    }
}

fn key<'a>(pin: &'a StrongRef, repo: &str, collection: &str) -> Result<&'a str, XrpcError> {
    pin.uri
        .strip_prefix("at://")
        .and_then(|path| path.strip_prefix(repo))
        .and_then(|path| path.strip_prefix('/'))
        .and_then(|path| path.strip_prefix(collection))
        .and_then(|path| path.strip_prefix('/'))
        .filter(|key| {
            Tid::decode(key).is_ok_and(|tid| tid.encode() == *key)
                && pin.extra.is_empty()
                && pin.cid.len() <= 128
                && pin.cid.parse::<Cid>().is_ok_and(|cid| cid.to_string() == pin.cid)
        })
        .ok_or_else(|| invalid("edit reference"))
}

/// The original request identifies the operation even after the post changes.
pub async fn edit_post(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let author = records::author(&caller, &input)?;
    let request: EditPost = decode_input(&input, "invalid edit request")?;
    if request.actor != author {
        return Err(super::forbidden());
    }
    let (_, session) = state.auth.delegated_session(&caller, &input.headers).await?;
    super::validate(&request.op, &request.world, &request.scene, &request.body)?;
    let rkey = key(&request.post, author, POST)?;
    key(&request.previous_admission, &request.world, "at.motet.pilot.admission")?;
    if rkey == request.op {
        return Err(invalid("new operation ID"));
    }
    let identity = json!(request);
    let intent = super::Intent {
        caller: &caller,
        headers: &input.headers,
        session,
        author,
        world: &request.world,
        op: &request.op,
        identity: &identity,
    };
    let id = intent.queue(&state, || request.payload(&state, &session, rkey)).await?;
    super::receipt(&state, id, &caller, &input.headers, session, &request.world).await
}

fn replacement(previous: &Value, request: &EditPost) -> Result<Value, XrpcError> {
    if previous.get("$type").and_then(Value::as_str) != Some(POST)
        || previous.get("world").and_then(Value::as_str) != Some(&request.world)
        || previous.get("scene").and_then(Value::as_str) != Some(&request.scene)
        || previous.get("memberCharacter").is_some()
        || previous
            .get("body")
            .and_then(Value::as_str)
            .is_none_or(|body| body == request.body)
        || compute_cid_from_json(previous).map_err(|_| unavailable())?.to_string() != request.post.cid
    {
        return Err(unavailable());
    }
    // Preserve extensions verbatim. The original decision owns its roll forever.
    let mut next = previous.clone();
    let fields = next.as_object_mut().ok_or_else(unavailable)?;
    fields.remove("roll");
    fields.insert("body".into(), json!(request.body));
    fields.insert("previousAdmission".into(), json!(request.previous_admission));
    Ok(next)
}

impl EditPost {
    async fn payload(&self, state: &State, session: &SessionRef, rkey: &str) -> Result<Value, XrpcError> {
        let previous = post_history::visible(
            &state.pool,
            &self.actor,
            &self.world,
            &self.scene,
            &self.post,
            Some(&self.previous_admission),
        )
        .await
        .map_err(internal)?
        .ok_or_else(unavailable)?;
        let record = replacement(&previous, self)?;
        let proof = super::posting(
            &state.pool,
            &state.auth,
            &state.client,
            session,
            &self.actor,
            &self.world,
            &record,
        )
        .await?;
        match proof {
            PublicPosting::Open => {}
            PublicPosting::Archived => return Err(super::public_closed()),
            _ => return Err(unavailable()),
        }
        let pds = super::origin(&state.auth, session, &self.actor, &self.world).await?;
        // A create-only worker cannot publish an edit: no `record` field.
        Ok(json!({
            "stage":"publish", "world":self.world, "rkey":rkey, "pds":pds, "replacement":record,
            "edit":{"replaces":self.post.cid, "previousAdmission":self.previous_admission, "previousPost":previous}
        }))
    }
}

pub(super) async fn still_visible(
    pool: &PgPool,
    actor: &str,
    send: &super::PublicSend<'_>,
    edit: &Value,
) -> sqlx::Result<bool> {
    let (Some(cid), Some(previous), Some(admission)) = (
        edit.get("replaces").and_then(Value::as_str),
        edit.get("previousPost"),
        edit.get("previousAdmission"),
    ) else {
        return Ok(false);
    };
    let Ok(pin) = StrongRef::deserialize(admission) else {
        return Ok(false);
    };
    let post = StrongRef {
        uri: format!("at://{actor}/{POST}/{}", send.rkey),
        cid: cid.to_owned(),
        extra: serde_json::Map::new(),
    };
    Ok(
        post_history::visible(pool, actor, send.world, send.scene, &post, Some(&pin))
            .await?
            .as_ref()
            == Some(previous),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copying the original roll would ask for a second draw. Dropping its
    /// request ID or changing the speaker would detach the correction from it.
    #[test]
    fn correcting_a_requested_roll_preserves_the_answer_and_speaker_but_not_the_dice() {
        let original = json!({
            "$type":POST,"world":"did:web:world.test","scene":"gate","body":"Go!","register":"in-character",
            "roll":{"count":1,"sides":6,"modifier":0},"rollPrompt":"3k5c5oqqa2224",
            "npc":{"grant":"3k5c5oqqa2225", "author":"did:web:owner.test", "controller":"did:web:player.test",
                "name":"Falcon", "card":"3k5c5oqqa2226", "cid":"bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454"}
        });
        let request = serde_json::from_value(json!({
            "actor":"did:web:player.test", "op":"3k5c5oqqa2227", "world":original["world"],
            "scene":original["scene"], "body":"Go now!",
            "post":{"uri":"at://did:web:player.test/at.motet.pilot.post/3k5c5oqqa2232",
                "cid": compute_cid_from_json(&original).unwrap().to_string()},
            "previousAdmission":{"uri":"at://did:web:world.test/at.motet.pilot.admission/3k5c5oqqa2233",
                "cid":"bafyreie5cvv4h45feadgeuwhbcutmh6t2ceseocckahdoe6uat64zmz454"}
        }))
        .unwrap();
        let next = replacement(&original, &request).unwrap();
        assert_eq!(next["npc"], original["npc"]);
        assert_eq!(next["rollPrompt"], original["rollPrompt"]);
        assert_eq!(next["previousAdmission"], json!(request.previous_admission));
        assert!(next.get("roll").is_none());
        let mut substituted = original;
        substituted["npc"]["name"] = json!("Wren");
        assert!(replacement(&substituted, &request).is_err());
    }
}
