//! Native post RPC for the controlled members-play router only.

use std::sync::Arc;

use axum::Json;
use axum::response::{IntoResponse, Response};
use motet_lexicons::at_motet_pilot_submitmemberspost;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use serde::Deserialize;
use uuid::Uuid;

use crate::api::State;
use crate::auth::scene_continuation::SceneUse;
use crate::private_spaces::continuation_wire;
use crate::writes::post::{decode_input, decode_roll};

use super::{
    Draft, Grant, MAX_POST_BYTES, Progress, Register, RollRequest, decode_npc, decode_tid, retry, send, status,
    unavailable, validate_send,
};

const POST: Method = Method {
    nsid: at_motet_pilot_submitmemberspost::NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    // JSON can escape a single input byte as six bytes. Leave room for the
    // other fields and bound allocation before decoding the action.
    max_body: 6 * (MAX_POST_BYTES + 4096),
};
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

pub(crate) fn register(service: Service<Arc<State>>) -> Service<Arc<State>> {
    service.method(POST, handle)
}

/// The outer response layer calls this on the decoded method, even on errors.
pub(crate) fn is_method(method: &str) -> bool {
    method == POST.nsid
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Action {
    Send {
        attempt: OpaqueId,
        selection: OpaqueId,
        body: String,
        register: Register,
        #[serde(default, rename = "memberCharacter", deserialize_with = "decode_tid")]
        member_character: Option<String>,
        #[serde(default, deserialize_with = "decode_roll")]
        roll: Option<RollRequest>,
        #[serde(default, deserialize_with = "decode_npc")]
        npc: Option<Box<Grant>>,
        #[serde(default, rename = "rollPrompt", deserialize_with = "decode_tid")]
        roll_prompt: Option<String>,
    },
    Retry {
        attempt: OpaqueId,
    },
    Status {
        attempt: OpaqueId,
    },
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct OpaqueId(Uuid);

impl TryFrom<String> for OpaqueId {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let uuid = Uuid::parse_str(&raw).map_err(|_| "invalid attempt ID")?;
        if uuid.is_nil() || uuid.hyphenated().to_string() != raw {
            return Err("invalid attempt ID");
        }
        Ok(Self(uuid))
    }
}

async fn handle(state: Arc<State>, caller: Caller, input: Input) -> Result<Response, XrpcError> {
    let action = decode(&input)?;
    if !matches!(caller, Caller::AppviewSession { .. }) {
        return Err(XrpcError::AuthRequired);
    }
    let headers = &input.headers;
    let progress = match action {
        Action::Send {
            attempt,
            selection,
            body,
            register,
            member_character,
            roll,
            npc,
            roll_prompt,
        } => {
            let selection = state
                .auth
                .begin_scene_use(headers, selection.0, SceneUse::Post)
                .await
                .map_err(|error| continuation_wire::error(&error))?;
            send(
                &state,
                &caller,
                headers,
                attempt.0,
                &selection,
                Draft {
                    body,
                    register,
                    member_character,
                    roll,
                    npc,
                    roll_prompt,
                },
            )
            .await?
        }
        Action::Retry { attempt } => retry(&state, &caller, headers, attempt.0).await?,
        Action::Status { attempt } => status(&state, &caller, headers, attempt.0).await?,
    };
    output(progress)
}

fn decode(input: &Input) -> Result<Action, XrpcError> {
    let action = decode_input(input, "invalid private post action")?;
    if let Action::Send {
        body,
        register,
        member_character,
        roll,
        npc,
        roll_prompt,
        ..
    } = &action
    {
        validate_send(
            body,
            *register,
            member_character.as_deref(),
            npc.as_deref(),
            roll.as_ref(),
            roll_prompt.as_deref(),
        )?;
    }
    Ok(action)
}

fn output(progress: Progress) -> Result<Response, XrpcError> {
    // `epoch` is a u32. Do not round a u64 `seq` on the browser's behalf or
    // alter the exact stored receipt when it cannot cross this interface.
    if matches!(progress, Progress::Admitted { seq, .. } if seq > MAX_SAFE_INTEGER) {
        return Err(unavailable());
    }
    Ok(Json(progress).into_response())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const ID: &str = "bb052945-0853-4f15-828d-bde1e0a75655";

    fn input(body: &Value) -> Input {
        Input {
            body: serde_json::to_vec(body).expect("test request").into(),
            ..Input::default()
        }
    }

    #[test]
    fn retry_and_status_cannot_carry_prose_or_a_different_target() {
        for action in ["retry", "status"] {
            let request = json!({"action":action, "attempt":ID});
            assert!(decode(&input(&request)).is_ok());
            for roll in [Value::Null, json!({"count":1,"sides":20,"modifier":0})] {
                assert!(decode(&input(&json!({"action":action, "attempt":ID, "roll":roll}))).is_err());
            }
            let switched = json!({"action":action, "attempt":ID, "memberCharacter":"3k5c5oqqa2224"});
            assert!(decode(&input(&switched)).is_err());
            for field in [
                "body",
                "selection",
                "world",
                "uri",
                "cid",
                "register",
                "npc",
                "rollPrompt",
            ] {
                let mut mixed = request.clone();
                mixed
                    .as_object_mut()
                    .expect("fixture object")
                    .insert(field.into(), json!("unexpected field"));
                assert!(decode(&input(&mixed)).is_err(), "{action} accepted {field}");
            }
        }
        assert!(
            decode(&Input {
                params: vec![("attempt".into(), ID.into())],
                ..input(&json!({"action":"status", "attempt":ID}))
            })
            .is_err()
        );
    }

    #[test]
    fn send_requires_the_opaque_post_selection_and_never_takes_an_author_or_generation() {
        let request = json!({"action":"send", "attempt":ID, "selection":ID, "body":"text", "register":"in-character"});
        assert!(matches!(decode(&input(&request)), Ok(Action::Send { .. })));
        assert!(
            decode(&input(
                &json!({"action":"send", "attempt":ID, "body":"text", "register":"in-character"})
            ))
            .is_err()
        );
        for field in ["author", "world", "generation", "uri", "pds"] {
            let mut mixed = request.clone();
            mixed
                .as_object_mut()
                .expect("fixture object")
                .insert(field.into(), json!("unexpected field"));
            assert!(decode(&input(&mixed)).is_err(), "send accepted {field}");
        }
        let mut wrong = request;
        wrong
            .as_object_mut()
            .expect("fixture object")
            .insert("selection".into(), json!("00000000-0000-0000-0000-000000000000"));
        assert!(decode(&input(&wrong)).is_err());
    }

    /// A role is optional, but treating an invalid ID as omission would change the speaker.
    #[test]
    fn send_allows_only_a_private_role_on_an_in_character_post() {
        let mut request = json!({"action":"send", "attempt":ID, "selection":ID, "body":"text",
            "register":"in-character", "memberCharacter":"3k5c5oqqa2224"});
        assert!(matches!(
            decode(&input(&request)),
            Ok(Action::Send {
                member_character: Some(_),
                ..
            })
        ));
        request["register"] = json!("out-of-character");
        assert!(decode(&input(&request)).is_err());
        request["register"] = json!("in-character");
        for invalid in [
            Value::Null,
            json!(""),
            json!("at://public/at.motet.pilot.character/3k5c5oqqa2224"),
        ] {
            request["memberCharacter"] = invalid;
            assert!(decode(&input(&request)).is_err());
        }
    }

    /// A malformed choice must fail before asking for consent. Falling back
    /// to plain prose, a regular role or an unprompted roll changes the post.
    #[test]
    fn private_choices_require_one_speaker_and_an_explicit_roll() {
        let request = json!({"action":"send", "attempt":ID, "selection":ID, "body":"text",
            "register":"in-character", "roll":{"count":1,"sides":6,"modifier":0}, "rollPrompt":"3k5c5oqqa2224",
            "npc":{"grant":"3k5c5oqqa2225", "author":"did:web:owner.example", "controller":"did:web:player.example",
                   "name":"Falcon", "card":"3k5c5oqqa2226", "revision":"3k5c5oqqa2227"}});
        assert!(decode(&input(&request)).is_ok());
        for (field, value) in [
            ("register", json!("out-of-character")),
            ("memberCharacter", json!("3k5c5oqqa2223")),
            ("rollPrompt", Value::Null),
            ("rollPrompt", json!("not a request")),
            ("npc", Value::Null),
        ] {
            let mut changed = request.clone();
            changed[field] = value;
            assert!(decode(&input(&changed)).is_err());
        }
        let mut missing = request.clone();
        missing.as_object_mut().unwrap().remove("roll");
        assert!(decode(&input(&missing)).is_err());
        let mut public = request.clone();
        public["npc"]["cid"] = Value::Null;
        assert!(decode(&input(&public)).is_err());
        public["npc"].as_object_mut().unwrap().remove("revision");
        public["npc"]["cid"] = json!(atproto_dasl::compute_cid_from_json(&request).unwrap().to_string());
        assert!(decode(&input(&public)).is_err());
        let duplicate = request
            .to_string()
            .replace(r#""name":"Falcon""#, r#""name":"Lark","name":"Falcon""#);
        assert!(
            decode(&Input {
                body: duplicate.into(),
                ..Input::default()
            })
            .is_err()
        );
    }

    /// Silently dropping a malformed or duplicate roll would publish a different post.
    #[test]
    fn send_allows_one_bounded_roll_but_never_an_author_result() {
        let send = |fields: &str| {
            let body = format!(
                r#"{{"action":"send","attempt":"{ID}","selection":"{ID}",
                    "body":"text","register":"out-of-character",{fields}}}"#
            );
            decode(&Input {
                body: body.into(),
                ..Input::default()
            })
        };
        let valid = r#""roll":{"count":20,"sides":1000,"modifier":-1000}"#;
        assert!(matches!(send(valid), Ok(Action::Send { roll: Some(_), .. })));
        assert!(send(&format!("{valid},{valid}")).is_err());
        for roll in [
            "null",
            "[1,0,20]",
            r#"{"count":1,"sides":20}"#,
            r#"{"count":1,"count":2,"sides":20,"modifier":0}"#,
            r#"{"count":1,"sides":20,"modifier":0,"faces":[20],"total":20}"#,
            r#"{"count":1,"sides":20,"modifier":0,"keep":1}"#,
            r#"{"count":0,"sides":20,"modifier":0}"#,
            r#"{"count":1,"sides":1,"modifier":0}"#,
            r#"{"count":1,"sides":20,"modifier":1001}"#,
        ] {
            assert!(send(&format!(r#""roll":{roll}"#)).is_err(), "accepted {roll}");
        }
    }

    #[test]
    fn sends_over_the_provider_byte_limit_never_reach_consent_or_pin_allocation() {
        let at_limit = "é".repeat(MAX_POST_BYTES / 2);
        let request = |body: &str| {
            input(&json!({"action":"send", "attempt":ID, "selection":ID,
            "body":body, "register":"in-character"}))
        };
        assert!(decode(&request(&at_limit)).is_ok());
        assert!(decode(&request(&format!("{at_limit}a"))).is_err());
        assert!(decode(&request("  \t\n")).is_err());
    }

    #[test]
    fn an_admission_place_must_survive_browser_number_round_trips() {
        assert!(
            output(Progress::Admitted {
                epoch: u32::MAX,
                seq: MAX_SAFE_INTEGER,
                published: true,
            })
            .is_ok()
        );
        assert!(
            output(Progress::Admitted {
                epoch: 1,
                seq: MAX_SAFE_INTEGER + 2,
                published: false,
            })
            .is_err()
        );
    }
}
