//! The controlled browser gets only the released presentation, never a repo reference.

use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::{at_motet_pilot_memberdraft, at_motet_pilot_memberprogress, at_motet_pilot_readmemberscene};
use motet_rules::world::Place;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use uuid::Uuid;

use super::continuation_wire;
use super::credential::draft::{self, Draft};
use super::credential::{MAX_PLAY_SEQUENCE, Progress, REQUEST_TIMEOUT, ReaderError, SceneReadError, SceneRuntime};
use crate::api::State;
use crate::auth::{Server, matches_account, scene_continuation::SceneUse, session_cookie, store::SessionRef};

const READ: Method = Method {
    nsid: at_motet_pilot_readmemberscene::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 256,
};

const PROGRESS: Method = Method {
    nsid: at_motet_pilot_memberprogress::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 4096,
};

const DRAFT: Method = Method {
    nsid: at_motet_pilot_memberdraft::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 6 * draft::MAX_BYTES + 1024,
};

pub(crate) fn register(mut service: Service<Arc<State>>, runtime: Arc<SceneRuntime>) -> Service<Arc<State>> {
    for (method, operation, runtime) in [
        (READ, Operation::Page, Arc::clone(&runtime)),
        (PROGRESS, Operation::Progress, Arc::clone(&runtime)),
        (DRAFT, Operation::Draft, runtime),
    ] {
        service = service.method(method, move |state, caller, input| {
            let runtime = Arc::clone(&runtime);
            async move { read(&state, &runtime, &caller, &input, operation).await }
        });
    }
    service
}

pub(crate) fn is_method(method: &str) -> bool {
    method == READ.nsid || method == PROGRESS.nsid || method == DRAFT.nsid
}

#[derive(Clone, Copy)]
enum Operation {
    Page,
    Progress,
    Draft,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum ProgressInput {
    Status {
        actor: String,
        id: Uuid,
    },
    Mark {
        actor: String,
        id: Uuid,
        #[serde(deserialize_with = "decode_mark")]
        place: Place,
    },
}

// A derived struct also accepts arrays. Require a map for marks and pass
// it straight to the cursor decoder so it can still reject duplicate fields.
fn decode_mark<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Place, D::Error> {
    struct Mark;

    impl<'de> Visitor<'de> for Mark {
        type Value = Place;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a place object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            decode_place(MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(Mark)
}

fn progress_request(did: &str, input: &Input) -> Result<(Uuid, Option<Place>), XrpcError> {
    let request = serde_json::from_slice(&input.body)
        .map_err(|_| XrpcError::InvalidRequest("Invalid scene progress request.".into()))?;
    let (actor, id, mark) = match request {
        ProgressInput::Status { actor, id } => (actor, id, None),
        ProgressInput::Mark { actor, id, place } => (actor, id, Some(place)),
    };
    if actor != did || !matches_account(&input.headers, did, true) {
        return Err(XrpcError::AuthRequired);
    }
    Ok((id, mark))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    id: Uuid,
    #[serde(default, deserialize_with = "decode_after")]
    after: Option<Place>,
}

fn decode_after<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Place>, D::Error> {
    decode_place(deserializer).map(Some)
}

fn decode_place<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Place, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Cursor {
        epoch: u32,
        seq: u64,
    }

    let Cursor { epoch, seq } = Cursor::deserialize(deserializer)?;
    if seq > MAX_PLAY_SEQUENCE {
        return Err(serde::de::Error::custom("invalid place sequence"));
    }
    Ok(Place { epoch, seq })
}

async fn read(
    state: &State,
    runtime: &SceneRuntime,
    caller: &Caller,
    input: &Input,
    operation: Operation,
) -> Result<Response, XrpcError> {
    // Bound the entire request, including the final browser check and database transaction.
    let request = read_selected(state, runtime, caller, input, operation);
    tokio::time::timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| unavailable())?
}

async fn read_selected(
    state: &State,
    runtime: &SceneRuntime,
    caller: &Caller,
    input: &Input,
    operation: Operation,
) -> Result<Response, XrpcError> {
    let Caller::AppviewSession { did, .. } = caller else {
        return Err(XrpcError::AuthRequired);
    };
    if !input.params.is_empty() {
        return Err(invalid_read());
    }
    let headers = &input.headers;
    let cookie = session_cookie(headers)?;
    let session = SessionRef::from_cookie(cookie).ok_or(XrpcError::AuthRequired)?;
    let auth = &state.auth;
    let client = state.client.roster_client(auth.pds()).map_err(|_| unavailable())?;
    let begin = async |id, usage| {
        auth.begin_scene_use(headers, id, usage)
            .await
            .map_err(|error| continuation_wire::error(&error))
    };
    let bytes = match operation {
        Operation::Page => {
            let ReadInput { id, after } = serde_json::from_slice(&input.body).map_err(|_| invalid_read())?;
            let selection = begin(id, SceneUse::Read).await?;
            let page = Box::pin(runtime.read_play(&client, &session, selection, after))
                .await
                .map_err(|error| read_error(&error))?;
            release(auth, headers, id, page).await?
        }
        Operation::Progress => {
            let (id, mark) = progress_request(did, input)?;
            let selection = begin(id, SceneUse::Read).await?;
            let progress = Progress {
                id,
                mark,
                actor: did,
                store: auth.members_world_seal(),
            };
            let reply = Box::pin(runtime.progress(&client, &session, selection, progress))
                .await
                .map_err(|error| read_error(&error))?;
            let reply = release(auth, headers, id, reply).await?;
            reply.finish(auth, caller, headers, session).await?
        }
        Operation::Draft => {
            let draft = Draft::parse(did, input, auth.members_world_seal())?;
            let id = draft.id;
            let selection = begin(id, SceneUse::Post).await?;
            let reply = Box::pin(runtime.draft(&client, &session, selection, draft))
                .await
                .map_err(|error| read_error(&error))?;
            auth.resolve_scene_continuation(headers, id, SceneUse::Post)
                .await
                .map_err(|error| continuation_wire::error(&error))?;
            reply.finish(auth, caller, headers, session).await?
        }
    };
    Ok(([(header::CONTENT_TYPE, "application/json")], bytes).into_response())
}

// A tab can cancel or switch choices without changing the reader's grant.
pub(crate) async fn release<T>(auth: &Server, headers: &HeaderMap, id: Uuid, reply: T) -> Result<T, XrpcError> {
    auth.resolve_scene_continuation(headers, id, SceneUse::Read)
        .await
        .map_err(|error| continuation_wire::error(&error))?;
    Ok(reply)
}

fn invalid_read() -> XrpcError {
    XrpcError::InvalidRequest("Expected a read choice and an optional place cursor in the body.".into())
}

pub(crate) fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "Unavailable",
        message: "The member scene is temporarily unavailable.".into(),
    }
}

fn read_error(error: &SceneReadError) -> XrpcError {
    match error {
        SceneReadError::Reader(ReaderError::Session) => XrpcError::AuthRequired,
        SceneReadError::Reader(ReaderError::ConsentRequired) => XrpcError::Protocol {
            status: StatusCode::FORBIDDEN,
            name: "ConsentRequired",
            message: "Scene read consent is required.".into(),
        },
        SceneReadError::Reader(ReaderError::NotFound) => XrpcError::NotFound,
        _ => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A delayed mark must not follow an account switch. Treating a missing
    /// header or a place on a status request as acceptable could save it anyway.
    /// A positional array could silently swap the epoch and sequence.
    #[test]
    fn progress_requires_one_displayed_actor_and_an_explicit_mark() {
        let actor = "did:web:alice.example";
        let id = Uuid::new_v4();
        let place = Place { epoch: 1, seq: 0 };
        let mark = json!({"action":"mark", "actor":actor, "id":id, "place":place});
        let mut input = Input {
            body: mark.to_string().into(),
            ..Input::default()
        };
        assert!(progress_request(actor, &input).is_err());
        input.headers.insert("x-motet-account", actor.parse().unwrap());
        assert_eq!(progress_request(actor, &input).unwrap(), (id, Some(place)));
        let status = json!({"action":"status", "actor":actor, "id":id});
        input.body = status.to_string().into();
        assert_eq!(progress_request(actor, &input).unwrap(), (id, None));
        for invalid in [
            json!({"action":"mark", "actor":"did:web:bob.example", "id":id, "place":place}),
            json!({"action":"mark", "actor":actor, "id":id}),
            json!({"action":"mark", "actor":actor, "id":id, "place":[1,0]}),
            json!({"action":"mark", "actor":actor, "id":id, "place":{"epoch":1,"seq":MAX_PLAY_SEQUENCE + 1}}),
            json!({"action":"status", "actor":actor, "id":id, "place":place}),
            json!({"action":"status", "actor":actor, "id":id, "scene":"other"}),
        ] {
            input.body = invalid.to_string().into();
            assert!(progress_request(actor, &input).is_err());
        }
        input.body = mark.to_string().into();
        input
            .headers
            .append("x-motet-account", "did:web:bob.example".parse().unwrap());
        assert!(progress_request(actor, &input).is_err());
        drop(input);
    }

    /// A cursor carries a position, not a document address; JSON rounding
    /// must never move a reader to a different position.
    #[test]
    fn read_input_never_accepts_an_external_target_or_lossy_cursor() {
        let id = Uuid::new_v4().to_string();
        let input: ReadInput = serde_json::from_value(json!({"id":id,"after":{"epoch":7,"seq":MAX_PLAY_SEQUENCE}}))
            .expect("last exact numeric position");
        assert_eq!(
            input.after,
            Some(Place {
                epoch: 7,
                seq: MAX_PLAY_SEQUENCE
            })
        );
        for invalid in [
            json!({"id":id,"scene":"forged"}),
            json!({"id":id,"after":{"epoch":7,"seq":8,"repo":"forged"}}),
            json!({"id":id,"after":{"epoch":7,"seq":MAX_PLAY_SEQUENCE + 1}}),
            json!({"id":id,"after":null}),
        ] {
            assert!(serde_json::from_value::<ReadInput>(invalid).is_err());
        }
    }
}
