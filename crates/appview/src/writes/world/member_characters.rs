//! Private sheets go only to the configured tenor, never to a player repo or
//! to a host selected by a World DID document alone.

use std::sync::Arc;

use atproto_lexicon::validation::syntax::validate_tid;
use axum::Json;
use axum::response::{IntoResponse as _, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use motet_lexicons::at_motet_pilot_character::Sheet;
use motet_lexicons::at_motet_pilot_membercharacters::{MemberCharactersInput, MemberCharactersOutput, NSID};
use motet_lexicons::at_motet_pilot_play_membercharacters as tenor;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};

use super::{creation::no_store, invalid, management, member_table, turns, upstream};
use crate::api::State;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: tenor::MemberCharactersInput::MAX_BODY,
};

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(METHOD, |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input) -> Result<Response, XrpcError> {
    let form: MemberCharactersInput = turns::command(input, "invalid character request")?;
    let session = management::session(state, caller, input, &form.actor).await?;
    let request = tenor::MemberCharactersInput {
        world: form.world,
        action: form.action,
        op: form.op,
        id: form.id,
        revision: form.revision,
        cursor: form.cursor,
        name: form.name,
        summary: form.summary,
        sheet: form.sheet,
        portrait: form.portrait,
        remove_portrait: form.remove_portrait,
        extra: form.extra,
    };
    if !request.valid() || !request.portrait.as_ref().is_none_or(bounded_jpeg) {
        return Err(invalid("invalid character request"));
    }
    let response = member_table::send(state, &session, &request.world, tenor::NSID, &request, None).await?;
    let reply: MemberCharactersOutput = turns::response_body(response)?;
    if !matches(&request, &form.actor, &reply) {
        return Err(upstream());
    }
    Ok(Json(reply).into_response())
}

// Check the envelope in both directions. Only the configured tenor decodes
// pixels and strips metadata, so reads cannot degrade a saved image.
fn bounded_jpeg(portrait: &tenor::Portrait) -> bool {
    STANDARD
        .decode(&portrait.jpeg)
        .is_ok_and(|bytes| motet_media::bounded_jpeg(&bytes, tenor::Portrait::MAX_BYTES, tenor::Portrait::MAX_EDGE))
}

fn matches(request: &tenor::MemberCharactersInput, actor: &str, reply: &MemberCharactersOutput) -> bool {
    if reply.world != request.world
        || reply.actor != actor
        || !reply.extra.is_empty()
        || reply
            .superseded
            .is_some_and(|later| !later || !matches!(request.action.as_str(), "create" | "update"))
        || !reply.sheet_fields.as_deref().is_none_or(Sheet::valid_fields)
        || reply.entries.len() > 100
        || !reply.entries.iter().all(|e| e.author != reply.world && e.valid())
    {
        return false;
    }
    if request.action != "list" {
        if reply.cursor.is_some() {
            return false;
        }
        if let [entry] = reply.entries.as_slice()
            && entry.portrait.as_ref().is_some_and(|portrait| !bounded_jpeg(portrait))
        {
            return false;
        }
        // Retries return current data. Edits can change the name but never the author.
        return match (request.action.as_str(), reply.entries.as_slice()) {
            ("delete", []) => true,
            ("get", [e]) => Some(&e.id) == request.id.as_ref(),
            ("create", [e]) => e.author == actor,
            ("update", [e]) => e.author == actor && Some(&e.id) == request.id.as_ref(),
            _ => false,
        };
    }
    let mut previous = request.cursor.as_ref();
    for entry in &reply.entries {
        if entry.sheet.is_some()
            || entry.summary.is_some()
            || entry.portrait.is_some()
            || previous.is_some_and(|id| id >= &entry.id)
        {
            return false;
        }
        previous = Some(&entry.id);
    }
    // The tenor scans at most 100 names and omits former members. The last
    // scanned ID can follow the last visible one, even on an empty page.
    reply.cursor.as_ref().is_none_or(|cursor| {
        validate_tid(cursor).is_ok()
            && request.cursor.as_ref().is_none_or(|start| start < cursor)
            && previous.is_none_or(|last| last <= cursor)
            && (reply.entries.len() < 100 || previous == Some(cursor))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Hidden authors can leave a short or empty page. Accept a cursor past
    /// them, but never let a stalled or backward cursor repeat a page.
    #[test]
    fn filtered_directory_pages_must_still_advance() {
        let actor = "did:web:member.test";
        let world = "did:web:world.test";
        let start = "3jzfcijpj2z2a";
        let list = serde_json::from_value(json!({"world":world,"action":"list","cursor":start})).unwrap();
        let mut reply: MemberCharactersOutput = serde_json::from_value(json!({
            "actor":actor, "world":world, "cursor":"3jzfcijpj2z2d", "entries":[
                {"author":actor,"name":"Charon","id":"3jzfcijpj2z2c","revision":"3jzfcijpj2z2c"}
            ]
        }))
        .unwrap();
        assert!(matches(&list, actor, &reply));
        reply.cursor = Some("3jzfcijpj2z2b".into());
        assert!(!matches(&list, actor, &reply));
        reply.entries.clear();
        assert!(matches(&list, actor, &reply));
        for cursor in [start, "not-a-tid"] {
            reply.cursor = Some(cursor.into());
            assert!(!matches(&list, actor, &reply));
        }
    }

    /// A valid image on a single sheet must not make it through the directory.
    /// A declared size or MIME type alone could admit an oversized frame.
    #[test]
    fn only_individual_sheets_can_return_bounded_jpegs() {
        use crate::post_images::jpeg::fixture;

        let actor = "did:web:member.test";
        let world = "did:web:world.test";
        let id = "3jzfcijpj2z2a";
        let list = serde_json::from_value(json!({"world":world,"action":"list"})).unwrap();
        let get = serde_json::from_value(json!({"world":world,"action":"get","id":id})).unwrap();
        let response = |bytes| {
            serde_json::from_value(json!({
                "actor":actor, "world":world, "entries":[{"author":"did:web:other.test", "name":"Charon",
                    "id":id,"revision":"3jzfcijpj2z2b", "portrait":{"jpeg":STANDARD.encode(bytes),"alt":"The keeper"}}]
            }))
            .unwrap()
        };
        let reply = response(fixture(512, 16));
        assert!(matches(&get, actor, &reply));
        assert!(!matches(&list, actor, &reply));
        for bad in [fixture(1, 513), fixture(513, 1), b"\xff\xd8<html>\xff\xd9".to_vec()] {
            assert!(!matches(&get, actor, &response(bad)));
        }
    }

    /// An expanded or misrouted directory response must not carry a private
    /// sheet or another account's results to the current reader.
    #[test]
    fn directory_is_only_names_for_the_requested_account_and_world() {
        let actor = "did:web:member.test";
        let world = "did:web:world.test";
        let list = serde_json::from_value(json!({"world":world,"action":"list"})).unwrap();
        let mut reply: MemberCharactersOutput = serde_json::from_value(json!({
            "actor":actor, "world":world, "entries":[{"author":"did:web:other.test", "name":"Charon",
                "id":"3jzfcijpj2z2a","revision":"3jzfcijpj2z2b"}]
        }))
        .unwrap();
        assert!(matches(&list, actor, &reply));
        assert!(!matches(&list, "did:web:other.test", &reply));
        reply.entries[0].summary = Some("The river is dry".into());
        assert!(!matches(&list, actor, &reply));
        let get = serde_json::from_value(json!({"world":world,"action":"get","id":"3jzfcijpj2z2a"})).unwrap();
        assert!(matches(&get, actor, &reply));
        reply.world = "did:web:different.test".into();
        assert!(!matches(&get, actor, &reply));
    }
}
