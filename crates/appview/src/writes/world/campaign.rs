//! Campaign entries are never public, even in a public World. Only the
//! World can check a member's current duties and resolve an operation retry.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse as _, Response};
use motet_lexicons::at_motet_pilot_campaign::{CampaignInput, CampaignOutput, NSID};
use motet_lexicons::at_motet_pilot_play_campaign as host;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde_json::Value;

use super::{creation::no_store, invalid, management, member_table, turns, upstream};
use crate::api::State;
use crate::writes::post::decode_input;

const METHOD: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: 64 * 1024,
};

pub(crate) fn register(service: Service<Arc<State>>, members_play: bool) -> Service<Arc<State>> {
    service.method(METHOD, move |state, caller, input| async move {
        Ok(no_store(perform(&state, &caller, &input, members_play).await))
    })
}

async fn perform(state: &State, caller: &Caller, input: &Input, members_play: bool) -> Result<Response, XrpcError> {
    let (actor, request) = command(input)?;
    let session = management::session(state, caller, input, &actor).await?;
    let response = if request.members_only {
        if !members_play {
            return Err(XrpcError::NotFound);
        }
        member_table::send(state, &session, &request.world, host::NSID, &request, None).await?
    } else {
        management::send_public(state, &session, &request.world, host::NSID, &request).await?
    };
    Ok(Json(checked_reply(&request, &actor, response)?).into_response())
}

fn command(input: &Input) -> Result<(String, host::CampaignInput), XrpcError> {
    let form: CampaignInput = decode_input(input, "invalid campaign request")?;
    let request = host::CampaignInput {
        world: form.world,
        members_only: form.members_only,
        audience: form.audience,
        action: form.action,
        cursor: form.cursor,
        op: form.op,
        id: form.id,
        revision: form.revision,
        content: form.content,
        answer: form.answer,
        extra: form.extra,
    };
    if !request.valid() || host::CampaignInput::has_null(&input.body) {
        return Err(invalid("invalid campaign request"));
    }
    Ok((form.actor, request))
}

fn checked_reply(request: &host::CampaignInput, actor: &str, value: Value) -> Result<CampaignOutput, XrpcError> {
    let reply: CampaignOutput = turns::response_body(value)?;
    if !reply.matches(request, actor) {
        return Err(upstream());
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ACTOR: &str = "did:web:player.test";
    const WORLD: &str = "did:web:world.test";

    fn input(fields: &Value) -> Input {
        Input {
            body: fields.to_string().into(),
            ..Input::default()
        }
    }

    /// A retry must reach the World unchanged, including the operation key,
    /// the visibility choice and revision. Only the token identifies its author.
    #[test]
    fn retry_keeps_the_reviewed_change_but_not_a_caller_supplied_identity() {
        let mut save = json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "audience":"gm", "action":"save",
            "op":"edit-note", "id":"3jzfcijpj2z2a", "revision":"3jzfcijpj2z2b",
            "content":{"kind":"note", "title":"The key", "body":" null island\n", "links":[]}
        });
        let (actor, edit) = command(&input(&save)).unwrap();
        assert_eq!(actor, ACTOR);
        save.as_object_mut().unwrap().remove("actor");
        assert_eq!(serde_json::to_value(edit).unwrap(), save);
        assert!(command(&input(&save)).is_err());
        save["actor"] = json!(ACTOR);
        save["content"]["date"] = Value::Null;
        assert!(command(&input(&save)).is_err());
    }

    /// Decoding via a generic JSON map could silently keep just one of two
    /// conflicting audiences or treat a stripped selector as a public request.
    #[test]
    fn campaign_requests_need_exactly_one_audience_and_visibility() {
        let missing = json!({"actor":ACTOR, "world":WORLD, "action":"list", "audience":"members"});
        assert!(command(&input(&missing)).is_err());
        let duplicate = r#"{"actor":"did:web:player.test","world":"did:web:world.test","action":"list",
            "membersOnly":false,"audience":"gm","audience":"members"}"#;
        assert!(
            command(&Input {
                body: duplicate.into(),
                ..Input::default()
            })
            .is_err()
        );
    }

    /// Accepting a regular page here could show a journal in the inbox.
    /// A repeated ID could expose an older version of the same notice.
    #[test]
    fn pinned_read_rejects_other_entries_and_duplicate_ids() {
        let fields = json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "action":"pinned", "audience":"members"
        });
        let (actor, read) = command(&input(&fields)).unwrap();
        for (field, value) in [("audience", "gm"), ("cursor", "3jzfcijpj2z2a"), ("op", "save")] {
            let mut invalid = fields.clone();
            invalid[field] = value.into();
            assert!(command(&input(&invalid)).is_err());
        }
        let announcement = |id: &str| {
            json!({
                "id":id, "revision":id, "author":ACTOR, "attendance":[],
                "content":{"kind":"announcement", "title":"Next week", "body":"", "links":[], "pinned":true}
            })
        };
        let mut page = json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "audience":"members", "archived":false,
            "lore":true, "scenes":false, "entries":[announcement("3jzfcijpj2z2d"),announcement("3jzfcijpj2z2c")]
        });
        assert!(checked_reply(&read, &actor, page.clone()).is_ok());
        for (field, wrong) in [
            ("kind", json!("journal")),
            ("kind", json!("note")),
            ("pinned", json!(false)),
        ] {
            let mut bad = page.clone();
            bad["entries"][0]["content"][field] = wrong;
            assert_eq!(checked_reply(&read, &actor, bad).unwrap_err(), upstream());
        }
        let mut unordered = page.clone();
        unordered["entries"].as_array_mut().unwrap().reverse();
        assert_eq!(checked_reply(&read, &actor, unordered).unwrap_err(), upstream());
        let mut stale = page.clone();
        stale["entries"][0]["id"] = "3jzfcijpj2z2c".into();
        assert_eq!(checked_reply(&read, &actor, stale).unwrap_err(), upstream());
        let extra = [announcement("3jzfcijpj2z2b"), announcement("3jzfcijpj2z2a")];
        page["entries"].as_array_mut().unwrap().extend(extra);
        assert_eq!(checked_reply(&read, &actor, page).unwrap_err(), upstream());
    }

    /// A valid list of GM notes must not leak via a members request or
    /// after a visibility change, even to someone with both permissions.
    #[test]
    fn a_page_is_only_for_the_selected_player_world_and_audience() {
        let (actor, mut list) = command(&input(&json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "action":"list", "audience":"gm"
        })))
        .unwrap();
        let mut page = json!({
            "actor":ACTOR, "world":WORLD, "membersOnly":true, "audience":"gm", "archived":false,
            "lore":true, "scenes":true, "entries":[{
                "id":"3jzfcijpj2z2a", "revision":"3jzfcijpj2z2b", "author":ACTOR, "attendance":[],
                "content":{"kind":"note", "title":"The key", "body":"Hidden", "links":[]}
            }]
        });
        assert!(checked_reply(&list, &actor, page.clone()).is_ok());
        for (field, wrong) in [
            ("actor", json!("did:web:other.test")),
            ("world", json!("did:web:another.test")),
            ("membersOnly", json!(false)),
            ("lore", json!(false)),
            ("cursor", Value::Null),
        ] {
            let mut bad = page.clone();
            bad[field] = wrong;
            assert_eq!(checked_reply(&list, &actor, bad).unwrap_err(), upstream());
        }
        list.audience = "members".into();
        assert_eq!(checked_reply(&list, &actor, page.clone()).unwrap_err(), upstream());
        page["audience"] = json!("members");
        assert_eq!(checked_reply(&list, &actor, page).unwrap_err(), upstream());
    }
}
